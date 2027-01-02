# Splee: open-source AI SDR and cold email platform

**Paste your website. Splee finds your buyers, writes each one a personal cold email, sends it from your own mailbox and answers the replies.**

![Splee: a campaign's leads, then a hot reply in the inbox with a drafted answer and booking link](docs/media/demo.gif)

[Website](https://iweisc.github.io/splee/) | [Quick start](#quick-start) | [Everything Splee does](docs/features.md) | [Demo video (mp4)](docs/media/demo.mp4)

<table>
  <tr>
    <td width="50%"><img src="docs/media/overview.png" alt="Project overview with leads, replies, hot leads, spend and cost per hot lead"><br><sub><b>Overview.</b> Replies, meetings and the cost of each hot lead.</sub></td>
    <td width="50%"><img src="docs/media/inbox.png" alt="Inbox with a hot reply and an auto-reply draft holding the booking link"><br><sub><b>Inbox.</b> Every hot reply gets an answer drafted.</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/media/campaign.png" alt="A campaign with its find companies, find people, write emails and start steps"><br><sub><b>Campaigns.</b> Find companies, find people, write, send.</sub></td>
    <td width="50%"><img src="docs/media/leads.png" alt="Leads table with titles, companies, emails, campaigns and statuses"><br><sub><b>Leads.</b> Every decision maker and where they stand.</sub></td>
  </tr>
</table>

<sub>The screenshots show Fieldnote, a made-up company with made-up leads.</sub>

Splee is a free, open-source AI SDR (an AI outbound agent) that you host yourself, modelled on [explee.com](https://explee.com). You paste your website. An AI agent, running on Claude or ChatGPT, then researches your company, competitors and buyer segments, and finds matching companies and their decision makers on the web. It writes a personal cold email to each person and sends them from your own mailboxes within a daily email limit. It also reads the replies over IMAP and answers interested leads with your booking link.

It runs on your machine or server, with your own mailboxes and your own Claude or ChatGPT subscription. Nothing goes through a third-party outbound platform.

## Quick start

You need [Docker](https://docs.docker.com/get-docker/) and a Claude subscription or an Anthropic API key. To use ChatGPT instead, see [Running on Codex](#running-on-codex).

```sh
mkdir splee && cd splee
curl -fsSLO https://raw.githubusercontent.com/Iweisc/splee/main/deploy/docker-compose.yml
echo "APP_SECRET=$(openssl rand -hex 32)" > .env
docker compose up -d
docker compose exec api claude   # sign in to Claude, then type /exit
```

Open http://localhost:3333, sign up and paste a website. The first account in an organization is its owner.

The first start takes a minute or two, because it installs Claude Code in the `api` container. If the last command says `claude` isn't found, wait a little and run it again. To use an API key instead of signing in, skip that command, add `ANTHROPIC_API_KEY=<your key>` to `.env` and run `docker compose up -d` again.

Every setting under [Configuration](#configuration) goes in the same `.env`. To fill the company database, add `OPERATOR_EMAILS=<the email you signed up with>`, run `docker compose up -d` and load a small country like LU from a project's Companies page. To update, run `docker compose pull && docker compose up -d`.

To run Splee from source, see [Development](#development).

### Running on Codex

Splee can run on OpenAI's Codex instead of Claude, with a ChatGPT subscription or an OpenAI API key. Pick a GPT model in `.env` before the first `docker compose up -d`, and sign in to Codex instead of Claude:

```sh
echo "AGENT_MODEL=gpt-6.2-sol" >> .env
docker compose up -d
docker compose exec api codex login --device-auth
```

To use an API key, run `docker compose exec -T api codex login --with-api-key` with the key on its standard input. Codex reports tokens and not costs, so Splee works out each run's cost, and its spending limits, from OpenAI's API prices.

## Features

- **Finds leads.** The agent profiles your company, proposes buyer segments, and finds matching companies and their decision makers. It flags the ones that are hiring, just raised money, use a competitor's tool or visited your site.
- **Writes each email.** Every lead gets a personal first email and follow-ups in their own language. Campaigns can A/B test angles and keep the winner.
- **Sends from your mailboxes.** It rotates SMTP, Google and Microsoft mailboxes under daily limits, warms them up, and sends only on the days and hours you set.
- **Answers replies.** It sorts replies into hot, question, not interested, out of office, unsubscribe or bounce, and drafts an answer with your booking link. You approve each one or let them go out.
- **Protects your domain.** It keeps a suppression list, adds an unsubscribe link to every outreach email, checks DNS and blocklists, and pauses a mailbox that bounces too much.
- **Runs on its own if you want.** Autopilot keeps campaigns stocked within a monthly AI budget, and plays act when a company raises money, posts a job or visits your site.
- **Takes deals to won.** It has a pipeline with call briefs, close plans and follow-ups on quiet deals, or it sends hot leads to HubSpot, Salesforce, Pipedrive, Attio and other CRMs.
- **Works from a chat.** An MCP server connects Claude, ChatGPT, Claude Code and Cursor. There's also a REST API, webhooks, and apps for Zapier, Make and n8n that you install from [`integrations/`](integrations).

[Everything Splee does](docs/features.md) covers each of these in full, plus LinkedIn and SMS steps, website chat, social posts, calls, coaching, targets and every integration.

## How Splee compares

**Is Splee an open-source alternative to Explee?** Yes. Explee is a hosted AI cold email agent, and Splee does the same job from your own server: you paste a website and get buyer segments, leads, written emails and answered replies. Splee is free under the AGPL and sends from your own mailboxes.

**Can it replace Instantly, Smartlead or lemlist?** Yes. As self-hosted cold email software, Splee rotates mailboxes under daily limits, warms them up, threads follow-ups, A/B tests angles and shows every reply in one inbox. It also finds the leads and writes the emails. Paste an API key from any of the three and your campaigns, leads and blocklist come over. The website compares Splee with [Instantly](https://iweisc.github.io/splee/instantly-alternative/), [Smartlead](https://iweisc.github.io/splee/smartlead-alternative/), [lemlist](https://iweisc.github.io/splee/lemlist-alternative/) and [Apollo](https://iweisc.github.io/splee/apollo-alternative/), with prices and limits.

**Is it an AI SDR?** Yes. The agent researches your market, finds decision makers, writes to each one, classifies the replies and answers interested leads with your booking link. You choose whether it waits for your approval on every draft.

**Is it an Apollo alternative for lead generation?** For finding leads and running sequences, yes. Splee ships no contact database. The agent finds companies and people on the web and through LinkedIn people search, the email finders you connect fill in addresses, and you can load every business with a website in a country from Overture Maps' open data.

**Does it work from Claude, ChatGPT, Claude Code or Cursor?** Yes. Splee's MCP server lets you search companies, start campaigns, find people and approve emails from a chat. ChatGPT and Claude.ai connect with its URL and a sign-in, Claude Code and Cursor with an API key.

[![Splee MCP server on Glama](https://glama.ai/mcp/servers/Iweisc/splee/badges/score.svg)](https://glama.ai/mcp/servers/Iweisc/splee)

## Configuration

With Docker, settings go in the `.env` beside `docker-compose.yml`. From source, the backend reads `backend/.env`, and the frontend reads its own environment.

| Variable | Default | What it does |
|---|---|---|
| `DATABASE_URL` | required | Postgres connection string. |
| `APP_SECRET` | required | Encrypts mailbox passwords. Set a long random value (`openssl rand -hex 32`) before you connect a real mailbox, and keep it, because changing it makes the saved passwords unreadable. With an `https://` `PUBLIC_URL` the API won't start on the example value or anything shorter than 32 characters. |
| `PUBLIC_URL` | `http://localhost:3333` | Where the app is served. Used for unsubscribe, invite and inbox links in emails, and as the address ChatGPT and Claude.ai sign in to the MCP server at. An `https://` URL also makes the sign-in cookie HTTPS-only. |
| `UNSUBSCRIBE_URL` | `PUBLIC_URL` | Where unsubscribe links in emails point, when the app itself isn't reachable from the internet. That host must serve `/unsubscribe/<token>` and pass `POST /api/unsubscribe/<token>` to the API. `deploy/unsubscribe-worker` is a Cloudflare Worker that does both and queues each unsubscribe until Splee takes it. |
| `BIND_ADDR` | `127.0.0.1:8787` | Address the API listens on. |
| `AGENT_MODEL` | `claude-sonnet-5-5` | Model for every agent run. One that starts with `gpt-`, like `gpt-6.2-sol`, runs on Codex instead of Claude. Website chat and describing companies in words use a small model of the same maker. |
| `AGENT_CONCURRENCY` | `2` | How many agent runs execute at once. |
| `SENDING_ENABLED` | `true` | `false` stops the sender, so approved emails, follow-ups, auto-replies and social posts wait. IMAP polling, agent runs and notification emails to your team still run. |
| `OPEN_SIGNUP` | `true` | `false` makes sign-up invite-only once the first account exists. Every account can run agents on your Claude or ChatGPT subscription, so turn this off on a public server. |
| `PUBLIC_AGENT` | `true` | `false` turns off the home page demo, the company explorer and the support chat for signed-out visitors, which otherwise run the agent on your Claude or ChatGPT subscription within hourly limits per visitor. |
| `BIRD_BIN` | unset | Path to the [bird](https://www.npmjs.com/package/@steipete/bird) CLI (`npm i -g @steipete/bird`). When set, research runs can search and read X, and projects can connect an X account to post from. |
| `OPERATOR_EMAILS` | unset | Comma-separated emails of the people who run this Splee. They can load countries into the company database from the Companies page. Every organization shares that database, so nobody else can. |
| `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | unset | A Google OAuth client, so people can connect Gmail and Google Workspace mailboxes by signing in. Without both, the Mailboxes page doesn't offer it. See "Running it for real". |
| `MICROSOFT_CLIENT_ID`, `MICROSOFT_CLIENT_SECRET` | unset | A Microsoft Entra app, the same for Microsoft 365 and Outlook.com mailboxes. Projects also connect Dynamics 365 Sales through it. |
| `TUMBLR_CLIENT_ID`, `TUMBLR_CLIENT_SECRET` | unset | A Tumblr app, so projects can connect Tumblr by signing in. Without both, the integrations page doesn't offer Tumblr. See "Running it for real". |
| `SALESFORCE_CLIENT_ID`, `SALESFORCE_CLIENT_SECRET` | unset | A Salesforce connected app, so projects can send leads to Salesforce by signing in. Without both, the integrations page doesn't offer it. See "Running it for real". |
| `ZOHO_CLIENT_ID`, `ZOHO_CLIENT_SECRET` | unset | A Zoho API client, the same for Zoho CRM. |
| `SEC_USER_AGENT` | unset | The User-Agent Splee sends to SEC EDGAR to find the Form D filings of companies that just raised money. EDGAR asks for your organization's name and a contact email, like `Acme Sales admin@acme.com`. Without it, Splee skips SEC filings and only reads companies' own blogs for news. |
| `VAPID_PUBLIC_KEY`, `VAPID_PRIVATE_KEY` | unset | The key pair browser push notifications are signed with, in the base64url form `npx web-push generate-vapid-keys` prints. Without both, Splee makes one on first use and keeps it encrypted in the database. Push needs PUBLIC_URL on `https://`. |
| `VAPID_SUBJECT` | `PUBLIC_URL` | How push services can reach whoever runs this Splee, a `mailto:` or `https:` URL. Apple's push service turns away a `localhost` one. |
| `IPINFO_TOKEN` | unset | An [IPinfo](https://ipinfo.io) token for finding the companies behind website visitors. Without it, Splee reads each IP's reverse DNS name and its network's RDAP record, which is free but names fewer companies. |
| `MICROSOFT_TENANT` | `common` | The Entra tenant people sign in through. `common` takes work and personal accounts. Set your tenant's ID to only take your own organization's. |
| `SLACK_CLIENT_ID`, `SLACK_CLIENT_SECRET`, `SLACK_SIGNING_SECRET` | unset | The Splee Slack app, so an organization can add it to its workspace on the Notifications page and act on hot replies and email drafts from Slack. Without all three, nothing about it shows. See "Running it for real". |
| `SLACK_API_URL` | `https://slack.com/api` | Where Splee reaches Slack's Web API. Only set it to point a test server at a fake. |
| `PORKBUN_API_URL` | `https://api.porkbun.com/api/json/v3` | Where Splee reaches Porkbun. Only set it to point a test server at a fake. |
| `PLACES_API_URL` | `https://places.googleapis.com` | Where Splee reaches Google's Places API (New). Only set it to point a test server at a fake. |
| `SEC_API_URL` | | Sends EDGAR's search and filing requests to this server instead, paths unchanged. Only set it to point a test server at a fake. |
| `NEWS_SITES_URL` | | Reads companies' homepages and blog feeds for news from this server instead, each under `/site/{domain}`. Only set it to point a test server at a fake. |
| `LOCAL_SITES_URL` | | Reads the websites of businesses added from Google Maps from this server instead, each under `/site/{domain}`. Only set it to point a test server at a fake. |
| `TWILIO_API_URL` | | Sends every Twilio call, messages and templates alike, to this server instead, path unchanged. Only set it to point a test server at a fake. |
| `AIRCALL_API_URL` | | Sends every Aircall request to this server instead, under `/aircall/v1`. Only set it to point a test server at a fake. |
| `DIALPAD_API_URL` | | Sends every Dialpad request to this server instead, under `/dialpad`. Only set it to point a test server at a fake. |
| `JUSTCALL_API_URL` | | Sends every JustCall request to this server instead, under `/justcall`. Only set it to point a test server at a fake. |
| `EMAIL_API_URL` | | Sends every email finder and verifier call to this server instead, path unchanged. Only set it to point a test server at a fake. |
| `RUST_LOG` | unset | Log filter, e.g. `splee=debug,tower_http=info`. |
| `API_URL` (frontend, build time) | `http://127.0.0.1:8787` | Where the Next.js server proxies `/api/*`. `next build` bakes it in, so set it when you build, not when you start. |
| `NEXT_PUBLIC_SOURCE_URL` (frontend, build time) | `https://github.com/Iweisc/splee` | Where the "Source code" links in the footer and sidebar point. If you run a modified version for other people, the AGPL requires you to point this at your source. |

bird reads X with the cookies of a browser that is logged into x.com, so the agent sees X as that account. Pick the browser in `~/.config/bird/config.json5`. A project that connects its own X account on the Integrations page gets searched and posted as that account instead, with the cookies it pasted and none of the server's.

## Running it for real

The quick start is for your own machine. To run Splee for a team with Docker, keep the quick start's setup and set `PUBLIC_URL`, `OPEN_SIGNUP` and `PUBLIC_AGENT` in `.env` as step 2 describes, then follow the steps from HTTPS on. To run it without Docker, follow all of them:

1. **Postgres.** Use a database with its own strong password. The compose file's password is public and only meant for local development.
2. **Backend.** Build it with `(cd backend && cargo build --release)` and start it with `(cd backend && ./target/release/splee)` as a user whose `claude` CLI, or `codex` with a GPT model, is signed in. It reads `.env` from the directory it starts in and applies migrations on start. Set `DATABASE_URL` to that database, `PUBLIC_URL` to the `https://` address people will use and `APP_SECRET` to the output of `openssl rand -hex 32`. With an `https://` `PUBLIC_URL` the API refuses the example secret and makes the sign-in cookie HTTPS-only. Set `OPEN_SIGNUP=false` too, so the first account can still sign up and everyone after it needs an invite, and `PUBLIC_AGENT=false` unless you want strangers to try the demo. Keep `BIND_ADDR` on loopback or a private network, because browsers only need to reach the frontend.
3. **Frontend.** Build it with `API_URL` pointing at the backend, `(cd frontend && pnpm install && API_URL=http://127.0.0.1:8787 pnpm build)`, then start it with `(cd frontend && pnpm start)` on port 3333.
4. **HTTPS.** Put a reverse proxy such as Caddy or nginx in front of port 3333 for `PUBLIC_URL`'s host. Only the frontend needs to be public, because it proxies `/api/*` to the backend. The proxy must set `X-Forwarded-For`, because the hourly limits on the public demo, explorer and support chat count each visitor by its last entry. Caddy does this by default, and nginx needs `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`. Without it, visitors can pick their own address and run up your Claude usage. The OpenAPI spec and llms.txt give the API's address as the one they were fetched at, which nginx only passes on with `proxy_set_header Host $host;` and `proxy_set_header X-Forwarded-Proto $scheme;`.
5. **Monitoring.** Point an uptime monitor at `https://<your host>/api/health`. It returns 200 when the frontend, the backend and Postgres all answer.
6. **Backups.** Back up the database and keep `APP_SECRET` with it. Mailbox passwords in a backup can't be decrypted without the secret they were saved with.
7. **Forgotten passwords.** "Forgot your password?" on the sign-in page emails a reset link when the person's team has a connected mailbox. Without one, run `(cd backend && ./target/release/splee reset-password person@example.com)`, which prints a new random password, signs that person out everywhere and clears their failed sign-ins. It's safe to run while the server is up. They can change the password under Account.
8. **Signing in with Google and Microsoft.** To offer Connect Google and Connect Microsoft on the Mailboxes page, and Continue with Google and Continue with Microsoft on the sign-in and sign-up pages, register an app with each and restart the backend. Register two redirect URIs with each app: `PUBLIC_URL` + `/api/mailboxes/oauth/callback` for mailboxes and `PUBLIC_URL` + `/api/auth/sso/callback` for signing in to Splee, like `https://splee.example.com/api/mailboxes/oauth/callback` and `https://splee.example.com/api/auth/sso/callback`. Each must match what you register exactly. Signing in to Splee only asks for `openid`, `email` and `profile`. Someone whose Google or Microsoft address matches an existing account is linked to it only when the provider vouches for the address. Microsoft does that for personal accounts, and for work accounts only when you add the optional `xms_edov` claim to the ID token under Token configuration. Otherwise they sign in with their password and connect the provider under Account. New accounts follow `OPEN_SIGNUP`, and two-factor sign-in still asks for its code. For a mailbox, Splee keeps the refresh token encrypted with `APP_SECRET`, like a password. When a provider signs it out, because someone changed their password or removed its access, the mailbox stops, says so on the Mailboxes page and in the daily digest, and waits for Reconnect.
   - **Google.** In the [Google Cloud console](https://console.cloud.google.com/), pick or create a project. Under Google Auth Platform, go to Branding and fill in the app name and support email, then Audience: Internal if only your Workspace's mailboxes connect, otherwise External, adding each address under Test users until the app is verified. Under Data Access, add the scope `https://mail.google.com/`. Under Clients, create a client of type Web application, add both redirect URIs above under Authorized redirect URIs and put its ID and secret in `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`. `https://mail.google.com/` is a restricted scope, so an External app outside testing needs Google's verification and a security assessment. Internal apps don't.
   - **Microsoft.** In the [Microsoft Entra admin center](https://entra.microsoft.com/), go to App registrations, New registration. Under Supported account types pick "Accounts in any organizational directory and personal Microsoft accounts" (or your organization only, with `MICROSOFT_TENANT` set to its tenant ID), and add both redirect URIs above as Web platform URIs. Under Certificates & secrets, create a client secret, and put the app's Application (client) ID and the secret's value in `MICROSOFT_CLIENT_ID` and `MICROSOFT_CLIENT_SECRET`. Under API permissions, add the delegated Microsoft Graph permissions `offline_access`, `openid`, `email`, `profile`, `IMAP.AccessAsUser.All` and `SMTP.Send`, then grant admin consent if your tenant requires it. Microsoft 365 also needs Authenticated SMTP turned on for each mailbox in the Microsoft 365 admin center (Users, Mail, Manage email apps), since signing in doesn't change that setting. A client secret expires, after at most two years. Put the new one in before then, or every Microsoft mailbox stops and has to reconnect.
9. **Slack app.** To offer Add to Slack on the Notifications page, create the app from [`docs/slack-app-manifest.yml`](docs/slack-app-manifest.yml): at [api.slack.com/apps](https://api.slack.com/apps) choose Create New App, From a manifest, and paste it with `https://splee.example.com` replaced by your `PUBLIC_URL`. It sends button presses to `PUBLIC_URL` + `/api/slack/interactions`, brings people back to `PUBLIC_URL` + `/api/slack/oauth/callback` after they add it, and asks for the bot scopes `chat:write`, `chat:write.public`, `channels:read`, `groups:read`, `commands`, `users:read` and `users:read.email`. Under Basic Information, put the Client ID, Client Secret and Signing Secret in `SLACK_CLIENT_ID`, `SLACK_CLIENT_SECRET` and `SLACK_SIGNING_SECRET` and restart the backend. For workspaces other than the one you made it in, turn on public distribution under Manage Distribution. An admin adds Splee to one workspace per organization, and each project picks a channel. Hot replies post there with the drafted answer and Send reply, Edit, Snooze 1 day and Open in Splee. At 08:00 UTC each project with emails waiting for approval gets a list with Approve all for each campaign, and Approve and Skip on each email when there are five or fewer. Splee checks Slack's signature on every press, acts only for the Splee member with the same email address as the person in Slack, and turns everyone else away. The bot token is stored encrypted with `APP_SECRET`, and Disconnect revokes it.
10. **Tumblr.** To offer Connect Tumblr on the integrations page, [register an app with Tumblr](https://www.tumblr.com/oauth/apps) with `PUBLIC_URL` + `/api/social/oauth/tumblr/callback` as its OAuth2 redirect URL, put its OAuth consumer key and secret in `TUMBLR_CLIENT_ID` and `TUMBLR_CLIENT_SECRET`, and restart the backend.
11. **Salesforce, Zoho CRM and Dynamics 365 Sales.** Projects connect these CRMs by signing in on the integrations page, which sends people back to `PUBLIC_URL` + `/api/crm/oauth/callback`. Register that redirect URL exactly with each and restart the backend. Splee keeps the refresh tokens encrypted with `APP_SECRET`. When a CRM signs Splee out, the integrations page says so and offers Reconnect, and new leads don't reach that CRM until someone does.
   - **Salesforce.** In Setup, App Manager, create a connected app (or an external client app) with OAuth on, the callback URL above, the scopes "Manage user data via APIs (api)" and "Perform requests at any time (refresh_token, offline_access)", and PKCE required. Put its consumer key and secret in `SALESFORCE_CLIENT_ID` and `SALESFORCE_CLIENT_SECRET`. One app serves every org, and the Sandbox org switch signs in at test.salesforce.com instead.
   - **Zoho CRM.** In the [Zoho API console](https://api-console.zoho.com/), add a Server-based Application with the redirect URL above, and under Settings turn on Multi-DC for every data centre your users are in. Put its client ID and secret in `ZOHO_CLIENT_ID` and `ZOHO_CLIENT_SECRET`.
   - **Dynamics 365 Sales.** It uses the Microsoft app from step 8. Add the redirect URL above to it as another Web platform URI, and under API permissions add the delegated Dynamics CRM permission `user_impersonation`. People enter their org's address, like `https://acme.crm.dynamics.com`, when connecting.
12. **Company database.** Put your email in `OPERATOR_EMAILS`, then pick countries under "Load a country" on any project's Companies page. Splee loads every business with a website in them from [Overture Maps](https://docs.overturemaps.org/guides/places/), an open dataset of about 88 million places, one country at a time, and shows each one's progress. You can also run `(cd backend && ./target/release/splee import-companies GB US)`, and leave out the countries to load the whole world. Both read the files over HTTPS without saving them, so they need no disk space beyond the database. They're safe to run while the server is up, and loading a country again picks up Overture's newest monthly release. Every organization on the server searches the same database and adds what it picks to its campaigns.
13. **Texts.** Each organization connects its own [Twilio](https://www.twilio.com/) account on the Integrations page, with no setup on the server. In the Twilio console, copy the Account SID and Auth token from the account's home page, and create a Standard API key under Account management, API keys & tokens. Splee calls Twilio with the API key and checks the signature on Twilio's webhooks with the auth token, which is what Twilio signs them with. Both are stored encrypted with `APP_SECRET`. Send SMS from a number you bought in Twilio or from a Messaging Service (MG...), which US numbers need with an approved A2P 10DLC campaign, and WhatsApp from a sender approved under Messaging, Senders, WhatsApp senders. Then paste the webhook Splee shows, `PUBLIC_URL` + `/api/twilio/inbound`, as the "A message comes in" webhook with HTTP POST on that number, Messaging Service or WhatsApp sender. Twilio has to reach `PUBLIC_URL` and Splee checks signatures against it, so it must be the exact public address. For WhatsApp steps, create a template in Content Template Builder, wait for WhatsApp to approve it, and paste its Content SID (HX...) on the Integrations page, where you pick the lead field that fills each variable.

To start both on boot and restart them after a crash, adapt the example systemd units in [`deploy/systemd/`](deploy/systemd). Stopping the backend's unit also stops any `claude` or `codex` processes it started. Run a single backend per database (see below), and if you change the code, point `NEXT_PUBLIC_SOURCE_URL` at your source as the AGPL requires.

## How it works

```
frontend/  Next.js 16, React 19, Tailwind 4. Proxies /api/* to the backend, so the session cookie is same-origin.
backend/   Rust: Axum 0.8, sqlx, Postgres. Runs the API and the background workers in one process.
SPEC.md    Endpoints, data contract, agent pipeline and workers.
```

The agent uses the local `claude` CLI through [`claude-agent-sdk-rs`](https://github.com/tyrchen/claude-agent-sdk-rs). Each call runs in a temp directory without your Claude settings. With a GPT model it uses `codex app-server` instead, which gets no file access and can't run commands. Codex does read your `~/.codex` settings, so from source set `CODEX_HOME` in `backend/.env` to an empty folder and sign in there with `CODEX_HOME=<folder> codex login`. Research calls can only use web search and fetch, plus the X tools when `BIRD_BIN` is set. Finding companies can also search the company database once it holds rows. Finding companies and people can also list a company's open roles from its job board. Social runs search and read X, Reddit, Bluesky, Mastodon, Threads, YouTube, Stack Exchange, Discourse forums, Lemmy, Nostr, Tumblr, Hashnode and LinkedIn as the project's own connected accounts instead. Writing and classification calls get no tools.

Every backend process runs the workers: the agent queue, the sender every 30 seconds, the IMAP poller, the text sender and the warmup sender every 60 seconds, the social poster and autopilot every 10 minutes, the hourly campaign optimizer and the notification digests. Run one backend per database. `SENDING_ENABLED=false` only stops the senders, warmup included, so a second backend would still poll mailboxes and process replies.

`backend/vendor/claude-agent-sdk-rs` is the crates.io 0.6.4 release with two patches. `MessageParser::parse_known` in `src/internal/message_parser.rs` lets every reader skip message types the crate doesn't know yet, because newer CLIs emit `tool_progress` and `rate_limit_event`. `src/internal/transport/subprocess.rs` spawns the CLI with `kill_on_drop`, so a timed-out call can't leave it running. Drop the `[patch.crates-io]` entry once upstream handles both.

## Browser extension

The extension lives in `extension/`. In Chrome or Edge, turn on Developer mode on the extensions page and load that folder unpacked. In Firefox, load `extension/manifest.json` as a temporary add-on from `about:debugging`. `npm run -s package` in `extension/` builds a zip to share. Sign in with your Splee address and an API key from the API keys page, which also has a shortcut to create one. The extension reads a page only when you open it, and only what that page already shows.

## Development

To run Splee from source you need Docker for Postgres, [Rust](https://rustup.rs) 1.93 or newer, Node.js 20 or newer with [pnpm](https://pnpm.io), and the [Claude Code CLI](https://docs.claude.com/en/docs/claude-code), signed in. From the repo root, run each of these in its own terminal and open http://localhost:3333:

```sh
docker compose up -d                                  # Postgres on 127.0.0.1:55432 (dev password, loopback only)
(cd backend && cp -n .env.example .env && cargo run)  # API on 127.0.0.1:8787, runs migrations on start
(cd frontend && pnpm install && pnpm dev)             # app on http://localhost:3333
```

These are the checks CI runs. Run them before you open a pull request:

```sh
(cd backend && cargo clippy --all-targets -- -D warnings && cargo test && cargo test -p claude-agent-sdk-rs --lib)
(cd frontend && pnpm lint && pnpm typecheck)
```

CI doesn't run the extension's tests, which read saved pages with each page reader. Run them when you change `extension/`:

```sh
(cd extension && npm install && npm test)
```

CI also runs the database tests that `cargo test` skips. [CONTRIBUTING.md](CONTRIBUTING.md) shows how to run them. See it for conventions and [SECURITY.md](SECURITY.md) to report a vulnerability.

## Responsible use

Splee sends real email to real people. You're responsible for following the law where you and your recipients are, including CAN-SPAM, GDPR, PECR and CASL. Splee gives you the tools for that: an unsubscribe link and header on every outreach email, a suppression list, bounce handling and daily limits. Send only to people with a legitimate business reason to hear from you. The website visitors snippet sets no cookies and sends nothing when the browser asks not to be tracked (Do Not Track or Global Privacy Control). Splee never stores a visitor's IP address, only an HMAC of it keyed with `APP_SECRET`, and deletes page views after 180 days. Mention it in your site's privacy policy all the same.

Texts have stricter rules than email. In the US, the TCPA and state laws like Florida's and Oklahoma's need the person's prior express written consent before you send a marketing text, carriers block numbers that text without an approved A2P 10DLC campaign, and fines run per message. Canada, the UK and the EU also need consent for marketing texts in most cases, and WhatsApp's Business Policy needs the person's opt-in before you message them. Only add text steps for leads who agreed to hear from you on their phone, and only import numbers you have that consent for. Splee adds a STOP line to the first text in the countries that expect one, takes a number off every list when its owner replies STOP, UNSUBSCRIBE, STOPALL, CANCEL, END or QUIT, and keeps texts inside your send hours and daily cap.

## License

[GNU Affero General Public License v3.0](LICENSE). You can self-host, modify and share Splee. If you run a modified version as a service for other people, you must offer them its source code.
