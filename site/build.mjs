// Builds the project website into site/dist. Run `node site/build.mjs`, then serve that folder.
// Plain strings on purpose: it's a handful of pages, and GitHub Pages only needs files.
import { cpSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const here = import.meta.dirname;
const dist = join(here, "dist");
const URL_BASE = "https://iweisc.github.io/splee/";
const REPO = "https://github.com/Iweisc/splee";
const CHECKED = "January 2, 2027";

const INSTALL = `mkdir splee && cd splee
curl -fsSLO https://raw.githubusercontent.com/Iweisc/splee/main/deploy/docker-compose.yml
echo "APP_SECRET=$(openssl rand -hex 32)" > .env
docker compose up -d
docker compose exec api claude   # sign in to Claude, then type /exit`;

const esc = (s) => s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

/** @param {{path: string, title: string, description: string, body: string, data?: object}} page */
function layout({ path, title, description, body, data }) {
  const root = path ? "../" : "./";
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${title}</title>
<meta name="description" content="${description}">
<link rel="canonical" href="${URL_BASE}${path}">
<meta property="og:type" content="website">
<meta property="og:title" content="${title}">
<meta property="og:description" content="${description}">
<meta property="og:url" content="${URL_BASE}${path}">
<meta property="og:image" content="${URL_BASE}overview.png">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#dfe9f3">
<link rel="icon" href="${root}icon.png">
<link rel="preload" href="${root}schibsted-grotesk.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="${root}style.css">
${data ? `<script type="application/ld+json">${JSON.stringify(data)}</script>` : ""}
</head>
<body>
<nav class="wrap top" aria-label="Main">
<a class="name" href="${root}">Splee</a>
<a href="${root}#install">Install</a>
<a href="${root}#compare">Compare</a>
<a href="${REPO}">GitHub</a>
</nav>
<main>
${body.replaceAll("{root}", root)}
</main>
<footer>
<div class="wrap">
<a href="${REPO}">Source code</a>
<a href="${REPO}/blob/main/docs/features.md">Everything Splee does</a>
<a href="${REPO}/discussions">Questions</a>
<a href="https://bsky.app/profile/spleehq.bsky.social">Bluesky</a>
<p>Splee is free software under the AGPL-3.0. You're responsible for following the email laws where you and your recipients are.</p>
</div>
</footer>
</body>
</html>
`;
}

const home = `
<div class="wrap pitch">
<article class="letter">
<header>
<h1>Cold email software you host yourself</h1>
<dl><dt>From</dt><dd>Splee</dd><dt>To</dt><dd>You, looking for a way to find customers</dd></dl>
</header>
<div class="text">
<p>Hi,</p>
<p><mark>You're comparing outbound tools, so I'll keep this short.</mark></p>
<p>Splee reads your website and works out who buys from you. It finds those companies and the people who decide, writes each of them an email and <mark>sends it from your own mailbox</mark>. When someone replies, it drafts your answer with your booking link.</p>
<p>It runs on your server with Docker. The code is open source and free. You bring a Claude or ChatGPT subscription, or an API key from Anthropic or OpenAI.</p>
<p>Want to try it on your own website?</p>
<p>Splee</p>
<div class="actions"><a class="button" href="#install">Install Splee</a><a class="button quiet" href="${REPO}">Read the code</a></div>
</div>
</article>
<ul class="notes">
<li>A real one opens with something true about the lead's company, like a job post, a funding round or a tool they use.</li>
<li>Gmail, Microsoft 365 or any SMTP mailbox works. Each one has a daily limit.</li>
<li>You can approve every draft before it goes out. Each outreach email has an unsubscribe link.</li>
</ul>
</div>

<figure class="film">
<div class="wrap">
<video src="{root}demo.mp4" poster="{root}overview.png" controls muted playsinline preload="none" width="1440" height="900" aria-label="Splee showing a campaign's leads, then a hot reply in the inbox with a drafted answer"></video>
<figcaption>A campaign's leads, then a hot reply with an answer drafted. Fieldnote and its leads are made up.</figcaption>
</div>
</figure>

<section class="paper" id="install">
<div class="wrap">
<h2>Install it with Docker</h2>
<div class="code"><pre tabindex="0" aria-label="Install commands"><code>${esc(INSTALL)}</code></pre><button type="button" id="copy">Copy</button></div>
<p class="after">Then open <code>http://localhost:3333</code>, sign up and paste your website. The images run on Intel, AMD and Apple silicon. For a server with its own domain, follow <a href="${REPO}/blob/main/docs/self-hosting.md">Self-hosting Splee</a>.</p>
</div>
</section>

<section>
<div class="wrap">
<div class="does">
<div><h2>It finds the leads</h2><p>The agent studies your product and competitors, proposes groups of buyers, and finds companies and decision makers on the web. It flags the ones that are hiring or just raised money.</p><p>Email finders you connect, like Hunter or Findymail, fill in the addresses.</p></div>
<img src="{root}campaign.png" loading="lazy" width="2880" height="1800" alt="A campaign with its steps: find companies, find people, write emails and start">
</div>
<div class="does">
<div><h2>It handles the replies</h2><p>Each reply is sorted as hot, a question, not interested, out of office, unsubscribe or a bounce. Hot ones get an answer drafted with your booking link.</p><p>Send the draft, edit it, or let Splee answer by itself.</p></div>
<img src="{root}inbox.png" loading="lazy" width="2880" height="1800" alt="The inbox with a hot reply and a drafted answer holding a booking link">
</div>
</div>
</section>

<section class="paper">
<div class="wrap">
<h2>Before you install it</h2>
<ul class="plain">
<li>Splee has no contact database. It searches the web for people, so building a list takes longer than exporting one.</li>
<li>It runs on Claude or OpenAI's Codex, not on local models. Runs count against your plan or API bill.</li>
<li>You look after the server, the backups and the sending domains.</li>
<li>It's a young project. The first release came out in January 2027.</li>
</ul>
</div>
</section>

<section id="compare">
<div class="wrap">
<h2>Compare it with what you use now</h2>
<ul class="others">
<li><a href="{root}explee-alternative/">Splee and Explee</a></li>
<li><a href="{root}instantly-alternative/">Splee and Instantly</a></li>
<li><a href="{root}smartlead-alternative/">Splee and Smartlead</a></li>
<li><a href="{root}lemlist-alternative/">Splee and lemlist</a></li>
<li><a href="{root}apollo-alternative/">Splee and Apollo</a></li>
</ul>
</div>
</section>
<script>
document.getElementById("copy").addEventListener("click", async (e) => {
  await navigator.clipboard.writeText(document.querySelector("pre").innerText);
  e.target.textContent = "Copied";
  setTimeout(() => (e.target.textContent = "Copy"), 2000);
});
</script>`;

const OURS = {
  Price: "Free. You pay for your server, your mailboxes and Claude or ChatGPT.",
  "Where it runs": "Your own server or computer",
  "Source code": "Open, under the AGPL-3.0",
  Warmup: "Your own mailboxes email each other, from 2 a day up to 40. There's no shared pool.",
  "Finding leads": "An agent searches the web. No contact database.",
  "AI agent": "Researches, finds leads, writes and drafts replies. Runs on your Claude or ChatGPT plan, or an API key.",
  LinkedIn: "Yes, through a Unipile account you pay for separately",
};

const MOVE = (name) => `<h2>Moving from ${name}</h2>
<p>Paste your ${name} API key into Splee and pick the campaigns you want. Each one arrives as a draft with its emails and leads, and Splee knows who was already contacted, replied, bounced or unsubscribed, so nobody gets the same email twice.</p>${name === "Smartlead" ? "<p>Smartlead includes API access from its $94 plan up.</p>" : ""}`;

const rivals = [
  {
    path: "explee-alternative/",
    name: "Explee",
    description: "An open-source Explee alternative you host yourself. How Splee and Explee compare on price, whose mailboxes send, where the leads come from and setup.",
    intro: "Explee is a hosted agent that finds companies, writes to them and charges for each email it sends. Splee was modelled on it. It's free software that does the same job from your own server and your own mailboxes.",
    theirs: ["You want to start today, without setting up mailboxes or a server.", "You want leads from a large contact database.", "You'd rather pay for each email than run anything yourself."],
    ours: ["You want the emails to come from your own address.", "You want your leads and replies in your own database.", "You already pay for Claude or ChatGPT and don't want a bill for each email on top."],
    table: {
      Price: "$0.04 for each email sent, with no subscription. New accounts get $30 of credit once they add a card.",
      "Where it runs": "Explee's servers",
      "Source code": "Closed",
      "Email accounts": "Explee's shared mailboxes by default. Your own domain with five mailboxes costs $17 a month.",
      "Finding leads": "Explee's own database, which it says has more than 105 million companies. Finding leads is free.",
      LinkedIn: "Teamscope found no LinkedIn steps",
    },
    ours_extra: { "Email accounts": "Your own mailboxes, as many as you like" },
    source: `Explee's own pages couldn't be read automatically, so its details come from two reviews, by <a href="https://kompanion.online/en/explee-review/">Kompanion</a> (December 1, 2026), which earns a commission from Explee, and <a href="https://teamscope.io/blog/explee-review-alternatives">Teamscope</a> (December 20, 2026), which sells a competing service.`,
    move: "<p>Splee can't bring campaigns over from Explee. If you have your contacts as a CSV or Excel file, you can import them into a Splee campaign.</p>",
  },
  {
    path: "instantly-alternative/",
    name: "Instantly",
    source: "https://instantly.ai/pricing",
    description: "An open-source Instantly alternative you host yourself. What Instantly does better, what Splee does better, and how prices and limits compare.",
    intro: "Instantly is a hosted service with a large sending operation behind it. Splee is free software that runs on your server and has an agent do the research and writing. Here is where each one fits.",
    theirs: ["You send tens of thousands of emails a month.", "You want to buy lead credits in the same place.", "You don't want to run a server."],
    ours: ["You write to fewer people and want each email researched.", "You want your leads and mailbox passwords in your own database.", "You don't want a monthly fee that grows with your contact list."],
    table: {
      Price: "Outreach plans at $47, $107 and $358 a month. Yearly billing is cheaper.",
      "Where it runs": "Instantly's servers",
      "Source code": "Closed",
      "Contacts and emails": "1,000 contacts and 5,000 emails a month on the $47 plan, 25,000 and 125,000 on the $107 plan",
      "Email accounts": "Unlimited",
      Warmup: "Unlimited",
      "Finding leads": "Lead credits on separate plans, from $47 a month",
      "AI agent": "AI Sales Agent in the bundles, which start at $94 a month",
    },
    move: true,
  },
  {
    path: "smartlead-alternative/",
    name: "Smartlead",
    source: "https://www.smartlead.ai/pricing",
    description: "An open-source Smartlead alternative you host yourself. How Splee and Smartlead compare on price, mailboxes, warmup, finding leads and running it.",
    intro: "Smartlead is built for sending a lot of email from a lot of mailboxes, often for agencies. Splee is free software for teams that want an agent to find and write to a smaller, better researched list.",
    theirs: ["You run campaigns for many clients at high volume.", "You want a shared warmup pool and dedicated sending servers.", "You already have your lead lists and copy."],
    ours: ["You need help finding the leads and writing the emails, as well as sending them.", "You want the API and webhooks without moving up a plan.", "You want to host it and read the code."],
    table: {
      Price: "$39, $94, $174 and $379 a month. Yearly billing takes 17% off.",
      "Where it runs": "Smartlead's servers",
      "Source code": "Closed",
      "Contacts and emails": "2,000 stored contacts and 6,000 emails a month on the $39 plan, 30,000 and 90,000 on the $94 plan",
      "Email accounts": "Unlimited",
      Warmup: "A shared pool, with better tiers on higher plans",
      "API and webhooks": "From the $94 plan",
    },
    ours_extra: { "API and webhooks": "Included, with an MCP server for Claude, ChatGPT and Cursor" },
    move: true,
  },
  {
    path: "lemlist-alternative/",
    name: "lemlist",
    source: "https://www.lemlist.com/pricing",
    description: "An open-source lemlist alternative you host yourself. How Splee and lemlist compare on price, LinkedIn, lead database, warmup and setup.",
    intro: "lemlist combines email with LinkedIn, calls and a large lead database in one hosted product. Splee covers email and LinkedIn from your own server, and its agent finds and writes to each lead.",
    theirs: ["LinkedIn and calls matter to you as much as email.", "You want to pick leads from a database of hundreds of millions.", "You want support and nothing to maintain."],
    ours: ["You want a whole team on it without paying per person.", "You'd rather have each lead researched than filtered from a database.", "You want to host it and read the code."],
    table: {
      Price: "$69 a month for email, with unlimited users. $109 a month per user with LinkedIn and calls.",
      "Where it runs": "lemlist's servers",
      "Source code": "Closed",
      "Contacts and emails": "50,000 emails a month on the $69 plan, unlimited on the $109 plan",
      "Email accounts": "Unlimited on the email plan, 5 senders per user on the $109 plan",
      Warmup: "Included in every plan",
      "Finding leads": "A database of more than 650 million leads. Enrichment credits cost extra.",
      "AI agent": "lemAgent, in every plan",
      LinkedIn: "Visits, invites, messages, voice messages and InMail on the $109 plan",
    },
    move: true,
  },
  {
    path: "apollo-alternative/",
    name: "Apollo",
    source: "https://www.apollo.io/pricing",
    description: "An open-source Apollo alternative for outbound that you host yourself. Where Apollo's database wins, and where Splee's web research and your own mailboxes fit better.",
    intro: "Apollo is a contact database with outreach built on top. Splee has no database. Its agent looks for companies and people on the web and writes to them, so the two suit different ways of working.",
    theirs: ["You want to filter millions of contacts and export a list today.", "You need phone numbers for a team that calls all day.", "You want a hosted product with a free plan."],
    ours: ["Your buyers are easier to describe than to filter for.", "You want each email to use something true about the company.", "You want your own mailboxes, your own database and open code."],
    table: {
      Price: "A free plan, then paid plans per user. Apollo's pricing page has the current prices.",
      "Where it runs": "Apollo's servers",
      "Source code": "Closed",
      "Finding leads": "A database of 240 million contacts and 30 million companies, paid for with credits",
      "AI agent": "AI features on the Professional plan",
      "Email accounts": "Gmail only on the free plan, other providers on paid plans",
      API: "On Custom plans",
    },
    ours_extra: { API: "Included, with an MCP server for Claude, ChatGPT and Cursor" },
  },
];

function comparison(r) {
  const ours = { "Contacts and emails": "No cap from Splee. Each mailbox and project has a daily limit you set.", "Email accounts": "No cap from Splee", ...OURS, ...r.ours_extra };
  const list = (items) => `<ul class="plain">${items.map((i) => `<li>${i}</li>`).join("")}</ul>`;
  return `
<div class="page">
<div class="wrap">
<h1>Splee and ${r.name}, compared</h1>
<p>${r.intro}</p>
<div class="choose">
<div><h2>${r.name} fits better if</h2>${list(r.theirs)}</div>
<div><h2>Splee fits better if</h2>${list(r.ours)}</div>
</div>
<h2>Side by side</h2>
<div class="scroll" tabindex="0" role="region" aria-label="Splee and ${r.name} side by side"><table>
<thead><tr><th scope="col" aria-label="What is compared"></th><th scope="col">Splee</th><th scope="col">${r.name}</th></tr></thead>
<tbody>${Object.entries(r.table).map(([k, v]) => `<tr><th scope="row">${k}</th><td>${ours[k]}</td><td>${v}</td></tr>`).join("\n")}</tbody>
</table></div>
<p class="source">${r.source.startsWith("https://") ? `${r.name}'s details come from <a href="${r.source}">its pricing page</a>, checked on ${CHECKED}.` : r.source} If something is out of date, please <a href="${REPO}/issues">open an issue</a>.</p>
${r.move === true ? MOVE(r.name) : `<h2>Moving from ${r.name}</h2>${r.move ?? `<p>Export your contacts from ${r.name} as a CSV file and import it into a Splee campaign.</p>`}`}
<h2>Try Splee</h2>
<p>You need Docker and a Claude subscription or an Anthropic API key. To use ChatGPT instead, see <a href="https://github.com/Iweisc/splee#use-chatgpt-instead">Use ChatGPT instead</a>.</p>
<p class="actions"><a class="button" href="{root}#install">Install Splee</a><a class="button quiet" href="${REPO}">Read the code</a></p>
</div>
</div>`;
}

const pages = [
  {
    path: "",
    title: "Splee: open-source cold email software and AI SDR you host yourself",
    description: "Splee finds your buyers, writes each one a cold email, sends it from your own mailbox and drafts the replies. Free, open source and self-hosted with Docker.",
    body: home,
    data: {
      "@context": "https://schema.org",
      "@type": "SoftwareApplication",
      name: "Splee",
      applicationCategory: "BusinessApplication",
      operatingSystem: "Linux, macOS, Windows with Docker",
      url: URL_BASE,
      downloadUrl: `${REPO}/releases`,
      license: "https://www.gnu.org/licenses/agpl-3.0.html",
      offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
    },
  },
  ...rivals.map((r) => ({ path: r.path, title: `Open-source ${r.name} alternative: Splee and ${r.name} compared`, description: r.description, body: comparison(r) })),
];

for (const r of rivals) for (const k of Object.keys(r.table)) if (!({ ...OURS, ...r.ours_extra, "Contacts and emails": 1, "Email accounts": 1 })[k]) throw new Error(`${r.name}: no Splee value for "${k}"`);

rmSync(dist, { recursive: true, force: true });
// static/1fa58385981bd375793a088e073fbafb.txt is the IndexNow key. It proves to Bing and others that we may submit these pages, so it has to stay.
cpSync(join(here, "static"), dist, { recursive: true });
for (const f of ["demo.mp4", "overview.png", "campaign.png", "inbox.png"]) cpSync(join(here, "../docs/media", f), join(dist, f));
cpSync(join(here, "../frontend/public/icons/icon-192.png"), join(dist, "icon.png"));
for (const p of pages) {
  mkdirSync(join(dist, p.path), { recursive: true });
  writeFileSync(join(dist, p.path, "index.html"), layout(p));
}
writeFileSync(join(dist, "sitemap.xml"), `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${pages.map((p) => `<url><loc>${URL_BASE}${p.path}</loc></url>`).join("\n")}\n</urlset>\n`);
console.log(`Built ${pages.length} pages into ${dist}`);
