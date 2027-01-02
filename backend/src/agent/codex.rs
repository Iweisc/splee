//! Runs a call on OpenAI's Codex instead of Claude, for an AGENT_MODEL that starts with `gpt-`. Starts `codex app-server` for the
//! call and talks JSON-RPC to it over stdio, one message a line.

use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{Context, bail};
use claude_agent_sdk_rs::{McpServerConfig, SdkMcpServer};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::Ctx;
use super::sdk::{Attempt, Call, report_text, report_tool};
use crate::state::AppState;

/// Answers the support chat and turns descriptions into filters, as Haiku does on Claude.
const SMALL_MODEL: &str = "gpt-6-luna";
/// What OpenAI charges for one web search.
const SEARCH_USD: f64 = 0.01;

/// Codex features a call has no use for. Some would let a web page talk the agent into running something.
const FEATURES_OFF: [&str; 8] = ["shell_tool", "unified_exec", "hooks", "plugins", "apps", "multi_agent", "goals", "image_generation"];

/// Codex cites its searches with links inside the text, which would end up in emails.
const ANSWER_RULES: &str =
    "Your answer is read by a program. Never add citations, source links or markdown to its values unless the task asks for them.";

const SIGN_IN: &str = "On the server, run `docker compose exec api codex login --device-auth`. For an OpenAI API key, run \
                       `docker compose exec -T api codex login --with-api-key` with the key on its standard input. If you don't use Docker, \
                       leave out the part before `codex`. Then try again.";

const INITIALIZE: u64 = 1;
const ACCOUNT: u64 = 2;
const THREAD: u64 = 3;
const TURN: u64 = 4;

pub fn runs(model: &str) -> bool {
    model.starts_with("gpt-")
}

/// One attempt at `call`, whose prompt and tools the caller already put together.
pub async fn run(
    state: &AppState,
    run: Option<&Ctx>,
    call: &Call,
    prompt: &str,
    servers: HashMap<String, McpServerConfig>,
    allowed: &[String],
) -> anyhow::Result<Attempt> {
    let model = if call.small { SMALL_MODEL } else { &state.cfg.agent_model };
    let tools = Tools::list(servers, allowed).await?;
    let mut codex = Codex::start()?;
    codex
        .request(INITIALIZE, "initialize", json!({"clientInfo": {"name": "splee", "version": "1"}, "capabilities": {"experimentalApi": true}}))
        .await?;
    codex.send(&json!({"method": "initialized"})).await?;
    let account = codex.request(ACCOUNT, "account/read", json!({})).await?;
    if account["account"].is_null() && account["requiresOpenaiAuth"] == true {
        bail!("Splee isn't signed in to Codex. {SIGN_IN}");
    }
    let thread = codex.request(THREAD, "thread/start", thread(call, model, &tools.specs)).await?;
    let input = json!([{"type": "text", "text": wire_names(&task(call, prompt)), "text_elements": []}]);
    codex.request(TURN, "turn/start", json!({"threadId": thread["thread"]["id"], "environments": [], "input": input})).await?;

    let (mut answer, mut steps, mut searches, mut tokens_usd) = (String::new(), 0, 0, 0.0);
    loop {
        let message = codex.next().await?;
        let params = &message["params"];
        let item = &params["item"];
        match message["method"].as_str().unwrap_or_default() {
            "item/tool/call" => {
                steps += 1;
                let (name, input) = (params["tool"].as_str().unwrap_or_default(), &params["arguments"]);
                if let Some(ctx) = run {
                    report_tool(state, ctx, &format!("mcp__{name}"), input.clone()).await;
                }
                let result = tools.call(name, input).await;
                codex.send(&json!({"id": message["id"], "result": result})).await?;
            }
            "item/completed" if item["type"] == "webSearch" => {
                steps += 1;
                let url = item["action"]["url"].as_str();
                searches += usize::from(url.is_none());
                if let Some(ctx) = run {
                    match url {
                        Some(url) => report_tool(state, ctx, "WebFetch", json!({"url": url})).await,
                        None => report_tool(state, ctx, "WebSearch", json!({"query": item["query"]})).await,
                    }
                }
            }
            "item/completed" if item["type"] == "agentMessage" => {
                let text = item["text"].as_str().unwrap_or_default();
                match run {
                    Some(ctx) if item["phase"] == "commentary" => report_text(state, ctx, text).await,
                    _ => answer = text.to_string(),
                }
            }
            // Codex retries a turned down sign-in for 20 seconds. That can renew a ChatGPT one, but a wrong API key stays wrong.
            "error" if turned_down(&params["error"]) && (params["willRetry"] == false || account["account"]["type"] == "apiKey") => {
                bail!("OpenAI turned down Splee's Codex sign-in. {SIGN_IN}");
            }
            "thread/tokenUsage/updated" => tokens_usd = usd(model, &params["tokenUsage"]["total"]),
            "turn/completed" => {
                let cost = tokens_usd + searches as f64 * SEARCH_USD;
                let (output, error) = match params["turn"]["error"]["message"].as_str() {
                    Some(error) => (None, Some(error.to_string())),
                    None => match parse(&answer, &call.schema) {
                        Ok(value) => (Some(value), None),
                        Err(e) => (None, Some(e.to_string())),
                    },
                };
                return Ok(Attempt { output, cost, error });
            }
            // Anything else Codex asks for, such as an approval. Left unanswered, it would wait for good.
            method if !message["id"].is_null() && !method.is_empty() => {
                codex.send(&json!({"id": message["id"], "error": {"code": -32601, "message": "not available"}})).await?;
            }
            _ => {}
        }
        // Codex has no limits of its own. Returning drops the process, which stops it.
        let cost = tokens_usd + searches as f64 * SEARCH_USD;
        // Claude counts a turn with several tool calls once and Codex reports each call, hence the slack.
        if steps > call.max_turns * 2 || cost > call.budget_usd {
            return Ok(Attempt { output: None, cost, error: Some(format!("it reached its limit after {steps} tool calls and ${cost:.2}")) });
        }
    }
}

/// Whether OpenAI answered 401. Codex gives the status inside whichever step failed, or only says `unauthorized`.
fn turned_down(error: &Value) -> bool {
    let info = &error["codexErrorInfo"];
    info == "unauthorized" || info.as_object().into_iter().flatten().any(|(_, step)| step["httpStatusCode"] == 401)
}

fn thread(call: &Call, model: &str, tools: &[Value]) -> Value {
    let mut params = json!({
        "model": model,
        "cwd": std::env::temp_dir(),
        "ephemeral": true,
        // No environment means no file access and no commands, whatever tools the model still lists.
        "environments": [],
        "sandbox": "read-only",
        "approvalPolicy": "never",
        "baseInstructions": wire_names(&call.system),
        "developerInstructions": ANSWER_RULES,
        "dynamicTools": tools,
        "config": {"web_search": if call.web { "live" } else { "disabled" }, "project_doc_max_bytes": 0},
    });
    if !call.web {
        // Leaves only our tools. It also removes web search, so research can't have it.
        params["isolatedDynamicTools"] = true.into();
    }
    params
}

/// The schema goes in the prompt because OpenAI's strict output mode turns down schemas with optional fields, which ours have.
fn task(call: &Call, prompt: &str) -> String {
    let limit = if call.web { format!("Use at most {} tool calls. ", call.max_turns) } else { String::new() };
    format!("{prompt}\n\n{limit}Answer with only a JSON value that matches this schema, without a code fence:\n{}", call.schema)
}

/// Codex reserves names that start with `mcp__`, so our tools go by what follows it.
fn wire_names(text: &str) -> String {
    text.replace("mcp__", "")
}

fn parse(answer: &str, schema: &Value) -> anyhow::Result<Value> {
    let answer = answer.trim();
    let json = answer.strip_prefix("```json").or(answer.strip_prefix("```")).and_then(|a| a.strip_suffix("```")).unwrap_or(answer);
    let value = serde_json::from_str(json).context("the answer was not JSON")?;
    if let Some(problem) = mismatch(&value, schema) {
        bail!("the answer did not match the schema: {problem}");
    }
    Ok(value)
}

/// What in `value` breaks the schema, as the Claude CLI would check it. Only the limits our schemas set that parsing into the
/// caller's type misses, so a new keyword in a schema needs a line here.
fn mismatch(value: &Value, schema: &Value) -> Option<String> {
    if let Some(choices) = schema["enum"].as_array()
        && !choices.contains(value)
    {
        return Some(format!("{value} is not one of {}", schema["enum"]));
    }
    let size = value.as_f64().map(|n| (n, "minimum", "maximum")).or(value.as_array().map(|a| (a.len() as f64, "minItems", "maxItems")));
    if let Some((n, min, max)) = size
        && (schema[min].as_f64().is_some_and(|min| n < min) || schema[max].as_f64().is_some_and(|max| n > max))
    {
        return Some(format!("{n} is outside {min} {} and {max} {}", schema[min], schema[max]));
    }
    let in_items = value.as_array().into_iter().flatten().find_map(|item| mismatch(item, &schema["items"]));
    in_items.or_else(|| value.as_object().into_iter().flatten().find_map(|(key, field)| mismatch(field, &schema["properties"][key])))
}

/// What the tokens cost at OpenAI's API prices of January 2027. A family's models differ, so each takes its highest price:
/// spending caps then stop a run early rather than late.
fn usd(model: &str, tokens: &Value) -> f64 {
    let (input, cached, output) = match model.rsplit('-').next() {
        Some("luna") => (0.2, 0.02, 1.2),
        Some("terra") => (1.0, 0.05, 5.0),
        Some("sol") => (2.0, 0.2, 10.0),
        _ => (10.0, 1.0, 50.0),
    };
    let count = |key: &str| tokens[key].as_f64().unwrap_or(0.0);
    let from_cache = count("cachedInputTokens");
    ((count("inputTokens") - from_cache) * input + from_cache * cached + count("outputTokens") * output) / 1_000_000.0
}

struct Tools {
    specs: Vec<Value>,
    /// The server behind each tool, and the tool's name there.
    servers: HashMap<String, (Arc<dyn SdkMcpServer>, String)>,
}

impl Tools {
    async fn list(configs: HashMap<String, McpServerConfig>, allowed: &[String]) -> anyhow::Result<Self> {
        let allowed: HashSet<String> = allowed.iter().map(|name| wire_names(name)).collect();
        let (mut specs, mut servers) = (vec![], HashMap::new());
        for (server_name, config) in configs {
            let McpServerConfig::Sdk(server) = config else { bail!("{server_name} is not an in-process tool server") };
            let list = server.instance.handle_message(json!({"id": 1, "method": "tools/list"})).await?;
            for tool in list["result"]["tools"].as_array().context("a tool server listed no tools")? {
                let tool_name = tool["name"].as_str().context("a tool has no name")?;
                let name = format!("{server_name}__{tool_name}");
                if allowed.contains(&name) {
                    specs.push(json!({"type": "function", "name": name, "description": tool["description"], "inputSchema": tool["inputSchema"]}));
                    servers.insert(name, (server.instance.clone(), tool_name.to_string()));
                }
            }
        }
        Ok(Self { specs, servers })
    }

    async fn call(&self, name: &str, input: &Value) -> Value {
        let result = match self.servers.get(name) {
            Some((server, tool)) => server
                .handle_message(json!({"id": 1, "method": "tools/call", "params": {"name": tool, "arguments": input}}))
                .await
                .map_err(|e| e.to_string()),
            None => Err(format!("there is no tool {name}")),
        };
        let (ok, text) = match result {
            Ok(response) => {
                let result = &response["result"];
                let parts = result["content"].as_array().into_iter().flatten().filter_map(|part| part["text"].as_str());
                (result.is_object() && result["isError"] != true, parts.collect::<Vec<_>>().join("\n"))
            }
            Err(e) => (false, e),
        };
        json!({"success": ok, "contentItems": [{"type": "inputText", "text": text}]})
    }
}

struct Codex {
    /// Killed when this drops, so a cancelled or timed out run stops spending.
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Codex {
    fn start() -> anyhow::Result<Self> {
        let mut child = Command::new("codex")
            .arg("app-server")
            .args(FEATURES_OFF.iter().flat_map(|feature| ["--disable", feature]))
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("could not start the Codex CLI")?;
        let stdin = child.stdin.take().expect("piped");
        let lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        Ok(Self { _child: child, stdin, lines })
    }

    async fn send(&mut self, message: &Value) -> anyhow::Result<()> {
        self.stdin.write_all(format!("{message}\n").as_bytes()).await.context("could not write to the Codex CLI")
    }

    async fn next(&mut self) -> anyhow::Result<Value> {
        let line = self.lines.next_line().await.context("Codex CLI stream failed")?.context("Codex CLI exited without a result")?;
        serde_json::from_str(&line).context("the Codex CLI sent something other than JSON")
    }

    /// Sends a request and waits for its result. Notifications that arrive first are dropped: before the turn starts, none matter.
    async fn request(&mut self, id: u64, method: &str, params: Value) -> anyhow::Result<Value> {
        self.send(&json!({"id": id, "method": method, "params": params})).await?;
        loop {
            let mut message = self.next().await?;
            if message["id"] != id || message.get("method").is_some() {
                continue;
            }
            if let Some(error) = message["error"]["message"].as_str() {
                bail!("Codex turned down {method}: {error}");
            }
            return Ok(message["result"].take());
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{parse, runs, turned_down, usd};

    #[test]
    fn only_gpt_models_run_on_codex() {
        assert!(runs("gpt-6.2-sol"));
        assert!(!runs("claude-sonnet-5-5") && !runs("sonnet") && !runs(""));
    }

    #[test]
    fn an_answer_has_to_match_the_schema() {
        let schema = json!({"type": "object", "properties": {
            "kind": {"type": "string", "enum": ["hot", "cold"]},
            "scores": {"type": "array", "maxItems": 2, "items": {"type": "integer", "minimum": 0, "maximum": 100}},
        }});
        let hot = json!({"kind": "hot"});
        assert_eq!(parse("{\"kind\": \"hot\"}", &schema).unwrap(), hot);
        assert_eq!(parse("```json\n{\"kind\": \"hot\"}\n```", &schema).unwrap(), hot);
        assert!(parse("{\"kind\": \"warm\"}", &schema).unwrap_err().to_string().contains("did not match the schema"));
        assert!(parse("{\"kind\": \"hot\", \"scores\": [5, 101]}", &schema).unwrap_err().to_string().contains("101 is outside"));
        assert!(parse("{\"kind\": \"hot\", \"scores\": [5, 6, 7]}", &schema).unwrap_err().to_string().contains("maxItems"));
        assert!(parse("Here you go", &schema).unwrap_err().to_string().contains("was not JSON"));
    }

    #[test]
    fn a_wrong_key_is_told_apart_from_a_lost_connection() {
        // What Codex 0.180 sends for a wrong API key, while it retries and when it gives up.
        assert!(turned_down(&json!({"codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": 401}}})));
        assert!(turned_down(&json!({"codexErrorInfo": {"httpConnectionFailed": {"httpStatusCode": 401}}})));
        assert!(!turned_down(&json!({"codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": null}}})));
        assert!(!turned_down(&json!({"codexErrorInfo": "usageLimitExceeded"})));
    }

    #[test]
    fn cached_input_costs_less() {
        let tokens = json!({"inputTokens": 1_000_000, "cachedInputTokens": 500_000, "outputTokens": 100_000});
        assert!((usd("gpt-6.2-sol", &tokens) - 2.1).abs() < 1e-9);
        assert!(usd("gpt-7", &tokens) > usd("gpt-6.2-sol", &tokens));
    }
}
