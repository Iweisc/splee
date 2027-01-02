//! Copies hot and booked leads, and leads someone talked with on a call or in a meeting, into the CRMs a project connected,
//! each with a note saying what happened, so the sales team finds them where they work. Tokens are kept encrypted like
//! mailbox passwords and never sent back to the browser.

mod affinity;
mod airtable;
mod attio;
mod baserow;
mod brevo;
mod capsule;
mod close;
mod copper;
mod dynamics;
mod espocrm;
mod folk;
mod freshsales;
mod grist;
mod teable;
mod hubspot;
mod insightly;
mod lacrm;
mod nocodb;
mod notion;
mod odoo;
mod pipedrive;
mod salesflare;
mod salesforce;
pub mod signin;
mod twenty;
mod zendesk_sell;
mod zoho;

use std::time::Duration;

use reqwest::Url;

use uuid::Uuid;

use crate::crypto;
use crate::hooks::{self, Alert};
use crate::models::Lead;
use crate::state::AppState;

/// Declares every CRM once: its variant, its module (with `check` and `push`), its name and its label.
macro_rules! crms {
    ($($variant:ident: $module:ident, $name:literal, $label:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Crm {
            $($variant,)+
        }

        impl Crm {
            /// Every CRM, in the order the integrations page lists them. Keep in sync with CRM_NAMES in
            /// frontend/src/lib/types.ts.
            pub const ALL: &[Crm] = &[$(Crm::$variant,)+];

            /// Also the prefix of its project_settings columns: {name}_token_enc, {name}_connected, {name}_error,
            /// {name}_failed_at.
            pub fn name(self) -> &'static str {
                match self {
                    $(Crm::$variant => $name,)+
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Crm::$variant => $label,)+
                }
            }

            /// Checks the CRM accepts the token, so a typo shows up when connecting and not on the first hot lead. A CRM that
            /// signs in gets a signin::Session as its token, here and in push.
            pub async fn check(self, token: &str) -> anyhow::Result<()> {
                match self {
                    $(Crm::$variant => $module::check(token).await,)+
                }
            }

            async fn push(self, token: &str, email: &str, lead: &Lead, note: &str) -> anyhow::Result<()> {
                match self {
                    $(Crm::$variant => $module::push(token, email, lead, note).await,)+
                }
            }
        }
    };
}

crms! {
    HubSpot: hubspot, "hubspot", "HubSpot";
    Salesforce: salesforce, "salesforce", "Salesforce";
    Zoho: zoho, "zoho", "Zoho CRM";
    Dynamics: dynamics, "dynamics", "Dynamics 365 Sales";
    Pipedrive: pipedrive, "pipedrive", "Pipedrive";
    Attio: attio, "attio", "Attio";
    Close: close, "close", "Close";
    Folk: folk, "folk", "folk";
    Capsule: capsule, "capsule", "Capsule";
    Brevo: brevo, "brevo", "Brevo";
    ZendeskSell: zendesk_sell, "zendesk_sell", "Zendesk Sell";
    Lacrm: lacrm, "lacrm", "Less Annoying CRM";
    Salesflare: salesflare, "salesflare", "Salesflare";
    Affinity: affinity, "affinity", "Affinity";
    Freshsales: freshsales, "freshsales", "Freshsales";
    Copper: copper, "copper", "Copper";
    Insightly: insightly, "insightly", "Insightly";
    Twenty: twenty_cloud, "twenty", "Twenty";
    TwentySelf: twenty_self, "twenty_self", "Twenty (self-hosted)";
    Espo: espocrm, "espocrm", "EspoCRM";
    Odoo: odoo, "odoo", "Odoo";
    Notion: notion, "notion", "Notion";
    Airtable: airtable, "airtable", "Airtable";
    Baserow: baserow, "baserow", "Baserow";
    NocoDb: nocodb, "nocodb", "NocoDB";
    Grist: grist, "grist", "Grist";
    Teable: teable, "teable", "Teable";
}

/// Twenty's cloud and a self-hosted Twenty share one client, which is told which it is.
mod twenty_cloud {
    use crate::models::Lead;

    pub async fn check(token: &str) -> anyhow::Result<()> {
        super::twenty::check(token, false).await
    }

    pub async fn push(token: &str, email: &str, lead: &Lead, note: &str) -> anyhow::Result<()> {
        super::twenty::push(token, false, email, lead, note).await
    }
}

mod twenty_self {
    use crate::models::Lead;

    pub async fn check(token: &str) -> anyhow::Result<()> {
        super::twenty::check(token, true).await
    }

    pub async fn push(token: &str, email: &str, lead: &Lead, note: &str) -> anyhow::Result<()> {
        super::twenty::push(token, true, email, lead, note).await
    }
}

impl Crm {
    pub fn parse(name: &str) -> Option<Crm> {
        Crm::ALL.iter().copied().find(|crm| crm.name() == name)
    }

    /// Connected by signing in on the integrations page rather than with a pasted token. See signin.
    pub fn signs_in(self) -> bool {
        matches!(self, Crm::Salesforce | Crm::Zoho | Crm::Dynamics)
    }

    /// What the CRM needs besides the token to find the account, asked for on its own. It's saved in the token, a line
    /// before it, so syncing needs nothing new.
    pub fn account(self) -> Option<&'static str> {
        match self {
            Crm::Freshsales => Some("bundle alias"),
            Crm::Copper => Some("email"),
            Crm::Insightly => Some("API URL"),
            Crm::TwentySelf | Crm::Espo | Crm::Odoo => Some("site URL"),
            Crm::Notion => Some("database link"),
            Crm::Airtable | Crm::Baserow | Crm::NocoDb | Crm::Teable => Some("table link"),
            Crm::Grist => Some("page link"),
            _ => None,
        }
    }
}

/// Adds or updates the lead in every connected CRM and puts `note` on it, with the lead's Splee deal when it has one.
/// Failures are logged and shown on the integrations page, they never fail the caller.
pub async fn sync(state: &AppState, project_id: Uuid, lead: &Lead, note: &str) {
    let Some(email) = lead.email.as_deref() else { return };
    // The column names come from Crm::name, never from input.
    let columns: Vec<String> = Crm::ALL.iter().map(|crm| format!("{}_token_enc", crm.name())).collect();
    let sql = format!("select array[{}] from project_settings where project_id = $1", columns.join(", "));
    let tokens: Option<Vec<String>> = sqlx::query_scalar(&sql).bind(project_id).fetch_optional(&state.db).await.ok().flatten();
    let Some(tokens) = tokens.filter(|t| t.iter().any(|enc| !enc.is_empty())) else { return };
    let note = match crate::deals::crm_line(&state.db, lead.id).await {
        Some(deal) => format!("{note}\n\n{deal}"),
        None => note.to_string(),
    };
    let note = note.as_str();
    for (crm, enc) in Crm::ALL.iter().copied().zip(tokens) {
        if enc.is_empty() {
            continue;
        }
        let result = match crypto::decrypt(&state.cfg.app_secret, &enc) {
            Ok(_) if crm.signs_in() => signin::push(state, project_id, crm, email, lead, note).await,
            Ok(token) => crm.push(&token, email, lead, note).await,
            Err(e) => Err(e),
        };
        if let Err(e) = &result {
            tracing::warn!(error = %e, crm = crm.name(), "crm sync failed");
        }
        hooks::record(&state.db, project_id, Alert::Crm(crm), &enc, &result).await;
    }
}

/// Checks the saved connection still works, for the Test button, and saves how it went like a sync does.
pub async fn test(state: &AppState, project_id: Uuid, crm: Crm) -> anyhow::Result<()> {
    // The column name comes from Crm::name, never from input.
    let sql = format!("select {}_token_enc from project_settings where project_id = $1", crm.name());
    let enc: String = sqlx::query_scalar(&sql).bind(project_id).fetch_optional(&state.db).await?.unwrap_or_default();
    anyhow::ensure!(!enc.is_empty(), "connect {} first", crm.label());
    let result = match crypto::decrypt(&state.cfg.app_secret, &enc) {
        Ok(_) if crm.signs_in() => signin::test(state, project_id, crm).await,
        Ok(token) => crm.check(&token).await,
        Err(e) => Err(e),
    };
    hooks::record(&state.db, project_id, Alert::Crm(crm), &enc, &result).await;
    result
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder().timeout(Duration::from_secs(20)).build()
}

const RETRY_AFTER: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(10) };

/// A 401. A CRM that signs in gets a new access token and tries once more (see signin).
#[derive(Debug, thiserror::Error)]
#[error("the API key or token is wrong or was revoked")]
struct Unauthorized;

/// Sends the request, and once more when the CRM couldn't be reached or is too busy, so a short outage doesn't lose a hot lead. Only
/// then: after a timeout or a 502 the CRM may have saved it, and a second try would add the note twice. Every request to a CRM goes
/// through here.
async fn try_twice(request: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    let again = request.try_clone();
    let sent = request.send().await;
    let refused = match &sent {
        Ok(res) => matches!(res.status(), reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE),
        Err(e) => e.is_connect(),
    };
    match again {
        Some(again) if refused => {
            tokio::time::sleep(RETRY_AFTER).await;
            again.send().await
        }
        _ => sent,
    }
}

/// Sends the request and turns a failure into a plain message: a 401 is Unauthorized, and anything else gives the CRM's own
/// message, or the status. Salesforce puts it in a list and Dynamics and Zoho one level down. reqwest's own errors quote the
/// URL, which can hold the lead's email and reads like noise on the integrations page.
async fn send(request: reqwest::RequestBuilder) -> anyhow::Result<reqwest::Response> {
    let res = try_twice(request).await.map_err(reqwest::Error::without_url)?;
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(Unauthorized.into());
    }
    let body: serde_json::Value = res.json().await.unwrap_or_default();
    let said = ["/message", "/error", "/0/message", "/error/message", "/data/0/message"].iter().find_map(|p| body.pointer(p)?.as_str());
    anyhow::bail!("{}", said.filter(|s| !s.is_empty()).map_or_else(|| status.to_string(), str::to_string))
}

/// "Sarah van Dijk" is ("Sarah", "van Dijk"). A one-word name has no last name.
fn split_name(full: &str) -> (&str, &str) {
    let full = full.trim();
    full.split_once(' ').map(|(f, l)| (f, l.trim())).unwrap_or((full, ""))
}

/// A note's first line, cut to `max` characters, for a CRM that wants a title or subject too.
fn first_line(note: &str, max: usize) -> String {
    note.lines().next().unwrap_or_default().chars().take(max).collect()
}

/// HubSpot, Pipedrive, Brevo, Insightly and Odoo render notes as HTML, so the reply is escaped and its line breaks kept.
fn note_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\n', "<br>")
}

/// A self-hosted CRM's root, whatever page of it was pasted, like https://acme.odoo.com/odoo/contacts. `https://` is
/// assumed.
fn site_root(site: &str) -> Option<Url> {
    let site = site.trim();
    let site = if site.contains("://") { site.to_string() } else { format!("https://{site}") };
    let url = Url::parse(&site).ok().filter(|u| u.host_str().is_some())?;
    Url::parse(&url.origin().ascii_serialization()).ok()
}

/// Twenty and EspoCRM read a note as markdown, so a reply's `#`, `*` or `1.` would become a heading, bold or a list. Every
/// punctuation mark is escaped, which markdown shows as written, except in a link, which they make clickable only as
/// written. Line breaks stay line breaks.
fn plain_markdown(text: &str) -> String {
    let word = |word: &str| {
        if word.starts_with("https://") || word.starts_with("http://") {
            return word.to_string();
        }
        word.chars().fold(String::new(), |mut out, c| {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
            out
        })
    };
    text.split('\n').map(|line| line.split(' ').map(word).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::{client, note_html, plain_markdown, send, site_root, split_name};

    #[test]
    fn names_split_at_the_first_space() {
        assert_eq!(split_name(" Sarah van Dijk "), ("Sarah", "van Dijk"));
        assert_eq!(split_name("Cher"), ("Cher", ""));
    }

    #[test]
    fn notes_keep_lines_and_escape_html() {
        assert_eq!(note_html("Tuesday works <3\nSarah & co"), "Tuesday works &lt;3<br>Sarah &amp; co");
    }

    #[test]
    fn replies_stay_plain_text() {
        assert_eq!(plain_markdown("# Hi *you*\n1. ok"), "\\# Hi \\*you\\*\n1\\. ok");
        assert_eq!(plain_markdown("Booked.\nhttps://app/p/1/inbox?lead=a_b"), "Booked\\.\nhttps://app/p/1/inbox?lead=a_b");
    }

    #[test]
    fn any_page_of_the_site_gives_its_root() {
        let root = |site: &str| site_root(site).map(|u| u.to_string()).unwrap_or_default();
        assert_eq!(root("https://acme.odoo.com/odoo/contacts"), "https://acme.odoo.com/");
        assert_eq!(root(" erp.acme.com "), "https://erp.acme.com/");
        assert_eq!(root("http://10.0.0.5:8069/web#action=1"), "http://10.0.0.5:8069/");
        assert_eq!(root("not a url"), "");
    }

    #[test]
    fn every_crm_sends_through_try_twice() {
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/crm")).unwrap() {
            let path = file.unwrap().path();
            let sends_itself = std::fs::read_to_string(&path).unwrap().contains(concat!(".send()", ".await"));
            assert!(!sends_itself || path.ends_with("mod.rs"), "{} sends without the retry", path.display());
        }
    }

    #[tokio::test]
    async fn a_busy_crm_gets_the_lead_once_more_and_a_failing_one_does_not() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::http::StatusCode;

        // Answers each path's status to the first request and 200 after that, counting them.
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        let app = axum::Router::new().route(
            "/{status}",
            axum::routing::post(move |axum::extract::Path(status): axum::extract::Path<u16>| {
                let first = counted.fetch_add(1, Ordering::SeqCst) == 0;
                async move { if first { StatusCode::from_u16(status).unwrap() } else { StatusCode::OK } }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        for (status, ok, tries) in [(200, true, 1), (429, true, 2), (503, true, 2), (502, false, 1), (400, false, 1), (401, false, 1)] {
            hits.store(0, Ordering::SeqCst);
            let sent = send(client().unwrap().post(format!("{base}/{status}")).json(&serde_json::json!({ "email": "ana@acme.test" }))).await;
            assert_eq!((sent.is_ok(), hits.load(Ordering::SeqCst)), (ok, tries), "{status}");
        }
    }
}
