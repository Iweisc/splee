# Splee

**The open-source AI SDR you host yourself.** Paste your website. Splee finds companies that could buy from you, writes each person a cold email, sends it from your own mailbox and drafts your answer when they reply.

![Splee: a campaign's leads, then a hot reply in the inbox with a drafted answer and booking link](docs/media/demo.gif)

[Website](https://iweisc.github.io/splee/) | [Quick start](#quick-start) | [Everything Splee does](docs/features.md) | [Demo video](docs/media/demo.mp4)

## What happens after you paste your website

1. **It works out who buys from you.** Splee reads your site, looks up your competitors and proposes groups of buyers.
2. **It finds the people.** It searches the web for companies that match and for who decides there. It flags the ones that are hiring or just raised money. Email finders you connect, like Hunter or Findymail, fill in the addresses.
3. **It writes to each one.** Each email starts from a fact about that company, like a job post or a funding round, and follow-ups go out if nobody answers. You approve the emails first, or let Splee send them.
4. **It handles the replies.** Interested people get an answer with your booking link. Anyone who unsubscribes goes on a do-not-email list.

![Inbox with a hot reply and a drafted answer holding the booking link](docs/media/inbox.png)

<sub>Fieldnote, the company in these screenshots, and its leads are made up.</sub>

## Why host it yourself

- **It's free.** There are no seats or credits to buy. You pay for your mailboxes, your server and the AI.
- **It runs on the AI plan you already have.** Use a Claude or ChatGPT subscription, or an API key.
- **Your leads stay in your database.** So do your replies and your mailbox passwords, which are encrypted.
- **It looks after your domain.** Splee warms up new mailboxes, limits what each one sends a day, and pauses one that bounces too much.
- **You can run it from a chat.** Its MCP server works with Claude, ChatGPT, Claude Code and Cursor. [![Splee MCP server on Glama](https://glama.ai/mcp/servers/Iweisc/splee/badges/score.svg)](https://glama.ai/mcp/servers/Iweisc/splee)

It also has LinkedIn and SMS steps, a sales pipeline, CRM sync, website chat and an API. [Everything Splee does](docs/features.md) has the full list.

## Quick start

You need [Docker](https://docs.docker.com/get-docker/) and a Claude subscription.

```sh
mkdir splee && cd splee
curl -fsSLO https://raw.githubusercontent.com/Iweisc/splee/main/deploy/docker-compose.yml
echo "APP_SECRET=$(openssl rand -hex 32)" > .env
docker compose up -d
docker compose exec api claude   # sign in to Claude, then type /exit
```

Open http://localhost:3333, sign up and paste your website.

If the last command says `claude` isn't found, wait a minute and run it again. Splee installs it on the first start. To use an Anthropic API key, skip that command, add `ANTHROPIC_API_KEY=<your key>` to `.env` and run `docker compose up -d` again.

To update, run `docker compose pull && docker compose up -d`.

### Use ChatGPT instead

Turn on device code login in ChatGPT's security settings. In a managed workspace, an admin does that. Then run these in place of the last two commands, and Splee works through OpenAI's Codex:

```sh
echo "AGENT_MODEL=gpt-6.2-sol" >> .env
docker compose up -d
docker compose exec api codex login --device-auth
```

To use an OpenAI API key, run `docker compose exec -T api codex login --with-api-key` with the key on its standard input.

### Running it for real

To run Splee for a team on your own domain, follow [Self-hosting Splee](docs/self-hosting.md). It covers HTTPS, backups, Google and Microsoft sign-in, the company database and every setting.

## How Splee compares

Splee does the job of [Explee](https://explee.com), Instantly, Smartlead or lemlist from your own server. If you use one of the last three, paste its API key and your campaigns, leads and blocklist come over.

Pick a hosted tool if you want a big contact database or don't want to run a server. Splee has no contact database. It searches for people, which takes longer than exporting a list.

Prices and limits side by side: [Explee](https://iweisc.github.io/splee/explee-alternative/), [Instantly](https://iweisc.github.io/splee/instantly-alternative/), [Smartlead](https://iweisc.github.io/splee/smartlead-alternative/), [lemlist](https://iweisc.github.io/splee/lemlist-alternative/), [Apollo](https://iweisc.github.io/splee/apollo-alternative/).

## Contributing

Ask questions in [Discussions](https://github.com/Iweisc/splee/discussions) and report bugs in [Issues](https://github.com/Iweisc/splee/issues). [CONTRIBUTING.md](CONTRIBUTING.md) explains how to run Splee from source and how the code fits together. Report vulnerabilities as [SECURITY.md](SECURITY.md) describes.

Splee sends real email to real people, so follow the law where you and they are. [Responsible use](docs/self-hosting.md#responsible-use) covers email, texts and visitor tracking.

Splee is licensed under the [AGPL-3.0](LICENSE). If you run a modified version for other people, you must offer them its source code.
