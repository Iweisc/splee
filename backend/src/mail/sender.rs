//! The sender loop, follow-up scheduling and the campaign optimizer.

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde_json::json;
use uuid::Uuid;

use super::warmup::{HAS_PEERS, HOLD_DAYS, LANDING_IN_SPAM, WARMUP_SENT_TODAY};
use super::providers::{self, Family};
use super::{attachments, dns, smtp};
use crate::agent::{self, kind};
use crate::hooks::{self, Alert};
use crate::models::{EmailMessage, Lead, Mailbox, Ts};
use crate::monthly_cap;
use crate::state::AppState;
use crate::verify::{self, Lookup, Verdict};

/// Replies people are waiting for, the follow-up after a sales meeting (agent/meetings.rs), a call (agent/calls.rs) or a
/// missed meeting (agent/no_shows.rs), the nudge on a quiet deal
/// (agent/nudges.rs), the email that tries a lost deal again (agent/win_backs.rs), the one that offers a customer more
/// (agent/expansions.rs), the one that asks a customer for introductions (agent/referrals.rs), the one to a customer
/// who might leave (agent/churn.rs), the one asking a customer to approve their case study (agent/stories.rs) and the one
/// telling someone a feature they asked for shipped (agent/feedback.rs). They skip the send window, the pause switch and the daily email limit.
const REPLY_KINDS: [&str; 12] = [
    "auto_reply", "manual_reply", "meeting_follow_up", "call_follow_up", "deal_nudge", "win_back", "expansion", "referral_ask", "retention", "story_ask",
    "feature_shipped", "no_show_follow_up",
];
/// The kinds Splee writes, ending with the signature WriterSettings::sign added. A reply someone typed is sent as they
/// wrote it.
const WRITTEN_KINDS: [&str; 13] = [
    "initial", "follow_up", "auto_reply", "meeting_follow_up", "call_follow_up", "deal_nudge", "win_back", "expansion", "referral_ask", "retention", "story_ask",
    "feature_shipped", "no_show_follow_up",
];

pub fn new_message_id(sender_email: &str) -> String {
    let domain = sender_email.rsplit('@').next().filter(|d| !d.is_empty()).unwrap_or("splee.local");
    format!("{}@{domain}", Uuid::new_v4())
}

#[derive(sqlx::FromRow)]
struct SendingProject {
    id: Uuid,
    org_id: Uuid,
    daily_email_limit: i32,
    timezone: String,
    #[sqlx(flatten)]
    hours: SendHours,
    paused: bool,
    autopilot: bool,
    autopilot_lead_cap: i32,
    monthly_cap_micros: Option<i64>,
    match_provider: bool,
    lead_time_zone: bool,
    mailbox_ids: Option<Vec<Uuid>>,
    company_daily_limit: Option<i32>,
}

impl SendingProject {
    fn tz(&self) -> Tz {
        self.timezone.parse().unwrap_or(Tz::UTC)
    }

    fn in_window(&self, now: Ts) -> bool {
        self.hours.open(self.tz(), now)
    }

    fn day_start(&self, now: Ts) -> Ts {
        day_start(self.tz(), now)
    }
}

/// Midnight of `now`'s day in the project's timezone, when its daily email limit starts again.
pub fn day_start(tz: Tz, now: Ts) -> Ts {
    let midnight = now.with_timezone(&tz).date_naive().and_hms_opt(0, 0, 0).expect("midnight exists");
    tz.from_local_datetime(&midnight).earliest().map(|d| d.with_timezone(&Utc)).unwrap_or(now)
}

/// A project's send days, hours and days off. They're read in the project's time zone, or with lead_time_zone in each
/// lead's, so the zone is passed in rather than kept here. LinkedIn sends and sequence texts keep to the same hours.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SendHours {
    #[sqlx(rename = "send_days")]
    pub days: Vec<i32>,
    pub days_off: Vec<NaiveDate>,
    #[sqlx(rename = "send_start_hour")]
    pub start_hour: i32,
    #[sqlx(rename = "send_end_hour")]
    pub end_hour: i32,
}

impl SendHours {
    /// A campaign's own days and hours, from its three columns, with the project's days off. None when it has none.
    pub fn own(days: Option<Vec<i32>>, start_hour: Option<i32>, end_hour: Option<i32>, days_off: &[NaiveDate]) -> Option<Self> {
        Some(Self { days: days?, days_off: days_off.to_vec(), start_hour: start_hour?, end_hour: end_hour? })
    }

    /// Whether `now` in `tz` is on a send day and inside the send hours, and isn't a day off there.
    pub fn open(&self, tz: Tz, now: Ts) -> bool {
        let local = now.with_timezone(&tz);
        let day = local.weekday().number_from_monday() as i32;
        let hour = local.hour() as i32;
        self.days.contains(&day) && hour >= self.start_hour && hour < self.end_hour && !self.days_off.contains(&local.date_naive())
    }

    /// `from` when the hours are open then, else the start of the next opening within eight days, plus a week for each day off, or
    /// None for hours that never open. Mirrors nextSendWindow on the project page.
    pub fn opens(&self, tz: Tz, from: Ts) -> Option<Ts> {
        if self.open(tz, from) {
            return Some(from);
        }
        // Quarter-hour steps, because some timezones are offset by 30 or 45 minutes.
        let quarter = chrono::Duration::minutes(15);
        let mut t = from.with_minute(from.minute() / 15 * 15).and_then(|t| t.with_second(0)).and_then(|t| t.with_nanosecond(0)).unwrap_or(from);
        // A day off can take a whole week's only send day, so each adds a week to how far it looks.
        for _ in 0..(8 + 7 * self.days_off.len()) * 24 * 4 {
            t += quarter;
            if self.open(tz, t) {
                return Some(t);
            }
        }
        None
    }
}

pub async fn tick(state: &AppState) -> anyhow::Result<()> {
    let approved = crate::review_window::approve_due(&state.db).await?;
    if approved > 0 {
        tracing::info!(approved, "approved drafts nobody reviewed within the review window");
    }
    schedule_follow_ups(state).await?;
    let projects = sqlx::query_as::<_, SendingProject>(
        "select p.id, p.org_id, s.daily_email_limit, s.timezone, s.send_days, s.days_off, s.send_start_hour, s.send_end_hour, s.paused,
                s.autopilot, s.autopilot_lead_cap, s.monthly_cap_micros, s.match_provider,
                s.lead_time_zone, s.mailbox_ids, s.company_daily_limit
         from projects p join project_settings s on s.project_id = p.id
         where p.org_id is not null and exists (
             select 1 from email_messages e where e.project_id = p.id and e.direction = 'outbound'
             and e.status in ('approved', 'scheduled') and (e.scheduled_for is null or e.scheduled_for <= now()))",
    )
    .fetch_all(&state.db)
    .await?;
    for project in projects {
        if let Err(e) = send_project(state, &project).await {
            tracing::error!(project_id = %project.id, error = ?e, "sending failed");
        }
    }
    Ok(())
}

/// SQL counting the first emails and follow-ups campaign `s` sent since `since`, a parameter, against its own daily_limit.
fn campaign_sent(since: &str) -> String {
    format!(
        "select count(*) from email_messages x where x.segment_id = s.id and x.direction = 'outbound' and x.kind in ('initial', 'follow_up')
           and x.status = 'sent' and x.sent_at >= {since}"
    )
}

/// SQL for whether the lead `l` of email `e`, a first email, is at a company that got `limit` first emails from the project since
/// `since`, both parameters, by company row or website like mail::COMPANY_REPLIED. False with a null limit.
fn company_full(since: &str, limit: &str) -> String {
    format!(
        "({limit}::int is not null and e.kind = 'initial' and (
           select count(*) from email_messages x join leads o on o.id = x.lead_id
           where x.project_id = e.project_id and x.direction = 'outbound' and x.kind = 'initial' and x.status = 'sent' and x.sent_at >= {since}
             and (o.company_id = l.company_id or (l.company_domain <> '' and o.company_domain = l.company_domain))) >= {limit}::int)"
    )
}

/// company_full for one email. One deleted since the pass picked it counts as full, so the pass skips it.
async fn company_is_full(db: &sqlx::PgPool, email: Uuid, since: Ts, limit: Option<i32>) -> sqlx::Result<bool> {
    let full: Option<bool> =
        sqlx::query_scalar(&format!("select {} from email_messages e join leads l on l.id = e.lead_id where e.id = $1", company_full("$2", "$3")))
            .bind(email)
            .bind(since)
            .bind(limit)
            .fetch_optional(db)
            .await?;
    Ok(full.unwrap_or(true))
}

/// SQL for whose send window email `e` keeps to: its campaign's id when the campaign is in `own`, a parameter listing those with
/// days and hours of their own, else the nil id for the project's. closed_zones pairs it with the lead's zone.
fn window_of(own: &str) -> String {
    format!("coalesce(case when e.segment_id = any({own}) then e.segment_id end, '00000000-0000-0000-0000-000000000000'::uuid)")
}

/// The project's campaigns with send days and hours of their own, which their first emails and follow-ups keep to instead of
/// the project's.
async fn own_hours(db: &sqlx::PgPool, p: &SendingProject) -> sqlx::Result<Vec<(Uuid, SendHours)>> {
    type Row = (Uuid, Option<Vec<i32>>, Option<i32>, Option<i32>);
    let rows: Vec<Row> =
        sqlx::query_as("select id, send_days, send_start_hour, send_end_hour from segments where project_id = $1 and send_days is not null")
            .bind(p.id)
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().filter_map(|(id, days, start, end)| Some((id, SendHours::own(days, start, end, &p.hours.days_off)?))).collect())
}

async fn send_project(state: &AppState, p: &SendingProject) -> anyhow::Result<()> {
    let now = Utc::now();
    let day_start = p.day_start(now);
    let own = own_hours(&state.db, p).await?;
    let own_ids: Vec<Uuid> = own.iter().map(|(id, _)| *id).collect();
    let own_open: Vec<Uuid> = own.iter().filter(|(_, hours)| hours.open(p.tz(), now)).map(|(id, _)| *id).collect();
    let project_open = p.in_window(now);
    // In leads' own time zones some lead's window may be open while the project's isn't, and a campaign's own hours may be open
    // too. The query below leaves out the emails whose window is closed.
    let cold_slots = if !p.paused && (p.lead_time_zone || project_open || !own_open.is_empty()) {
        // Replies count toward the limit too, so a busy inbox slows cold sending rather than adding to it.
        let sent_today: i64 = sqlx::query_scalar(
            "select count(*) from email_messages where project_id = $1 and direction = 'outbound' and status = 'sent' and sent_at >= $2",
        )
        .bind(p.id)
        .bind(day_start)
        .fetch_one(&state.db)
        .await?;
        (i64::from(p.daily_email_limit) - sent_today).max(0)
    } else {
        0
    };

    // Replies first, then campaigns the optimizer marked as scaling. A campaign with a limit of its own takes no more of the
    // selection than what's left of it, so the rest goes to the others. A cancelled email doesn't use up its room, and the
    // next tick picks the one after it.
    let closed = if p.lead_time_zone && cold_slots > 0 { closed_zones(&state.db, p, &own, now).await? } else { Zones::default() };
    let own_mailboxes = own_mailboxes(&state.db, p.id).await?;
    let (picking, full_picks, project_full) = full_picks(state, p, &own_mailboxes).await?;
    let due = sqlx::query_as::<_, EmailMessage>(&format!(
        "(select e.* from email_messages e
          where e.project_id = $1 and e.direction = 'outbound' and e.status in ('approved', 'scheduled')
            and (e.scheduled_for is null or e.scheduled_for <= now()) and e.kind = any($2)
          order by e.created_at limit 20)
         union all
         (select e.* from email_messages e join (
              select e.id, s.status = 'scaling' as scaling, c.room,
                     row_number() over (partition by e.segment_id order by e.kind = 'follow_up' desc, e.scheduled_for nulls first, e.created_at) as nth
              from email_messages e left join segments s on s.id = e.segment_id join leads l on l.id = e.lead_id
                left join (select s.id, s.daily_limit - ({}) as room from segments s where s.project_id = $1 and s.daily_limit is not null) c
                  on c.id = e.segment_id
              where e.project_id = $1 and e.direction = 'outbound' and e.status in ('approved', 'scheduled')
                and (e.scheduled_for is null or e.scheduled_for <= $7) and e.kind in ('initial', 'follow_up')
                and s.status is distinct from 'paused' and s.archived_at is null
                and ({window}, left(l.phone, 4), l.country_code) not in (select * from unnest($12::uuid[], $5::text[], $6::text[]))
                -- A campaign with days and hours of its own sends in them, the rest in the project's. In leads' own time zones
                -- the line above has left out whoever's window is closed.
                and ($9 or case when e.segment_id = any($10) then e.segment_id = any($11) else $13 end)
                -- Hold the lead while the agent rewrites its emails, so the old text can't go out mid-run.
                and not exists (select 1 from agent_runs r where r.project_id = e.project_id and r.kind = 'write_emails'
                                and r.status in ('queued', 'running') and r.input -> 'lead_ids' ? e.lead_id::text)
                -- A follow-up waiting out its thread's mailbox gap would only be put back, so it can't take a first email's place.
                and not (e.kind = 'follow_up' and exists (
                  select 1 from mailboxes m
                  where m.id = {THREAD_MAILBOX} and m.status = 'active' and {IN_GAP}))
                -- A first email to a company that had its first emails for today waits too, so it can't hold back other companies.
                and not {company_full}
                -- So does one whose picked mailboxes are all full, so it can't hold back a campaign that picks others. A follow-up
                -- goes from the pick too once its thread's mailbox is gone, rather than active or held by Deliverability (pick_from).
                and not ((e.kind = 'initial' or not exists (select 1 from mailboxes t where t.id = {THREAD_MAILBOX}
                                                            and (t.status = 'active' or (t.status = 'paused' and t.health_held_at is not null))))
                         and case when e.segment_id = any($14) then e.segment_id = any($15) else $16 end)
            ) r on r.id = e.id
          where r.room is null or r.nth <= r.room
          order by r.scaling desc nulls last, e.kind = 'follow_up' desc, e.scheduled_for nulls first, e.created_at
          limit $3)",
        campaign_sent("$4"),
        company_full = company_full("$4", "$8"),
        window = window_of("$10"),
    ))
    .bind(p.id)
    .bind(&REPLY_KINDS[..])
    .bind(cold_slots)
    .bind(day_start)
    // Leads outside their window, in their own time zones, are left out before the limit, so they can't hide the rest.
    .bind(&closed.phone_prefixes)
    .bind(&closed.countries)
    // The tick's moment, which closed_zones looked at, so an email due since can't slip past it.
    .bind(now)
    .bind(p.company_daily_limit)
    .bind(p.lead_time_zone)
    .bind(&own_ids)
    .bind(&own_open)
    .bind(&closed.windows)
    .bind(project_open)
    .bind(&picking)
    .bind(&full_picks)
    .bind(project_full)
    .fetch_all(&state.db)
    .await?;

    // On autopilot, first emails also stop at the month's cap on new leads. Follow-ups go to leads already contacted.
    let mut new_leads = if p.autopilot && due.iter().any(|e| e.kind == "initial") {
        i64::from(p.autopilot_lead_cap) - crate::autopilot::contacted_since(&state.db, p.id, crate::autopilot::month_start(now)).await?
    } else {
        i64::MAX
    };
    // Past the month's cap, cold emails wait for the 1st. Replies to leads still go out.
    let mut cap_left = match p.monthly_cap_micros {
        Some(cap) => cap - monthly_cap::spent_since(&state.db, p.id, crate::autopilot::month_start(now)).await?,
        None => i64::MAX,
    };
    // Replies sent in this tick also use up the day's room, so cold emails stop at the limit rather than one past it.
    let mut room = cold_slots;
    for email in due {
        let cold = !REPLY_KINDS.contains(&email.kind.as_str());
        if cold && (room <= 0 || cap_left <= 0) {
            continue;
        }
        if email.kind == "initial" {
            if new_leads <= 0 {
                continue;
            }
            // The query leaves out companies that were full when it ran. One it picked twice is full after the first send.
            if p.company_daily_limit.is_some() && company_is_full(&state.db, email.id, day_start, p.company_daily_limit).await? {
                continue;
            }
            new_leads -= 1;
        }
        let id = email.id;
        deliver(state, p, &own_mailboxes, email).await?;
        room -= 1;
        if p.monthly_cap_micros.is_some() {
            cap_left -= monthly_cap::cost_of(&state.db, id).await?;
        }
    }
    Ok(())
}

/// What a lead's send window depends on: whose days and hours their email keeps to (window_of), the first 4 characters of their
/// phone number, a + and at most 3 digits of calling code, which is as long as phone::COUNTRIES' codes get, and their country.
#[derive(Default)]
struct Zones {
    windows: Vec<Uuid>,
    phone_prefixes: Vec<String>,
    countries: Vec<String>,
}

/// The windows, phone prefixes and countries, in threes, of the project's leads with first emails or follow-ups due whose send
/// window, their campaign's own or else the project's, in their own time zone or else the project's, is closed at `now`.
async fn closed_zones(db: &sqlx::PgPool, p: &SendingProject, own: &[(Uuid, SendHours)], now: Ts) -> anyhow::Result<Zones> {
    let own_ids: Vec<Uuid> = own.iter().map(|(id, _)| *id).collect();
    let leads: Vec<(Uuid, String, String)> = sqlx::query_as(&format!(
        "select distinct {}, left(l.phone, 4), l.country_code from email_messages e join leads l on l.id = e.lead_id
         where e.project_id = $1 and e.direction = 'outbound' and e.status in ('approved', 'scheduled')
           and (e.scheduled_for is null or e.scheduled_for <= $2) and e.kind in ('initial', 'follow_up')",
        window_of("$3"),
    ))
    .bind(p.id)
    .bind(now)
    .bind(&own_ids)
    .fetch_all(db)
    .await?;
    let mut closed = Zones::default();
    for (window, prefix, country) in leads {
        let hours = own.iter().find(|(id, _)| *id == window).map_or(&p.hours, |(_, hours)| hours);
        let tz = crate::phone::time_zone(&prefix, &country).unwrap_or(p.tz());
        if !hours.open(tz, now) {
            closed.windows.push(window);
            closed.phone_prefixes.push(prefix);
            closed.countries.push(country);
        }
    }
    Ok(closed)
}

enum Skip {
    /// Not sent on purpose: the lead opted out, replied or is on the do-not-contact list.
    Cancel(&'static str),
    /// Can never be delivered as it stands. Failed emails show in the Failed tab with the reason.
    Fail(&'static str),
    /// Try again on a later tick.
    Wait,
}

/// Whose servers take the lead's mail, from their domain's MX.
async fn lead_family(lead: &Lead) -> anyhow::Result<Option<Family>> {
    let domain = lead.email.as_deref().and_then(|e| e.rsplit_once('@')).map(|(_, d)| d).unwrap_or_default();
    Ok(providers::family_of_mx(&dns::mx_exchanges(&dns::resolver()?, domain).await))
}

async fn check_recipient(state: &AppState, org_id: Uuid, email: &EmailMessage, lead: &Lead) -> anyhow::Result<Option<Skip>> {
    let Some(address) = lead.email.as_deref().filter(|e| e.contains('@')) else {
        return Ok(Some(Skip::Fail("Lead has no email address")));
    };
    if matches!(lead.status.as_str(), "unsubscribed" | "bounced" | "do_not_contact") {
        return Ok(Some(Skip::Cancel("Lead opted out or bounced")));
    }
    if email.kind == "follow_up" && lead.status != "contacted" {
        return Ok(Some(Skip::Cancel("Lead already replied")));
    }
    let domain = address.rsplit('@').next().unwrap_or_default();
    if suppressed(&state.db, org_id, lead, address).await? {
        return Ok(Some(Skip::Cancel("Recipient is on the do-not-contact list")));
    }
    // A sure bounce hurts the mailbox's reputation, so don't send what DNS says can't arrive.
    if dns::undeliverable(&dns::resolver()?, domain).await {
        return Ok(Some(Skip::Fail("The recipient's domain can't receive email")));
    }
    Ok(None)
}

/// Whether `address` is on the org's do-not-contact list, by itself or its domain, or on one of its lists that covers the
/// lead's project, by itself, its domain or the lead's company domain.
pub(crate) async fn suppressed(db: &sqlx::PgPool, org_id: Uuid, lead: &Lead, address: &str) -> sqlx::Result<bool> {
    let listed = crate::routes::suppression_lists::listed("$1", "$4", "$2", "$5");
    sqlx::query_scalar(&format!("select exists (select 1 from suppressions where org_id = $1 and value in ($2, $3)) or {listed}"))
        .bind(org_id)
        .bind(address.to_lowercase())
        .bind(address.rsplit('@').next().unwrap_or_default().to_lowercase())
        .bind(lead.project_id)
        .bind(lead.company_domain.as_deref())
        .fetch_one(db)
        .await
}

/// Checks a first email's address with the project's verifier. A follow-up's address was already sent to, and a reply's
/// came from the lead.
async fn verify_first(state: &AppState, email: &EmailMessage, lead: &Lead, to: &str) -> anyhow::Result<Option<Skip>> {
    const INVALID: Skip = Skip::Fail("The email verifier says this address doesn't exist");
    if email.kind != "initial" || lead.email_status == "verified" {
        return Ok(None);
    }
    if lead.email_status == "invalid" {
        return Ok(Some(INVALID));
    }
    // A found address beats a guessed one. The email waits a tick so the new address gets the do-not-contact and domain
    // checks too. Skipped when another lead in the project already has it, so nobody gets two first emails.
    let lookup = if lead.email_status == "guessed" { verify::find(state, email.project_id, lead, to).await } else { Lookup::Nothing };
    let finder_failed = matches!(lookup, Lookup::Failed);
    if let Lookup::Found(found) = lookup {
        if found.email != to.to_lowercase() {
            if replace_guessed(&state.db, lead, &found).await? {
                return Ok(Some(Skip::Wait));
            }
        } else if found.verified {
            sqlx::query("update leads set email_status = 'verified' where id = $1").bind(lead.id).execute(&state.db).await?;
            return Ok(None);
        }
    }
    let status = match verify::verify(state, email.project_id, to, finder_failed).await {
        Some(Verdict::Valid) => "verified",
        Some(Verdict::Invalid) => "invalid",
        Some(Verdict::Unsure) | None => return Ok(None),
    };
    sqlx::query("update leads set email_status = $2 where id = $1").bind(lead.id).bind(status).execute(&state.db).await?;
    Ok((status == "invalid").then_some(INVALID))
}

/// Points the lead at the found address, unless another lead in the project already has it. True when it moved.
async fn replace_guessed(db: &sqlx::PgPool, lead: &Lead, found: &verify::Found) -> sqlx::Result<bool> {
    let moved = sqlx::query(
        "update leads set email = $2, email_status = $3 where id = $1
           and not exists (select 1 from leads o where o.project_id = $4 and o.id <> $1 and lower(o.email::text) = $2)",
    )
    .bind(lead.id)
    .bind(&found.email)
    .bind(if found.verified { "verified" } else { "found" })
    .bind(lead.project_id)
    .execute(db)
    .await?;
    Ok(moved.rows_affected() == 1)
}

/// How many emails mailbox `m` may send today. A ramping mailbox starts at 10 on its first day and adds 4 a day until it
/// reaches its daily limit. Keep in sync with todayLimit in frontend/src/lib/mailbox.ts.
const TODAY_LIMIT: &str = "case when m.ramp_up then least(m.daily_limit, 10 + 4 * (current_date - coalesce(m.first_sent_on, current_date)))
                           else m.daily_limit end";

/// Mailbox `m` sent an email less than its min_gap_minutes ago, so cold email from it waits.
const IN_GAP: &str = "(m.min_gap_minutes > 0 and exists (select 1 from email_messages g
                       where g.mailbox_id = m.id and g.status = 'sent' and g.sent_at > now() - make_interval(mins => m.min_gap_minutes)))";

/// Mailboxes of the org that may still send campaigns today, least used first. A warming mailbox also stays under its
/// total with today's warmup emails. One held until warm sends none in its first 14 days of warmup, or while its warmup
/// emails land in spam. One that can't start warming up, with no other mailbox to trade emails with or no IMAP, isn't held, or it
/// would never send. With `spaced`, so is one that sent within its min_gap_minutes: a first email goes from another
/// mailbox, a follow-up waits for its thread's, and a reply still goes (pick_from).
pub(crate) async fn mailboxes_with_room(db: &sqlx::PgPool, org_id: Uuid, spaced: bool) -> anyhow::Result<Vec<Mailbox>> {
    Ok(sqlx::query_as::<_, Mailbox>(&format!(
        "select m.* from mailboxes m
         left join lateral (select count(*) as sent, max(sent_at) as last_sent from email_messages e
                            where e.mailbox_id = m.id and e.status = 'sent' and e.sent_at >= date_trunc('day', now())) t on true
         where m.org_id = $1 and m.status = 'active' and coalesce(t.sent, 0) < {TODAY_LIMIT}
           and (not m.warmup or coalesce(t.sent, 0) + ({WARMUP_SENT_TODAY}) < m.total_daily_limit)
           and not (m.warmup and m.hold_until_warm and (
             case when m.warmup_started_on is null then m.imap_host <> '' and {HAS_PEERS} else current_date - m.warmup_started_on < {HOLD_DAYS} end
             or {LANDING_IN_SPAM}))
           and not ($2 and {IN_GAP})
         order by coalesce(t.sent, 0), t.last_sent nulls first",
    ))
    .bind(org_id)
    .bind(spaced)
    .fetch_all(db)
    .await?)
}

/// Follow-ups and replies go out from the mailbox the lead already talks to, so the thread stays together.
async fn pick_mailbox(
    db: &sqlx::PgPool,
    org_id: Uuid,
    email: &EmailMessage,
    prefer: Option<Family>,
    only: Option<&[Uuid]>,
) -> anyhow::Result<Option<Mailbox>> {
    pick_from(db, mailboxes_with_room(db, org_id, true).await?, email, prefer, only).await
}

/// pick_mailbox's choice among `available`, the organization's mailboxes_with_room. A first email goes out from the least
/// used one, or with `prefer`, the least used one on that provider when one has room, so matching never holds it back.
/// `only` is the campaign's or else the project's `mailbox_ids`, None for all. It picks who starts a thread, never moves one already going.
pub(crate) async fn pick_from(
    db: &sqlx::PgPool,
    available: Vec<Mailbox>,
    email: &EmailMessage,
    prefer: Option<Family>,
    only: Option<&[Uuid]>,
) -> anyhow::Result<Option<Mailbox>> {
    let allowed = |m: &Mailbox| only.is_none_or(|ids| ids.contains(&m.id));
    if email.kind == "initial" {
        let available: Vec<Mailbox> = available.into_iter().filter(allowed).collect();
        let matched = prefer.and_then(|f| available.iter().position(|m| providers::mailbox_family(&m.provider, &m.smtp_host) == Some(f)));
        return Ok(available.into_iter().nth(matched.unwrap_or(0)));
    }
    let thread_mailbox: Option<Uuid> = match email.mailbox_id {
        Some(id) => Some(id),
        None => sqlx::query_scalar(
            "select mailbox_id from email_messages where lead_id = $1 and mailbox_id is not null and (direction = 'inbound' or status = 'sent')
             order by created_at desc limit 1",
        )
        .bind(email.lead_id)
        .fetch_optional(db)
        .await?
        .flatten(),
    };
    let Some(wanted) = thread_mailbox else { return Ok(available.into_iter().find(allowed)) };
    if let Some(mb) = available.iter().find(|m| m.id == wanted) {
        return Ok(Some(mb.clone()));
    }
    // A mailbox Deliverability held keeps its threads waiting for the user to resume it, rather than moving them to another sender.
    let held: bool = sqlx::query_scalar("select exists (select 1 from mailboxes where id = $1 and status = 'paused' and health_held_at is not null)")
        .bind(wanted)
        .fetch_one(db)
        .await?;
    if held {
        return Ok(None);
    }
    let thread_mailbox = sqlx::query_as::<_, Mailbox>("select * from mailboxes where id = $1 and status = 'active'")
        .bind(wanted)
        .fetch_optional(db)
        .await?;
    match thread_mailbox {
        // The daily limit paces cold email. A lead waiting for an answer gets it today.
        Some(mb) if REPLY_KINDS.contains(&email.kind.as_str()) => Ok(Some(mb)),
        // A follow-up waits for the thread's mailbox to have room again rather than switch senders mid-thread.
        Some(_) => Ok(None),
        None => Ok(available.into_iter().find(allowed)),
    }
}

/// Writes the email as the sending mailbox: its signature and booking link, when it has them, in place of the project's,
/// so a team sending from several people's mailboxes signs each email as the person it comes from and books the call on
/// their calendar. The mailbox is only known now, after the email was written and approved.
async fn as_mailbox(db: &sqlx::PgPool, email: &EmailMessage, mb: &Mailbox) -> anyhow::Result<String> {
    let (signature, link) = (mb.signature.trim(), mb.booking_link.trim());
    if (signature.is_empty() && link.is_empty()) || !WRITTEN_KINDS.contains(&email.kind.as_str()) {
        return Ok(email.body.clone());
    }
    let (project_signature, sender_name, project_link): (String, String, String) =
        sqlx::query_as("select signature, sender_name, booking_link from project_settings where project_id = $1")
            .bind(email.project_id)
            .fetch_optional(db)
            .await?
            .unwrap_or_default();
    Ok(rewrite(&email.body, (agent::signature(&project_signature, &sender_name), signature), (project_link.trim(), link)))
}

/// Swaps each (old, new) pair whose new value is set. The signature goes first, since it can hold the booking link and
/// then wouldn't match the project's anymore.
fn rewrite(body: &str, (old_signature, signature): (&str, &str), (old_link, link): (&str, &str)) -> String {
    let body = if signature.is_empty() { body.to_string() } else { swap_signature(body, old_signature, signature) };
    if link.is_empty() { body } else { swap_link(&body, old_link, link) }
}

/// Replaces each `old` link in `body` with `new`. A longer link that starts with it, like another page on the same
/// calendar, is left alone.
fn swap_link(body: &str, old: &str, new: &str) -> String {
    if old.is_empty() {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find(old) {
        let after = &rest[at + old.len()..];
        // The link ends at a space, the end, closing punctuation, or a full stop ending the sentence.
        let ends = after.chars().next().is_none_or(|c| c.is_whitespace() || ",;:!)>]\"'".contains(c))
            || after.strip_prefix('.').is_some_and(|a| a.chars().next().is_none_or(char::is_whitespace));
        out.push_str(&rest[..at]);
        out.push_str(if ends { new } else { old });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Replaces the `old` signature at the end of `body` with `new`. A body that no longer ends with it was edited by hand,
/// so it's left alone rather than signed twice.
fn swap_signature(body: &str, old: &str, new: &str) -> String {
    let body = body.trim_end();
    let unsigned = if old.is_empty() { Some(body) } else { body.strip_suffix(old).and_then(|rest| rest.strip_suffix("\n\n")) };
    match unsigned {
        Some(rest) => format!("{}\n\n{new}", rest.trim_end()),
        None => body.to_string(),
    }
}

/// Cold emails carry an unsubscribe footer, in the email's language. Replies go without one, like any other message in a conversation.
pub(super) fn with_footer(kind: &str, body: &str, unsubscribe_page: &str, language: &str) -> String {
    if kind == "initial" || kind == "follow_up" {
        format!("{}\n\n--\n{} {unsubscribe_page}", body.trim_end(), crate::language::or_english(language).footer)
    } else {
        body.trim_end().to_string()
    }
}

/// The project's campaigns that pick their own mailboxes, each with its pick.
async fn own_mailboxes(db: &sqlx::PgPool, project: Uuid) -> anyhow::Result<HashMap<Uuid, Vec<Uuid>>> {
    let rows = sqlx::query_as::<_, (Uuid, Vec<Uuid>)>("select id, mailbox_ids from segments where project_id = $1 and mailbox_ids is not null")
        .bind(project)
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().collect())
}

/// The mailbox the email's thread goes out from, as pick_from finds it, for the due query in send_project.
const THREAD_MAILBOX: &str = "coalesce(e.mailbox_id, (select x.mailbox_id from email_messages x
                                                     where x.lead_id = e.lead_id and x.mailbox_id is not null
                                                       and (x.direction = 'inbound' or x.status = 'sent')
                                                     order by x.created_at desc limit 1))";

/// The campaigns with a pick of their own, those of them none of whose mailboxes has room, and whether that's so for the
/// project's pick. Without any pick nothing is full here, so a first email still reaches the checks that cancel it.
async fn full_picks(state: &AppState, p: &SendingProject, own_mailboxes: &HashMap<Uuid, Vec<Uuid>>) -> anyhow::Result<(Vec<Uuid>, Vec<Uuid>, bool)> {
    if own_mailboxes.is_empty() && p.mailbox_ids.is_none() {
        return Ok((vec![], vec![], false));
    }
    let room: Vec<Uuid> = mailboxes_with_room(&state.db, p.org_id, true).await?.into_iter().map(|m| m.id).collect();
    let full = |ids: &[Uuid]| !ids.iter().any(|id| room.contains(id));
    let full_picks = own_mailboxes.iter().filter(|(_, ids)| full(ids)).map(|(id, _)| *id).collect();
    Ok((own_mailboxes.keys().copied().collect(), full_picks, p.mailbox_ids.as_deref().is_some_and(full)))
}

/// The mailboxes an email may start a thread from: its campaign's own pick, else the project's, None for all.
fn send_from<'a>(own_mailboxes: &'a HashMap<Uuid, Vec<Uuid>>, project: Option<&'a [Uuid]>, email: &EmailMessage) -> Option<&'a [Uuid]> {
    email.segment_id.and_then(|id| own_mailboxes.get(&id)).map(Vec::as_slice).or(project)
}

async fn deliver(state: &AppState, p: &SendingProject, own_mailboxes: &HashMap<Uuid, Vec<Uuid>>, email: EmailMessage) -> anyhow::Result<()> {
    let claimed = sqlx::query("update email_messages set status = 'sending' where id = $1 and status in ('approved', 'scheduled')")
        .bind(email.id)
        .execute(&state.db)
        .await?;
    if claimed.rows_affected() == 0 {
        return Ok(());
    }
    let id = email.id;
    if let Err(e) = attempt(state, p, own_mailboxes, email).await {
        tracing::error!(email_id = %id, error = ?e, "could not send an email, trying again later");
        // It may have settled before the error, like a bounce whose suppression failed, and then keeps its status.
        sqlx::query("update email_messages set status = 'approved', scheduled_for = now() + make_interval(mins => $2), error = $3 where id = $1 and status = 'sending'")
            .bind(id)
            .bind(RETRY_MINUTES)
            .bind(format!("Splee could not send this and will try again: {e:#}"))
            .execute(&state.db)
            .await?;
    }
    Ok(())
}

/// How long an email waits after something other than a mail server stopped it, like a lookup that failed.
const RETRY_MINUTES: i32 = 15;

/// Sends an email `deliver` claimed. An error means the lead didn't get it, so it can go again.
async fn attempt(state: &AppState, p: &SendingProject, own_mailboxes: &HashMap<Uuid, Vec<Uuid>>, email: EmailMessage) -> anyhow::Result<()> {
    let org_id = p.org_id;
    let lead = sqlx::query_as::<_, Lead>("select * from leads where id = $1").bind(email.lead_id).fetch_one(&state.db).await?;

    if let Some(skip) = check_recipient(state, org_id, &email, &lead).await? {
        return release(state, &email, skip).await;
    }
    let prefer = if p.match_provider && email.kind == "initial" { lead_family(&lead).await? } else { None };
    let only = send_from(own_mailboxes, p.mailbox_ids.as_deref(), &email);
    let Some(mb) = pick_mailbox(&state.db, org_id, &email, prefer, only).await? else {
        return release(state, &email, Skip::Wait).await;
    };
    let to = lead.email.clone().unwrap_or_default();
    // After a mailbox is free, so an email waiting for room isn't verified, and paid for, on every tick.
    if let Some(skip) = verify_first(state, &email, &lead, &to).await? {
        return release(state, &email, skip).await;
    }

    let message_id = new_message_id(&mb.email);
    let references: Vec<String> = sqlx::query_scalar(
        "select message_id from email_messages where lead_id = $1 and message_id is not null and (direction = 'inbound' or status = 'sent')
         order by created_at",
    )
    .bind(lead.id)
    .fetch_all(&state.db)
    .await?;
    // Unthreaded follow-ups (written before the parent had an id) still attach to the latest message.
    let in_reply_to = email.in_reply_to.clone().or_else(|| if email.kind == "initial" { None } else { references.last().cloned() });
    let unsubscribe_page = format!("{}/unsubscribe/{}", state.cfg.unsubscribe_url, lead.unsubscribe_token);
    let one_click = format!("{}/api/unsubscribe/{}", state.cfg.unsubscribe_url, lead.unsubscribe_token);
    // Saved as sent, so the app shows the signature the lead got.
    let email = EmailMessage { body: as_mailbox(&state.db, &email, &mb).await?, ..email };
    let body = with_footer(&email.kind, &email.body, &unsubscribe_page, &email.language);
    let tracked = crate::tracking::prepare(state, &email, &mb, &body).await?;
    // A reply waits in the queue a while, so an address put on the do-not-contact list meanwhile still comes off.
    let suppressed = super::suppressed_among(&state.db, org_id, email.project_id, &email.cc_emails).await?;
    let cc: Vec<String> = email.cc_emails.iter().filter(|c| !suppressed.contains(c) && !c.eq_ignore_ascii_case(&to)).cloned().collect();
    let stored = attachments::for_sending(&state.db, email.id).await?;
    let files: Vec<smtp::OutgoingFile> = stored.iter().map(|(filename, content_type, data)| smtp::OutgoingFile { filename, content_type, data }).collect();
    // Only to a mailbox Splee still reads, or the replies would never reach it. Otherwise they come back to this one.
    let reply_to: Option<String> = match mb.reply_to_mailbox_id {
        Some(id) => sqlx::query_scalar("select email::text from mailboxes where id = $1 and imap_host <> ''").bind(id).fetch_optional(&state.db).await?,
        None => None,
    };

    let built = smtp::build(
        &mb,
        &smtp::Outgoing {
            to_name: &lead.full_name,
            to_email: &to,
            subject: &email.subject,
            body: &tracked.text,
            message_id: &message_id,
            in_reply_to: in_reply_to.as_deref(),
            references: if in_reply_to.is_some() { &references } else { &[] },
            unsubscribe_url: Some(&one_click),
            warmup: None,
            html: tracked.html.as_deref(),
            cc: &cc,
            files: &files,
            reply_to: reply_to.as_deref(),
        },
    );
    let message = match built {
        Ok(m) => m,
        Err(e) => {
            sqlx::query("update email_messages set status = 'failed', error = $2 where id = $1").bind(email.id).bind(e.to_string()).execute(&state.db).await?;
            return Ok(());
        }
    };
    let transport = match smtp::transport(state, &mb).await {
        Ok(t) => t,
        Err(e) => return mailbox_failed(state, &mb, &email, &e.to_string(), recheck_after_setup(&e)).await,
    };
    let raw = message.formatted();

    match smtp::send(&transport, message).await {
        Ok(()) => {
            // The lead has it, so not being able to save that mustn't send it again. It stays `sending` until a restart.
            if let Err(e) = record_sent(state, &email, &lead, &mb, &message_id, in_reply_to.as_deref(), &to, &cc).await {
                tracing::error!(email_id = %email.id, error = ?e, "sent an email but could not record it");
                return Ok(());
            }
            copy_to_bcc(state, &transport, &mb, email.project_id, &raw).await;
            Ok(())
        }
        Err(e) => {
            // A 4xx asks us to try again later, often a server greylisting a sender it hasn't seen before, so the mailbox is
            // fine. Anything else that isn't about the recipient is a problem with the mailbox or the connection.
            if smtp::recipient_rejected(&e) {
                sqlx::query("update email_messages set status = 'failed', error = $2 where id = $1")
                    .bind(email.id)
                    .bind(format!("Rejected by the recipient's server: {e}"))
                    .execute(&state.db)
                    .await?;
                super::suppress_lead(state, &lead, Some(org_id), "bounced", "bounce").await?;
                Ok(())
            } else if e.is_transient() {
                defer(&state.db, &email, &e.to_string()).await
            } else {
                mailbox_failed(state, &mb, &email, &format!("SMTP: {e}"), recheck_after(&e)).await
            }
        }
    }
}

/// Sends a copy of a sent email to the project's BCC address, like a CRM's logging address. It goes in an SMTP
/// transaction of its own, so a refused copy can't fail or bounce the email the lead got. How it went shows on the
/// integrations page.
async fn copy_to_bcc(state: &AppState, transport: &smtp::Transport, mb: &Mailbox, project_id: Uuid, raw: &[u8]) {
    let bcc: Option<String> = sqlx::query_scalar("select bcc_email from project_settings where project_id = $1 and bcc_email <> ''")
        .bind(project_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
    let Some(bcc) = bcc else { return };
    let result = async {
        let envelope = lettre::address::Envelope::new(Some(mb.email.parse()?), vec![bcc.parse()?])?;
        // lettre's message already holds the server's reply, which its source would repeat.
        lettre::AsyncTransport::send_raw(transport, &envelope, raw).await.map_err(|e| anyhow::anyhow!("SMTP: {e}"))?;
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = &result {
        tracing::warn!(error = %e, "bcc copy failed");
    }
    hooks::record(&state.db, project_id, Alert::Bcc, &bcc, &result).await;
}

async fn release(state: &AppState, email: &EmailMessage, skip: Skip) -> anyhow::Result<()> {
    match skip {
        Skip::Cancel(reason) | Skip::Fail(reason) => {
            let status = if matches!(skip, Skip::Fail(_)) { "failed" } else { "cancelled" };
            sqlx::query("update email_messages set status = $3, error = $2 where id = $1")
                .bind(email.id)
                .bind(reason)
                .bind(status)
                .execute(&state.db)
                .await?;
        }
        Skip::Wait => {
            sqlx::query("update email_messages set status = 'approved' where id = $1").bind(email.id).execute(&state.db).await?;
        }
    }
    Ok(())
}

/// Tries a deferred email again later, waiting longer each time: 30 minutes, then an hour, and so on, about 18 hours in
/// all. Then it gives up, since the server is unlikely to change its mind.
const MAX_DEFERRALS: i32 = 8;

async fn defer(db: &sqlx::PgPool, email: &EmailMessage, error: &str) -> anyhow::Result<()> {
    if email.deferrals + 1 >= MAX_DEFERRALS {
        sqlx::query("update email_messages set status = 'failed', deferrals = deferrals + 1, error = $2 where id = $1")
            .bind(email.id)
            .bind(format!("The recipient's server kept asking to try again later: {error}"))
            .execute(db)
            .await?;
        return Ok(());
    }
    sqlx::query(
        "update email_messages set status = 'approved', deferrals = deferrals + 1,
           scheduled_for = now() + make_interval(mins => 30 * (deferrals + 1)), error = $2
         where id = $1",
    )
    .bind(email.id)
    .bind(format!("The recipient's server asked to try again later: {error}"))
    .execute(db)
    .await?;
    Ok(())
}

/// How long a mailbox whose server couldn't be reached waits before the sender tests it again.
const RECHECK_MINUTES: i32 = 15;
/// Gmail doesn't say when its daily limit resets, so a mailbox over quota tries once an hour. Each try costs one rejected
/// send, and the email goes back in the queue.
const QUOTA_RECHECK_MINUTES: i32 = 60;

/// Stops a mailbox. An unreachable server is often a short outage and a sending quota resets, so those are tested again
/// after `recheck` minutes. Anything else, like a rejected login, waits for someone to fix it and press Test, since
/// retrying a bad password can lock the account.
async fn mailbox_failed(state: &AppState, mb: &Mailbox, email: &EmailMessage, error: &str, recheck: Option<i32>) -> anyhow::Result<()> {
    stop_mailbox(&state.db, mb, error, recheck).await?;
    sqlx::query("update email_messages set status = 'approved', error = $2 where id = $1").bind(email.id).bind(error).execute(&state.db).await?;
    Ok(())
}

/// Sets the mailbox to error, which stops its campaign and warmup sends until it works again.
pub(super) async fn stop_mailbox(db: &sqlx::PgPool, mb: &Mailbox, error: &str, recheck: Option<i32>) -> sqlx::Result<()> {
    tracing::warn!(mailbox = %mb.email, %error, "mailbox failed, pausing it");
    sqlx::query("update mailboxes set status = 'error', last_error = $2, recheck_at = now() + make_interval(mins => $3) where id = $1")
        .bind(mb.id)
        .bind(error)
        .bind(recheck)
        .execute(db)
        .await?;
    Ok(())
}

/// When the sender tests a mailbox stopped by this SMTP error again on its own. None waits for someone to press Test.
pub(super) fn recheck_after(e: &lettre::transport::smtp::Error) -> Option<i32> {
    if smtp::unreachable(e) {
        Some(RECHECK_MINUTES)
    } else if smtp::over_quota(e) {
        Some(QUOTA_RECHECK_MINUTES)
    } else {
        None
    }
}

/// When the sender tests a mailbox again whose transport couldn't be set up. Only a sign-in provider that was down or busy
/// is worth it. A bad setting or a revoked sign-in waits for someone.
pub(super) fn recheck_after_setup(e: &anyhow::Error) -> Option<i32> {
    super::oauth::retry_later(e).then_some(RECHECK_MINUTES)
}

/// Tests the mailboxes stopped by an unreachable server or a sending quota, and puts each one back to work once its server
/// answers again. A quota that hasn't reset yet stops it again on its next send.
pub async fn recheck_mailboxes(state: &AppState) -> anyhow::Result<()> {
    let due = sqlx::query_as::<_, Mailbox>("select * from mailboxes where status = 'error' and recheck_at <= now()").fetch_all(&state.db).await?;
    for mb in due {
        let (status, error, recheck) = match smtp::transport(state, &mb).await {
            Err(e) => ("error", e.to_string(), recheck_after_setup(&e).is_some()),
            Ok(t) => match t.test_connection().await {
                Ok(true) => ("active", String::new(), false),
                // Lettre hides why NOOP failed, but the login had already worked, so testing again can't lock the account.
                Ok(false) => ("error", "SMTP: the server did not answer NOOP".to_string(), true),
                Err(e) => ("error", format!("SMTP: {e}"), smtp::unreachable(&e)),
            },
        };
        tracing::info!(mailbox = %mb.email, %status, "rechecked a stopped mailbox");
        // The status check leaves alone a mailbox someone fixed or paused while the test ran.
        sqlx::query(
            "update mailboxes set status = $2, last_error = $3, recheck_at = case when $4 then now() + make_interval(mins => $5) end
             where id = $1 and status = 'error'",
        )
        .bind(mb.id)
        .bind(status)
        .bind(&error)
        .bind(recheck)
        .bind(RECHECK_MINUTES)
        .execute(&state.db)
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn record_sent(
    state: &AppState,
    email: &EmailMessage,
    lead: &Lead,
    mb: &Mailbox,
    message_id: &str,
    in_reply_to: Option<&str>,
    to: &str,
    cc: &[String],
) -> anyhow::Result<()> {
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "update email_messages set status = 'sent', sent_at = now(), message_id = $2, in_reply_to = $3, mailbox_id = $4, from_email = $5,
                                   to_email = $6, cost_micros = $7, error = '', body = $8, cc_emails = $9
         where id = $1",
    )
    .bind(email.id)
    .bind(message_id)
    .bind(in_reply_to)
    .bind(mb.id)
    .bind(&mb.email)
    .bind(to)
    .bind(mb.cost_per_email_micros)
    .bind(&email.body)
    .bind(cc)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "update leads set last_contacted_at = now(), status = case when status in ('new', 'queued') then 'contacted' else status end where id = $1",
    )
    .bind(lead.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("update mailboxes set first_sent_on = current_date where id = $1 and first_sent_on is null").bind(mb.id).execute(&mut *tx).await?;
    if email.kind == "initial" {
        queue_linkedin(&mut *tx, lead.id).await?;
    }

    tx.commit().await?;
    // The body as written, without the unsubscribe footer. Keep in sync with the email_sent note on the integrations page.
    let sent = json!({
        "id": email.id, "kind": email.kind, "step": email.step, "subject": email.subject, "body": email.body,
        "from": mb.email, "to": to, "message_id": message_id,
    });
    crate::hooks::send_lead_event(state, lead.project_id, "email_sent", lead, Some(("email", sent))).await;
    Ok(())
}

/// With LinkedIn on, a lead's first email also gets their LinkedIn sequence written, so the connect note comes due the same day.
/// Leads without a profile, or with a sequence written or being written, are left alone.
async fn queue_linkedin<'e, E: sqlx::PgExecutor<'e>>(db: E, lead: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "insert into agent_runs (kind, project_id, org_id, input)
         select $2, p.id, p.org_id, jsonb_build_object('lead_id', l.id)
         from leads l
         join projects p on p.id = l.project_id
         join project_settings ps on ps.project_id = l.project_id
         where l.id = $1 and l.linkedin_url <> '' and p.org_id is not null and coalesce((ps.channels ->> 'linkedin')::boolean, false)
           and not exists (select 1 from linkedin_messages m where m.lead_id = l.id)
           and not exists (select 1 from agent_runs r where r.kind = $2 and r.status in ('queued', 'running') and r.input ->> 'lead_id' = l.id::text)",
    )
    .bind(lead)
    .bind(kind::LINKEDIN_SEQUENCE)
    .execute(db)
    .await?;
    Ok(())
}

/// Leads whose next follow-up is due within 12 hours get one written by the agent. A campaign brought over from another tool
/// follows its own steps and their delays and stops after its last one. Other campaigns follow their own follow-ups, else the
/// project's (FOLLOW_UPS), where a call step waits for its call to be logged or skipped (calls.rs), and the email after it
/// counts its delay from then.
pub(crate) async fn schedule_follow_ups(state: &AppState) -> anyhow::Result<()> {
    let due: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(&format!(
        "select l.project_id, p.org_id, l.id
         from leads l
         join projects p on p.id = l.project_id
         join project_settings ps on ps.project_id = l.project_id
         left join segments s on s.id = l.segment_id
         join {LAST_STEP} on true
         left join segment_steps own on own.segment_id = l.segment_id and own.position = last.step + 1
         where p.org_id is not null and not ps.paused and l.status = 'contacted'
           and coalesce(s.status, 'working') <> 'paused' and s.archived_at is null
           and (own.segment_id is not null
                or (not exists (select 1 from segment_steps x where x.segment_id = l.segment_id)
                    and jsonb_typeof({FOLLOW_UPS}) = 'array' and jsonb_array_length({FOLLOW_UPS}) > last.step
                    and coalesce(({FOLLOW_UPS} -> last.step ->> 'enabled')::boolean, false)
                    and coalesce({FOLLOW_UPS} -> last.step ->> 'kind', 'email') <> 'call'))
           and last.at + make_interval(days => greatest(1, coalesce(own.delay_days, ({FOLLOW_UPS} -> last.step ->> 'delay_days')::int, 3)))
               <= now() + interval '12 hours'
           and not exists (select 1 from email_messages f where f.lead_id = l.id and f.kind = 'follow_up' and f.step = last.step + 1)
           and not {ANSWERED} and {BACK}
           and not {COMPANY_REPLIED}
           and not exists (select 1 from agent_runs r where r.kind = 'write_emails' and r.project_id = l.project_id
                           and (r.status in ('queued', 'running') or r.created_at > now() - interval '6 hours')
                           and r.input -> 'lead_ids' ? l.id::text)
         limit 200",
        LAST_STEP = crate::calls::LAST_STEP,
        ANSWERED = super::ANSWERED,
        BACK = super::BACK,
        COMPANY_REPLIED = super::COMPANY_REPLIED,
        FOLLOW_UPS = super::FOLLOW_UPS,
    ))
    .fetch_all(&state.db)
    .await?;

    let mut by_project: HashMap<(Uuid, Uuid), Vec<Uuid>> = HashMap::new();
    for (project_id, org_id, lead_id) in due {
        by_project.entry((project_id, org_id)).or_default().push(lead_id);
    }
    for ((project_id, org_id), leads) in by_project {
        for batch in leads.chunks(20) {
            agent::enqueue(&state.db, kind::WRITE_EMAILS, Some(project_id), Some(org_id), json!({"lead_ids": batch, "follow_up": true})).await?;
        }
    }
    Ok(())
}

/// Hourly: campaigns with enough data move between scaling, working and paused by emails sent per hot lead, and A/B tests
/// with auto-pick on keep their winner.
pub async fn optimize(db: &sqlx::PgPool) -> anyhow::Result<()> {
    let rows: Vec<(Uuid, String, bool, i64, i64)> = sqlx::query_as(
        "select s.id, s.status, s.auto_paused_at is not null,
                (select count(*) from email_messages e where e.segment_id = s.id and e.status = 'sent'),
                (select count(*) from leads l where l.segment_id = s.id and l.status in ('hot', 'meeting_booked'))
         from segments s join project_settings ps on ps.project_id = s.project_id
         where s.status in ('working', 'scaling') and not ps.paused",
    )
    .fetch_all(db)
    .await?;
    for (id, status, paused_before, sent, hot) in rows {
        let Some(mut next) = campaign_status(sent, hot) else { continue };
        // You resumed it after we paused it, so it's yours to stop now.
        if next == "paused" && paused_before {
            next = "working";
        }
        if next != status {
            tracing::info!(segment_id = %id, from = %status, to = next, "optimizer moved campaign");
            sqlx::query("update segments set status = $2, auto_paused_at = case when $2 = 'paused' then now() else auto_paused_at end where id = $1")
                .bind(id)
                .bind(next)
                .execute(db)
                .await?;
        }
    }
    crate::ab_test::auto_pick(db).await
}

/// Where the optimizer puts a campaign, or None while it has too little data to judge.
fn campaign_status(sent: i64, hot: i64) -> Option<&'static str> {
    if sent < 40 {
        return None;
    }
    // These were $10 and $25 per hot lead when every email cost $0.04.
    // No hot lead yet counts as all the emails sent so far for one, the most optimistic reading.
    Some(if hot > 0 && sent < 250 * hot {
        "scaling"
    } else if sent > 625 * hot.max(1) {
        "paused"
    } else {
        "working"
    })
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;
    use uuid::Uuid;

    use super::{
        Family, MAX_DEFERRALS, campaign_status, company_is_full, defer, mailboxes_with_room, optimize, own_mailboxes, pick_mailbox,
        queue_linkedin, replace_guessed, rewrite, send_from, swap_link, swap_signature, with_footer,
    };
    use crate::models::{EmailMessage, Lead};
    use crate::verify::Found;

    #[test]
    fn the_unsubscribe_footer_is_in_the_emails_language() {
        let page = "https://s.example/unsubscribe/t1";
        assert_eq!(with_footer("initial", "Guten Tag\n", page, "de"), "Guten Tag\n\n--\nNicht relevant? Abmelden: https://s.example/unsubscribe/t1");
        assert_eq!(with_footer("follow_up", "Bonjour", page, "fr"), "Bonjour\n\n--\nPas pertinent ? Se désinscrire : https://s.example/unsubscribe/t1");
        assert_eq!(with_footer("initial", "Hola", page, "es"), "Hola\n\n--\n¿No le interesa? Darse de baja: https://s.example/unsubscribe/t1");
        // English for emails written before languages, and replies get no footer in any language.
        assert_eq!(with_footer("initial", "Hi", page, ""), "Hi\n\n--\nNot relevant? Unsubscribe: https://s.example/unsubscribe/t1");
        assert_eq!(with_footer("auto_reply", "Hallo", page, "de"), "Hallo");
    }

    #[test]
    fn the_sending_mailbox_links_its_own_calendar() {
        let body = "Worth a chat?\nhttps://cal.com/acme\n\nOr see https://cal.com/acme. Prices: https://cal.com/acme/pricing";
        let want = "Worth a chat?\nhttps://cal.com/jo\n\nOr see https://cal.com/jo. Prices: https://cal.com/acme/pricing";
        assert_eq!(swap_link(body, "https://cal.com/acme", "https://cal.com/jo"), want);
        assert_eq!(swap_link("Worth a chat?", "", "https://cal.com/jo"), "Worth a chat?");
    }

    #[test]
    fn a_project_signature_holding_the_booking_link_is_still_replaced() {
        let body = "Worth a chat?\n\nAlex\nhttps://cal.com/acme";
        let got = rewrite(body, ("Alex\nhttps://cal.com/acme", "Jo\nhttps://cal.com/jo"), ("https://cal.com/acme", "https://cal.com/jo"));
        assert_eq!(got, "Worth a chat?\n\nJo\nhttps://cal.com/jo");
    }

    #[test]
    fn the_sending_mailbox_signs_in_place_of_the_project() {
        assert_eq!(swap_signature("Hi Sam,\n\nWorth a chat?\n\nAlex\nAcme\n", "Alex\nAcme", "Jo Lee\nAcme"), "Hi Sam,\n\nWorth a chat?\n\nJo Lee\nAcme");
        // A project with no signature or sender name signs nothing, so the mailbox's goes under the body.
        assert_eq!(swap_signature("Worth a chat?", "", "Jo"), "Worth a chat?\n\nJo");
        // Edited by hand to end some other way, so it's sent as it is.
        assert_eq!(swap_signature("Worth a chat?\n\nCheers, Alex B", "Alex", "Jo"), "Worth a chat?\n\nCheers, Alex B");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn first_emails_wait_once_autopilot_reaches_its_lead_cap(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        sqlx::query(
            "insert into project_settings (project_id, paused, send_days, send_start_hour, send_end_hour, autopilot, autopilot_lead_cap)
             values ($1, false, '{1,2,3,4,5,6,7}', 0, 24, true, 1)",
        )
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        // One lead emailed this month already. The next is on the do-not-contact list, so a send attempt cancels it
        // without SMTP, and an email the cap holds stays approved.
        sqlx::query(
            "with l as (insert into leads (project_id, email, status) values ($1, 'ana@sent.example', 'contacted') returning id)
             insert into email_messages (project_id, lead_id, direction, kind, status, sent_at) select $1, id, 'outbound', 'initial', 'sent', now() from l",
        )
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("insert into suppressions (org_id, value, kind, reason) values ($1, 'bo@held.example', 'email', 'manual')")
            .bind(org)
            .execute(&db)
            .await
            .unwrap();
        let email: Uuid = sqlx::query_scalar(
            "with l as (insert into leads (project_id, email, status) values ($1, 'bo@held.example', 'queued') returning id)
             insert into email_messages (project_id, lead_id, direction, kind, status) select $1, id, 'outbound', 'initial', 'approved' from l
             returning id",
        )
        .bind(project)
        .fetch_one(&db)
        .await
        .unwrap();
        let state = crate::autopilot::tests::state(db.clone());
        let status = || sqlx::query_scalar::<_, String>("select status from email_messages where id = $1").bind(email).fetch_one(&db);

        super::tick(&state).await.unwrap();
        assert_eq!(status().await.unwrap(), "approved");

        sqlx::query("update project_settings set autopilot = false").execute(&db).await.unwrap();
        super::tick(&state).await.unwrap();
        assert_eq!(status().await.unwrap(), "cancelled");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn emails_keep_to_send_hours_in_the_leads_time_zone(db: PgPool) {
        use chrono::Timelike;
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        // Sending hours that hold the current hour in Tokyo, which is 9 hours from the project's UTC, so they're closed there.
        let tokyo = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Tokyo).hour() as i32;
        sqlx::query(
            "insert into project_settings (project_id, paused, timezone, send_days, send_start_hour, send_end_hour)
             values ($1, false, 'UTC', '{1,2,3,4,5,6,7}', $2, $3)",
        )
        .bind(project)
        .bind(tokyo)
        .bind((tokyo + 2).min(24))
        .execute(&db)
        .await
        .unwrap();
        // Every address is on the do-not-contact list, so a send attempt cancels the email without SMTP, and one outside its
        // window stays approved.
        sqlx::query("insert into suppressions (org_id, value, kind, reason) values ($1, 'held.example', 'domain', 'manual')").bind(org).execute(&db).await.unwrap();
        let email = |address: &'static str, country: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "with l as (insert into leads (project_id, email, country_code, status) values ($1, $2, $3, 'queued') returning id)
                 insert into email_messages (project_id, lead_id, direction, kind, status) select $1, id, 'outbound', 'initial', 'approved' from l
                 returning id",
            )
            .bind(project)
            .bind(address)
            .bind(country)
            .fetch_one(&db)
        };
        let (in_japan, unknown) = (email("aiko@held.example", "JP").await.unwrap(), email("sam@held.example", "").await.unwrap());
        // A page's worth of older emails to leads outside their window, which the Japanese lead's must not wait behind.
        sqlx::query(
            "with l as (insert into leads (project_id, email, status) select $1, 'p' || n || '@held.example', 'queued' from generate_series(1, 500) n
                        returning id)
             insert into email_messages (project_id, lead_id, direction, kind, status, created_at)
             select $1, id, 'outbound', 'initial', 'approved', now() - interval '1 hour' from l",
        )
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        let state = crate::autopilot::tests::state(db.clone());
        let status = |id: Uuid| sqlx::query_scalar::<_, String>("select status from email_messages where id = $1").bind(id).fetch_one(&db);

        super::tick(&state).await.unwrap();
        assert_eq!((status(in_japan).await.unwrap(), status(unknown).await.unwrap()), ("approved".into(), "approved".into()), "the project's hours");

        sqlx::query("update project_settings set lead_time_zone = true").execute(&db).await.unwrap();
        super::tick(&state).await.unwrap();
        assert_eq!(status(in_japan).await.unwrap(), "cancelled", "sent in Tokyo's hours, from the page after the closed ones");
        assert_eq!(status(unknown).await.unwrap(), "approved", "a lead without a time zone keeps to the project's");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_campaign_sends_in_its_own_hours_while_the_projects_are_closed(db: PgPool) {
        use chrono::Timelike;
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        // The project's one hour is 3 hours from now in UTC, so it's closed both there and in Tokyo, 9 hours ahead.
        let utc = chrono::Utc::now().hour() as i32;
        let tokyo = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Tokyo).hour() as i32;
        sqlx::query(
            "insert into project_settings (project_id, paused, timezone, send_days, send_start_hour, send_end_hour)
             values ($1, false, 'UTC', '{1,2,3,4,5,6,7}', $2, $2 + 1)",
        )
        .bind(project)
        .bind((utc + 3) % 24)
        .execute(&db)
        .await
        .unwrap();
        let campaign = |start: Option<i32>, end: Option<i32>| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into segments (project_id, name, status, send_days, send_start_hour, send_end_hour)
                 values ($1, 'C', 'working', case when $2::int is not null then '{1,2,3,4,5,6,7}'::int[] end, $2, $3) returning id",
            )
            .bind(project)
            .bind(start)
            .bind(end)
            .fetch_one(&db)
        };
        let (all_day, projects) = (campaign(Some(0), Some(24)).await.unwrap(), campaign(None, None).await.unwrap());
        // Every address is on the do-not-contact list, so a send attempt cancels the email without SMTP, and one outside its
        // hours stays approved.
        sqlx::query("insert into suppressions (org_id, value, kind, reason) values ($1, 'held.example', 'domain', 'manual')").bind(org).execute(&db).await.unwrap();
        let email = |segment: Uuid, address: &'static str, country: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "with l as (insert into leads (project_id, segment_id, email, country_code, status) values ($1, $2, $3, $4, 'queued') returning id)
                 insert into email_messages (project_id, segment_id, lead_id, direction, kind, status) select $1, $2, id, 'outbound', 'initial', 'approved' from l
                 returning id",
            )
            .bind(project)
            .bind(segment)
            .bind(address)
            .bind(country)
            .fetch_one(&db)
        };
        let (own, other) = (email(all_day, "ana@held.example", "").await.unwrap(), email(projects, "bo@held.example", "").await.unwrap());
        let state = crate::autopilot::tests::state(db.clone());
        let status = |id: Uuid| sqlx::query_scalar::<_, String>("select status from email_messages where id = $1").bind(id).fetch_one(&db);

        super::tick(&state).await.unwrap();
        assert_eq!(status(own).await.unwrap(), "cancelled", "sent in the campaign's own hours");
        assert_eq!(status(other).await.unwrap(), "approved", "a campaign without its own keeps to the project's");

        // In each lead's time zone, the campaign's own hours hold the current hour in Tokyo and not in UTC.
        sqlx::query("update project_settings set lead_time_zone = true").execute(&db).await.unwrap();
        let tokyo_hours = campaign(Some(tokyo), Some((tokyo + 2).min(24))).await.unwrap();
        let (in_japan, unknown) =
            (email(tokyo_hours, "aiko@held.example", "JP").await.unwrap(), email(tokyo_hours, "sam@held.example", "").await.unwrap());
        super::tick(&state).await.unwrap();
        assert_eq!(status(in_japan).await.unwrap(), "cancelled", "sent in the campaign's hours in Tokyo");
        assert_eq!(status(unknown).await.unwrap(), "approved", "a lead without a time zone keeps to the campaign's hours in the project's");
        assert_eq!(status(other).await.unwrap(), "approved");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_campaign_stops_at_its_own_daily_limit_and_the_others_carry_on(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        // 1 sent today and 3 more fill the project's 4, so the capped campaign's older emails could take the whole selection.
        sqlx::query(
            "insert into project_settings (project_id, paused, send_days, send_start_hour, send_end_hour, daily_email_limit)
             values ($1, false, '{1,2,3,4,5,6,7}', 0, 24, 4)",
        )
            .bind(project)
            .execute(&db)
            .await
            .unwrap();
        let campaign = |limit: Option<i32>| {
            sqlx::query_scalar::<_, Uuid>("insert into segments (project_id, name, status, daily_limit) values ($1, 'C', 'working', $2) returning id")
                .bind(project)
                .bind(limit)
                .fetch_one(&db)
        };
        let (capped, open) = (campaign(Some(2)).await.unwrap(), campaign(None).await.unwrap());
        // Every address is on the do-not-contact list, so a send attempt cancels the email without SMTP, and one the limit
        // holds stays approved.
        sqlx::query("insert into suppressions (org_id, value, kind, reason) values ($1, 'held.example', 'domain', 'manual')").bind(org).execute(&db).await.unwrap();
        let email = |segment: Uuid, n: i32, status: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "with l as (insert into leads (project_id, segment_id, email, status) values ($1, $2, 'p' || $3 || '@held.example', 'queued') returning id)
                 insert into email_messages (project_id, segment_id, lead_id, direction, kind, status, sent_at, created_at)
                 select $1, $2, id, 'outbound', 'initial', $4, case when $4 = 'sent' then now() end, now() + make_interval(secs => $3) from l
                 returning id",
            )
            .bind(project)
            .bind(segment)
            .bind(n)
            .bind(status)
            .fetch_one(&db)
        };
        email(capped, 0, "sent").await.unwrap();
        let held = [email(capped, 1, "approved").await.unwrap(), email(capped, 2, "approved").await.unwrap(), email(capped, 3, "approved").await.unwrap()];
        let other = email(open, 4, "approved").await.unwrap();
        let state = crate::autopilot::tests::state(db.clone());
        let statuses = |ids: Vec<Uuid>| {
            sqlx::query_scalar::<_, String>("select status from email_messages where id = any($1) order by created_at").bind(ids).fetch_all(&db)
        };

        super::tick(&state).await.unwrap();
        assert_eq!(statuses(held.to_vec()).await.unwrap(), ["cancelled", "approved", "approved"], "1 sent today and 1 more makes its 2");
        assert_eq!(statuses(vec![other]).await.unwrap(), ["cancelled"], "the campaign without a limit of its own sends in the same tick");

        super::tick(&state).await.unwrap();
        assert_eq!(statuses(held.to_vec()).await.unwrap(), ["cancelled", "cancelled", "approved"], "a cancelled email doesn't use up its room");

        email(capped, 5, "sent").await.unwrap();
        super::tick(&state).await.unwrap();
        assert_eq!(statuses(held.to_vec()).await.unwrap(), ["cancelled", "cancelled", "approved"], "2 sent makes its 2");

        sqlx::query("update segments set daily_limit = null where id = $1").bind(capped).execute(&db).await.unwrap();
        super::tick(&state).await.unwrap();
        assert_eq!(statuses(held.to_vec()).await.unwrap(), ["cancelled", "cancelled", "cancelled"]);
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_campaign_whose_mailboxes_are_full_leaves_the_days_room_to_the_others(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        // Room for one email today, which the stuck campaign's older email would take every tick.
        sqlx::query(
            "insert into project_settings (project_id, paused, send_days, send_start_hour, send_end_hour, daily_email_limit)
             values ($1, false, '{1,2,3,4,5,6,7}', 0, 24, 1)",
        )
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        let paused: Uuid = sqlx::query_scalar(
            "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc, status)
             values ($1, 'paused@example.test', 'smtp.example.test', 'paused', 'x', 'paused') returning id",
        )
        .bind(org)
        .fetch_one(&db)
        .await
        .unwrap();
        let campaign = |own: Option<Vec<Uuid>>| {
            sqlx::query_scalar::<_, Uuid>("insert into segments (project_id, name, status, mailbox_ids) values ($1, 'C', 'working', $2) returning id")
                .bind(project)
                .bind(own)
                .fetch_one(&db)
        };
        let (stuck, open) = (campaign(Some(vec![paused])).await.unwrap(), campaign(None).await.unwrap());
        // On the do-not-contact list, so an email the tick picks is cancelled without SMTP or DNS, and one it leaves stays approved.
        sqlx::query("insert into suppressions (org_id, value, kind, reason) values ($1, 'held.example', 'domain', 'manual')").bind(org).execute(&db).await.unwrap();
        // A follow-up whose thread has no mailbox left goes from the pick too, and sorts ahead of first emails.
        let email = |segment: Uuid, n: i32, kind: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "with l as (insert into leads (project_id, segment_id, email, status)
                            values ($1, $2, 'p' || $3 || '@held.example', case when $4 = 'initial' then 'queued' else 'contacted' end) returning id)
                 insert into email_messages (project_id, segment_id, lead_id, direction, kind, status, created_at)
                 select $1, $2, id, 'outbound', $4, 'approved', now() + make_interval(secs => $3) from l
                 returning id",
            )
            .bind(project)
            .bind(segment)
            .bind(n)
            .bind(kind)
            .fetch_one(&db)
        };
        let waiting = [email(stuck, 0, "initial").await.unwrap(), email(stuck, 1, "follow_up").await.unwrap()];
        let other = email(open, 2, "initial").await.unwrap();
        let state = crate::autopilot::tests::state(db.clone());
        let status = |id: Uuid| sqlx::query_scalar::<_, String>("select status from email_messages where id = $1").bind(id).fetch_one(&db);

        super::tick(&state).await.unwrap();
        for id in waiting {
            assert_eq!(status(id).await.unwrap(), "approved");
        }
        assert_eq!(status(other).await.unwrap(), "cancelled");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn cold_emails_wait_once_the_months_email_spend_reaches_the_cap(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        sqlx::query(
            "insert into project_settings (project_id, paused, send_days, send_start_hour, send_end_hour, monthly_cap_micros)
             values ($1, false, '{1,2,3,4,5,6,7}', 0, 24, 5000000)",
        )
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        // $5 of emails this month reaches the cap. Last month's $50 doesn't count.
        sqlx::query(
            "with l as (insert into leads (project_id, email, status) values ($1, 'ana@sent.example', 'contacted') returning id)
             insert into email_messages (project_id, lead_id, direction, kind, status, sent_at, cost_micros)
             select $1, id, 'outbound', 'initial', 'sent', at, cost
             from l, (values (now(), 5000000), (now() - interval '40 days', 50000000)) v (at, cost)",
        )
        .bind(project)
        .execute(&db)
        .await
        .unwrap();
        // The next lead is on the do-not-contact list, so a send attempt cancels an email without SMTP, and one the cap holds
        // stays approved.
        sqlx::query("insert into suppressions (org_id, value, kind, reason) values ($1, 'bo@held.example', 'email', 'manual')")
            .bind(org)
            .execute(&db)
            .await
            .unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id, email, status) values ($1, 'bo@held.example', 'queued') returning id")
            .bind(project)
            .fetch_one(&db)
            .await
            .unwrap();
        let email = |kind: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into email_messages (project_id, lead_id, direction, kind, status) values ($1, $2, 'outbound', $3, 'approved') returning id",
            )
            .bind(project)
            .bind(lead)
            .bind(kind)
            .fetch_one(&db)
        };
        let (first, reply) = (email("initial").await.unwrap(), email("manual_reply").await.unwrap());
        let state = crate::autopilot::tests::state(db.clone());
        let status = |id: Uuid| sqlx::query_scalar::<_, String>("select status from email_messages where id = $1").bind(id).fetch_one(&db);

        super::tick(&state).await.unwrap();
        assert_eq!((status(first).await.unwrap(), status(reply).await.unwrap()), ("approved".into(), "cancelled".into()), "the reply still went");
        let now = chrono::Utc::now();
        let cap = crate::monthly_cap::status(&db, project, now).await.unwrap();
        assert_eq!((cap.spent_this_month_micros, cap.reached, cap.resumes_at), (5_000_000, true, Some(crate::autopilot::next_month(now))));

        sqlx::query("update project_settings set monthly_cap_micros = 10000000").execute(&db).await.unwrap();
        super::tick(&state).await.unwrap();
        assert_eq!(status(first).await.unwrap(), "cancelled");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_ramping_mailbox_sends_10_then_4_more_a_day(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let mailbox: Uuid = sqlx::query_scalar(
            "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc, daily_limit, ramp_up)
             values ($1, 'new@example.test', 'smtp.example.test', 'new', 'x', 40, true) returning id",
        )
        .bind(org)
        .fetch_one(&db)
        .await
        .unwrap();
        let send = |n: i32| {
            sqlx::query(
                "insert into email_messages (project_id, lead_id, mailbox_id, direction, kind, status, sent_at)
                 select $1, $2, $3, 'outbound', 'initial', 'sent', now() from generate_series(1, $4)",
            )
            .bind(project)
            .bind(lead)
            .bind(mailbox)
            .bind(n)
            .execute(&db)
        };
        let has_room = || async { !mailboxes_with_room(&db, org, true).await.unwrap().is_empty() };

        // Its first day: 10.
        send(9).await.unwrap();
        assert!(has_room().await);
        send(1).await.unwrap();
        assert!(!has_room().await);

        // Three days after its first send: 10 + 3 * 4.
        sqlx::query("update mailboxes set first_sent_on = current_date - 3 where id = $1").bind(mailbox).execute(&db).await.unwrap();
        send(11).await.unwrap();
        assert!(has_room().await);
        send(1).await.unwrap();
        assert!(!has_room().await);

        // Once the ramp passes the daily limit, the limit applies.
        sqlx::query("update mailboxes set first_sent_on = current_date - 30 where id = $1").bind(mailbox).execute(&db).await.unwrap();
        send(17).await.unwrap();
        assert!(has_room().await);
        send(1).await.unwrap();
        assert!(!has_room().await);
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_warming_mailbox_keeps_campaign_and_warmup_emails_under_its_total(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let mailbox = |email: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc, daily_limit, warmup, warmup_started_on,
                                        total_daily_limit)
                 values ($1, $2, 'smtp.example.test', 'x', 'x', 50, true, current_date - 20, 60) returning id",
            )
            .bind(org)
            .bind(email)
            .fetch_one(&db)
        };
        let (warming, peer) = (mailbox("warm@alpha.test").await.unwrap(), mailbox("peer@beta.test").await.unwrap());
        sqlx::query("update mailboxes set status = 'paused' where id = $1").bind(peer).execute(&db).await.unwrap();
        let campaign = |n: i32| {
            sqlx::query(
                "insert into email_messages (project_id, lead_id, mailbox_id, direction, kind, status, sent_at)
                 select $1, $2, $3, 'outbound', 'initial', 'sent', now() from generate_series(1, $4)",
            )
            .bind(project)
            .bind(lead)
            .bind(warming)
            .bind(n)
            .execute(&db)
        };
        let warmup = |n: i32, landed: &'static str, days_ago: i32| {
            sqlx::query(
                "insert into warmup_emails (token, from_mailbox_id, to_mailbox_id, subject, message_id, status, sent_at, landed)
                 select gen_random_uuid()::text, $1, $2, 'Hi', gen_random_uuid()::text, 'sent', now() - make_interval(days => $3), nullif($4, '')
                 from generate_series(1, $5)",
            )
            .bind(warming)
            .bind(peer)
            .bind(days_ago)
            .bind(landed)
            .bind(n)
            .execute(&db)
        };
        let set = |sql: &'static str| sqlx::query(sql).bind(warming).execute(&db);
        let has_room = || async { !mailboxes_with_room(&db, org, true).await.unwrap().is_empty() };

        // 30 warmup and 29 campaign emails today, under the total of 60 and the daily limit of 50.
        warmup(30, "", 0).await.unwrap();
        campaign(29).await.unwrap();
        assert!(has_room().await);
        campaign(1).await.unwrap();
        assert!(!has_room().await, "60 in all");
        // Without warmup, only the daily limit counts, like before warmup existed.
        set("update mailboxes set warmup = false where id = $1").await.unwrap();
        assert!(has_room().await);

        // Nobody to warm up with, so there's nothing to wait for. Once there is, it waits.
        set("update mailboxes set warmup = true, total_daily_limit = 1000, hold_until_warm = true, warmup_started_on = null, imap_host = 'imap.alpha.test' where id = $1")
            .await
            .unwrap();
        assert!(has_room().await, "the only mailbox warming up");
        sqlx::query("update mailboxes set status = 'active', warmup = true, hold_until_warm = true, warmup_started_on = null, imap_host = 'imap.beta.test' where id = $1")
            .bind(peer)
            .execute(&db)
            .await
            .unwrap();
        assert!(!has_room().await, "two that warm each other up");
        set("update mailboxes set imap_host = '' where id = $1").await.unwrap();
        assert_eq!(mailboxes_with_room(&db, org, true).await.unwrap().len(), 2, "without IMAP on one of them, neither can warm up");
        sqlx::query("update mailboxes set status = 'paused' where id = $1").bind(peer).execute(&db).await.unwrap();

        // Held until warm: on day 6 of warmup no campaign goes out.
        set("update mailboxes set warmup = true, total_daily_limit = 1000, hold_until_warm = true, warmup_started_on = current_date - 5 where id = $1")
            .await
            .unwrap();
        assert!(!has_room().await);
        set("update mailboxes set warmup_started_on = current_date - 14 where id = $1").await.unwrap();
        assert!(has_room().await, "day 15");
        // Past day 14 but landing in spam: 3 of the last 10 the peers saw.
        warmup(7, "inbox", 2).await.unwrap();
        warmup(3, "spam", 2).await.unwrap();
        assert!(!has_room().await);
        set("update mailboxes set hold_until_warm = false where id = $1").await.unwrap();
        assert!(has_room().await);
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_mailbox_waits_its_minutes_between_emails_except_for_replies(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let mailbox: Uuid = sqlx::query_scalar(
            "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc, min_gap_minutes)
             values ($1, 'paced@example.test', 'smtp.example.test', 'paced', 'x', 10) returning id",
        )
        .bind(org)
        .fetch_one(&db)
        .await
        .unwrap();
        let sent: Uuid = sqlx::query_scalar(
            "insert into email_messages (project_id, lead_id, mailbox_id, direction, kind, status, sent_at)
             values ($1, $2, $3, 'outbound', 'initial', 'sent', now() - interval '9 minutes') returning id",
        )
        .bind(project)
        .bind(lead)
        .bind(mailbox)
        .fetch_one(&db)
        .await
        .unwrap();
        let queued = |kind: &'static str| {
            sqlx::query_as::<_, EmailMessage>(
                "insert into email_messages (project_id, lead_id, direction, kind, status) values ($1, $2, 'outbound', $3, 'approved') returning *",
            )
            .bind(project)
            .bind(lead)
            .bind(kind)
            .fetch_one(&db)
        };
        let pool = &db;
        let picks = |email: EmailMessage| async move { pick_mailbox(pool, org, &email, None, None).await.unwrap().map(|m| m.id) };

        // 9 minutes after its last email, cold email waits, a reply doesn't, and the campaign's status doesn't count it as full.
        assert_eq!(picks(queued("initial").await.unwrap()).await, None);
        assert_eq!(picks(queued("follow_up").await.unwrap()).await, None);
        assert_eq!(picks(queued("manual_reply").await.unwrap()).await, Some(mailbox));
        assert_eq!(mailboxes_with_room(&db, org, false).await.unwrap().len(), 1);

        sqlx::query("update email_messages set sent_at = now() - interval '11 minutes' where id = $1").bind(sent).execute(&db).await.unwrap();
        assert_eq!(picks(queued("initial").await.unwrap()).await, Some(mailbox));
        assert_eq!(picks(queued("follow_up").await.unwrap()).await, Some(mailbox));
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_project_starts_threads_only_from_its_mailboxes_and_keeps_the_ones_going(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let mailbox = |email: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc)
                 values ($1, $2, 'smtp.example.test', $2, 'x') returning id",
            )
            .bind(org)
            .bind(email)
            .fetch_one(&db)
        };
        let (other, picked) = (mailbox("other@example.test").await.unwrap(), mailbox("picked@example.test").await.unwrap());
        let lead = || sqlx::query_scalar::<_, Uuid>("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db);
        let (started, fresh) = (lead().await.unwrap(), lead().await.unwrap());
        // `started` heard from `other` earlier, and `picked` sent one today, so `other` is the least used.
        for (lead, mailbox, at) in [(started, other, "now() - interval '2 days'"), (fresh, picked, "now()")] {
            sqlx::query(&format!(
                "insert into email_messages (project_id, lead_id, mailbox_id, direction, kind, status, sent_at)
                 values ($1, $2, $3, 'outbound', 'initial', 'sent', {at})"
            ))
            .bind(project)
            .bind(lead)
            .bind(mailbox)
            .execute(&db)
            .await
            .unwrap();
        }
        let queued = |lead: Uuid, kind: &'static str| {
            sqlx::query_as::<_, EmailMessage>(
                "insert into email_messages (project_id, lead_id, direction, kind, status) values ($1, $2, 'outbound', $3, 'approved') returning *",
            )
            .bind(project)
            .bind(lead)
            .bind(kind)
            .fetch_one(&db)
        };
        let pool = &db;
        let picks = |email: EmailMessage, only: Option<Vec<Uuid>>| async move {
            pick_mailbox(pool, org, &email, None, only.as_deref()).await.unwrap().map(|m| m.id)
        };

        let first = queued(fresh, "initial").await.unwrap();
        assert_eq!(picks(first.clone(), None).await, Some(other));
        assert_eq!(picks(first, Some(vec![picked])).await, Some(picked));
        assert_eq!(picks(queued(started, "follow_up").await.unwrap(), Some(vec![picked])).await, Some(other), "the thread keeps its mailbox");
        // Its only mailbox deleted, the project starts no threads rather than send from the rest.
        assert_eq!(picks(queued(fresh, "initial").await.unwrap(), Some(vec![])).await, None);
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_campaign_starts_threads_from_its_own_mailboxes_and_the_others_from_the_projects(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let mailbox = |email: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc)
                 values ($1, $2, 'smtp.example.test', $2, 'x') returning id",
            )
            .bind(org)
            .bind(email)
            .fetch_one(&db)
        };
        let (brand, other) = (mailbox("brand@example.test").await.unwrap(), mailbox("other@example.test").await.unwrap());
        let campaign = |own: Option<Vec<Uuid>>| {
            sqlx::query_scalar::<_, Uuid>("insert into segments (project_id, name, mailbox_ids) values ($1, 'C', $2) returning id")
                .bind(project)
                .bind(own)
                .fetch_one(&db)
        };
        let (own, follows) = (campaign(Some(vec![other])).await.unwrap(), campaign(None).await.unwrap());
        let lead = sqlx::query_scalar::<_, Uuid>("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let queued = |segment: Option<Uuid>| {
            sqlx::query_as::<_, EmailMessage>(
                "insert into email_messages (project_id, segment_id, lead_id, direction, kind, status)
                 values ($1, $2, $3, 'outbound', 'initial', 'approved') returning *",
            )
            .bind(project)
            .bind(segment)
            .bind(lead)
            .fetch_one(&db)
        };
        let loaded = own_mailboxes(&db, project).await.unwrap();
        let project_pick = [brand];
        let picks = |email: EmailMessage| {
            let (db, loaded) = (&db, &loaded);
            async move { pick_mailbox(db, org, &email, None, send_from(loaded, Some(&project_pick), &email)).await.unwrap().map(|m| m.id) }
        };

        assert_eq!(picks(queued(Some(own)).await.unwrap()).await, Some(other), "its own pick, not the project's");
        assert_eq!(picks(queued(Some(follows)).await.unwrap()).await, Some(brand));
        assert_eq!(picks(queued(None).await.unwrap()).await, Some(brand), "an email outside any campaign keeps to the project's");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_company_gets_its_first_emails_for_the_day_and_the_rest_wait(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead = |domain: &'static str| {
            sqlx::query_scalar::<_, Uuid>("insert into leads (project_id, company_domain) values ($1, $2) returning id")
                .bind(project)
                .bind(domain)
                .fetch_one(&db)
        };
        // `ago` is how long before now it was sent, or None for not yet.
        let email = |lead: Uuid, kind: &'static str, status: &'static str, ago: Option<&'static str>| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into email_messages (project_id, lead_id, direction, kind, status, sent_at)
                 values ($1, $2, 'outbound', $3, $4, now() - $5::interval) returning id",
            )
            .bind(project)
            .bind(lead)
            .bind(kind)
            .bind(status)
            .bind(ago)
            .fetch_one(&db)
        };
        let (sam, ana, bo) = (lead("acme.example").await.unwrap(), lead("ACME.example").await.unwrap(), lead("other.example").await.unwrap());
        email(sam, "initial", "sent", Some("1 hour")).await.unwrap();
        // Ana works at Sam's company, by website in another case. Bo doesn't.
        let ana_first = email(ana, "initial", "approved", None).await.unwrap();
        let ana_follow_up = email(ana, "follow_up", "approved", None).await.unwrap();
        let bo_first = email(bo, "initial", "approved", None).await.unwrap();
        let today = chrono::Utc::now() - chrono::Duration::hours(2);
        let full = |email: Uuid, limit: Option<i32>| company_is_full(&db, email, today, limit);
        let full_since = |email: Uuid, since| company_is_full(&db, email, since, Some(1));

        assert!(full(ana_first, Some(1)).await.unwrap());
        assert!(!full(ana_first, Some(2)).await.unwrap());
        assert!(!full(ana_first, None).await.unwrap());
        assert!(!full(ana_follow_up, Some(1)).await.unwrap(), "follow-ups never wait");
        assert!(!full(bo_first, Some(1)).await.unwrap());
        // With the day starting after Sam's email went out, Ana's company has had none today.
        assert!(!full_since(ana_first, chrono::Utc::now()).await.unwrap());
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_reply_goes_out_after_the_mailbox_hits_its_daily_limit(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let mailbox: Uuid = sqlx::query_scalar(
            "insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc, daily_limit)
             values ($1, 'full@example.test', 'smtp.example.test', 'full', 'x', 3) returning id",
        )
        .bind(org)
        .fetch_one(&db)
        .await
        .unwrap();
        // The lead's thread started from this mailbox, which has used up today's limit.
        sqlx::query(
            "insert into email_messages (project_id, lead_id, mailbox_id, direction, kind, status, sent_at)
             select $1, $2, $3, 'outbound', 'initial', 'sent', now() from generate_series(1, 3)",
        )
        .bind(project)
        .bind(lead)
        .bind(mailbox)
        .execute(&db)
        .await
        .unwrap();
        let queued = |kind: &'static str| {
            sqlx::query_as::<_, EmailMessage>(
                "insert into email_messages (project_id, lead_id, direction, kind, status) values ($1, $2, 'outbound', $3, 'approved') returning *",
            )
            .bind(project)
            .bind(lead)
            .bind(kind)
            .fetch_one(&db)
        };

        for kind in ["manual_reply", "auto_reply"] {
            let reply = queued(kind).await.unwrap();
            assert_eq!(pick_mailbox(&db, org, &reply, None, None).await.unwrap().map(|m| m.id), Some(mailbox), "{kind}");
        }
        let follow_up = queued("follow_up").await.unwrap();
        assert!(pick_mailbox(&db, org, &follow_up, None, None).await.unwrap().is_none());

        // Held by Deliverability, the thread waits for it even with another mailbox free, replies included.
        sqlx::query("update mailboxes set status = 'paused', health_held_at = now() where id = $1").bind(mailbox).execute(&db).await.unwrap();
        sqlx::query("insert into mailboxes (org_id, email, smtp_host, smtp_username, smtp_password_enc) values ($1, 'free@example.test', 'smtp.example.test', 'free', 'x')")
            .bind(org)
            .execute(&db)
            .await
            .unwrap();
        for kind in ["follow_up", "manual_reply"] {
            assert!(pick_mailbox(&db, org, &queued(kind).await.unwrap(), None, None).await.unwrap().is_none(), "{kind}");
        }
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_first_email_prefers_a_mailbox_on_the_preferred_provider(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let mailbox = |email: &'static str, provider: &'static str, host: &'static str| {
            sqlx::query_scalar::<_, Uuid>(
                "insert into mailboxes (org_id, email, provider, smtp_host, smtp_username, smtp_password_enc) values ($1, $2, $3, $4, $2, 'x') returning id",
            )
            .bind(org)
            .bind(email)
            .bind(provider)
            .bind(host)
            .fetch_one(&db)
        };
        let google = mailbox("g@example.test", "google", "smtp.gmail.com").await.unwrap();
        let microsoft = mailbox("m@example.test", "password", "smtp.office365.com").await.unwrap();
        // The Microsoft mailbox has sent once today, so without a preference the Google one goes first.
        sqlx::query(
            "insert into email_messages (project_id, lead_id, mailbox_id, direction, kind, status, sent_at)
             values ($1, $2, $3, 'outbound', 'initial', 'sent', now())",
        )
        .bind(project)
        .bind(lead)
        .bind(microsoft)
        .execute(&db)
        .await
        .unwrap();
        let first = sqlx::query_as::<_, EmailMessage>(
            "insert into email_messages (project_id, lead_id, direction, kind, status) values ($1, $2, 'outbound', 'initial', 'approved') returning *",
        )
        .bind(project)
        .bind(lead)
        .fetch_one(&db)
        .await
        .unwrap();

        let pick = |prefer| pick_mailbox(&db, org, &first, prefer, None);
        assert_eq!(pick(None).await.unwrap().map(|m| m.id), Some(google));
        assert_eq!(pick(Some(Family::Microsoft)).await.unwrap().map(|m| m.id), Some(microsoft));
        // With no Microsoft mailbox free, matching doesn't hold the email back.
        sqlx::query("update mailboxes set status = 'paused' where id = $1").bind(microsoft).execute(&db).await.unwrap();
        assert_eq!(pick(Some(Family::Microsoft)).await.unwrap().map(|m| m.id), Some(google));
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_deferred_email_waits_longer_each_time_then_fails(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id) values ($1) returning id").bind(project).fetch_one(&db).await.unwrap();
        let id: Uuid = sqlx::query_scalar(
            "insert into email_messages (project_id, lead_id, direction, kind, status) values ($1, $2, 'outbound', 'initial', 'sending') returning id",
        )
        .bind(project)
        .bind(lead)
        .fetch_one(&db)
        .await
        .unwrap();
        let load = || sqlx::query_as::<_, EmailMessage>("select * from email_messages where id = $1").bind(id).fetch_one(&db);

        for attempt in 1..MAX_DEFERRALS {
            defer(&db, &load().await.unwrap(), "451 4.7.1 Greylisted").await.unwrap();
            let email = load().await.unwrap();
            assert_eq!((email.status.as_str(), email.deferrals), ("approved", attempt));
            let wait = (email.scheduled_for.unwrap() - chrono::Utc::now()).num_minutes();
            assert!((30 * attempt as i64 - 1..=30 * attempt as i64).contains(&wait), "attempt {attempt} waits {wait} minutes");
        }
        defer(&db, &load().await.unwrap(), "451 4.7.1 Greylisted").await.unwrap();
        let email = load().await.unwrap();
        assert_eq!((email.status.as_str(), email.deferrals), ("failed", MAX_DEFERRALS));
        assert!(email.error.contains("kept asking"));
    }

    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn an_error_puts_an_email_back_and_does_not_hold_up_the_next_one(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        sqlx::query("insert into project_settings (project_id) values ($1)").bind(project).execute(&db).await.unwrap();
        for email in ["anna@brauhaus.example", "ben@brauhaus.example"] {
            sqlx::query(
                "with l as (insert into leads (project_id, email) values ($1, $2) returning id)
                 insert into email_messages (project_id, lead_id, direction, kind, status) select $1, id, 'outbound', 'manual_reply', 'approved' from l",
            )
            .bind(project)
            .bind(email)
            .execute(&db)
            .await
            .unwrap();
        }
        // Every check of the do-not-contact list now fails.
        sqlx::query("alter table suppressions rename to gone").execute(&db).await.unwrap();

        super::tick(&crate::autopilot::tests::state(db.clone())).await.unwrap();
        let emails: Vec<(String, bool, String)> = sqlx::query_as(
            "select status, coalesce(scheduled_for > now() + interval '14 minutes', false), error from email_messages",
        )
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(emails.len(), 2);
        assert!(emails.iter().all(|(status, later, error)| status == "approved" && *later && error.contains("will try again")), "{emails:?}");
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_resumed_campaign_is_not_paused_again(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        sqlx::query("insert into project_settings (project_id, paused) values ($1, false)").bind(project).execute(&db).await.unwrap();
        let segment: Uuid = sqlx::query_scalar("insert into segments (project_id, name, status) values ($1, 'Costly', 'working') returning id")
            .bind(project)
            .fetch_one(&db)
            .await
            .unwrap();
        let lead: Uuid = sqlx::query_scalar("insert into leads (project_id, segment_id, status) values ($1, $2, 'contacted') returning id")
            .bind(project)
            .bind(segment)
            .fetch_one(&db)
            .await
            .unwrap();
        // 700 sends and no hot lead is over the 625-per-hot-lead line.
        sqlx::query(
            "insert into email_messages (project_id, lead_id, segment_id, direction, kind, status, sent_at)
             select $1, $2, $3, 'outbound', 'initial', 'sent', now() from generate_series(1, 700)",
        )
        .bind(project)
        .bind(lead)
        .bind(segment)
        .execute(&db)
        .await
        .unwrap();
        let status = || sqlx::query_scalar::<_, String>("select status from segments where id = $1").bind(segment).fetch_one(&db);

        optimize(&db).await.unwrap();
        assert_eq!(status().await.unwrap(), "paused");

        sqlx::query("update segments set status = 'working' where id = $1").bind(segment).execute(&db).await.unwrap();
        optimize(&db).await.unwrap();
        assert_eq!(status().await.unwrap(), "working");
    }

    #[test]
    fn waits_for_enough_sends() {
        assert_eq!(campaign_status(39, 5), None);
    }

    #[test]
    fn scales_cheap_campaigns_and_pauses_expensive_ones() {
        assert_eq!(campaign_status(400, 2), Some("scaling"));
        assert_eq!(campaign_status(800, 2), Some("working"));
        // 625.5 emails per hot lead is over the line, which integer division used to miss.
        assert_eq!(campaign_status(1251, 2), Some("paused"));
    }

    #[test]
    fn no_hot_lead_pauses_only_past_the_threshold() {
        assert_eq!(campaign_status(625, 0), Some("working"));
        assert_eq!(campaign_status(626, 0), Some("paused"));
    }

    // Ignored by default: sqlx::test creates throwaway databases on the DATABASE_URL server, which may come from .env. See CONTRIBUTING.md.
    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_found_address_replaces_a_guess_unless_another_lead_has_it(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Acme') returning id").bind(org).fetch_one(&db).await.unwrap();
        let lead = |email: &'static str| {
            sqlx::query_as::<_, Lead>("insert into leads (project_id, full_name, email, email_status) values ($1, 'Sam Lee', $2, 'guessed') returning *")
                .bind(project)
                .bind(email)
                .fetch_one(&db)
        };
        let guessed = lead("s.lee@acme.example").await.unwrap();
        lead("Sam@acme.example").await.unwrap();

        let taken = Found { email: "sam@acme.example".into(), verified: true };
        assert!(!replace_guessed(&db, &guessed, &taken).await.unwrap());
        let fresh = Found { email: "samuel@acme.example".into(), verified: false };
        assert!(replace_guessed(&db, &guessed, &fresh).await.unwrap());
        let (email, status): (String, String) =
            sqlx::query_as("select email::text, email_status from leads where id = $1").bind(guessed.id).fetch_one(&db).await.unwrap();
        assert_eq!((email.as_str(), status.as_str()), ("samuel@acme.example", "found"));
    }

    #[sqlx::test]
    #[ignore = "needs Postgres"]
    async fn a_first_email_queues_one_linkedin_sequence_when_linkedin_is_on(db: PgPool) {
        let org: Uuid = sqlx::query_scalar("insert into organizations (name) values ('Test') returning id").fetch_one(&db).await.unwrap();
        let project: Uuid =
            sqlx::query_scalar("insert into projects (org_id, name) values ($1, 'Test') returning id").bind(org).fetch_one(&db).await.unwrap();
        sqlx::query("insert into project_settings (project_id) values ($1)").bind(project).execute(&db).await.unwrap();
        let lead = |url: &'static str| {
            sqlx::query_scalar::<_, Uuid>("insert into leads (project_id, linkedin_url) values ($1, $2) returning id")
                .bind(project)
                .bind(url)
                .fetch_one(&db)
        };
        let (with_profile, without) = (lead("https://www.linkedin.com/in/sam").await.unwrap(), lead("").await.unwrap());
        let runs = || async {
            sqlx::query_scalar::<_, i64>("select count(*) from agent_runs where kind = 'linkedin_sequence'").fetch_one(&db).await.unwrap()
        };

        // LinkedIn is off by default.
        queue_linkedin(&db, with_profile).await.unwrap();
        assert_eq!(runs().await, 0);

        sqlx::query("update project_settings set channels = '{\"email\": true, \"linkedin\": true}' where project_id = $1")
            .bind(project)
            .execute(&db)
            .await
            .unwrap();
        for lead in [with_profile, with_profile, without] {
            queue_linkedin(&db, lead).await.unwrap();
        }
        let input: serde_json::Value = sqlx::query_scalar("select input from agent_runs").fetch_one(&db).await.unwrap();
        assert_eq!((runs().await, input), (1, serde_json::json!({ "lead_id": with_profile })));
    }
}
