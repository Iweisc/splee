//! One model call: a prompt in, a typed JSON answer out. Drives the local `claude` CLI through claude-agent-sdk-rs, or
//! `codex` through codex.rs, and turns its tool calls into run events.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use claude_agent_sdk_rs::{ClaudeAgentOptions, ClaudeClient, ContentBlock, McpServerConfig, McpServers, Message, Tools};
use futures::StreamExt;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Ctx, ask, bluesky, channels, codex, directory, discourse, hashnode, hiring, lemmy, linkedin, mastodon, nostr, places, reddit, stackexchange, threads,
    tumblr, x, youtube,
};
use crate::events;
use crate::state::AppState;

/// What `Call::small` runs on. codex.rs has its own.
const SMALL_MODEL: &str = "claude-haiku-5-5";
const WEB_TOOLS: [&str; 2] = ["WebSearch", "WebFetch"];

pub struct Call {
    pub system: String,
    pub prompt: String,
    pub schema: Value,
    pub web: bool,
    /// Offers the company database tool, leaving out the companies this project already has.
    pub directory: Option<Uuid>,
    /// Offers the company database's lookalikes tool too. Only for a project with customers to match.
    pub lookalikes: bool,
    /// Offers Google Maps search through the organization's key, as (organization, project). See places.rs.
    pub places: Option<(Uuid, Uuid)>,
    /// Offers the tool that lists a company's open roles from its job board.
    pub hiring: bool,
    pub max_turns: u32,
    pub budget_usd: f64,
    pub timeout: Duration,
    /// In-process MCP servers by name, and the tools from them Claude may use. When set they replace the X tools a
    /// research call gets otherwise.
    pub servers: HashMap<String, McpServerConfig>,
    pub server_tools: Vec<String>,
    /// Runs on the small, cheap model instead of AGENT_MODEL.
    pub small: bool,
}

impl Call {
    /// A task that searches and reads the web before answering.
    pub fn research(system: impl Into<String>, prompt: impl Into<String>, schema: Value, max_turns: u32) -> Self {
        Self {
            system: system.into(),
            prompt: prompt.into(),
            schema,
            web: true,
            directory: None,
            lookalikes: false,
            places: None,
            hiring: false,
            max_turns,
            budget_usd: 1.0,
            timeout: Duration::from_secs(6 * 60),
            servers: HashMap::new(),
            server_tools: vec![],
            small: false,
        }
    }

    /// A task that only reasons over the prompt: writing, classifying, answering.
    pub fn writing(system: impl Into<String>, prompt: impl Into<String>, schema: Value) -> Self {
        Self {
            system: system.into(),
            prompt: prompt.into(),
            schema,
            web: false,
            directory: None,
            lookalikes: false,
            places: None,
            hiring: false,
            max_turns: 4,
            budget_usd: 0.25,
            timeout: Duration::from_secs(2 * 60),
            servers: HashMap::new(),
            server_tools: vec![],
            small: false,
        }
    }
}

pub(super) struct Attempt {
    pub output: Option<Value>,
    pub cost: f64,
    pub error: Option<String>,
}

/// Runs the call, retrying once when the model ends without a structured answer that parses as `T`.
/// With a run context, tool calls become events and the cost is added to the run.
pub async fn ask<T: DeserializeOwned>(state: &AppState, run: Option<&Ctx>, call: &Call) -> anyhow::Result<T> {
    let mut problem = String::new();
    for try_no in 0..2 {
        let prompt = if try_no == 0 {
            call.prompt.clone()
        } else {
            format!(
                "{}\n\nYour previous attempt ended without a valid answer ({problem}). Use at most 3 more tool calls, then return the answer.",
                call.prompt
            )
        };
        let attempt = once(state, run, call, prompt).await?;
        if let Some(ctx) = run {
            ctx.add_cost(attempt.cost).await;
        }
        match (attempt.output, attempt.error) {
            (Some(value), _) => match serde_json::from_value::<T>(value) {
                Ok(parsed) => return Ok(parsed),
                Err(e) => problem = format!("the answer did not match the schema: {e}"),
            },
            (None, Some(error)) => problem = error,
            (None, None) => problem = "no structured answer".into(),
        }
        if let Some(message) = sign_in_error(&problem) {
            return Err(anyhow!(message));
        }
        tracing::warn!(try_no, %problem, "the model returned no usable answer");
    }
    Err(anyhow!("{} did not return a usable answer ({problem})", name(state)))
}

/// What people call the agent that AGENT_MODEL picks.
fn name(state: &AppState) -> &'static str {
    if codex::runs(&state.cfg.agent_model) { "Codex" } else { "Claude" }
}

/// What to do about a CLI that isn't signed in or whose key was turned down. Most people who see it just installed Splee and
/// skipped the sign-in, and the CLI's own "Please run /login" doesn't say where. The CLI marks these only by their text.
fn sign_in_error(problem: &str) -> Option<String> {
    let signed_out = ["Not logged in", "Invalid API key", "Failed to authenticate"].iter().any(|start| problem.starts_with(start));
    signed_out.then(|| {
        format!(
            "Splee can't sign in to Claude ({problem}). On the server, run `docker compose exec api claude`, or `claude` if you don't use \
             Docker, and sign in. If you set ANTHROPIC_API_KEY or CLAUDE_CODE_OAUTH_TOKEN, check it. Then try again."
        )
    })
}

/// One attempt and no retry, for callers that pay per message and cap their spend: the answer, if it parsed as `T`, and
/// what the call cost either way.
pub async fn ask_once<T: DeserializeOwned>(state: &AppState, call: &Call) -> anyhow::Result<(Option<T>, f64)> {
    let attempt = once(state, None, call, call.prompt.clone()).await?;
    let parsed = attempt.output.and_then(|value| serde_json::from_value(value).ok());
    if parsed.is_none() {
        tracing::warn!(error = ?attempt.error, "the model returned no usable answer");
    }
    Ok((parsed, attempt.cost))
}

async fn once(state: &AppState, run: Option<&Ctx>, call: &Call, mut prompt: String) -> anyhow::Result<Attempt> {
    let tools: Vec<String> = if call.web { WEB_TOOLS.iter().map(|t| t.to_string()).collect() } else { vec![] };
    let mut allowed = tools.clone();
    let mut servers = call.servers.clone();
    allowed.extend(call.server_tools.iter().cloned());
    if let (true, true, Some(bird)) = (call.web, servers.is_empty(), &state.cfg.bird_bin) {
        servers.insert("x".to_string(), x::server(bird.clone(), None));
        allowed.extend([x::SEARCH.to_string(), x::READ.to_string()]);
        // In the task prompt, not the system prompt: the tasks' own step lists win over system guidance.
        prompt.push_str(x::GUIDANCE);
    }
    if let Some(project_id) = call.directory {
        servers.insert("directory".to_string(), directory::server(state.db.clone(), project_id, call.lookalikes));
        allowed.push(directory::SEARCH.to_string());
        prompt.push_str(directory::GUIDANCE);
        if call.lookalikes {
            allowed.push(directory::LOOKALIKES.to_string());
            prompt.push_str(directory::LOOKALIKE_GUIDANCE);
        }
    }
    if let Some((org_id, project_id)) = call.places {
        servers.insert("places".to_string(), places::server(state.clone(), org_id, project_id));
        allowed.push(places::SEARCH.to_string());
        prompt.push_str(places::GUIDANCE);
    }
    if call.hiring {
        servers.insert("hiring".to_string(), hiring::server(state.db.clone(), Arc::new(crate::jobs::Boards::new()?)));
        allowed.push(hiring::JOB_OPENINGS.to_string());
        prompt.push_str(hiring::GUIDANCE);
    }
    let late = || anyhow!("{} did not finish within {} minutes", name(state), call.timeout.as_secs().div_ceil(60));
    if codex::runs(&state.cfg.agent_model) {
        return tokio::time::timeout(call.timeout, codex::run(state, run, call, &prompt, servers, &allowed)).await.map_err(|_| late())?;
    }
    let model = if call.small { SMALL_MODEL } else { &state.cfg.agent_model };
    let opts = ClaudeAgentOptions::builder()
        // `tools` only picks built-in tools. MCP tools such as the X ones just need to be allowed.
        .tools(Tools::List(tools))
        .allowed_tools(allowed)
        .mcp_servers(McpServers::Dict(servers))
        // Never load the host user's ~/.claude settings, CLAUDE.md or plugins.
        .setting_sources(vec![])
        .cwd(std::env::temp_dir())
        .model(model)
        .system_prompt(call.system.clone())
        .max_turns(call.max_turns)
        .max_budget_usd(call.budget_usd)
        .output_format(json!({"type": "json_schema", "schema": call.schema}))
        // stderr is piped by the SDK. Reading it keeps a chatty CLI from blocking on a full pipe.
        .stderr_callback(Arc::new(|line: String| tracing::debug!(target: "claude_cli", "{}", line.trim_end())))
        .skip_version_check(true)
        .build();

    // ClaudeClient rather than query_stream: only the client answers the CLI's calls to in-process MCP tools.
    let mut guard = DisconnectOnDrop(Some(ClaudeClient::new(opts)));
    let client = guard.0.as_mut().expect("just set");
    client.connect().await.context("could not start the Claude CLI")?;
    let attempt = tokio::time::timeout(call.timeout, async {
        client.query(prompt).await.context("could not send the prompt to the Claude CLI")?;
        read_answer(state, run, client).await
    })
    .await;
    attempt.map_err(|_| late())?
}

/// Dropping a ClaudeClient does not stop the CLI: the SDK's reader task keeps it alive. So this disconnects a
/// connected client on every path, including a cancelled run, which drops `once` mid-await. Without it the CLI
/// kept working, and spending, until its turn ended. A cancel during `connect()` itself still isn't covered.
struct DisconnectOnDrop(Option<ClaudeClient>);

impl Drop for DisconnectOnDrop {
    fn drop(&mut self) {
        let (Some(mut client), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current()) else { return };
        // A CLI still mid-turn won't exit on its own, and giving up on the wait drops the child, which the vendored
        // SDK spawns with kill_on_drop.
        runtime.spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(10), client.disconnect()).await;
        });
    }
}

async fn read_answer(state: &AppState, run: Option<&Ctx>, client: &ClaudeClient) -> anyhow::Result<Attempt> {
    let mut stream = client.receive_response();
    while let Some(message) = stream.next().await {
        match message.context("Claude CLI stream failed")? {
            Message::Assistant(msg) => {
                let Some(ctx) = run else { continue };
                for block in msg.message.content {
                    match block {
                        ContentBlock::ToolUse(tool) if tool.name != "StructuredOutput" => report_tool(state, ctx, &tool.name, tool.input).await,
                        ContentBlock::Text(text) => report_text(state, ctx, &text.text).await,
                        _ => {}
                    }
                }
            }
            Message::Result(result) => {
                let error = result.is_error.then(|| result.result.clone().filter(|r| !r.is_empty()).unwrap_or(result.subtype.clone()));
                return Ok(Attempt { output: result.structured_output, cost: result.total_cost_usd.unwrap_or(0.0), error });
            }
            _ => {}
        }
    }
    Err(anyhow!("Claude CLI exited without a result"))
}

pub(super) async fn report_tool(state: &AppState, ctx: &Ctx, name: &str, input: Value) {
    let line = match name {
        "WebSearch" => format!("searching \"{}\"…", input["query"].as_str().unwrap_or_default()),
        "WebFetch" => format!("fetching {}…", short_url(input["url"].as_str().unwrap_or_default())),
        x::SEARCH => format!("searching X \"{}\"…", input["query"].as_str().unwrap_or_default()),
        x::READ => format!("reading X post {}…", short_url(input["post"].as_str().unwrap_or_default())),
        directory::SEARCH => {
            let words = ["q", "category", "city", "country"].iter().filter_map(|k| input[*k].as_str()).filter(|s| !s.trim().is_empty());
            format!("searching the company database for \"{}\"…", words.collect::<Vec<_>>().join(" "))
        }
        directory::LOOKALIKES => "finding companies like your customers in the company database…".to_string(),
        places::SEARCH => format!(
            "searching Google Maps for \"{} in {}\"…",
            input["what"].as_str().unwrap_or_default(),
            input["where"].as_str().unwrap_or_default()
        ),
        hiring::JOB_OPENINGS => format!("checking open roles at {}…", input["domain"].as_str().unwrap_or_default()),
        reddit::SEARCH => match input["subreddit"].as_str().filter(|s| !s.is_empty()) {
            Some(sr) => format!("searching r/{sr} \"{}\"…", input["query"].as_str().unwrap_or_default()),
            None => format!("searching Reddit \"{}\"…", input["query"].as_str().unwrap_or_default()),
        },
        reddit::READ => format!("reading {}…", short_url(input["thread"].as_str().unwrap_or_default())),
        bluesky::SEARCH => format!("searching Bluesky \"{}\"…", input["query"].as_str().unwrap_or_default()),
        mastodon::SEARCH => format!("searching Mastodon \"{}\"…", input["query"].as_str().unwrap_or_default()),
        linkedin::SEARCH => format!("searching LinkedIn \"{}\"…", input["query"].as_str().unwrap_or_default()),
        linkedin::PEOPLE => match input["company"].as_str().filter(|c| !c.trim().is_empty()) {
            Some(company) => format!("searching LinkedIn for people at {}…", company.trim()),
            None => format!("searching LinkedIn for {}…", input["titles"].as_str().or(input["keywords"].as_str()).unwrap_or("people")),
        },
        linkedin::PROFILE => format!("reading {}…", short_url(input["profile"].as_str().unwrap_or_default())),
        threads::SEARCH => format!("searching Threads \"{}\"…", input["query"].as_str().unwrap_or_default()),
        youtube::SEARCH => format!("searching YouTube \"{}\"…", input["query"].as_str().unwrap_or_default()),
        bluesky::READ | mastodon::READ | linkedin::READ | threads::READ => format!("reading {}…", short_url(input["post"].as_str().unwrap_or_default())),
        youtube::READ => format!("reading {}…", short_url(input["video"].as_str().unwrap_or_default())),
        stackexchange::SEARCH => format!("searching Stack Exchange \"{}\"…", input["query"].as_str().unwrap_or_default()),
        stackexchange::READ => format!("reading {}…", short_url(input["question"].as_str().unwrap_or_default())),
        discourse::SEARCH => match input["forum"].as_str().filter(|f| !f.trim().is_empty()) {
            Some(forum) => format!("searching {} \"{}\"…", short_url(forum), input["query"].as_str().unwrap_or_default()),
            None => format!("searching Discourse \"{}\"…", input["query"].as_str().unwrap_or_default()),
        },
        discourse::READ => format!("reading {}…", short_url(input["topic"].as_str().unwrap_or_default())),
        lemmy::SEARCH => format!("searching Lemmy \"{}\"…", input["query"].as_str().unwrap_or_default()),
        lemmy::READ => format!("reading {}…", short_url(input["link"].as_str().unwrap_or_default())),
        nostr::SEARCH => format!("searching Nostr \"{}\"…", input["query"].as_str().unwrap_or_default()),
        tumblr::SEARCH => format!("searching Tumblr #{}…", input["tag"].as_str().unwrap_or_default().trim_start_matches('#')),
        hashnode::SEARCH => format!("searching Hashnode #{}…", input["tag"].as_str().unwrap_or_default().trim_start_matches('#')),
        channels::DISCORD_SEARCH => format!("searching Discord \"{}\"…", input["keywords"].as_str().unwrap_or_default()),
        channels::TELEGRAM_SEARCH => format!("searching Telegram \"{}\"…", input["keywords"].as_str().unwrap_or_default()),
        nostr::READ | tumblr::READ | hashnode::READ | channels::DISCORD_READ | channels::TELEGRAM_READ => {
            format!("reading {}…", short_url(input["link"].as_str().unwrap_or_default()))
        }
        other if other.starts_with(ask::PREFIX) => ask::progress(other),
        other => format!("{other}…"),
    };
    let step = ctx.step();
    // `tool` carries the raw call for UIs that want it, `log` is the human line.
    let _ = events::emit(state, ctx.run.id, step, "tool", "", json!({"name": name, "input": input})).await;
    let _ = events::emit(state, ctx.run.id, step, "log", &line, json!({})).await;
}

/// Short single-line remarks ("Now checking the team page") read like progress lines. Longer text is
/// Claude thinking out loud and stays out of the log.
pub(super) async fn report_text(state: &AppState, ctx: &Ctx, text: &str) {
    let text = text.trim();
    if text.is_empty() || text.len() > 120 || text.contains('\n') {
        return;
    }
    let _ = events::emit(state, ctx.run.id, ctx.step(), "log", text, json!({})).await;
}

fn short_url(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest).trim_end_matches('/');
    if rest.chars().count() > 60 { format!("{}…", rest.chars().take(59).collect::<String>()) } else { rest.to_string() }
}

#[cfg(test)]
mod tests {
    use super::sign_in_error;

    #[test]
    fn a_signed_out_cli_says_where_to_sign_in() {
        // What Claude Code 2.1 answers without a sign-in, with a bad key and with a bad token.
        for problem in ["Not logged in · Please run /login", "Invalid API key · Fix external API key", "Failed to authenticate. API Error: 401 OAuth access token is invalid."] {
            let message = sign_in_error(problem).expect(problem);
            assert!(message.contains(problem) && message.contains("docker compose exec api claude"), "{message}");
        }
        assert_eq!(sign_in_error("the answer did not match the schema: missing field `email`"), None);
    }
}
