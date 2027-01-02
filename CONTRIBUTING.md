# Contributing to Splee

Thanks for helping. Bug reports, fixes, features and docs are all welcome. Before you put a lot of work into a new feature, please open an issue, so we can agree on the shape first.

## Set up

To run Splee from source you need Docker for Postgres, [Rust](https://rustup.rs) 1.93 or newer, Node.js 20 or newer with [pnpm](https://pnpm.io), and the [Claude Code CLI](https://docs.claude.com/en/docs/claude-code), signed in. From the repo root, run each of these in its own terminal and open http://localhost:3333:

```sh
docker compose up -d                                  # Postgres on 127.0.0.1:55432 (dev password, loopback only)
(cd backend && cp -n .env.example .env && cargo run)  # API on 127.0.0.1:8787, runs migrations on start
(cd frontend && pnpm install && pnpm dev)             # app on http://localhost:3333
```

Splee sends real email. Before you connect a real mailbox, use test addresses or a sink like [Mailpit](https://mailpit.axllent.org). Don't point a development backend at a database with live campaigns. Every backend process runs the sender, the IMAP poller and the agent queue. `SENDING_ENABLED=false` stops only the sender.

## Before you open a pull request

Run what CI runs:

```sh
(cd backend && cargo clippy --all-targets -- -D warnings && cargo test && cargo test -p claude-agent-sdk-rs --lib)
(cd frontend && pnpm lint && pnpm typecheck)
```

`cargo test` skips the tests that need Postgres. CI runs them too. To run them locally, start the compose database and point `DATABASE_URL` at its `postgres` database:

```sh
(cd backend && DATABASE_URL=postgres://splee:splee@127.0.0.1:55432/postgres cargo test -- --include-ignored)
```

These tests create and drop throwaway databases on that server. Without `DATABASE_URL` set they'd use the one in `backend/.env`, so never run them against a server with real data.

CI doesn't run the extension's tests, which read saved pages with each page reader. Run them when you change `extension/`:

```sh
(cd extension && npm install && npm test)
```

Then try the change in the running app. For a UI change, add a screenshot or short clip to the pull request.

## How it works

```
frontend/  Next.js 16, React 19, Tailwind 4. Proxies /api/* to the backend, so the session cookie is same-origin.
backend/   Rust: Axum 0.8, sqlx, Postgres. Runs the API and the background workers in one process.
SPEC.md    Endpoints, data contract, agent pipeline and workers.
```

The agent uses the local `claude` CLI through [`claude-agent-sdk-rs`](https://github.com/tyrchen/claude-agent-sdk-rs). Each call runs in a temp directory without your Claude settings. With a GPT model it uses `codex app-server` instead, which gets no file access and can't run commands. Codex does read your `~/.codex` settings, so from source set `CODEX_HOME` in `backend/.env` to an empty folder and sign in there with `CODEX_HOME=<folder> codex login`. Research calls can only use web search and fetch, plus the X tools when `BIRD_BIN` is set. Finding companies can also search the company database once it holds rows. Finding companies and people can also list a company's open roles from its job board. Social runs search and read X, Reddit, Bluesky, Mastodon, Threads, YouTube, Stack Exchange, Discourse forums, Lemmy, Nostr, Tumblr, Hashnode and LinkedIn as the project's own connected accounts instead. Writing and classification calls get no tools.

Every backend process runs the workers: the agent queue, the sender every 30 seconds, the IMAP poller, the text sender and the warmup sender every 60 seconds, the social poster and autopilot every 10 minutes, the hourly campaign optimizer and the notification digests. Run one backend per database. `SENDING_ENABLED=false` only stops the senders, warmup included, so a second backend would still poll mailboxes and process replies.

`backend/vendor/claude-agent-sdk-rs` is the crates.io 0.6.4 release with two patches. `MessageParser::parse_known` in `src/internal/message_parser.rs` lets every reader skip message types the crate doesn't know yet, because newer CLIs emit `tool_progress` and `rate_limit_event`. `src/internal/transport/subprocess.rs` spawns the CLI with `kill_on_drop`, so a timed-out call can't leave it running. Drop the `[patch.crates-io]` entry once upstream handles both.

## Conventions

- **Commit and PR titles** follow [Conventional Commits](https://www.conventionalcommits.org) and describe what a user gets, not what you edited. Write `fix: stop cancelled research from leaving a project stuck researching`, not `fix: add settle_research call to cancel route`. Pull requests are squash-merged, so the title becomes the commit on `main`.
- **One change per pull request.** Keep refactors apart from behavior changes.
- **The data contract** is `backend/migrations/`, `backend/src/models.rs` and `frontend/src/lib/types.ts`. Change all three together.
- **Migrations** are append-only. Add the next numbered file and never edit one that's already on `main`.
- **SQL** uses sqlx runtime queries (`sqlx::query_as::<_, T>(...)`), so you don't need a live database to build.
- **Rust formatting:** the backend isn't `rustfmt`-formatted and uses long lines on purpose. Don't run `cargo fmt` over the tree. Match the surrounding code.
- **Agent work** goes through `agent::enqueue(...)` from routes. Don't call Claude inside a request handler. The support chat is the one exception.
- **Next.js 16** has breaking changes from earlier versions. Check `frontend/node_modules/next/dist/docs/` before you rely on an API you remember.
- **Comments** explain why something is the way it is, for the next developer. Don't narrate what the code does.

`SPEC.md` describes the endpoints, the agent pipeline and the background workers. Update it when you change one of them.

## Reporting bugs

Open an issue with what you did, what you expected and what happened instead. Include your OS, how you run Splee, and any backend log lines around the failure. Remove email addresses, mailbox credentials and API keys from logs before you paste them.

Report security problems privately as described in [SECURITY.md](SECURITY.md), not in a public issue.

## License

By contributing, you agree that your contribution is licensed under the [AGPL-3.0](LICENSE), the same license as the rest of Splee.
