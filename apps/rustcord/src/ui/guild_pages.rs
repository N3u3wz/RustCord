//! A server's channel-list header (banner, Boost Goal bar, and the Events /
//! Server Shop / Members / Server Boosts rows) and what those rows open:
//! RustCord's own Server Boosts page, Discord's Members table and the Server
//! Shop in place of the chat, and the Events popup with Discord's Create
//! Event flow.

use super::button::Look;
use super::paint_avatar;
use crate::app::RustCord;
use crate::store::{ScheduledEvent, Store};
use crate::style::{bold_font, icon, icon_font, overlay, rgb, POPOUT_SHADOW, Theme};
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike, Utc};
use discord::model::{channel_kind, permissions, Guild, Id, Role, User};
use eframe::egui::{
    self, pos2, vec2, Align2, CentralPanel, Color32, FontId, Frame, Key, Margin, Order, Pos2, Rect, Response,
    RichText, Rounding, Sense, Stroke, TextEdit, TopBottomPanel, Ui,
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Permission bits `discord::model::permissions` doesn't name.
pub const KICK_MEMBERS: u64 = 1 << 1;
pub const BAN_MEMBERS: u64 = 1 << 2;
pub const MANAGE_EVENTS: u64 = 1 << 33;
pub const MODERATE_MEMBERS: u64 = 1 << 40;
pub const CREATE_EVENTS: u64 = 1 << 44;

const GREEN: Color32 = Color32::from_rgb(0x23, 0xa5, 0x5a);

/// Discord web asks for an event's interested count again after half an
/// hour at the soonest.
const EVENT_COUNTS_EVERY: Duration = Duration::from_secs(30 * 60);
/// Tag of an interested count's answer (then the event's id).
pub const EVENT_COUNT_TAG: &str = "gp:event-count:";
/// Tag of the answer listing who's interested (then the event's id).
const EVENT_USERS_TAG: &str = "gp:event-users:";

/// The banner at the top of the channel list (Discord's proportions).
/// Discord's sidebar banner height.
pub(super) const BANNER_H: f32 = 130.0;

/// Boosts each level needs, in total (Discord's thresholds).
pub const LEVELS: [u32; 3] = [2, 7, 14];
// Segoe Fluent glyphs.
const G_CALENDAR: &str = "\u{E787}";
const G_PIN: &str = "\u{E707}";
const G_LINK: &str = "\u{E71B}";
const G_LEFT: &str = "\u{E76B}";
const G_OPEN: &str = "\u{E8A7}";
const G_CONTACT: &str = "\u{E77B}";
const G_DOWNLOAD: &str = "\u{E896}";
/// A page shown in place of the chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GuildPage {
    Members,
    Boosts,
    Shop,
    Customize,
    Browse,
    Guide,
}

#[derive(Default)]
pub struct GuildPages {
    /// The page in place of the chat: server, page, and the channel that was
    /// open then (going to any other channel or server leaves the page).
    pub open: Option<(Id, GuildPage, Option<Id>)>,
    pub events: Option<EventsPopup>,
    pub members: Option<MembersPage>,
    /// The Server Boosts page (what Discord sent for it, the perks pop-up).
    pub boosts: super::boosts::BoostsState,
    pub(super) onboarding: super::onboarding::State,
    /// Positions before a drag-and-drop reorder, put back if Discord refuses it.
    pub reorder_undo: Vec<(Id, i32, Option<Id>)>,
    /// Happening Now notices closed in the channel list (this session).
    pub dismissed_events: HashSet<Id>,
    /// When each event's interested count last came in.
    pub event_counts_at: HashMap<Id, Instant>,
    /// The channel list's Events row and notice, worked out once per change.
    header_events: Option<HeaderEvents>,
}

/// The channel list's "N Events" row and Happening Now notice for a server,
/// as of a version of its events.
struct HeaderEvents {
    guild: Id,
    version: u64,
    locale: &'static str,
    label: String,
    /// The live event somewhere else Discord shows a notice for: id, name, where.
    notice: Option<(Id, String, String)>,
}

/// The Events popup (and its Create Event steps, and Event Details).
pub struct EventsPopup {
    pub guild: Id,
    pub opened_frame: u64,
    pub create: Option<EventDraft>,
    /// Event Details for this event, in place of the list.
    detail: Option<Id>,
    /// Event Details was opened from the list (closing it goes back there).
    from_list: bool,
    /// Event Details shows who's interested (else Event Info).
    interested_tab: bool,
    /// Who's interested in the event shown (user, name), once loaded.
    interested: Option<Result<Vec<(User, String)>, String>>,
    /// A card's "…" menu: the event, where it opens, the frame it opened on.
    menu: Option<(Id, Pos2, u64)>,
    /// The event whose Copy Link says "Copied", since (egui's clock).
    copied: Option<(Id, f64)>,
    /// Starting (true) or ending an event, waiting for Discord's "are you sure".
    confirm: Option<(Id, bool)>,
    /// Cancel Event, waiting for its "are you sure".
    cancel: Option<Id>,
    /// The cards, the server's name and icon, and the (events version, day)
    /// they were made for.
    cards: Vec<EventCard>,
    guild_info: (String, Option<String>),
    cards_for: Option<(u64, NaiveDate)>,
}

impl EventsPopup {
    fn new(guild: Id, opened_frame: u64, create: Option<EventDraft>) -> Self {
        EventsPopup {
            guild,
            opened_frame,
            create,
            detail: None,
            from_list: false,
            interested_tab: false,
            interested: None,
            menu: None,
            copied: None,
            confirm: None,
            cancel: None,
            cards: Vec::new(),
            guild_info: (String::new(), None),
            cards_for: None,
        }
    }
}

/// Discord's Create Event flow: Location → Event Info → Review.
pub struct EventDraft {
    pub step: u8,
    /// Discord's entity types: 1 stage, 2 voice, 3 somewhere else.
    pub kind: u8,
    pub channel: Option<Id>,
    pub location: String,
    pub name: String,
    pub start_date: NaiveDate,
    pub start_min: u32,
    pub end_date: NaiveDate,
    pub end_min: u32,
    pub description: String,
    /// What Discord said when creating failed.
    pub error: Option<String>,
    /// Edit Event: the event being changed (PATCHed instead of created).
    pub editing: Option<Id>,
    /// Event Frequency.
    pub repeat: Repeat,
    pub cover: Cover,
    /// Edit Event: the event's cover as it is.
    pub cover_url: Option<String>,
}

impl EventDraft {
    /// The cover the form shows: a picked one, else the event's own.
    fn cover_shown(&self) -> Option<&str> {
        match &self.cover {
            Cover::New { uri, .. } => Some(uri),
            Cover::Keep => self.cover_url.as_deref(),
            Cover::Removed => None,
        }
    }
}

/// A picked cover's picture leaves egui's memory with the form.
fn forget_cover(ctx: &egui::Context, d: &EventDraft) {
    if let Cover::New { uri, .. } = &d.cover {
        ctx.forget_image(uri);
    }
}

/// Discord's Event Frequency choices.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Repeat {
    #[default]
    None,
    Weekly,
    /// Every other week.
    Biweekly,
    /// On the start's nth weekday of each month.
    Monthly,
    Yearly,
    Daily,
    /// Monday to Friday.
    Weekdays,
}

/// rrule's weekday numbers (Monday 0 … Sunday 6), of the local and the UTC day.
fn rrule_days(start: DateTime<Local>) -> (u32, u32) {
    (start.weekday().num_days_from_monday(), start.with_timezone(&Utc).weekday().num_days_from_monday())
}

/// "Monday to Friday" as rrule weekdays in UTC, the way Discord web shifts
/// them when the UTC day differs from the local one (its sign test, as is).
fn weekdays_rule(start: DateTime<Local>) -> [u32; 5] {
    let (local, utc) = rrule_days(start);
    match utc as i32 - local as i32 {
        d if d > 0 => [1, 2, 3, 4, 5],
        d if d < 0 => [6, 0, 1, 2, 3],
        _ => [0, 1, 2, 3, 4],
    }
}

/// "Monthly on the second Tuesday" (`repeats`: "Repeats monthly on the …"):
/// one text per week of the month, as Discord words each.
fn monthly(repeats: bool, nth: u32, weekday: &str) -> String {
    let template = match (repeats, nth) {
        (false, 1) => "Monthly on the first {weekday}",
        (false, 2) => "Monthly on the second {weekday}",
        (false, 3) => "Monthly on the third {weekday}",
        (false, 4) => "Monthly on the fourth {weekday}",
        (false, _) => "Monthly on the fifth {weekday}",
        (true, 1) => "Repeats monthly on the first {weekday}",
        (true, 2) => "Repeats monthly on the second {weekday}",
        (true, 3) => "Repeats monthly on the third {weekday}",
        (true, 4) => "Repeats monthly on the fourth {weekday}",
        (true, _) => "Repeats monthly on the fifth {weekday}",
    };
    crate::i18n::trf(template, &[("weekday", &weekday)])
}

impl Repeat {
    /// The choices for an event starting at `start`, in Discord's order, with
    /// its labels ("Every weekday" only for a start on a weekday).
    fn options(start: DateTime<Local>) -> Vec<(Repeat, String)> {
        let weekday = crate::dates::weekday(&start);
        let nth = start.day().div_ceil(7);
        let date = crate::dates::format(&start, crate::dates::Format::ShortMonthDay);
        let mut out = vec![
            (Repeat::None, crate::i18n::tr("Does not repeat").to_string()),
            (Repeat::Weekly, crate::i18n::trf("Weekly on {weekday}", &[("weekday", &weekday)])),
            (Repeat::Biweekly, crate::i18n::trf("Every other {weekday}", &[("weekday", &weekday)])),
            (Repeat::Monthly, monthly(false, nth, weekday)),
            (Repeat::Yearly, crate::i18n::trf("Annually on {date}", &[("date", &date)])),
            (Repeat::Daily, crate::i18n::tr("Every day").to_string()),
        ];
        if start.weekday().num_days_from_monday() < 5 {
            out.push((Repeat::Weekdays, crate::i18n::tr("Every weekday (Monday to Friday)").to_string()));
        }
        out
    }

    /// The `recurrence_rule` Discord web sends for this choice: rrule.js's
    /// options once it has filled them in (UTC days, as it counts them).
    fn rule(self, start: DateTime<Local>) -> Value {
        let utc = start.with_timezone(&Utc);
        let utc_day = utc.weekday().num_days_from_monday();
        let mut rule = json!({
            "start": utc.with_nanosecond(0).unwrap_or(utc).to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "frequency": 3,
            "interval": 1,
            "by_weekday": null,
            "by_month": null,
            "by_month_day": null,
            "by_year_day": null,
            "count": null,
        });
        match self {
            Repeat::None => return Value::Null,
            Repeat::Weekly | Repeat::Biweekly => {
                rule["frequency"] = json!(2);
                rule["interval"] = json!(if self == Repeat::Biweekly { 2 } else { 1 });
                rule["by_weekday"] = json!([utc_day]);
            }
            Repeat::Monthly => {
                rule["frequency"] = json!(1);
                rule["by_n_weekday"] = json!([{ "n": utc.day().div_ceil(7), "day": utc_day }]);
            }
            Repeat::Yearly => {
                rule["frequency"] = json!(0);
                rule["by_month"] = json!([utc.month()]);
                rule["by_month_day"] = json!([utc.day()]);
            }
            Repeat::Daily => {}
            Repeat::Weekdays => rule["by_weekday"] = json!(weekdays_rule(start)),
        }
        rule
    }

    /// The line under an event's time: "Repeats every Tuesday" (none for a
    /// one-off).
    fn repeats(self, start: DateTime<Local>) -> Option<String> {
        let weekday = crate::dates::weekday(&start);
        Some(match self {
            Repeat::None => return None,
            Repeat::Weekly => crate::i18n::trf("Repeats every {weekday}", &[("weekday", &weekday)]),
            Repeat::Biweekly => crate::i18n::trf("Repeats every other {weekday}", &[("weekday", &weekday)]),
            Repeat::Monthly => monthly(true, start.day().div_ceil(7), weekday),
            Repeat::Yearly => crate::i18n::trf("Repeats every {date}", &[("date", &crate::dates::format(&start, crate::dates::Format::ShortMonthDay))]),
            Repeat::Daily => crate::i18n::tr("Repeats every day").to_string(),
            Repeat::Weekdays => crate::i18n::tr("Repeats every weekday (Monday to Friday)").to_string(),
        })
    }

    /// Which choice an event's rule is (Discord web's reading of it; a rule
    /// none of them makes reads as "Does not repeat").
    fn of(rule: &Value, start: DateTime<Local>) -> Repeat {
        let days: Vec<u32> = rule["by_weekday"].as_array().into_iter().flatten().filter_map(|d| d.as_u64()).map(|d| d as u32).collect();
        match (rule["frequency"].as_u64(), rule["interval"].as_u64().unwrap_or(1)) {
            (Some(2), 1) => Repeat::Weekly,
            (Some(2), 2) => Repeat::Biweekly,
            (Some(0), _) => Repeat::Yearly,
            (Some(1), _) => Repeat::Monthly,
            (Some(3), _) if days.is_empty() => Repeat::Daily,
            (Some(3), _) if days == weekdays_rule(start) => Repeat::Weekdays,
            _ => Repeat::None,
        }
    }
}

/// The event's cover in the Create / Edit Event form.
#[derive(Default)]
pub enum Cover {
    /// None yet, or the event's own cover, kept.
    #[default]
    Keep,
    /// Picked from disk: sent as a data URI, shown from `uri`.
    New { data_uri: String, uri: String },
    /// The event's cover taken off.
    Removed,
}

impl EventDraft {
    fn new(kind: u8, channel: Option<Id>) -> Self {
        // On the hour, at least half an hour from now; ending an hour later.
        let start = Local::now() + chrono::Duration::minutes(90);
        let end = start + chrono::Duration::hours(1);
        EventDraft {
            step: 0,
            kind,
            channel,
            location: String::new(),
            name: String::new(),
            start_date: start.date_naive(),
            start_min: start.hour() * 60,
            end_date: end.date_naive(),
            end_min: end.hour() * 60,
            description: String::new(),
            error: None,
            editing: None,
            repeat: Repeat::None,
            cover: Cover::Keep,
            cover_url: None,
        }
    }

    /// Edit Event's draft: the event as it is.
    fn of(e: &ScheduledEvent) -> Self {
        let mut d = EventDraft::new(e.entity_type, e.channel_id);
        d.location = e.location.clone();
        d.name = e.name.clone();
        d.description = e.description.clone();
        let at = |t: DateTime<Utc>| {
            let l = t.with_timezone(&Local);
            (l.date_naive(), l.hour() * 60 + l.minute())
        };
        if let Some(s) = e.start {
            (d.start_date, d.start_min) = at(s);
        }
        if let Some(end) = e.end {
            (d.end_date, d.end_min) = at(end);
        }
        if let (Some(rule), Some(start)) = (&e.recurrence, d.start()) {
            d.repeat = Repeat::of(rule, start);
        }
        d.cover_url = e.image.as_ref().map(|h| format!("https://cdn.discordapp.com/guild-events/{}/{h}.png?size=1024", e.id));
        d.editing = Some(e.id);
        d
    }

    fn start(&self) -> Option<DateTime<Local>> {
        local_at(self.start_date, self.start_min)
    }

    fn end(&self) -> Option<DateTime<Local>> {
        local_at(self.end_date, self.end_min)
    }

    /// Why "Next" / "Create Event" can't go on yet.
    fn problem(&self, step: u8) -> Option<&'static str> {
        if step == 0 || step == 2 {
            match self.kind {
                1 | 2 if self.channel.is_none() => return Some("Pick a channel for the event."),
                3 if self.location.trim().is_empty() => return Some("Enter where the event is."),
                _ => {}
            }
        }
        if step >= 1 {
            if self.name.trim().is_empty() {
                return Some("Give your event a topic.");
            }
            match self.start() {
                Some(s) if s > Local::now() => {
                    if self.kind == 3 && self.end().is_none_or(|e| e <= s) {
                        return Some("The end has to be after the start.");
                    }
                }
                _ => return Some("Pick a start time in the future."),
            }
        }
        None
    }

    /// POST /guilds/{id}/scheduled-events body.
    fn body(&self) -> Option<Value> {
        let iso = |t: DateTime<Local>| t.with_timezone(&Utc).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mut body = json!({
            "name": self.name.trim(),
            "privacy_level": 2,
            "entity_type": self.kind,
            "scheduled_start_time": iso(self.start()?),
        });
        if !self.description.trim().is_empty() {
            body["description"] = json!(self.description.trim());
        }
        if self.kind == 3 {
            body["entity_metadata"] = json!({ "location": self.location.trim() });
            body["scheduled_end_time"] = json!(iso(self.end()?));
        } else {
            body["channel_id"] = json!(self.channel?.to_string());
        }
        match &self.cover {
            Cover::New { data_uri, .. } => body["image"] = json!(data_uri),
            Cover::Removed => body["image"] = Value::Null,
            Cover::Keep => {}
        }
        // (Always there, null when it doesn't repeat, as Discord web sends it.)
        body["recurrence_rule"] = self.repeat.rule(self.start()?);
        Some(body)
    }
}

/// Discord's Members table.
pub struct MembersPage {
    pub guild: Id,
    pub search: String,
    /// When the search box last changed (searches are debounced).
    pub edited: Option<Instant>,
    /// The search the rows are for.
    pub query: String,
    /// Discord's member sort: 1 newest members, 2 oldest members, 3 newest
    /// accounts, 4 oldest accounts.
    pub sort: u8,
    pub page: usize,
    pub per_page: usize,
    pub rows: Vec<MemberRow>,
    pub total: Option<u64>,
    /// Request counter: answers to older searches are dropped.
    pub seq: u64,
    /// When the last one was made.
    asked: Instant,
    pub loading: bool,
    pub append: bool,
    /// No more pages to fetch.
    pub exhausted: bool,
    pub error: Option<String>,
    /// Discord is still indexing the server: ask again then.
    pub retry_at: Option<Instant>,
    /// How often this search was asked again for that.
    retries: u8,
    /// Showing members RustCord already knew (member search failed).
    pub fallback: bool,
    /// Pending Members / Applicants tab state.
    pub tab_pending: bool,
    pub applicant_status: &'static str,
    pub applicant_search: String,
    pub applicant_loading: bool,
    pub applicant_error: Option<String>,
    pub applicant_seq: u64,
    pub applicant_append: bool,
    pub applicant_exhausted: bool,
    pub applicant_reject: Option<(Id, String)>,
}

impl MembersPage {
    fn new(guild: Id) -> Self {
        MembersPage {
            guild,
            search: String::new(),
            edited: None,
            query: String::new(),
            sort: 1,
            page: 0,
            per_page: 12,
            rows: Vec::new(),
            total: None,
            seq: 0,
            asked: Instant::now(),
            loading: false,
            append: false,
            exhausted: false,
            error: None,
            retry_at: None,
            retries: 0,
            fallback: false,
            tab_pending: false,
            applicant_status: "SUBMITTED",
            applicant_search: String::new(),
            applicant_loading: false,
            applicant_error: None,
            applicant_seq: 0,
            applicant_append: false,
            applicant_exhausted: false,
            applicant_reject: None,
        }
    }
}

#[derive(Clone)]
pub struct MemberRow {
    pub user: User,
    pub nick: Option<String>,
    pub roles: Vec<Id>,
    pub joined: Option<DateTime<Utc>>,
    pub invite: Option<String>,
    /// Discord's join source type (bot, discovery, invite, vanity URL…).
    pub source: Option<u64>,
    /// Still needs to complete membership screening / rules.
    pub pending: bool,
}

/// A scheduled event, as the Events popup shows it.
#[derive(Clone, Default)]
struct EventCard {
    /// None: Create Event's preview.
    id: Option<Id>,
    /// Discord's entity type: 1 stage, 2 voice, 3 somewhere else.
    kind: u8,
    live: bool,
    start: Option<DateTime<Utc>>,
    name: String,
    description: String,
    /// The description cut short for the list.
    blurb: String,
    /// When it starts.
    when: String,
    /// When a live one ends ("" without an end).
    ends: String,
    place_glyph: &'static str,
    place: String,
    interested: Option<u64>,
    /// Whether you're interested (None: no Interested button, e.g. while
    /// it's on or in a server you only preview).
    rsvp: Option<bool>,
    image: Option<String>,
    /// Who made it, their name here, and their role colour.
    creator: Option<(User, String, Option<Color32>)>,
    /// "Repeats every Tuesday", under the time, for a recurring event.
    repeats: Option<String>,
}

// ---- small helpers ------------------------------------------------------

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc))
}

fn local_at(date: NaiveDate, minutes: u32) -> Option<DateTime<Local>> {
    date.and_hms_opt(minutes / 60, minutes % 60, 0).and_then(|n| Local.from_local_datetime(&n).earliest())
}

fn clock(minutes: u32) -> String {
    let t = chrono::NaiveTime::from_hms_opt(minutes / 60, minutes % 60, 0).unwrap_or_default();
    crate::dates::format(&NaiveDate::default().and_time(t), crate::dates::Format::Time)
}

/// Discord's Members table times: "17 hrs ago", "4 months ago".
fn ago(secs: i64) -> String {
    let s = secs.max(0);
    let (n, one, many) = match s {
        s if s < 60 => return crate::i18n::tr("just now").into(),
        s if s < 3_600 => (s / 60, "{n} min ago", "{n} mins ago"),
        s if s < 86_400 => (s / 3_600, "{n} hr ago", "{n} hrs ago"),
        s if s < 86_400 * 30 => (s / 86_400, "{n} day ago", "{n} days ago"),
        s if s < 86_400 * 365 => (s / (86_400 * 30), "{n} month ago", "{n} months ago"),
        s => (s / (86_400 * 365), "{n} year ago", "{n} years ago"),
    };
    crate::i18n::trf(if n == 1 { one } else { many }, &[("n", &n)])
}

/// "Today at 7:00 PM", "Tomorrow at …" (Discord's calendar words), else
/// "Sat, Nov 8 · 7:00 PM".
fn event_when(start: DateTime<Utc>) -> String {
    let l = start.with_timezone(&Local);
    crate::dates::day_words(&l).unwrap_or_else(|| {
        format!("{} · {}", crate::dates::format(&l, crate::dates::Format::ShortWeekdayDate), crate::dates::format(&l, crate::dates::Format::Time))
    })
}

pub(super) fn has_feature(g: &Guild, f: &str) -> bool {
    g.has_feature(f)
}

/// Boost level and count (the level from Discord when it says, else from the count).
pub(super) fn boost_level(g: &Guild) -> (u8, u32) {
    let boosts = g.premium_subscription_count.unwrap_or(0);
    let tier = g.premium_tier.unwrap_or_else(|| LEVELS.iter().filter(|n| boosts >= **n).count() as u8);
    (tier.min(3), boosts)
}

/// Members page: Discord shows it to moderators.
fn can_see_members(perms: u64) -> bool {
    perms & (permissions::MANAGE_GUILD | KICK_MEMBERS | BAN_MEMBERS | MODERATE_MEMBERS) != 0
}

/// Server Shop row, as Discord shows it: the server sells something, or it's
/// eligible for creator monetization and you could set a shop up. (A server
/// without either has no row, even for its owner.)
fn shows_shop(g: &Guild, perms: u64) -> bool {
    ["CREATOR_STORE_PAGE", "PRODUCTS_AVAILABLE_FOR_PURCHASE", "ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE"]
        .iter()
        .any(|f| has_feature(g, f))
        || (["CREATOR_MONETIZABLE", "CREATOR_MONETIZABLE_PROVISIONAL", "ROLE_SUBSCRIPTIONS_ENABLED"].iter().any(|f| has_feature(g, f))
            && perms & permissions::MANAGE_GUILD != 0)
}

/// A rounded rect filled with a left → right gradient.
fn gradient_rrect(painter: &egui::Painter, rect: Rect, r: f32, left: Color32, right: Color32) {
    let mut outline = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(&mut outline, rect, Rounding::same(r));
    let color = |x: f32| left.lerp_to_gamma(right, ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color(rect.center().x));
    for p in &outline {
        mesh.colored_vertex(*p, color(p.x));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn hexagon(c: Pos2, r: f32) -> Vec<Pos2> {
    (0..6)
        .map(|i| {
            let a = std::f32::consts::FRAC_PI_3 * i as f32 - std::f32::consts::FRAC_PI_2;
            c + vec2(a.cos() * r * 0.9, a.sin() * r)
        })
        .collect()
}

/// Discord's Server Boost gem: a hexagon outline with a solid core.
pub(super) fn paint_boost_gem(p: &egui::Painter, c: Pos2, size: f32, color: Color32) {
    let r = size / 2.0;
    p.add(egui::Shape::closed_line(hexagon(c, r), Stroke::new((size / 9.0).max(1.4), color)));
    p.add(egui::Shape::convex_polygon(hexagon(c, r * 0.42), color, Stroke::NONE));
}

/// A 4-point sparkle.
fn paint_sparkle(p: &egui::Painter, c: Pos2, r: f32, color: Color32) {
    let k = r * 0.28;
    let pts = vec![c + vec2(0.0, -r), c + vec2(k, -k), c + vec2(r, 0.0), c + vec2(k, k), c + vec2(0.0, r), c + vec2(-k, k), c + vec2(-r, 0.0), c + vec2(-k, -k)];
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Discord's medium button (40 px, a 16 px label).
fn button(ui: &mut Ui, t: &Theme, look: Look, label: &str, enabled: bool) -> Response {
    super::button::Button::new(look, label).enabled(enabled).show(ui, t)
}

/// Buttons and combo boxes styled as Discord's form inputs.
fn input_look(ui: &mut Ui, t: &Theme) {
    ui.style_mut().spacing.button_padding = vec2(12.0, 9.0);
    let w = &mut ui.visuals_mut().widgets;
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.weak_bg_fill = t.input_bg;
        s.bg_fill = t.input_bg;
        s.rounding = Rounding::same(8.0);
        s.expansion = 0.0;
    }
    w.inactive.bg_stroke = Stroke::new(1.0_f32, t.border_subtle);
    w.hovered.bg_stroke = Stroke::new(1.0_f32, t.interactive_muted);
    w.open.bg_stroke = Stroke::new(1.0_f32, t.accent);
}

/// A dark, rounded text input like Discord's forms.
fn form_input(ui: &mut Ui, t: &Theme, text: &mut String, hint: &str, max: usize, id: egui::Id, multiline: bool) -> Response {
    let out = Frame::none()
        .fill(t.input_bg)
        .rounding(8.0)
        .stroke(Stroke::new(1.0_f32, t.border_subtle))
        .inner_margin(Margin::symmetric(10.0, 9.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let edit = if multiline { TextEdit::multiline(text).desired_rows(4) } else { TextEdit::singleline(text) };
            ui.add(
                edit.id(id)
                    .frame(false)
                    .desired_width(ui.available_width())
                    .hint_text(RichText::new(crate::i18n::tr(hint)).color(t.text_muted))
                    .font(FontId::proportional(15.0))
                    .text_color(t.text_normal)
                    .char_limit(max),
            )
        });
    if out.inner.has_focus() {
        ui.painter().rect_stroke(out.response.rect, 8.0, Stroke::new(1.0_f32, t.accent));
    }
    out.inner
}

fn field_label(ui: &mut Ui, t: &Theme, text: &str, required: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.label(RichText::new(crate::i18n::tr(text)).font(bold_font(13.0)).color(t.header_secondary));
        if required {
            ui.label(RichText::new("*").font(bold_font(13.0)).color(t.danger));
        }
    });
    ui.add_space(6.0);
}

/// The 48px page header: icon, title, bottom border.
pub(super) fn page_header(ui: &mut Ui, t: &Theme, id: &str, title: &str, glyph: Option<&str>, right: impl FnOnce(&mut Ui)) {
    TopBottomPanel::top(egui::Id::new(id))
        .exact_height(super::HEADER)
        .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(16.0, 0.0)))
        .show_inside(ui, |ui| {
            let full = ui.max_rect().expand2(vec2(16.0, 0.0));
            ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                match glyph {
                    Some(g) => {
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, g, icon_font(19.0), t.text_muted);
                    }
                    None => super::onboarding::paint_icon(ui, title, r.center(), t.text_muted),
                }
                ui.label(RichText::new(crate::i18n::tr(title)).font(bold_font(16.0)).color(t.header_primary));
                right(ui);
            });
        });
}

/// Paint the header's part of the server banner (top of the channel list).
/// `scroll`: how far the channel list is scrolled.
/// How much of the server banner still shows after scrolling the channel list
/// by `scroll` px: Discord fades it out over the first 88 px.
pub(super) fn banner_visibility(scroll: f32) -> f32 {
    (1.0 - scroll / 88.0).clamp(0.0, 1.0)
}

/// Discord's server banner at the top of the channel list, behind the header
/// and the list's first rows (`area` is the whole sidebar column): 130 px tall,
/// sliding up 90 px over the first 88 px of scrolling while it fades out. An animated one
/// moves while pointed at: it would redraw the window all the time otherwise.
pub(super) fn paint_sidebar_banner(ui: &Ui, area: Rect, url: &str, scroll: f32) {
    let opacity = banner_visibility(scroll);
    if opacity <= 0.0 {
        return;
    }
    let shift = (scroll * 90.0 / 88.0).clamp(0.0, 90.0);
    let rect = Rect::from_min_size(pos2(area.left(), area.top() - shift), vec2(area.width(), BANNER_H));
    let img = egui::Image::new(super::anim_if(url, super::animating() && eframe::pointer_over(ui, rect.intersect(area))));
    if let Ok(egui::load::TexturePoll::Ready { texture }) = img.load_for_size(ui.ctx(), rect.size()) {
        // object-fit: cover.
        let (tw, th) = (texture.size.x.max(1.0), texture.size.y.max(1.0));
        let scale = (rect.width() / tw).max(rect.height() / th);
        let (vw, vh) = ((rect.width() / scale / tw).min(1.0), (rect.height() / scale / th).min(1.0));
        let uv = Rect::from_min_max(pos2((1.0 - vw) / 2.0, (1.0 - vh) / 2.0), pos2((1.0 + vw) / 2.0, (1.0 + vh) / 2.0));
        // What shows of it: inside the column, under its rounded top-left corner.
        let shown = rect.intersect(area);
        if shown.height() <= 0.5 {
            return;
        }
        let mut outline = Vec::new();
        egui::epaint::tessellator::path::rounded_rectangle(&mut outline, shown, Rounding { nw: 8.0, ..Rounding::ZERO });
        let tint = Color32::WHITE.gamma_multiply(opacity);
        let uv_at = |p: egui::Pos2| {
            pos2(
                uv.left() + (p.x - rect.left()) / rect.width() * uv.width(),
                uv.top() + (p.y - rect.top()) / rect.height() * uv.height(),
            )
        };
        let mut mesh = egui::Mesh::with_texture(texture.id);
        mesh.vertices.push(egui::epaint::Vertex::new(shown.center(), uv_at(shown.center()), tint));
        for q in &outline {
            mesh.vertices.push(egui::epaint::Vertex::new(*q, uv_at(*q), tint));
        }
        let n = outline.len() as u32;
        for i in 0..n {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
        }
        ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).add(egui::Shape::mesh(mesh));
    }
}

/// The soft dark ellipse Discord puts behind the server name over a banner
/// (black 52 %, blurred 10 px; 1.5 × the sidebar wide, twice the header tall).
pub(super) fn paint_header_shadow(painter: &egui::Painter, header: Rect, opacity: f32) {
    if opacity <= 0.0 {
        return;
    }
    let center = pos2(header.center().x, header.top() + 4.0);
    let (rx, ry, blur) = (header.width() * 0.75, super::HEADER + 1.0, 10.0);
    let core = Color32::from_black_alpha((0.52 * opacity * 255.0) as u8);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, core);
    let n = 48u32;
    // Inner ring at full strength, outer ring clear: a blurred edge.
    for ring in 0..2 {
        let (sx, sy, c) = if ring == 0 { (rx - blur, ry - blur, core) } else { (rx + blur, ry + blur, Color32::TRANSPARENT) };
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(center + vec2(a.cos() * sx, a.sin() * sy), c);
        }
    }
    for i in 0..n {
        let j = (i + 1) % n;
        mesh.add_triangle(0, 1 + i, 1 + j);
        mesh.add_triangle(1 + i, 1 + n + i, 1 + n + j);
        mesh.add_triangle(1 + i, 1 + n + j, 1 + j);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// The "Boost Goal" bar. Discord's goal is everything Boosts can buy: Level 3
/// (14) plus every standalone perk (Server Tag 3, Enhanced Role Styles 3 and
/// the four badge packs 3 + 5 + 3 + 2), 33 in all; a server Discord gives
/// Level 3 for free only counts the perks.
/// Discord's boost progress pill: the panel surface, a pink fill (40 % at its
/// leading edge fading to 10 %) inset 2 px, 12 px semibold labels and a chevron.
fn paint_boost_bar(ui: &Ui, bar: Rect, goal: u32, boosts: u32, hovered: bool, t: &Theme) {
    let p = ui.painter();
    let goal_label = crate::i18n::tr("Boost Goal");
    let label = if boosts >= goal { format!("{goal_label} \u{1F389}") } else { goal_label.to_string() };
    let right = if boosts >= goal { crate::i18n::trf("{boosts} Boosts", &[("boosts", &boosts)]) } else { crate::i18n::trf("{boosts}/{goal} Boosts", &[("boosts", &boosts), ("goal", &goal)]) };
    let frac = (boosts as f32 / goal.max(1) as f32).clamp(0.0, 1.0);
    let h = bar.height();
    if !super::paint_theme_surface(ui.ctx(), p, bar, h / 2.0, super::surface::PANEL, t) {
        p.rect_filled(bar, h / 2.0, t.bg_secondary_alt);
    }
    if hovered {
        p.rect_filled(bar, h / 2.0, t.bg_hover);
    }
    if frac > 0.0 {
        let inner = bar.shrink(2.0);
        let fill = Rect::from_min_size(inner.min, vec2((inner.width() * frac).max(inner.height()).min(inner.width()), inner.height()));
        let pink = |a: f32| crate::style::rgba(255, 76, 210, (a * 255.0) as u8);
        gradient_rrect(p, fill, fill.height() / 2.0, pink(0.1), pink(0.4));
    }
    let text = t.text_normal;
    super::paint_text_emoji(ui, p, pos2(bar.left() + 8.0, bar.center().y), &label, bold_font(12.0), text);
    p.text(pos2(bar.right() - 14.0, bar.center().y), Align2::CENTER_CENTER, icon::CHEVRON, icon_font(9.0), text);
    p.text(pos2(bar.right() - 22.0, bar.center().y), Align2::RIGHT_CENTER, right, bold_font(12.0), text);
}

/// One fixed row under the banner (Events, Server Shop, …).
fn header_row(ui: &mut Ui, t: &Theme, glyph: Option<&str>, label: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let inner = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 1.0), pos2(rect.right() - 8.0, rect.bottom() - 1.0));
    // Same metrics as a channel row (Discord: 20 px icon 8 px in, 16 px medium at 36 px).
    if selected || resp.hovered() {
        ui.painter().rect_filled(inner, 8.0, if selected { t.bg_selected } else { t.bg_hover });
    }
    let fg = if selected {
        t.interactive_active
    } else if resp.hovered() {
        t.interactive_hover
    } else {
        t.channel_default
    };
    let c = pos2(inner.left() + 18.0, inner.center().y);
    match glyph {
        Some(g) => {
            ui.painter().text(c, Align2::CENTER_CENTER, g, icon_font(20.0), fg);
        }
        None => super::onboarding::paint_icon(ui, label, c, fg),
    }
    let font = if selected { bold_font(16.0) } else { crate::style::medium(16.0) };
    ui.painter().text(pos2(inner.left() + 36.0, inner.center().y), Align2::LEFT_CENTER, crate::i18n::tr(label), font, fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The Events popup's cards for a server's events (Discord web lists only
/// those whose channel you can see).
fn event_cards(store: &Store, guild: Id) -> Vec<EventCard> {
    store
        .guild_events(guild)
        .iter()
        .filter(|e| event_visible(store, e))
        .map(|e| {
            let channel = e.channel_id.and_then(|c| store.channels.get(&c)).map(Store::channel_label);
            let (place_glyph, place) = match e.entity_type {
                1 => (icon::MIC, channel.unwrap_or_else(|| crate::i18n::tr("Stage channel").into())),
                2 => (icon::SPEAK, channel.unwrap_or_else(|| crate::i18n::tr("Voice channel").into())),
                _ => (G_PIN, e.location.clone()),
            };
            // Discord: only the time when it ends the day it starts.
            let ends = match (e.start, e.end) {
                (Some(s), Some(end)) if s.with_timezone(&Local).date_naive() == end.with_timezone(&Local).date_naive() => {
                    crate::dates::format(&end.with_timezone(&Local), crate::dates::Format::Time)
                }
                (_, Some(end)) => event_when(end),
                _ => String::new(),
            };
            let blurb = if e.description.chars().count() > 320 {
                format!("{}…", e.description.chars().take(320).collect::<String>())
            } else {
                e.description.clone()
            };
            let creator = e.creator_id.and_then(|u| store.users.get(&u)).map(|u| {
                let color = store.members.get(&(guild, u.id)).and_then(|m| store.role_color(Some(guild), &m.roles)).map(rgb);
                (u.clone(), store.name_in(Some(guild), None, u), color)
            });
            EventCard {
                id: Some(e.id),
                kind: e.entity_type,
                live: e.live(),
                start: e.start,
                name: e.name.clone(),
                description: e.description.clone(),
                blurb,
                when: e.start.map(event_when).unwrap_or_default(),
                ends,
                place_glyph,
                place,
                interested: store.event_counts.get(&e.id).copied(),
                rsvp: (!e.live() && !store.lurking.contains(&guild)).then(|| store.my_rsvps.contains(&e.id)),
                image: e.image.as_ref().map(|h| format!("https://cdn.discordapp.com/guild-events/{}/{h}.png?size=512", e.id)),
                creator,
                repeats: e.recurrence.as_ref().zip(e.start).and_then(|(rule, s)| {
                    let s = s.with_timezone(&Local);
                    Repeat::of(rule, s).repeats(s)
                }),
            }
        })
        .collect()
}

/// An ICS file with one event (what Discord web's "Download ICS file" saves).
fn event_ics(e: &ScheduledEvent, start: DateTime<Utc>, end: DateTime<Utc>, location: &str) -> String {
    // RFC 5545 text: backslash, semicolon, comma and new lines escaped.
    let text = |s: &str| {
        let bs = char::from(92).to_string();
        s.replace(&bs, &(bs.clone() + &bs)).replace(';', &(bs.clone() + ";")).replace(',', &(bs.clone() + ",")).replace('\n', &(bs.clone() + "n"))
    };
    let at = |t: DateTime<Utc>| t.format("%Y%m%dT%H%M%SZ").to_string();
    let lines = [
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//RustCord//Events//EN".to_string(),
        "BEGIN:VEVENT".to_string(),
        format!("UID:{}@discord.com", e.id),
        format!("DTSTAMP:{}", at(Utc::now())),
        format!("DTSTART:{}", at(start)),
        format!("DTEND:{}", at(end)),
        format!("SUMMARY:{}", text(&e.name)),
        format!("DESCRIPTION:{}", text(&e.description)),
        format!("LOCATION:{}", text(location)),
        "END:VEVENT".to_string(),
        "END:VCALENDAR".to_string(),
    ];
    lines.join("\r\n") + "\r\n"
}

/// Discord web shows an event only if you can see its channel (one
/// somewhere else has none).
fn event_visible(store: &Store, e: &ScheduledEvent) -> bool {
    e.channel_id.is_none_or(|c| store.channels.get(&c).is_some_and(|ch| store.can_view(ch)))
}

/// What a live event says it is: Happening Now somewhere else, Live Now in
/// a channel (Discord's words).
fn live_label(kind: u8) -> &'static str {
    crate::i18n::tr(if kind == 3 { "Happening Now" } else { "Live Now" })
}

/// Discord lets an event be started from 15 minutes before its start.
fn may_start(e: &EventCard) -> bool {
    e.start.is_some_and(|s| s <= Utc::now() + chrono::Duration::minutes(15))
}

/// Who's interested, from GET …/users?limit=100&with_member=true: each
/// one's user and name here.
fn interested_rows(v: &Value) -> Vec<(User, String)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let user = User::deserialize(&row["user"]).ok().filter(|u| u.id.0 != 0)?;
            let name = row["member"]["nick"].as_str().filter(|n| !n.is_empty()).map_or_else(|| crate::streamer::name(&user).into_owned(), String::from);
            Some((user, name))
        })
        .collect()
}

/// Discord's notice at the top of the channel list for a live event
/// somewhere else: Happening Now, its name and where, and Event Details.
/// Some(true): Event Details; Some(false): closed.
fn live_event_notice(ui: &mut Ui, t: &Theme, name: &str, place: &str) -> Option<bool> {
    let mut out = None;
    let w = ui.available_width();
    Frame::none().inner_margin(Margin { left: 16.0, right: 12.0, top: 10.0, bottom: 14.0 }).show(ui, |ui| {
        let iw = w - 28.0;
        ui.set_width(iw);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let (r, _) = ui.allocate_exact_size(vec2(iw, 20.0), Sense::hover());
            ui.painter().circle_filled(pos2(r.left() + 4.0, r.center().y), 4.0, GREEN);
            ui.painter().text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Happening Now"), bold_font(12.0), GREEN);
            if close_button(ui, t, pos2(r.right() - 10.0, r.center().y), "live_event_notice") {
                out = Some(false);
            }
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(vec2(iw, 22.0), Sense::hover());
            let font = bold_font(16.0);
            let shown = super::elide_text_emoji(ui, name, &font, iw);
            ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, shown, font, t.header_primary);
            if !place.is_empty() {
                let (r, _) = ui.allocate_exact_size(vec2(iw, 20.0), Sense::hover());
                ui.painter().text(pos2(r.left() + 7.0, r.center().y), Align2::CENTER_CENTER, G_PIN, icon_font(14.0), t.text_muted);
                let font = FontId::proportional(12.0);
                let shown = super::elide_text_emoji(ui, place, &font, iw - 22.0);
                ui.painter().text(pos2(r.left() + 22.0, r.center().y), Align2::LEFT_CENTER, shown, font, t.text_muted);
            }
            ui.add_space(10.0);
            let (b, resp) = ui.allocate_exact_size(vec2(iw, 32.0), Sense::click());
            ui.painter().rect_filled(b, 8.0, if resp.hovered() { GREEN.lerp_to_gamma(Color32::BLACK, 0.15) } else { GREEN });
            ui.painter().text(b.center(), Align2::CENTER_CENTER, crate::i18n::tr("Event Details"), crate::style::medium(14.0), Color32::WHITE);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                out = Some(true);
            }
        });
    });
    out
}

/// What an event's card or buttons asked for.
enum CardAct {
    CopyLink(Id),
    /// Start (true) or end the event, once confirmed.
    Confirm(Id, bool),
    Open(String),
    /// Event Details (a click on the card).
    Details(Id),
    /// The "…" menu, opening at this point.
    More(Id, Pos2),
    /// Interested (true) or not any more.
    Rsvp(Id, bool),
}

/// The "…" menu's rows.
#[derive(Clone, Copy)]
enum EventMenuAct {
    /// Add to Calendar: 0 Google, 1 an ICS file, 2 Yahoo, 3 Outlook.
    Calendar(u8),
    Edit,
    End,
    Cancel,
    Start,
    CopyLink,
    CopyId,
}

/// An event's button, `h` tall and right-aligned at `right` on the line at
/// `cy`: the x left of it, and its response. No label: a square "…".
#[allow(clippy::too_many_arguments)]
fn card_button(ui: &mut Ui, t: &Theme, right: f32, cy: f32, h: f32, glyph: Option<&str>, label: &str, primary: bool, id: egui::Id) -> (f32, Response) {
    let font = crate::style::medium(if h > 34.0 { 15.0 } else { 13.5 });
    let fg = if primary { Color32::WHITE } else { t.header_primary };
    let g = (!label.is_empty()).then(|| ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), font, fg));
    let w = match &g {
        Some(g) => g.size().x + 24.0 + if glyph.is_some() { 22.0 } else { 0.0 },
        None => h,
    };
    let r = Rect::from_min_max(pos2(right - w, cy - h / 2.0), pos2(right, cy + h / 2.0));
    let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = match (primary, resp.hovered()) {
        (true, false) => t.accent,
        (true, true) => t.accent.lerp_to_gamma(Color32::BLACK, 0.12),
        (false, hovered) => overlay(if hovered { 0.16 } else { 0.1 }),
    };
    ui.painter().rect_filled(r, 8.0, fill);
    match g {
        None => {
            ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph.unwrap_or(icon::MORE), icon_font(h * 0.5), fg);
        }
        Some(g) => {
            let mut x = r.left() + 12.0;
            if let Some(gl) = glyph {
                ui.painter().text(pos2(x + 8.0, cy), Align2::CENTER_CENTER, gl, icon_font(15.0), fg);
                x += 22.0;
            }
            ui.painter().galley(pos2(x, cy - g.size().y / 2.0), g, fg);
        }
    }
    (r.left() - 8.0, resp)
}

/// An event's buttons from `right` leftwards. From the left, as in Discord
/// web: "…", Copy Link ("Copied" for a second after), then for whoever may
/// manage an event somewhere else Start (from 15 minutes before) or End
/// Event. The x left of them.
#[allow(clippy::too_many_arguments)]
fn event_buttons(ui: &mut Ui, t: &Theme, e: &EventCard, id: Id, right: f32, cy: f32, h: f32, manage: bool, copied: bool, act: &mut Option<CardAct>) -> f32 {
    let mut right = right;
    if manage && e.kind == 3 && (e.live || may_start(e)) {
        let (label, primary) = if e.live { ("End Event", false) } else { ("Start", true) };
        let (next, resp) = card_button(ui, t, right, cy, h, None, label, primary, egui::Id::new(("event_status", id, h as u32)));
        if resp.clicked() {
            *act = Some(CardAct::Confirm(id, !e.live));
        }
        right = next;
    }
    // Discord: Interested (a bell; a tick and filled in once you are).
    if let Some(on) = e.rsvp {
        let glyph = if on { icon::CHECK } else { icon::BELL };
        let (next, resp) = card_button(ui, t, right, cy, h, Some(glyph), "Interested", on, egui::Id::new(("event_rsvp", id, h as u32)));
        if resp.clicked() {
            *act = Some(CardAct::Rsvp(id, !on));
        }
        right = next;
    }
    let (glyph, label) = if copied { (icon::CHECK, "Copied") } else { (icon::LINK, "Copy Link") };
    let (next, resp) = card_button(ui, t, right, cy, h, Some(glyph), label, false, egui::Id::new(("event_link", id, h as u32)));
    if resp.clicked() && !copied {
        *act = Some(CardAct::CopyLink(id));
    }
    let (next, resp) = card_button(ui, t, next, cy, h, None, "", false, egui::Id::new(("event_more", id, h as u32)));
    if resp.clicked() {
        *act = Some(CardAct::More(id, resp.rect.left_bottom() + vec2(0.0, 6.0)));
    }
    next
}

/// Where an event is, after its icon: a web address somewhere else is a
/// link. Drawn from `x` to `right` on the line at `cy`.
#[allow(clippy::too_many_arguments)]
fn event_place(ui: &mut Ui, t: &Theme, e: &EventCard, x: f32, right: f32, cy: f32, font: FontId, act: &mut Option<CardAct>) {
    let shown = super::elide_text_emoji(ui, &e.place, &font, (right - x).max(0.0));
    let link = e.kind == 3 && (e.place.starts_with("https://") || e.place.starts_with("http://"));
    let color = if link { t.text_link } else { t.text_normal };
    let g = ui.painter().layout_no_wrap(shown.to_string(), font, color);
    let at = Rect::from_min_size(pos2(x, cy - g.size().y / 2.0), g.size());
    if link {
        let lr = ui.interact(at, egui::Id::new(("event_place", e.id, x as u32)), Sense::click());
        if lr.hovered() {
            ui.painter().hline(at.x_range(), at.bottom(), Stroke::new(1.0_f32, t.text_link));
        }
        if lr.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(&e.place).clicked() {
            *act = Some(CardAct::Open(e.place.clone()));
        }
    }
    ui.painter().galley(at.min, g, color);
}

/// An event card as Discord's Events list draws it: the cover, then when
/// (or Happening Now / Live Now) with who made it and how many are
/// interested, the name and description, and at the foot where it is and
/// the buttons (`manage`: Start / End Event). A click elsewhere on it opens
/// Event Details. Create Event's review shows it without the buttons.
fn event_card(ui: &mut Ui, t: &Theme, e: &EventCard, width: f32, manage: bool, copied: bool) -> Option<CardAct> {
    let mut act = None;
    Frame::none().fill(t.bg_secondary).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).show(ui, |ui| {
        ui.set_width(width);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let top = ui.cursor().top();
            if let Some(img) = &e.image {
                let (r, _) = ui.allocate_exact_size(vec2(width, (width * 0.217).round()), Sense::hover());
                super::paint_cover(ui, r, img, Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 });
            }
            let iw = width - 36.0;
            Frame::none().inner_margin(Margin { left: 18.0, right: 18.0, top: 16.0, bottom: 22.0 }).show(ui, |ui| {
                ui.set_width(iw);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    // When, and who made it and how many are interested.
                    let (r, _) = ui.allocate_exact_size(vec2(iw, 20.0), Sense::hover());
                    let (text, c) = if e.live { (live_label(e.kind), GREEN) } else { (e.when.as_str(), t.text_muted) };
                    ui.painter().text(pos2(r.left() + 8.0, r.center().y), Align2::CENTER_CENTER, G_CALENDAR, icon_font(16.0), c);
                    ui.painter().text(pos2(r.left() + 26.0, r.center().y), Align2::LEFT_CENTER, text, bold_font(13.0), c);
                    if let Some(repeats) = &e.repeats {
                        ui.painter().text(pos2(r.left() + 26.0, r.bottom() + 8.0), Align2::LEFT_CENTER, repeats, FontId::proportional(12.0), t.text_normal);
                        ui.add_space(16.0);
                    }
                    let mut x = r.right();
                    if let Some(n) = e.interested {
                        let g = ui.painter().layout_no_wrap(n.to_string(), bold_font(12.5), t.text_normal);
                        let pill = Rect::from_min_max(pos2(x - g.size().x - 30.0, r.top()), pos2(x, r.bottom()));
                        ui.painter().rect_filled(pill, 10.0, Color32::from_black_alpha(80));
                        ui.painter().text(pos2(pill.left() + 12.0, r.center().y), Align2::CENTER_CENTER, icon::PEOPLE, icon_font(12.0), t.text_normal);
                        ui.painter().galley(pos2(pill.right() - 8.0 - g.size().x, r.center().y - g.size().y / 2.0), g, t.text_normal);
                        x = pill.left() - 6.0;
                    }
                    if let Some((u, name, _)) = &e.creator {
                        let av = Rect::from_center_size(pos2(x - 9.0, r.center().y), vec2(18.0, 18.0));
                        paint_avatar(ui, av, Some(u.avatar_or_default(64)), name);
                    }
                    ui.add_space(12.0);
                    let g = ui.painter().layout(e.name.clone(), crate::style::medium(19.0), t.header_primary, iw);
                    let (r, _) = ui.allocate_exact_size(vec2(iw, g.size().y), Sense::hover());
                    ui.painter().galley(r.min, g, t.header_primary);
                    if !e.blurb.trim().is_empty() {
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(&e.blurb).size(14.0).color(t.text_normal)).wrap());
                    }
                });
            });
            // The card above the foot opens Event Details (the foot's buttons
            // and link come after, so they keep their clicks).
            if let Some(id) = e.id {
                let body = Rect::from_min_max(pos2(ui.max_rect().left(), top), pos2(ui.max_rect().left() + width, ui.cursor().top()));
                if ui.interact(body, egui::Id::new(("event_open", id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    act = Some(CardAct::Details(id));
                }
            }
            if e.place.is_empty() && e.id.is_none() {
                return;
            }
            // The foot: where, then "…", Copy Link and Start / End Event.
            let (row, _) = ui.allocate_exact_size(vec2(width, 60.0), Sense::hover());
            ui.painter().hline(row.x_range(), row.top() + 0.5, Stroke::new(1.0_f32, t.border_subtle));
            let cy = row.center().y;
            let right = match e.id {
                Some(id) => event_buttons(ui, t, e, id, row.right() - 16.0, cy, 30.0, manage, copied, &mut act),
                None => row.right() - 16.0,
            };
            if !e.place.is_empty() {
                ui.painter().text(pos2(row.left() + 26.0, cy), Align2::CENTER_CENTER, e.place_glyph, icon_font(16.0), t.interactive_normal);
                event_place(ui, t, e, row.left() + 41.0, right, cy, FontId::proportional(13.0), &mut act);
            }
        });
    });
    act
}

/// Discord's "are you sure" before starting (`start`) or ending an event:
/// Some(true) when confirmed, Some(false) when not.
fn confirm_event(ctx: &egui::Context, t: &Theme, start: bool, name: &str) -> Option<bool> {
    // Discord: a green Start Event, a red "Yes, end the event".
    let (title, action, body) = if start {
        ("Start Event", super::button::Button::new(super::button::Look::Positive, "Start Event"), name)
    } else {
        ("End Event", super::button::Button::critical("Yes, end the event"), crate::i18n::tr("Are you sure you want to end the event?"))
    };
    let answer = super::button::Alert::new("event_confirm", crate::i18n::tr(title), action).subtitle(body).order(Order::Tooltip).show(ctx, t, |_| {});
    if answer.confirm {
        Some(true)
    } else if answer.cancel {
        Some(false)
    } else {
        None
    }
}

/// Body of POST /guilds/{id}/members-search (see the report for what is
/// assumed about it).
fn members_search_body(query: &str, sort: u8, limit: u32, cursor: Option<&MemberRow>) -> Value {
    let mut body = json!({ "limit": limit, "sort": sort, "or_query": {}, "and_query": {} });
    let q = query.trim();
    if !q.is_empty() {
        if q.len() >= 15 && q.chars().all(|c| c.is_ascii_digit()) {
            body["and_query"] = json!({ "user_id": { "or_query": [q] } });
        } else {
            body["and_query"] = json!({ "usernames": { "or_query": [q] } });
        }
    }
    if let (Some(last), true) = (cursor, sort <= 2) {
        let at = json!({
            "guild_joined_at": last.joined.map(|j| j.timestamp_millis()).unwrap_or(0),
            "user_id": last.user.id.to_string(),
        });
        // Newest first: the next page joined before the last row.
        body[if sort == 2 { "after" } else { "before" }] = at;
    }
    body
}

fn parse_member_rows(v: &Value) -> Vec<MemberRow> {
    v["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let mem = &m["member"];
            let user = User::deserialize(&mem["user"]).ok().filter(|u| u.id.0 != 0)?;
            Some(MemberRow {
                user,
                nick: mem["nick"].as_str().map(String::from),
                roles: mem["roles"].as_array().map(|a| a.iter().filter_map(Id::from_value).collect()).unwrap_or_default(),
                joined: mem["joined_at"].as_str().and_then(parse_time),
                invite: m["source_invite_code"].as_str().filter(|s| !s.is_empty()).map(String::from),
                source: m["join_source_type"].as_u64(),
                pending: mem["pending"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// How someone joined: (glyph, text).
fn join_method(row: &MemberRow) -> (Option<&'static str>, String) {
    if let Some(code) = &row.invite {
        return (Some(G_LINK), code.clone());
    }
    let text = match row.source {
        Some(1) => "Bot",
        Some(2) => "Integration",
        Some(3) => "Server Discovery",
        Some(4) => "Student Hub",
        Some(5) => "Invite",
        Some(6) => "Vanity URL",
        Some(7) => "Manual approval",
        _ => "Unknown",
    };
    (None, crate::i18n::tr(text).to_string())
}

struct Product {
    name: String,
    description: String,
    price: Option<String>,
    role: bool,
}

fn price_text(cents: u64, currency: &str) -> String {
    let amount = format!("{}.{:02}", cents / 100, cents % 100);
    match currency.to_ascii_lowercase().as_str() {
        "usd" => format!("${amount}"),
        "eur" => format!("€{amount}"),
        "gbp" => format!("£{amount}"),
        other => format!("{amount} {}", other.to_uppercase()),
    }
}

fn parse_products(v: &Value) -> Vec<Product> {
    let list = v.as_array().or_else(|| v["listings"].as_array()).or_else(|| v["products"].as_array());
    list.into_iter()
        .flatten()
        .filter(|p| p["published"].as_bool() != Some(false) || p.get("published").is_none())
        .map(|p| {
            let cents = p["price_tier"].as_u64().or_else(|| p["price"]["amount"].as_u64());
            Product {
                name: p["name"].as_str().unwrap_or(crate::i18n::tr("Product")).to_string(),
                description: p["description"].as_str().unwrap_or_default().to_string(),
                price: cents.map(|c| price_text(c, p["price"]["currency"].as_str().unwrap_or("usd"))),
                role: Id::from_value(&p["role_id"]).is_some(),
            }
        })
        .collect()
}

/// Modal chrome over a dimmed window. The card is a sublayer of the dim, so
/// it always sits right above it (a press on the dim raises the dim) while
/// its own drop-downs can still open on top. Returns whether the dim was
/// clicked.
pub(super) fn modal_frame(ctx: &egui::Context, t: &Theme, id: &str, width: f32, body: impl FnOnce(&mut Ui)) -> bool {
    modal_frame_on(ctx, t, id, Order::Foreground, width, body)
}

/// [`modal_frame`] on layer level `order` (above Server Settings, say).
pub(super) fn modal_frame_on(ctx: &egui::Context, t: &Theme, id: &str, order: Order, width: f32, body: impl FnOnce(&mut Ui)) -> bool {
    let screen = ctx.screen_rect();
    let dim = egui::Area::new(egui::Id::new((id, "dim"))).order(order).fixed_pos(screen.min).show(ctx, |ui| {
        let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(170));
        r.clicked()
    });
    let area = egui::Area::new(egui::Id::new(id)).order(order).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
        Frame::none()
            .fill(t.surface_high)
            .rounding(12.0)
            .stroke(Stroke::new(1.0_f32, t.border_subtle))
            .shadow(POPOUT_SHADOW)
            .show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                body(ui);
            });
    });
    ctx.set_sublayer(dim.response.layer_id, area.response.layer_id);
    dim.inner
}

/// The close "X" at a modal's top right.
pub(super) fn close_button(ui: &mut Ui, t: &Theme, at: Pos2, id: &str) -> bool {
    let x = Rect::from_center_size(at, vec2(28.0, 28.0));
    let xr = ui.interact(x, egui::Id::new((id, "close")), Sense::click());
    if xr.hovered() {
        ui.painter().rect_filled(x, 6.0, t.bg_hover);
    }
    ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(14.0), if xr.hovered() { t.header_primary } else { t.interactive_normal });
    xr.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

enum MembersAction {
    None,
    Refetch,
    More,
    Open(Box<User>, Pos2),
}

impl RustCord {
    /// A server page is showing in place of the chat.
    pub fn guild_page_active(&self) -> bool {
        matches!(self.guild_pages.open, Some((g, _, ch)) if Some(g) == self.current_guild && ch == self.current_channel)
    }

    /// Leave the page (and the Events popup) once you've gone elsewhere.
    pub fn guild_pages_follow_navigation(&mut self) {
        if self.guild_pages.open.is_some() && !self.guild_page_active() {
            self.guild_pages.open = None;
        }
        if self.guild_pages.members.is_some() && !matches!(self.guild_pages.open, Some((_, GuildPage::Members, _))) {
            self.guild_pages.members = None;
        }
        if self.guild_pages.events.as_ref().is_some_and(|e| Some(e.guild) != self.current_guild) {
            self.guild_pages.events = None;
        }
    }

    pub fn open_guild_page(&mut self, guild: Id, page: GuildPage) {
        if self.current_guild != Some(guild) {
            self.select_guild(Some(guild));
        }
        self.guild_pages.open = Some((guild, page, self.current_channel));
        self.server_menu = None;
        match page {
            GuildPage::Customize | GuildPage::Browse | GuildPage::Guide => self.onboarding_open(guild, page),
            GuildPage::Boosts => self.boosts_open(guild),
            GuildPage::Shop => {
                let tag = format!("gp:shop:{guild}");
                if !self.api_busy(&tag) {
                    self.api(&tag, Method::GET, format!("/guilds/{guild}/products"), None);
                }
            }
            GuildPage::Members => {
                self.guild_pages.members = Some(MembersPage::new(guild));
                self.members_fetch(false);
            }
        }
    }

    /// The Events popup (`create`: straight into Create Event). Its events
    /// are the ones READY and the gateway keep up to date, as in Discord web.
    pub fn open_events(&mut self, guild: Id, create: bool) {
        let can_create = self.store.has_perm(guild, MANAGE_EVENTS | CREATE_EVENTS);
        let draft = (create && can_create).then(|| self.new_event_draft(guild));
        self.guild_pages.events = Some(EventsPopup::new(guild, self.ctx.cumulative_pass_nr(), draft));
        self.server_menu = None;
        self.ask_my_rsvps(guild);
    }

    /// Which of a server's events you're interested in (Discord web's
    /// getGuildEventsForCurrentUser: once per server and connection, only
    /// when it has events).
    fn ask_my_rsvps(&mut self, guild: Id) {
        if self.demo || self.store.guild_events(guild).is_empty() || !self.store.rsvps_asked.insert(guild) {
            return;
        }
        self.api(&format!("gp:my-rsvps:{guild}"), Method::GET, format!("/users/@me/scheduled-events?guild_ids={guild}"), None);
    }

    /// Event Details for one event (from the channel list's notice).
    pub fn open_event_details(&mut self, guild: Id, event: Id) {
        self.open_events(guild, false);
        if let Some(p) = self.guild_pages.events.as_mut() {
            p.detail = Some(event);
        }
        self.fetch_event_counts(guild, Some(event));
    }

    /// How many are interested in a server's events (`only`: in one), as
    /// Discord web asks on opening one of the server's channels or an
    /// event's details: each at most every half hour, one after another.
    pub fn fetch_event_counts(&mut self, guild: Id, only: Option<Id>) {
        let now = Instant::now();
        let gets: Vec<(String, String)> = self
            .store
            .guild_events(guild)
            .iter()
            .filter(|e| only.is_none_or(|id| id == e.id))
            .filter(|e| self.guild_pages.event_counts_at.get(&e.id).is_none_or(|at| now.duration_since(*at) >= EVENT_COUNTS_EVERY))
            .map(|e| (format!("{EVENT_COUNT_TAG}{}", e.id), format!("/guilds/{guild}/scheduled-events/{}/users/counts", e.id)))
            .filter(|(tag, _)| !self.api_pending.contains(tag))
            .collect();
        if gets.is_empty() {
            return;
        }
        for (tag, _) in &gets {
            self.api_pending.insert(tag.clone());
        }
        self.backend.send(crate::backend::Command::ApiGetsPaced(gets));
    }

    /// An event's interested count arrived (under [`EVENT_COUNT_TAG`]).
    pub fn event_count_loaded(&mut self, tag: &str, result: Result<Value, String>) {
        self.api_pending.remove(tag);
        let Some(event) = tag.strip_prefix(EVENT_COUNT_TAG).and_then(|id| id.parse().ok()).map(Id) else { return };
        match result {
            Ok(v) => {
                if let Some(n) = v["guild_scheduled_event_count"].as_u64() {
                    self.store.set_event_count(event, n);
                }
                self.guild_pages.event_counts_at.insert(event, Instant::now());
            }
            Err(e) => log::warn!("events: no interested count for {event}: {e}"),
        }
    }

    /// The channel list's Events row label and Happening Now notice for a
    /// server, worked out again only when its events change.
    fn header_events(&mut self, gid: Id) -> HeaderEvents {
        let (version, locale) = (self.store.events_version, crate::i18n::locale());
        if let Some(h) = self.guild_pages.header_events.take().filter(|h| h.guild == gid && h.version == version && h.locale == locale) {
            return h;
        }
        let visible: Vec<&ScheduledEvent> = self.store.guild_events(gid).iter().filter(|e| event_visible(&self.store, e)).collect();
        let label = match visible.len() {
            0 => crate::i18n::tr("Events").to_string(),
            1 => crate::i18n::tr("1 Event").to_string(),
            n => crate::i18n::trf("{n} Events", &[("n", &n)]),
        };
        // Discord web's notice is for the first live event; this is its
        // kind for one somewhere else (those in a channel have their own).
        let notice = visible.iter().find(|e| e.live()).filter(|e| e.entity_type == 3).map(|e| (e.id, e.name.clone(), e.location.clone()));
        HeaderEvents { guild: gid, version, locale, label, notice }
    }

    /// Voice and stage channels you can see in a server: (id, kind, name).
    fn event_channels(&self, guild: Id) -> Vec<(Id, u8, String)> {
        let Some(g) = self.store.guilds.get(&guild) else { return Vec::new() };
        let mut list: Vec<(i32, Id, u8, String)> = g
            .channels
            .iter()
            .filter_map(|c| self.store.channels.get(c))
            .filter(|c| channel_kind::is_voice(c.kind) && self.store.can_view(c))
            .map(|c| (c.position, c.id, c.kind, Store::channel_label(c)))
            .collect();
        list.sort();
        list.into_iter().map(|(_, id, k, n)| (id, k, n)).collect()
    }

    fn new_event_draft(&self, guild: Id) -> EventDraft {
        let voice = self.event_channels(guild).into_iter().find(|c| c.1 == channel_kind::GUILD_VOICE).map(|c| c.0);
        match voice {
            Some(v) => EventDraft::new(2, Some(v)),
            None => EventDraft::new(3, None),
        }
    }

    /// The server's banner for the channel list, when it may show one. An
    /// animated banner (`a_` hash) gets its GIF URL; `paint_sidebar_banner`
    /// plays it while it's pointed at.
    pub(super) fn sidebar_banner(&self, gid: Id) -> Option<String> {
        let g = &self.store.guilds.get(&gid)?.guild;
        let allowed = has_feature(g, "BANNER") || has_feature(g, "ANIMATED_BANNER") || g.premium_tier.unwrap_or(0) >= 2;
        if !allowed {
            return None;
        }
        g.banner_url(480)
    }

    /// Top of a server's channel list: the rest of the banner, the Boost Goal
    /// bar and the Events / Server Shop / Members / Server Boosts rows.
    pub(super) fn guild_list_header(&mut self, ui: &mut Ui, gid: Id, t: &Theme, banner: Option<&str>) {
        let Some(gs) = self.store.guilds.get(&gid) else { return };
        let (_, boosts) = boost_level(&gs.guild);
        let goal = super::boosts::boost_goal(&gs.guild);
        let bar = gs.guild.premium_progress_bar_enabled.unwrap_or(false);
        let perms = self.store.guild_perms(gid);
        let shop = shows_shop(&gs.guild, perms);
        // Discord's Members page: Community servers, ones approving members by
        // hand, and others that switched "Show Members In Channel List" on.
        let members = ["COMMUNITY", "MEMBER_VERIFICATION_MANUAL_APPROVAL", "ENABLED_MODERATION_EXPERIENCE_FOR_NON_COMMUNITY"].iter().any(|f| has_feature(&gs.guild, f)) && can_see_members(perms);
        if banner.is_some() {
            // The banner itself is painted behind the header and the list
            // (`paint_sidebar_banner`); here Discord's spacer keeps the first
            // rows below it: the boost bar 19 px under the banner.
            let banner_bottom = ui.max_rect().top() - super::HEADER + BANNER_H;
            let need = banner_bottom + if bar { 19.0 } else { 8.0 } - ui.cursor().top();
            if need > 0.0 {
                ui.add_space(need);
            }
        }
        let mut open: Option<Option<GuildPage>> = None;
        let events = self.header_events(gid);
        let mut details = None;
        if let Some((id, name, place)) = events.notice.as_ref().filter(|(id, ..)| !self.guild_pages.dismissed_events.contains(id)) {
            match live_event_notice(ui, t, name, place) {
                Some(true) => details = Some(*id),
                Some(false) => {
                    self.guild_pages.dismissed_events.insert(*id);
                }
                None => {}
            }
        }
        if bar {
            // Discord: a 26 px pill 12 px in from both sides, then a divider.
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
            let b = Rect::from_min_max(pos2(r.left() + 12.0, r.top()), pos2(r.right() - 13.0, r.bottom()));
            paint_boost_bar(ui, b, goal, boosts, resp.hovered(), t);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                open = Some(Some(GuildPage::Boosts));
            }
            ui.add_space(12.0);
            let y = ui.cursor().top() + 0.5;
            let x = ui.max_rect().x_range();
            ui.painter().hline((x.min + 16.0)..=(x.max - 16.0), y, Stroke::new(1.0_f32, t.border_subtle));
            ui.add_space(13.0);
        }
        let shown = self.guild_pages.open.filter(|_| self.guild_page_active()).map(|(_, p, _)| p);
        let (guide, channels) = super::onboarding::sidebar(&self.store, gid);
        if guide && header_row(ui, t, None, "Server Guide", shown == Some(GuildPage::Guide)).clicked() {
            open = Some(Some(GuildPage::Guide));
        }
        let events_open = self.guild_pages.events.as_ref().is_some_and(|e| e.guild == gid);
        if header_row(ui, t, Some(G_CALENDAR), &events.label, events_open).clicked() {
            open = Some(None);
        }
        self.guild_pages.header_events = Some(events);
        if let Some(page) = channels {
            let selected = matches!(shown, Some(GuildPage::Customize | GuildPage::Browse));
            let title = if page == GuildPage::Customize { "Channels & Roles" } else { "Browse Channels" };
            if header_row(ui, t, None, title, selected).clicked() {
                open = Some(Some(page));
            }
        }
        if shop && header_row(ui, t, Some(icon::SHOP), "Server Shop", shown == Some(GuildPage::Shop)).clicked() {
            open = Some(Some(GuildPage::Shop));
        }
        if members {
            let pending_n = self.store.pending_applicant_count(gid);
            let label = if pending_n > 0 { format!("Members ({pending_n})") } else { "Members".to_string() };
            if header_row(ui, t, Some(icon::PEOPLE), &label, shown == Some(GuildPage::Members)).clicked() {
                open = Some(Some(GuildPage::Members));
            }
        }
        if header_row(ui, t, Some(icon::BOOST), "Server Boosts", shown == Some(GuildPage::Boosts)).clicked() {
            open = Some(Some(GuildPage::Boosts));
        }
        // Discord: the divider 11 px under the last row, the category right after.
        ui.add_space(11.0);
        let y = ui.cursor().top() + 0.5;
        let x = ui.max_rect().x_range();
        ui.painter().hline((x.min + 16.0)..=(x.max - 16.0), y, Stroke::new(1.0_f32, t.border_subtle));
        ui.add_space(1.0);
        match open {
            Some(Some(p)) => self.open_guild_page(gid, p),
            Some(None) => self.open_events(gid, false),
            None => {}
        }
        if let Some(id) = details {
            self.open_event_details(gid, id);
        }
    }

    /// The page in place of the chat.
    pub fn guild_page_ui(&mut self, ui: &mut Ui) {
        let Some((gid, page, _)) = self.guild_pages.open else { return };
        match page {
            GuildPage::Customize | GuildPage::Browse | GuildPage::Guide => self.onboarding_ui(ui, gid, page),
            GuildPage::Boosts => self.boosts_page_ui(ui, gid),
            GuildPage::Members => self.members_page_ui(ui, gid),
            GuildPage::Shop => self.shop_page_ui(ui, gid),
        }
    }

    // ---- Members ----------------------------------------------------------

    /// Ask Discord's member search for the current query (or the next page).
    fn members_fetch(&mut self, append: bool) {
        let Some(m) = self.guild_pages.members.as_mut() else { return };
        // Sorting by account age can't page by join date: ask for more at once.
        let (limit, cursor) = match (append, m.sort <= 2) {
            (true, true) => (250, m.rows.last().cloned()),
            (true, false) => ((m.rows.len() as u32 + 250).min(1000), None),
            (false, _) => (250, None),
        };
        let append = append && cursor.is_some();
        m.seq += 1;
        let tag = format!("gp:members:{}", m.seq);
        let body = members_search_body(&m.search, m.sort, limit, cursor.as_ref());
        m.query = m.search.trim().to_string();
        m.edited = None;
        m.asked = Instant::now();
        m.loading = true;
        m.append = append;
        m.retries = if m.retry_at.take().is_some() { m.retries + 1 } else { 0 };
        if !append {
            m.error = None;
        }
        let path = format!("/guilds/{}/members-search", m.guild);
        self.api_results.retain(|k, _| !k.starts_with("gp:members:") || *k == tag);
        self.api(&tag, Method::POST, path, Some(body));
    }

    /// Pick up member search answers.
    fn members_poll(&mut self, ctx: &egui::Context) {
        let Some(seq) = self.guild_pages.members.as_ref().map(|m| m.seq) else { return };
        let current = format!("gp:members:{seq}");
        // Answers to searches typed over since.
        self.api_results.retain(|k, _| !k.starts_with("gp:members:") || *k == current);
        let Some(result) = self.api_take(&current) else { return };
        let Some((gid, asked)) = self.guild_pages.members.as_ref().map(|m| (m.guild, m.asked)) else { return };
        let result = match result {
            // "Index not yet available": Discord is indexing the server. It is
            // asked again when it says, three times at most (as on the web).
            Ok(v) if v.get("members").is_none() && v["code"].as_u64() == Some(110_000) => {
                let Some(m) = self.guild_pages.members.as_mut() else { return };
                if m.retries < 3 {
                    let wait = Duration::from_secs_f64(v["retry_after"].as_f64().filter(|s| *s > 0.0).unwrap_or(5.0).clamp(1.0, 600.0));
                    m.retry_at = Some(Instant::now() + wait);
                    return ctx.request_repaint_after(wait);
                }
                Err(crate::i18n::tr("Discord is still indexing this server's members…").to_string())
            }
            result => result,
        };
        match result {
            Ok(v) => {
                // Remember who RustCord saw (names and colours elsewhere use it).
                for m in v["members"].as_array().into_iter().flatten() {
                    self.store.remember_answered_member(gid, &m["member"], asked);
                }
                let rows = parse_member_rows(&v);
                let Some(m) = self.guild_pages.members.as_mut() else { return };
                let before = if m.append { m.rows.len() } else { 0 };
                if m.append {
                    for r in rows {
                        if !m.rows.iter().any(|x| x.user.id == r.user.id) {
                            m.rows.push(r);
                        }
                    }
                } else {
                    m.rows = rows;
                    m.page = 0;
                }
                m.total = v["total_result_count"].as_u64();
                // Done when a page brings nobody new (or RustCord has everyone).
                m.exhausted = m.rows.len() == before || m.total.is_some_and(|t| m.rows.len() as u64 >= t);
                if m.exhausted && !m.rows.is_empty() {
                    m.page = m.page.min((m.rows.len() - 1) / m.per_page);
                }
                m.loading = false;
                m.fallback = false;
            }
            Err(e) if self.guild_pages.members.as_ref().is_some_and(|m| m.append) => {
                // A later page failed: keep what RustCord has.
                if let Some(m) = self.guild_pages.members.as_mut() {
                    m.loading = false;
                    m.exhausted = true;
                    m.error = Some(e);
                }
            }
            Err(e) => {
                // Member search refused or unknown: show the members RustCord
                // has already seen in this server instead.
                let q = self.guild_pages.members.as_ref().map(|m| m.query.to_lowercase()).unwrap_or_default();
                let mut rows: Vec<MemberRow> = self
                    .store
                    .members
                    .iter()
                    .filter(|((g, _), _)| *g == gid)
                    .filter_map(|((_, u), info)| {
                        let user = self.store.users.get(u)?.clone();
                        Some(MemberRow { user, nick: info.nick.clone(), roles: info.roles.clone(), joined: None, invite: None, source: None, pending: info.pending })
                    })
                    .filter(|r| {
                        q.is_empty()
                            || r.user.id.to_string() == q
                            || r.user.username.to_lowercase().contains(&q)
                            || r.user.display_name().to_lowercase().contains(&q)
                            || r.nick.as_deref().is_some_and(|n| n.to_lowercase().contains(&q))
                    })
                    .collect();
                rows.sort_by_key(|r| std::cmp::Reverse(r.user.id));
                let Some(m) = self.guild_pages.members.as_mut() else { return };
                m.total = Some(rows.len() as u64);
                m.rows = rows;
                m.page = 0;
                m.loading = false;
                m.exhausted = true;
                m.fallback = true;
                m.error = Some(e);
            }
        }
    }

    // ---- Pending Members / Applicants -------------------------------------

    fn applicants_fetch(&mut self, gid: Id) {
        let Some(m) = self.guild_pages.members.as_mut() else { return };
        m.applicant_seq += 1;
        let tag = format!("gp:applicants:{}", m.applicant_seq);
        let status = m.applicant_status;
        m.applicant_loading = true;
        m.applicant_error = None;
        m.applicant_append = false;
        m.applicant_exhausted = false;
        let path = format!("/guilds/{gid}/requests?status={status}&limit=50");
        self.api_results.retain(|k, _| !k.starts_with("gp:applicants:") || *k == tag);
        self.api(&tag, Method::GET, path, None);
    }

    fn applicants_fetch_more(&mut self, gid: Id) {
        let Some(status) = self.guild_pages.members.as_ref().map(|m| m.applicant_status) else { return };
        let last_id = self
            .store
            .guild_applicants
            .get(&gid)
            .and_then(|b| b.items.iter().filter(|a| a.status == status).min_by_key(|a| a.id).map(|a| a.id));
        let Some(last_id) = last_id else { return };
        let Some(m) = self.guild_pages.members.as_mut() else { return };
        m.applicant_seq += 1;
        let tag = format!("gp:applicants:{}", m.applicant_seq);
        m.applicant_loading = true;
        m.applicant_error = None;
        m.applicant_append = true;
        let path = format!("/guilds/{gid}/requests?status={status}&limit=50&before={}", last_id.0);
        self.api_results.retain(|k, _| !k.starts_with("gp:applicants:") || *k == tag);
        self.api(&tag, Method::GET, path, None);
    }

    fn applicants_poll(&mut self) {
        let Some((gid, seq, status)) = self.guild_pages.members.as_ref().map(|m| (m.guild, m.applicant_seq, m.applicant_status)) else { return };
        let current = format!("gp:applicants:{seq}");
        if let Some(res) = self.api_take(&current) {
            match res {
                Ok(v) => {
                    let append = self.guild_pages.members.as_ref().is_some_and(|m| m.applicant_append);
                    let mut fetched = 0usize;
                    let bucket = self.store.guild_applicants.entry(gid).or_default();
                    if !append {
                        bucket.items.clear();
                    }
                    for item in v["guild_join_requests"].as_array().into_iter().flatten() {
                        if let Some(app) = crate::store::Applicant::from_value(item) {
                            fetched += 1;
                            if !bucket.items.iter().any(|a| a.id == app.id) {
                                bucket.items.push(app);
                            }
                        }
                    }
                    let total = v["total"].as_u64().or_else(|| Some(bucket.items.len() as u64));
                    bucket.total = total;
                    bucket.fetched_status = Some(status.to_string());
                    let exhausted = fetched < 50 || total.is_some_and(|t| bucket.items.len() as u64 >= t);
                    if let Some(m) = self.guild_pages.members.as_mut() {
                        m.applicant_loading = false;
                        m.applicant_append = false;
                        m.applicant_exhausted = exhausted;
                        m.applicant_error = None;
                    }
                }
                Err(e) => {
                    if let Some(m) = self.guild_pages.members.as_mut() {
                        m.applicant_loading = false;
                        m.applicant_append = false;
                        m.applicant_error = Some(e);
                    }
                }
            }
        }
        // Poll interview DM creation responses.
        if let Some(Ok(v)) = self.api_take("gp:applicant:interview") {
            if let Some(ch) = Id::from_value(&v["interview_channel_id"]).or_else(|| Id::from_value(&v["id"])) {
                self.current_guild = None;
                self.friends_open = false;
                self.select_channel(Some(ch));
            }
        }
    }

    fn applicants_tab_ui(&mut self, ui: &mut Ui, t: &Theme, gid: Id) {
        let mut refetch = false;
        let mut load_more = false;
        let mut approve: Vec<Id> = Vec::new();
        let mut reject: Option<(Id, String)> = None;
        let mut interview: Option<Id> = None;

        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
            crate::ui::scroll::vertical().id_salt("gp_applicants_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(16.0);
                let pad = 24.0;
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    let mut status_pick: Option<&'static str> = None;
                    let cur = self.guild_pages.members.as_ref().map_or("SUBMITTED", |m| m.applicant_status);
                    for (code, label) in [("SUBMITTED", "Pending"), ("APPROVED", "Approved"), ("REJECTED", "Rejected")] {
                        if ui.selectable_label(cur == code, RichText::new(crate::i18n::tr(label)).font(bold_font(13.0))).clicked() && cur != code {
                            status_pick = Some(code);
                        }
                    }
                    if let Some(code) = status_pick {
                        if let Some(m) = self.guild_pages.members.as_mut() {
                            m.applicant_status = code;
                        }
                        refetch = true;
                    }
                    ui.add_space(12.0);
                    if let Some(m) = self.guild_pages.members.as_mut() {
                        ui.add(
                            TextEdit::singleline(&mut m.applicant_search)
                                .desired_width(220.0)
                                .hint_text(RichText::new(crate::i18n::tr("Filter applicants…")).color(t.text_muted)),
                        );
                    }
                    if ui.button(crate::i18n::tr("Refresh")).clicked() {
                        refetch = true;
                    }
                    if cur == "SUBMITTED" {
                        let submitted_ids: Vec<Id> = self
                            .store
                            .guild_applicants
                            .get(&gid)
                            .map(|b| b.items.iter().filter(|a| a.status == "SUBMITTED").map(|a| a.id).collect())
                            .unwrap_or_default();
                        if !submitted_ids.is_empty() && ui.button(format!("{} ({})", crate::i18n::tr("Approve All"), submitted_ids.len())).clicked() {
                            approve.extend(submitted_ids);
                        }
                    }
                });
                ui.add_space(12.0);

                let (loading, err, status, query, mut rejecting, exhausted) = match self.guild_pages.members.as_mut() {
                    Some(m) => (
                        m.applicant_loading,
                        m.applicant_error.clone(),
                        m.applicant_status,
                        m.applicant_search.trim().to_lowercase(),
                        m.applicant_reject.clone(),
                        m.applicant_exhausted,
                    ),
                    None => return,
                };
                if loading {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        ui.spinner();
                        ui.label(RichText::new(crate::i18n::tr("Loading applications…")).color(t.text_muted));
                    });
                    return;
                }
                if let Some(e) = err {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        ui.label(RichText::new(e).color(t.danger));
                    });
                    ui.add_space(8.0);
                }

                let now_ms = Utc::now().timestamp_millis();
                let (loaded, total) = self
                    .store
                    .guild_applicants
                    .get(&gid)
                    .map(|b| (b.items.iter().filter(|a| a.status == status).count(), b.total))
                    .unwrap_or((0, None));
                let has_more = !exhausted && total.is_some_and(|t| t as usize > loaded);
                let items: Vec<crate::store::Applicant> = self
                    .store
                    .guild_applicants
                    .get(&gid)
                    .map(|b| {
                        b.items
                            .iter()
                            .filter(|a| a.status == status)
                            .filter(|a| {
                                if query.is_empty() {
                                    return true;
                                }
                                let name = a.user.as_ref().map(|u| format!("{} {}", u.username, u.display_name()).to_lowercase()).unwrap_or_default();
                                name.contains(&query)
                                    || a.user_id.to_string().contains(&query)
                                    || a.form_responses.iter().any(|(q, ans)| q.to_lowercase().contains(&query) || ans.to_lowercase().contains(&query))
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();

                if items.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        ui.label(RichText::new(crate::i18n::tr("No applications found.")).color(t.text_muted));
                    });
                    if has_more {
                        ui.horizontal(|ui| {
                            ui.add_space(pad);
                            if ui.button(crate::i18n::tr("Load more")).clicked() {
                                load_more = true;
                            }
                        });
                    }
                    return;
                }

                for app in items {
                    let display = app.user.as_ref().map(|u| format!("{} (@{})", u.display_name(), u.username)).unwrap_or_else(|| app.user_id.to_string());
                    let created_ms = ((app.user_id.0 >> 22) + 1_420_070_400_000) as i64;
                    let age_days = ((now_ms - created_ms) / 86_400_000).max(0);
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        Frame::none()
                            .fill(t.bg_secondary)
                            .rounding(8.0)
                            .stroke(Stroke::new(1.0_f32, t.border_subtle))
                            .inner_margin(Margin::symmetric(14.0, 12.0))
                            .show(ui, |ui| {
                                ui.set_width((ui.available_width() - pad).max(260.0));
                                ui.horizontal(|ui| {
                                    if let Some(u) = &app.user {
                                        let (av, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                                        paint_avatar(ui, av, Some(u.avatar_or_default(64)), u.display_name());
                                        ui.add_space(8.0);
                                    }
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(display).font(bold_font(14.0)).color(t.header_primary));
                                            if age_days < 7 {
                                                ui.label(RichText::new(format!("⚠ {}d old", age_days)).size(12.0).color(Color32::from_rgb(240, 178, 50)));
                                            } else {
                                                ui.label(RichText::new(format!("{}d old", age_days)).size(12.0).color(t.text_muted));
                                            }
                                        });
                                        if let Some(ts) = &app.created_at {
                                            ui.label(RichText::new(format!("Applied: {ts}")).size(12.0).color(t.text_muted));
                                        }
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if app.status == "SUBMITTED" {
                                            if ui.button(RichText::new(crate::i18n::tr("Reject")).color(t.danger)).clicked() {
                                                rejecting = Some((app.id, String::new()));
                                            }
                                            if ui.button(RichText::new(crate::i18n::tr("Approve")).color(GREEN)).clicked() {
                                                approve.push(app.id);
                                            }
                                        }
                                        if ui.button(crate::i18n::tr("Interview")).clicked() {
                                            interview = Some(app.id);
                                        }
                                    });
                                });
                                if !app.form_responses.is_empty() {
                                    ui.add_space(8.0);
                                    for (q, a) in &app.form_responses {
                                        ui.label(RichText::new(q).font(bold_font(12.0)).color(t.text_muted));
                                        ui.label(RichText::new(a).size(13.0).color(t.text_normal));
                                        ui.add_space(4.0);
                                    }
                                }
                                if let Some(reason) = &app.rejection_reason {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(format!("Rejection reason: {reason}")).size(12.0).color(t.danger));
                                }
                                if let Some((rid, reason)) = rejecting.as_mut() {
                                    if *rid == app.id {
                                        ui.add_space(8.0);
                                        let mut confirm = false;
                                        let mut cancel = false;
                                        ui.horizontal(|ui| {
                                            ui.add(TextEdit::singleline(reason).hint_text(crate::i18n::tr("Optional rejection reason…")).desired_width(240.0));
                                            if ui.button(RichText::new(crate::i18n::tr("Confirm Reject")).color(t.danger)).clicked() {
                                                confirm = true;
                                            }
                                            if ui.button(crate::i18n::tr("Cancel")).clicked() {
                                                cancel = true;
                                            }
                                        });
                                        if confirm {
                                            reject = Some((*rid, reason.clone()));
                                        }
                                        if cancel {
                                            rejecting = None;
                                        }
                                    }
                                }
                            });
                    });
                    ui.add_space(8.0);
                }
                if has_more {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        if ui.button(crate::i18n::tr("Load more")).clicked() {
                            load_more = true;
                        }
                    });
                }
                if let Some(m) = self.guild_pages.members.as_mut() {
                    m.applicant_reject = rejecting;
                }
            });
        });

        for id in approve {
            let body = serde_json::json!({ "action": "APPROVED" });
            self.api(&format!("gp:app:approve:{id}"), Method::PATCH, format!("/guilds/{gid}/requests/id/{id}"), Some(body));
            if let Some(b) = self.store.guild_applicants.get_mut(&gid) {
                if let Some(a) = b.items.iter_mut().find(|a| a.id == id) {
                    a.status = "APPROVED".into();
                }
            }
        }
        if let Some((id, reason)) = reject {
            let mut body = serde_json::json!({ "action": "REJECTED" });
            if !reason.trim().is_empty() {
                body["rejection_reason"] = serde_json::Value::String(reason.trim().to_string());
            }
            self.api(&format!("gp:app:reject:{id}"), Method::PATCH, format!("/guilds/{gid}/requests/id/{id}"), Some(body));
            if let Some(b) = self.store.guild_applicants.get_mut(&gid) {
                if let Some(a) = b.items.iter_mut().find(|a| a.id == id) {
                    a.status = "REJECTED".into();
                    a.rejection_reason = (!reason.trim().is_empty()).then(|| reason.trim().to_string());
                }
            }
            if let Some(m) = self.guild_pages.members.as_mut() {
                m.applicant_reject = None;
            }
        }
        if let Some(id) = interview {
            self.api("gp:applicant:interview", Method::POST, format!("/guilds/{gid}/requests/id/{id}/interview"), None);
        }
        if refetch {
            self.applicants_fetch(gid);
        }
        if load_more {
            self.applicants_fetch_more(gid);
        }
    }

    fn members_page_ui(&mut self, ui: &mut Ui, gid: Id) {
        let t = self.theme.clone();
        if self.guild_pages.members.as_ref().is_none_or(|m| m.guild != gid) {
            self.guild_pages.members = Some(MembersPage::new(gid));
            self.members_fetch(false);
        }
        self.members_poll(ui.ctx());
        self.applicants_poll();
        let can_manage_applicants = self.store.has_perm(gid, KICK_MEMBERS) || self.store.has_perm(gid, permissions::MANAGE_GUILD);
        let pending_count = self.store.pending_applicant_count(gid);
        page_header(ui, &t, "gp_members_header", "Members", Some(icon::PEOPLE), |_| {});
        if can_manage_applicants {
            let mut switch_to: Option<bool> = None;
            let on_pending = self.guild_pages.members.as_ref().is_some_and(|m| m.tab_pending);
            egui::TopBottomPanel::top("gp_members_tabs")
                .exact_height(40.0)
                .show_separator_line(true)
                .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(24.0, 6.0)))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let members_btn = ui.selectable_label(!on_pending, RichText::new(crate::i18n::tr("Members")).font(bold_font(13.5)));
                        if members_btn.clicked() && on_pending {
                            switch_to = Some(false);
                        }
                        let plabel = if pending_count > 0 {
                            format!("{} ({pending_count})", crate::i18n::tr("Pending"))
                        } else {
                            crate::i18n::tr("Pending").to_string()
                        };
                        let pending_btn = ui.selectable_label(on_pending, RichText::new(plabel).font(bold_font(13.5)));
                        if pending_btn.clicked() && !on_pending {
                            switch_to = Some(true);
                        }
                    });
                });
            if let Some(pending) = switch_to {
                if let Some(m) = self.guild_pages.members.as_mut() {
                    m.tab_pending = pending;
                }
                if pending {
                    self.applicants_fetch(gid);
                }
            }
            if self.guild_pages.members.as_ref().is_some_and(|m| m.tab_pending) {
                self.applicants_tab_ui(ui, &t, gid);
                return;
            }
        }
        // A member's Mod View, beside the table (Discord's sidebar).
        if self.mod_view_shown() {
            egui::SidePanel::right("gp_mod_view")
                .exact_width(super::server_settings::MOD_VIEW_WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)))
                .show_inside(ui, |ui| {
                    let r = ui.max_rect();
                    ui.painter().vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                    self.mod_view_ui(ui);
                });
        }
        let mut action = MembersAction::None;
        let now = Utc::now();
        {
            let store = &self.store;
            let Some(m) = self.guild_pages.members.as_mut() else { return };
            let roles: &[Role] = store.guilds.get(&gid).map(|g| g.guild.roles.as_slice()).unwrap_or(&[]);
            CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
                crate::ui::scroll::vertical().id_salt("gp_members_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(16.0);
                    let full = ui.available_width();
                    let w = full - 32.0;
                    let left = ui.max_rect().left() + 16.0;
                    let card_top = ui.cursor().top();
                    let bg = ui.painter().add(egui::Shape::Noop);

                    // Title, search, sort.
                    ui.allocate_ui_with_layout(vec2(full, 60.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(32.0);
                        let title = if m.query.is_empty() && m.sort == 1 { "Recent Members" } else { "Members" };
                        ui.label(RichText::new(crate::i18n::tr(title)).font(bold_font(16.0)).color(t.header_primary));
                        if let Some(n) = m.total {
                            ui.add_space(6.0);
                            ui.label(RichText::new(format!("{n}")).font(bold_font(13.0)).color(t.text_muted));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(32.0);
                            ui.scope(|ui| {
                                input_look(ui, &t);
                                let before = m.sort;
                                let label = |s: u8| match s {
                                    1 => "Newest members",
                                    2 => "Oldest members",
                                    3 => "Newest accounts",
                                    _ => "Oldest accounts",
                                };
                                crate::ui::select::Select::from_id_salt("gp_members_sort").width(190.0).field_height(32.0).selected_text(RichText::new(crate::i18n::trf("Sort: {sort}", &[("sort", &crate::i18n::tr(label(m.sort)))])).size(13.0)).show_ui(ui, |ui| {
                                    for s in 1..=4u8 {
                                        crate::ui::select::option_value(ui, &mut m.sort, s, crate::i18n::tr(label(s)));
                                    }
                                });
                                if m.sort != before {
                                    action = MembersAction::Refetch;
                                }
                            });
                            ui.add_space(8.0);
                            let (sr, _) = ui.allocate_exact_size(vec2(260.0, 34.0), Sense::hover());
                            ui.painter().rect(sr, 8.0, t.input_bg, Stroke::new(1.0_f32, t.border_subtle));
                            ui.painter().text(pos2(sr.left() + 16.0, sr.center().y), Align2::CENTER_CENTER, icon::SEARCH, icon_font(13.0), t.interactive_normal);
                            let edit = Rect::from_min_max(pos2(sr.left() + 30.0, sr.top() + 1.0), pos2(sr.right() - 8.0, sr.bottom() - 1.0));
                            let resp = ui.put(
                                edit,
                                TextEdit::singleline(&mut m.search)
                                    .id(egui::Id::new(("gp_members_search", gid.0)))
                                    .frame(false)
                                    .desired_width(edit.width())
                                    .hint_text(RichText::new(crate::i18n::tr("Search by username or ID")).color(t.text_muted))
                                    .font(FontId::proportional(14.0))
                                    .margin(vec2(0.0, 8.0)),
                            );
                            if resp.has_focus() {
                                ui.painter().rect_stroke(sr, 8.0, Stroke::new(1.0_f32, t.accent));
                            }
                            if resp.changed() {
                                m.edited = Some(Instant::now());
                                ui.ctx().request_repaint_after(Duration::from_millis(360));
                            }
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                action = MembersAction::Refetch;
                            }
                        });
                    });
                    if let Some(e) = &m.error {
                        let text = if m.fallback {
                            crate::i18n::trf("Discord's member search didn't answer ({e}). Showing the members RustCord has seen here instead.", &[("e", e)])
                        } else {
                            crate::i18n::trf("Couldn't load more members: {e}", &[("e", e)])
                        };
                        let (r, _) = ui.allocate_exact_size(vec2(full, 30.0), Sense::hover());
                        let note = Rect::from_min_max(pos2(left + 16.0, r.top()), pos2(left + w - 16.0, r.bottom() - 4.0));
                        ui.painter().rect_filled(note, 6.0, t.danger.gamma_multiply(0.12));
                        ui.painter_at(note).text(pos2(note.left() + 10.0, note.center().y), Align2::LEFT_CENTER, text, FontId::proportional(12.5), t.text_normal);
                        ui.add_space(6.0);
                    }

                    // Column headings.
                    let inner_l = left + 16.0;
                    let inner_w = w - 32.0;
                    let fr = [0.0, 0.30, 0.44, 0.58, 0.74, 1.0];
                    let col = |i: usize| inner_l + inner_w * fr[i];
                    let (hr, _) = ui.allocate_exact_size(vec2(full, 36.0), Sense::hover());
                    for (i, label) in ["Name", "Member Since", "Joined Discord", "Join Method", "Roles"].iter().enumerate() {
                        ui.painter().text(pos2(col(i) + if i == 0 { 8.0 } else { 0.0 }, hr.center().y), Align2::LEFT_CENTER, crate::i18n::tr(label), bold_font(12.5), t.header_secondary);
                    }
                    ui.painter().hline(inner_l..=(inner_l + inner_w), hr.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));

                    // Rows of this page.
                    let start = m.page * m.per_page;
                    let page_rows: Vec<MemberRow> = m.rows.iter().skip(start).take(m.per_page).cloned().collect();
                    if page_rows.is_empty() {
                        let (r, _) = ui.allocate_exact_size(vec2(full, 120.0), Sense::hover());
                        if m.loading || m.retry_at.is_some() {
                            let text = crate::i18n::tr(if m.retry_at.is_some() { "Discord is still indexing this server's members…" } else { "Loading members…" });
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), t.text_muted);
                        } else {
                            let text = crate::i18n::tr(if m.query.is_empty() { "No members to show." } else { "No members match that search." });
                            ui.painter().text(r.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, text, bold_font(15.0), t.header_primary);
                            ui.painter().text(r.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, crate::i18n::tr("Search by username, display name or user ID."), FontId::proportional(13.0), t.text_muted);
                        }
                    }
                    for row in &page_rows {
                        let (r, resp) = ui.allocate_exact_size(vec2(full, 56.0), Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let rr = Rect::from_x_y_ranges(inner_l..=(inner_l + inner_w), r.y_range());
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        if resp.hovered() {
                            ui.painter().rect_filled(rr.shrink2(vec2(0.0, 2.0)), 6.0, t.bg_hover);
                        }
                        ui.painter().hline(rr.x_range(), rr.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
                        let cy = r.center().y;
                        // Name: avatar, display name in the role colour, username.
                        let display = row.nick.clone().unwrap_or_else(|| crate::streamer::name(&row.user).into_owned());
                        let av = Rect::from_center_size(pos2(col(0) + 24.0, cy), vec2(32.0, 32.0));
                        paint_avatar(ui, av, Some(row.user.avatar_or_default(64)), &display);
                        let color = roles.iter().filter(|r| r.color != 0 && row.roles.contains(&r.id)).max_by_key(|r| r.position).map(|r| rgb(r.color)).unwrap_or(t.header_primary);
                        let np = ui.painter_at(Rect::from_x_y_ranges((av.right() + 8.0)..=(col(1) - 10.0), r.y_range()));
                        let nr = np.text(pos2(av.right() + 10.0, cy - 8.0), Align2::LEFT_CENTER, &display, bold_font(14.0), color);
                        let mut nx = nr.right() + 4.0;
                        if let Some(edge) = super::paint_bot_badge(&np, nx, cy - 8.0, &row.user, &t) {
                            nx = edge + 4.0;
                        }
                        if row.pending {
                            let amber = Color32::from_rgb(240, 178, 50);
                            let g = np.layout_no_wrap(crate::i18n::tr("Pending").to_string(), bold_font(10.0), amber);
                            let pill = Rect::from_min_size(pos2(nx, cy - 8.0), vec2(g.size().x + 12.0, 16.0));
                            if pill.right() <= col(1) - 10.0 {
                                np.rect_filled(pill, 4.0, amber.gamma_multiply(0.18));
                                np.galley(pos2(pill.left() + 6.0, cy - g.size().y / 2.0), g, amber);
                            }
                        }
                        np.text(pos2(av.right() + 10.0, cy + 10.0), Align2::LEFT_CENTER, crate::streamer::username(&row.user), FontId::proportional(12.0), t.text_muted);
                        // Member since / joined Discord (full date on hover).
                        let created = DateTime::from_timestamp_millis(row.user.id.timestamp_ms() as i64);
                        for (i, when) in [(1usize, row.joined), (2, created)] {
                            let cell = Rect::from_x_y_ranges(col(i)..=(col(i + 1) - 8.0), r.y_range());
                            match when {
                                Some(w) => {
                                    ui.painter_at(cell).text(pos2(cell.left(), cy), Align2::LEFT_CENTER, ago((now - w).num_seconds()), FontId::proportional(13.5), t.text_normal);
                                    // Discord's Members table: "Dec 5, 2026, 5:51 PM", made only while hovered.
                                    ui.interact(cell, egui::Id::new(("gp_member_cell", row.user.id.0, i)), Sense::hover()).on_hover_ui(|ui| {
                                        ui.label(&*crate::dates::cached(w.timestamp(), crate::dates::Shown::Format(crate::dates::Format::ShortMonthDateTime)));
                                    });
                                }
                                None => {
                                    ui.painter().text(pos2(cell.left(), cy), Align2::LEFT_CENTER, "—", FontId::proportional(13.5), t.text_muted);
                                }
                            }
                        }
                        // Join method chip.
                        if !m.fallback {
                            let (glyph, text) = join_method(row);
                            let cell = Rect::from_x_y_ranges(col(3)..=(col(4) - 8.0), r.y_range());
                            let cp = ui.painter_at(cell);
                            let g = cp.layout_no_wrap(text, FontId::proportional(13.0), t.text_normal);
                            let pad = if glyph.is_some() { 26.0 } else { 10.0 };
                            let chip = Rect::from_min_size(pos2(cell.left(), cy - 12.0), vec2(g.size().x + pad + 10.0, 24.0));
                            cp.rect(chip, 6.0, overlay(0.08), Stroke::new(1.0_f32, t.border_subtle));
                            if let Some(gl) = glyph {
                                cp.text(pos2(chip.left() + 14.0, cy), Align2::CENTER_CENTER, gl, icon_font(12.0), t.interactive_normal);
                            }
                            cp.galley(pos2(chip.left() + pad, cy - g.size().y / 2.0), g, t.text_normal);
                        } else {
                            ui.painter().text(pos2(col(3), cy), Align2::LEFT_CENTER, "—", FontId::proportional(13.5), t.text_muted);
                        }
                        // Roles: the highest one, then "+N".
                        let mut mine: Vec<&Role> = roles.iter().filter(|r| r.id != gid && row.roles.contains(&r.id)).collect();
                        mine.sort_by_key(|r| std::cmp::Reverse(r.position));
                        let cell = Rect::from_x_y_ranges(col(4)..=(col(5)), r.y_range());
                        let cp = ui.painter_at(cell);
                        let mut x = cell.left();
                        if let Some(top) = mine.first() {
                            let g = cp.layout_no_wrap(top.name.clone(), bold_font(12.0), t.header_primary);
                            let chip = Rect::from_min_size(pos2(x, cy - 12.0), vec2((g.size().x + 30.0).min(cell.width() - 40.0), 24.0));
                            cp.rect_filled(chip, 6.0, overlay(0.12));
                            cp.circle_filled(pos2(chip.left() + 12.0, cy), 5.0, if top.color != 0 { rgb(top.color) } else { t.interactive_muted });
                            cp.with_clip_rect(chip.shrink(2.0).intersect(cell)).galley(pos2(chip.left() + 22.0, cy - g.size().y / 2.0), g, t.header_primary);
                            x = chip.right() + 6.0;
                        } else {
                            cp.text(pos2(x, cy), Align2::LEFT_CENTER, crate::i18n::tr("No roles"), FontId::proportional(13.0), t.text_muted);
                        }
                        if mine.len() > 1 {
                            let more = format!("+{}", mine.len() - 1);
                            let g = cp.layout_no_wrap(more, bold_font(12.0), t.interactive_normal);
                            let chip = Rect::from_min_size(pos2(x, cy - 12.0), vec2(g.size().x + 14.0, 24.0));
                            cp.rect_filled(chip, 6.0, overlay(0.08));
                            cp.galley(pos2(chip.left() + 7.0, cy - g.size().y / 2.0), g, t.interactive_normal);
                            let names: Vec<String> = mine.iter().skip(1).map(|r| r.name.clone()).collect();
                            ui.interact(chip, egui::Id::new(("gp_member_roles", row.user.id.0)), Sense::hover()).on_hover_text(names.join("\n"));
                        }
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            action = MembersAction::Open(Box::new(row.user.clone()), pos2(col(1), r.top()));
                        }
                    }

                    // Footer: page size and pages.
                    let known = if m.exhausted { m.rows.len() } else { m.total.map(|t| t as usize).unwrap_or(m.rows.len()).max(m.rows.len()) };
                    let pages = known.div_ceil(m.per_page).max(1);
                    ui.allocate_ui_with_layout(vec2(full, 60.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(32.0);
                        ui.label(RichText::new(crate::i18n::tr("Showing")).size(14.0).color(t.text_muted));
                        ui.add_space(6.0);
                        ui.scope(|ui| {
                            input_look(ui, &t);
                            let before = m.per_page;
                            crate::ui::select::Select::from_id_salt("gp_members_per_page").width(76.0).field_height(32.0).selected_text(m.per_page.to_string()).show_ui(ui, |ui| {
                                for n in [12usize, 25, 50, 100] {
                                    crate::ui::select::option_value(ui, &mut m.per_page, n, n.to_string());
                                }
                            });
                            if m.per_page != before {
                                m.page = 0;
                            }
                        });
                        ui.add_space(6.0);
                        let of = match m.total {
                            Some(n) => crate::i18n::trf("members of {n}", &[("n", &super::popups::group_digits(n))]),
                            None => crate::i18n::tr("members").to_string(),
                        };
                        ui.label(RichText::new(of).size(14.0).color(t.text_muted));
                        if m.loading && !page_rows.is_empty() {
                            ui.add_space(8.0);
                            ui.spinner();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(32.0);
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let mut go: Option<usize> = None;
                            let nav = |ui: &mut Ui, label: &str, glyph: &str, left_glyph: bool, enabled: bool| -> bool {
                                let label = crate::i18n::tr(label);
                                let g = ui.painter().layout_no_wrap(label.to_string(), bold_font(14.0), t.header_primary);
                                let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 30.0, 30.0), if enabled { Sense::click() } else { Sense::hover() });
                                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let c = if !enabled { t.interactive_muted } else if resp.hovered() { t.header_primary } else { t.interactive_normal };
                                if enabled && resp.hovered() {
                                    ui.painter().rect_filled(r, 6.0, t.bg_hover);
                                }
                                let (gx, tx) = if left_glyph { (r.left() + 9.0, r.left() + 20.0) } else { (r.right() - 9.0, r.left() + 8.0) };
                                ui.painter().text(pos2(gx, r.center().y), Align2::CENTER_CENTER, glyph, icon_font(9.0), c);
                                ui.painter().text(pos2(tx, r.center().y), Align2::LEFT_CENTER, label, bold_font(14.0), c);
                                enabled && resp.clicked()
                            };
                            if nav(ui, "Next", icon::CHEVRON, false, m.page + 1 < pages) {
                                go = Some(m.page + 1);
                            }
                            // Page numbers (right to left): 1 2 3 4 5 … last.
                            let mut shown: Vec<Option<usize>> = Vec::new();
                            let lo = m.page.saturating_sub(2).min(pages.saturating_sub(5));
                            let hi = (lo + 5).min(pages);
                            if lo > 0 {
                                shown.push(Some(0));
                                if lo > 1 {
                                    shown.push(None);
                                }
                            }
                            shown.extend((lo..hi).map(Some));
                            if hi < pages {
                                if hi + 1 < pages {
                                    shown.push(None);
                                }
                                shown.push(Some(pages - 1));
                            }
                            for p in shown.iter().rev() {
                                match p {
                                    Some(p) => {
                                        let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                                        let cur = *p == m.page;
                                        if cur {
                                            ui.painter().circle_filled(r.center(), 13.0, t.accent);
                                        } else if resp.hovered() {
                                            ui.painter().circle_filled(r.center(), 13.0, t.bg_hover);
                                        }
                                        ui.painter().text(r.center(), Align2::CENTER_CENTER, (p + 1).to_string(), bold_font(13.5), if cur { Color32::WHITE } else { t.interactive_normal });
                                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                            go = Some(*p);
                                        }
                                    }
                                    None => {
                                        ui.label(RichText::new("…").size(14.0).color(t.text_muted));
                                    }
                                }
                            }
                            if nav(ui, "Previous", G_LEFT, true, m.page > 0) {
                                go = Some(m.page - 1);
                            }
                            if let Some(p) = go {
                                m.page = p;
                                if (p + 1) * m.per_page > m.rows.len() && !m.exhausted && !m.loading {
                                    action = MembersAction::More;
                                }
                            }
                        });
                    });
                    // The card behind it all.
                    let card = Rect::from_min_max(pos2(left, card_top), pos2(left + w, ui.cursor().top()));
                    ui.painter().set(bg, egui::Shape::rect_filled(card, 10.0, t.bg_secondary));
                    ui.painter().rect_stroke(card, 10.0, Stroke::new(1.0_f32, t.border_subtle));
                    ui.add_space(40.0);
                });
            });
        }
        // Search as you type (debounced), and retries while Discord indexes.
        if let Some(m) = self.guild_pages.members.as_mut() {
            if let Some(at) = m.edited {
                let left = Duration::from_millis(350).saturating_sub(at.elapsed());
                if left.is_zero() {
                    if m.search.trim() != m.query {
                        action = MembersAction::Refetch;
                    } else {
                        m.edited = None;
                    }
                } else {
                    ui.ctx().request_repaint_after(left);
                }
            }
            if let Some(at) = m.retry_at {
                match at.checked_duration_since(Instant::now()) {
                    Some(left) if !left.is_zero() => ui.ctx().request_repaint_after(left),
                    _ => action = MembersAction::Refetch,
                }
            }
        }
        match action {
            MembersAction::None => {}
            MembersAction::Refetch => self.members_fetch(false),
            MembersAction::More => self.members_fetch(true),
            // Discord: a row opens the member's Mod View when you may, else their profile.
            MembersAction::Open(u, _) if self.can_mod_view(gid) => self.open_mod_view(gid, *u),
            MembersAction::Open(u, at) => self.open_profile(*u, Some(gid), at),
        }
    }

    // ---- Server Shop --------------------------------------------------------

    fn shop_page_ui(&mut self, ui: &mut Ui, gid: Id) {
        let t = self.theme.clone();
        let Some(gs) = self.store.guilds.get(&gid) else { return };
        let name = gs.guild.name.clone();
        let manage = self.store.has_perm(gid, permissions::MANAGE_GUILD);
        let me = self.store.me.as_ref().map(|u| u.display_name().to_string()).unwrap_or_default();
        let tag = format!("gp:shop:{gid}");
        let products: Option<Vec<Product>> = match self.api_result(&tag) {
            None if self.api_busy(&tag) => None,
            Some(Ok(v)) => Some(parse_products(v)),
            // Not set up (or not available to you): the intro.
            _ => Some(Vec::new()),
        };
        let empty = products.as_ref().is_some_and(|p| p.is_empty());
        let mut open_web = false;
        page_header(ui, &t, "gp_shop_header", "Server Shop", Some(icon::SHOP), |ui| {
            if manage && empty {
                ui.add_space(8.0);
                Frame::none()
                    .rounding(6.0)
                    .stroke(Stroke::new(1.0_f32, t.border_subtle))
                    .inner_margin(Margin::symmetric(10.0, 4.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new("\u{ED1A}").font(icon_font(12.0)).color(t.text_muted));
                            ui.label(RichText::new(crate::i18n::tr("Your members can't see this page until a product is published.")).size(12.5).color(t.text_muted));
                        });
                    });
            }
        });
        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
            crate::ui::scroll::vertical().id_salt("gp_shop_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let full = ui.available_width();
                let w = (full - 48.0).min(920.0);
                let left = ui.max_rect().left() + (full - w) / 2.0;
                ui.add_space(24.0);

                // Banner: "Server Shop" with sparkles.
                let (row, _) = ui.allocate_exact_size(vec2(full, 150.0), Sense::hover());
                let hero = Rect::from_min_size(pos2(left, row.top()), vec2(w, 150.0));
                let p = ui.painter();
                gradient_rrect(p, hero, 14.0, Color32::from_rgb(0x58, 0x65, 0xf2), Color32::from_rgb(0xb3, 0x6c, 0xf0));
                for (dx, dy, r) in [(0.1, 0.3, 6.0), (0.18, 0.72, 4.0), (0.82, 0.25, 7.0), (0.9, 0.68, 4.0), (0.72, 0.8, 3.0), (0.28, 0.2, 3.0)] {
                    paint_sparkle(p, pos2(hero.left() + hero.width() * dx, hero.top() + hero.height() * dy), r, Color32::WHITE.gamma_multiply(0.8));
                }
                p.text(hero.center() - vec2(0.0, 20.0), Align2::CENTER_CENTER, icon::SHOP, icon_font(34.0), Color32::WHITE);
                p.text(hero.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, crate::i18n::tr("Server Shop"), bold_font(28.0), Color32::WHITE);
                ui.add_space(16.0);

                // Welcome card.
                let intro_h = 92.0;
                let (row, _) = ui.allocate_exact_size(vec2(full, intro_h), Sense::hover());
                let card = Rect::from_min_size(pos2(left, row.top()), vec2(w, intro_h));
                let p = ui.painter();
                p.rect_filled(card, 12.0, t.bg_secondary);
                p.rect_stroke(card, 12.0, Stroke::new(1.0_f32, t.border_subtle));
                let bubble = pos2(card.left() + 46.0, card.center().y);
                p.circle_filled(bubble, 26.0, Color32::from_rgb(0x8a, 0x6c, 0xf6));
                p.text(bubble, Align2::CENTER_CENTER, icon::SHOP, icon_font(22.0), Color32::WHITE);
                let tp = ui.painter_at(card.shrink(8.0));
                let (title, line1, line2) = match (&products, manage) {
                    (Some(list), _) if !list.is_empty() => (
                        crate::i18n::trf("{name}'s Shop", &[("name", &name)]),
                        crate::i18n::tr("Roles and downloads from this server.").to_string(),
                        crate::i18n::tr("Buying happens on discord.com, where your payment details are.").to_string(),
                    ),
                    (_, true) => (
                        crate::i18n::tr("Shop access unlocked!").to_string(),
                        crate::i18n::trf("Hey {me}! This is where your server can offer members roles and downloads.", &[("me", &me)]),
                        crate::i18n::tr("Members won't see it until you publish your first product.").to_string(),
                    ),
                    _ => (
                        crate::i18n::tr("Nothing for sale yet").to_string(),
                        crate::i18n::trf("{name} hasn't published anything in its shop.", &[("name", &name)]),
                        crate::i18n::tr("Check back later!").to_string(),
                    ),
                };
                tp.text(pos2(card.left() + 88.0, card.top() + 26.0), Align2::LEFT_CENTER, title, bold_font(20.0), t.header_primary);
                tp.text(pos2(card.left() + 88.0, card.top() + 52.0), Align2::LEFT_CENTER, line1, FontId::proportional(14.0), t.text_normal);
                tp.text(pos2(card.left() + 88.0, card.top() + 72.0), Align2::LEFT_CENTER, line2, FontId::proportional(13.0), t.text_muted);
                ui.add_space(20.0);

                match &products {
                    None => {
                        // Stand-in cards (260+ wide, 250 tall, 14 apart) until the shop arrives.
                        let (gap, w) = (14.0, ui.available_width());
                        let cols = ((w + gap) / (260.0 + gap)).floor().max(1.0);
                        super::chat_placeholder::tiles(ui, t.text_normal, vec2((w - gap * (cols - 1.0)) / cols, 250.0), gap, cols as usize, 8.0);
                    }
                    Some(list) if !list.is_empty() => {
                        let gap = 14.0;
                        let cols = ((w + gap) / (260.0 + gap)).floor().max(1.0) as usize;
                        let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
                        for chunk in list.chunks(cols) {
                            let (row, _) = ui.allocate_exact_size(vec2(full, 250.0), Sense::hover());
                            for (j, prod) in chunk.iter().enumerate() {
                                let r = Rect::from_min_size(pos2(left + j as f32 * (cw + gap), row.top()), vec2(cw, 250.0));
                                let resp = ui.interact(r, egui::Id::new(("gp_product", row.top() as i64, j)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                let p = ui.painter();
                                p.rect_filled(r, 12.0, if resp.hovered() { t.bg_secondary_alt } else { t.bg_secondary });
                                p.rect_stroke(r, 12.0, Stroke::new(1.0_f32, t.border_subtle));
                                let art = Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(cw - 20.0, 120.0));
                                gradient_rrect(p, art, 8.0, Color32::from_rgb(0x4e, 0x5d, 0xe8), Color32::from_rgb(0xa8, 0x5c, 0xe6));
                                p.text(art.center(), Align2::CENTER_CENTER, if prod.role { G_CONTACT } else { G_DOWNLOAD }, icon_font(34.0), Color32::WHITE);
                                let kind = if prod.role { "ROLE" } else { "DOWNLOAD" };
                                let g = p.layout_no_wrap(crate::i18n::tr(kind).to_string(), bold_font(10.5), Color32::WHITE);
                                let chip = Rect::from_min_size(art.min + vec2(8.0, 8.0), g.size() + vec2(12.0, 6.0));
                                p.rect_filled(chip, 4.0, Color32::from_black_alpha(110));
                                p.galley(chip.min + vec2(6.0, 3.0), g, Color32::WHITE);
                                let tp = ui.painter_at(r.shrink(12.0));
                                tp.text(pos2(r.left() + 14.0, art.bottom() + 20.0), Align2::LEFT_CENTER, &prod.name, bold_font(16.0), t.header_primary);
                                let desc = tp.layout(prod.description.chars().take(140).collect(), FontId::proportional(13.0), t.text_muted, cw - 28.0);
                                tp.galley(pos2(r.left() + 14.0, art.bottom() + 34.0), desc, t.text_muted);
                                if let Some(price) = &prod.price {
                                    tp.text(pos2(r.left() + 14.0, r.bottom() - 22.0), Align2::LEFT_CENTER, price, bold_font(15.0), t.header_primary);
                                }
                                let b = Rect::from_min_size(pos2(r.right() - 84.0, r.bottom() - 36.0), vec2(72.0, 28.0));
                                p.rect_filled(b, 6.0, if resp.hovered() { t.accent.lerp_to_gamma(Color32::BLACK, 0.12) } else { t.accent });
                                p.text(b.center(), Align2::CENTER_CENTER, crate::i18n::tr("View"), bold_font(13.0), Color32::WHITE);
                                if resp.on_hover_text(crate::i18n::tr("Opens the shop on discord.com")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    open_web = true;
                                }
                            }
                            ui.add_space(gap);
                        }
                    }
                    Some(_) if manage => {
                        // What a shop can hold, and where to set it up.
                        let gap = 14.0;
                        let cols = if w >= 640.0 { 2 } else { 1 };
                        let cw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
                        let cards: [(&str, &str, &str, &str); 2] = [
                            (G_DOWNLOAD, "Sell a download or a role", "Wallpapers, presets, guides, or a role that unlocks", "members-only channels. You set the price."),
                            (G_OPEN, "What will your first product be?", "Products are created and priced in Discord's", "Server Shop settings on discord.com."),
                        ];
                        for chunk in cards.chunks(cols) {
                            let (row, _) = ui.allocate_exact_size(vec2(full, 210.0), Sense::hover());
                            for (j, (glyph, title, l1, l2)) in chunk.iter().enumerate() {
                                let r = Rect::from_min_size(pos2(left + j as f32 * (cw + gap), row.top()), vec2(cw, 210.0));
                                let p = ui.painter();
                                p.rect_filled(r, 12.0, t.bg_secondary);
                                p.rect_stroke(r, 12.0, Stroke::new(1.0_f32, t.border_subtle));
                                let art = Rect::from_min_size(r.min, vec2(cw, 110.0));
                                let mut art_round = Rounding::same(12.0);
                                art_round.sw = 0.0;
                                art_round.se = 0.0;
                                p.rect_filled(art, art_round, if j == 0 { Color32::from_rgb(0x6a, 0x5c, 0xf0) } else { Color32::from_rgb(0x3b, 0x3f, 0x8c) });
                                for (dx, dy, rr) in [(0.15, 0.3, 14.0), (0.8, 0.25, 10.0), (0.88, 0.75, 16.0), (0.25, 0.8, 9.0)] {
                                    p.circle_filled(pos2(art.left() + art.width() * dx, art.top() + art.height() * dy), rr, Color32::WHITE.gamma_multiply(0.08));
                                }
                                p.text(art.center(), Align2::CENTER_CENTER, *glyph, icon_font(38.0), Color32::WHITE);
                                let tp = ui.painter_at(r.shrink(8.0));
                                tp.text(pos2(r.left() + 16.0, art.bottom() + 24.0), Align2::LEFT_CENTER, crate::i18n::tr(title), bold_font(16.0), t.header_primary);
                                tp.text(pos2(r.left() + 16.0, art.bottom() + 50.0), Align2::LEFT_CENTER, crate::i18n::tr(l1), FontId::proportional(13.0), t.text_muted);
                                tp.text(pos2(r.left() + 16.0, art.bottom() + 68.0), Align2::LEFT_CENTER, crate::i18n::tr(l2), FontId::proportional(13.0), t.text_muted);
                            }
                            ui.add_space(gap);
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.add_space(left - ui.max_rect().left());
                            if button(ui, &t, Look::Primary, "Set Up on discord.com", true).clicked() {
                                open_web = true;
                            }
                        });
                    }
                    Some(_) => {}
                }
                ui.add_space(40.0);
            });
        });
        if open_web {
            self.ctx.open_url(egui::OpenUrl::new_tab(format!("https://discord.com/channels/{gid}/shop")));
        }
    }

    // ---- Events -------------------------------------------------------------

    pub fn events_popup_ui(&mut self, ctx: &egui::Context) {
        let Some(mut pop) = self.guild_pages.events.take() else { return };
        let t = self.theme.clone();
        let gid = pop.guild;
        // What comes back is the event as it is now (the gateway says so
        // too): shown at once, nothing asked again.
        if let Some(result) = self.api_take("gp:event-create") {
            match result {
                // (The new or changed event shows in the list: no toast, as on Discord.)
                Ok(v) => {
                    if let Some(d) = &pop.create {
                        forget_cover(ctx, d);
                    }
                    pop.create = None;
                    self.store.scheduled_event_upsert(&v);
                }
                Err(e) => {
                    if let Some(d) = pop.create.as_mut() {
                        d.error = Some(e);
                    }
                }
            }
        }
        // Your own RSVPs in this server, asked once per connection.
        if let Some(Ok(v)) = self.api_take(&format!("gp:my-rsvps:{gid}")) {
            for r in v.as_array().into_iter().flatten().filter(|r| r["guild_scheduled_event_exception_id"].is_null() && r["response"].as_u64() == Some(1)) {
                if let Some(e) = Id::from_value(&r["guild_scheduled_event_id"]) {
                    self.store.my_rsvps.insert(e);
                }
            }
            self.store.events_version += 1;
        }
        if let Some(Err(e)) = self.api_take("gp:event-rsvp") {
            self.toast(crate::i18n::trf("Couldn't change the event: {e}", &[("e", &e)]), true);
            self.store.rsvps_asked.remove(&gid);
            self.ask_my_rsvps(gid);
        }
        if let Some(result) = self.api_take("gp:event-status") {
            match result {
                Ok(v) if v.is_object() => self.store.scheduled_event_upsert(&v),
                Ok(_) => {}
                Err(e) => self.toast(crate::i18n::trf("Couldn't change the event: {e}", &[("e", &e)]), true),
            }
        }
        if let Some(id) = pop.detail.filter(|_| pop.interested_tab && pop.interested.is_none()) {
            if let Some(result) = self.api_take(&format!("{EVENT_USERS_TAG}{id}")) {
                pop.interested = Some(result.map(|v| interested_rows(&v)));
            }
        }
        let key = (self.store.events_version, Local::now().date_naive());
        if pop.cards_for != Some(key) {
            pop.cards = event_cards(&self.store, gid);
            pop.guild_info = self.store.guilds.get(&gid).map(|g| (g.guild.name.clone(), g.guild.icon_url(32))).unwrap_or_default();
            pop.cards_for = Some(key);
        }
        // An event that's gone (ended, canceled) leaves its details.
        if pop.detail.is_some_and(|id| !pop.cards.iter().any(|c| c.id == Some(id))) {
            pop.detail = None;
        }
        let now = ctx.input(|i| i.time);
        if let Some((_, at)) = pop.copied {
            match 1.0 - (now - at) {
                left if left > 0.0 => ctx.request_repaint_after(Duration::from_secs_f64(left)),
                _ => pop.copied = None,
            }
        }
        let creating = self.api_busy("gp:event-create");
        let can_create = self.store.has_perm(gid, MANAGE_EVENTS | CREATE_EVENTS);
        let can_roles = self.store.has_perm(gid, permissions::MANAGE_ROLES);
        // Discord: MANAGE_EVENTS, or CREATE_EVENTS for your own events.
        let (manage_all, create_own, me) = (self.store.has_perm(gid, MANAGE_EVENTS), self.store.has_perm(gid, CREATE_EVENTS), self.store.me_id());
        let may_manage = |e: &EventCard| manage_all || (create_own && e.creator.as_ref().map(|c| c.0.id) == me);
        let chans = if pop.create.is_some() { self.event_channels(gid) } else { Vec::new() };
        let default_draft = if can_create && pop.create.is_none() { Some(self.new_event_draft(gid)) } else { None };
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape)) && pop.menu.is_none() && pop.confirm.is_none() && pop.cancel.is_none();
        let mut submit: Option<Value> = None;
        // Cover Image: pick one (true) or take it off (false).
        let mut cover_act: Option<bool> = None;
        let mut open_settings = false;
        let mut card_act: Option<CardAct> = None;
        let mut show_interested = false;
        let copied = pop.copied.map(|(id, _)| id);
        let detail = pop.detail.and_then(|id| pop.cards.iter().find(|c| c.id == Some(id)));
        let width = if pop.create.is_some() {
            500.0
        } else if detail.is_some() {
            680.0
        } else {
            600.0
        };
        let list_h = (ctx.screen_rect().height() - 260.0).max(260.0);
        let header = self.guild_pages.header_events.as_ref().filter(|h| h.guild == gid).map_or(crate::i18n::tr("Events"), |h| h.label.as_str());
        let dim = modal_frame(ctx, &t, "events_popup", width, |ui| match pop.create.as_mut() {
            None if detail.is_some() => {
                let Some(e) = detail else { return };
                let Some(id) = e.id else { return };
                let iw = width - 48.0;
                // Title: the event's name; close.
                let (bar, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
                let font = bold_font(18.0);
                let name = super::elide_text_emoji(ui, &e.name, &font, iw - 40.0);
                ui.painter().text(pos2(bar.left() + 24.0, bar.top() + 36.0), Align2::LEFT_CENTER, name, font, t.header_primary);
                if close_button(ui, &t, pos2(bar.right() - 28.0, bar.top() + 32.0), "events_popup") {
                    close = true;
                }
                Frame::none().inner_margin(Margin { left: 24.0, right: 24.0, top: 0.0, bottom: 22.0 }).show(ui, |ui| {
                    ui.set_width(iw);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        if let Some(img) = &e.image {
                            let (r, _) = ui.allocate_exact_size(vec2(iw, (iw / 2.625).round()), Sense::hover());
                            super::paint_cover(ui, r, img, Rounding::same(8.0));
                        }
                        // Event Info | N Interested.
                        ui.add_space(5.0);
                        let (tabs, _) = ui.allocate_exact_size(vec2(iw, 46.0), Sense::hover());
                        let n = e.interested.unwrap_or(0);
                        let mut x = tabs.left();
                        for (i, label) in [crate::i18n::tr("Event Info").to_string(), crate::i18n::trf("{n} Interested", &[("n", &n)])].into_iter().enumerate() {
                            let g = ui.painter().layout_no_wrap(label, crate::style::medium(14.0), Color32::PLACEHOLDER);
                            let r = Rect::from_min_max(pos2(x, tabs.top()), pos2(x + g.size().x, tabs.bottom()));
                            let resp = ui.interact(r, egui::Id::new(("event_tab", i)), Sense::click());
                            let on = pop.interested_tab == (i == 1);
                            let c = if on || resp.hovered() { t.header_primary } else { t.text_muted };
                            ui.painter().galley(pos2(x, tabs.top() + 20.0 - g.size().y / 2.0), g, c);
                            if on {
                                ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), tabs.bottom() - 2.0), r.right_bottom()), 1.0, t.accent);
                            }
                            // (Discord asks for who's interested on switching to that tab.)
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !on {
                                if i == 1 {
                                    show_interested = true;
                                } else {
                                    pop.interested_tab = false;
                                }
                            }
                            x = r.right() + 32.0;
                        }
                        ui.painter().hline(tabs.x_range(), tabs.bottom() + 0.5, Stroke::new(1.0_f32, t.border_subtle));
                        if !pop.interested_tab {
                            ui.add_space(29.0);
                            // When: Happening Now / Live Now — Ends …, or the start.
                            let (r, _) = ui.allocate_exact_size(vec2(iw, 20.0), Sense::hover());
                            let c = if e.live { GREEN } else { t.text_muted };
                            ui.painter().text(pos2(r.left() + 9.0, r.center().y), Align2::CENTER_CENTER, G_CALENDAR, icon_font(16.0), c);
                            let lead = if e.live { live_label(e.kind) } else { e.when.as_str() };
                            if e.live && !e.ends.is_empty() {
                                // Discord's "{start} — Ends {end}", the start in green.
                                let line = crate::i18n::tr("{start} — Ends {end}").replace("{end}", &e.ends);
                                let (pre, post) = line.split_once("{start}").unwrap_or(("", line.as_str()));
                                let mut x = r.left() + 28.0;
                                for (text, c) in [(pre, t.header_primary), (lead, GREEN), (post, t.header_primary)] {
                                    if !text.is_empty() {
                                        x = ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, text, bold_font(13.0), c).right();
                                    }
                                }
                            } else {
                                ui.painter().text(pos2(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, lead, bold_font(13.0), c);
                            }
                            if let Some(repeats) = &e.repeats {
                                let (r, _) = ui.allocate_exact_size(vec2(iw, 16.0), Sense::hover());
                                ui.painter().text(pos2(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, repeats, FontId::proportional(12.0), t.text_normal);
                            }
                            ui.add_space(16.0);
                            let g = ui.painter().layout(e.name.clone(), bold_font(18.0), t.header_primary, iw);
                            let (r, _) = ui.allocate_exact_size(vec2(iw, g.size().y), Sense::hover());
                            ui.painter().galley(r.min, g, t.header_primary);
                            ui.add_space(11.0);
                            // As in Discord web: the server, where, who's
                            // interested, who made it, then the description.
                            let row = |ui: &mut Ui| ui.allocate_exact_size(vec2(iw, 28.0), Sense::hover()).0;
                            let small = FontId::proportional(13.0);
                            let (guild_name, guild_icon) = &pop.guild_info;
                            let r = row(ui);
                            let ic = Rect::from_center_size(pos2(r.left() + 9.0, r.center().y), vec2(16.0, 16.0));
                            match guild_icon {
                                Some(url) => egui::Image::new(url.as_str()).rounding(4.0).paint_at(ui, ic),
                                None => {
                                    ui.painter().rect_filled(ic, 4.0, overlay(0.16));
                                }
                            }
                            ui.painter().text(pos2(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, guild_name, small.clone(), t.text_normal);
                            if !e.place.is_empty() {
                                let r = row(ui);
                                ui.painter().text(pos2(r.left() + 9.0, r.center().y), Align2::CENTER_CENTER, e.place_glyph, icon_font(16.0), t.interactive_normal);
                                event_place(ui, &t, e, r.left() + 28.0, r.right(), r.center().y, small.clone(), &mut card_act);
                            }
                            if let Some(n) = e.interested {
                                let r = row(ui);
                                ui.painter().text(pos2(r.left() + 9.0, r.center().y), Align2::CENTER_CENTER, icon::PEOPLE, icon_font(15.0), t.interactive_normal);
                                let who = match n {
                                    1 => crate::i18n::tr("1 person is interested").to_string(),
                                    n => crate::i18n::trf("{n} people are interested", &[("n", &n)]),
                                };
                                let g = ui.painter().layout_no_wrap(who, small.clone(), t.text_normal);
                                let at = Rect::from_min_size(pos2(r.left() + 28.0, r.center().y - g.size().y / 2.0), g.size());
                                let resp = ui.interact(at, egui::Id::new(("event_interested_count", id)), Sense::click());
                                if resp.hovered() {
                                    ui.painter().hline(at.x_range(), at.bottom(), Stroke::new(1.0_f32, t.text_normal));
                                }
                                ui.painter().galley(at.min, g, t.text_normal);
                                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    show_interested = true;
                                }
                            }
                            if let Some((u, name, color)) = &e.creator {
                                let r = row(ui);
                                paint_avatar(ui, Rect::from_center_size(pos2(r.left() + 9.0, r.center().y), vec2(16.0, 16.0)), Some(u.avatar_or_default(64)), name);
                                // "Created by {name}", the name in its role colour.
                                let line = crate::i18n::tr("Created by {name}");
                                let (pre, post) = line.split_once("{name}").unwrap_or((line, ""));
                                let mut x = r.left() + 28.0;
                                for (text, c) in [(pre, t.text_normal), (name.as_str(), color.unwrap_or(t.header_primary)), (post, t.text_normal)] {
                                    if !text.is_empty() {
                                        x = ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, text, small.clone(), c).right();
                                    }
                                }
                            }
                            if !e.description.trim().is_empty() {
                                ui.add_space(8.0);
                                ui.add(egui::Label::new(RichText::new(&e.description).size(14.0).color(t.text_normal)).wrap());
                            }
                        } else {
                            // Who's interested.
                            ui.add_space(12.0);
                            match &pop.interested {
                                None => {
                                    let (r, _) = ui.allocate_exact_size(vec2(iw, 120.0), Sense::hover());
                                    ui.put(Rect::from_center_size(r.center(), vec2(24.0, 24.0)), egui::Spinner::new());
                                }
                                Some(Err(_)) => {
                                    let text = crate::i18n::tr("We are having problems looking up who is interested in this event. Please try again later.");
                                    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
                                }
                                Some(Ok(list)) if list.is_empty() => {
                                    let (r, _) = ui.allocate_exact_size(vec2(iw, 80.0), Sense::hover());
                                    ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::i18n::tr("No one's interested in this event yet."), bold_font(16.0), t.header_primary);
                                }
                                Some(Ok(list)) => {
                                    crate::ui::scroll::vertical().id_salt("event_interested").max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        for (u, name) in list {
                                            let (r, _) = ui.allocate_exact_size(vec2(iw, 48.0), Sense::hover());
                                            paint_avatar(ui, Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(32.0, 32.0)), Some(u.avatar_or_default(64)), name);
                                            let g = ui.painter().text(pos2(r.left() + 44.0, r.center().y), Align2::LEFT_CENTER, name, bold_font(15.0), t.header_primary);
                                            ui.painter().text(pos2(g.right() + 6.0, r.center().y), Align2::LEFT_CENTER, crate::streamer::username(u), FontId::proportional(13.0), t.text_muted);
                                        }
                                    });
                                }
                            }
                        }
                        // "…", Copy Link, Start / End Event.
                        ui.add_space(if pop.interested_tab { 20.0 } else { 60.0 });
                        let (foot, _) = ui.allocate_exact_size(vec2(iw, 40.0), Sense::hover());
                        event_buttons(ui, &t, e, id, foot.right(), foot.center().y, 40.0, may_manage(e), copied == Some(id), &mut card_act);
                    });
                });
            }
            None => {
                // Header: "N Events" | Create Event, close.
                let (bar, _) = ui.allocate_exact_size(vec2(width, 60.0), Sense::hover());
                ui.painter().text(pos2(bar.left() + 28.0, bar.center().y), Align2::CENTER_CENTER, G_CALENDAR, icon_font(18.0), t.header_primary);
                let title = ui.painter().text(pos2(bar.left() + 44.0, bar.center().y), Align2::LEFT_CENTER, header, bold_font(16.0), t.header_primary);
                if can_create {
                    let x = title.right() + 14.0;
                    ui.painter().vline(x, (bar.center().y - 10.0)..=(bar.center().y + 10.0), Stroke::new(1.0_f32, t.border_subtle));
                    let b = Rect::from_min_size(pos2(x + 14.0, bar.center().y - 15.0), vec2(112.0, 30.0));
                    let br = ui.interact(b, egui::Id::new("events_create_btn"), Sense::click());
                    ui.painter().rect_filled(b, 8.0, if br.hovered() { t.accent.lerp_to_gamma(Color32::BLACK, 0.12) } else { t.accent });
                    ui.painter().text(b.center(), Align2::CENTER_CENTER, crate::i18n::tr("Create Event"), bold_font(13.5), Color32::WHITE);
                    if br.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        pop.create = default_draft;
                    }
                }
                close |= close_button(ui, &t, pos2(bar.right() - 26.0, bar.center().y), "events_popup");
                ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
                // (min_scrolled_height: a popup's list could otherwise only
                // be as tall as the popup was the frame before.)
                crate::ui::scroll::vertical().id_salt("events_list").max_height(list_h).min_scrolled_height(list_h.min(480.0)).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if pop.cards.is_empty() {
                        let (r, _) = ui.allocate_exact_size(vec2(width, 230.0), Sense::hover());
                        let c = r.center();
                        ui.painter().text(c - vec2(0.0, 26.0), Align2::CENTER_CENTER, crate::i18n::tr("There are no upcoming events."), bold_font(20.0), t.header_primary);
                        ui.painter().text(c + vec2(0.0, 6.0), Align2::CENTER_CENTER, crate::i18n::tr("Schedule an event for any planned activity in your server."), FontId::proportional(14.0), t.text_normal);
                        if can_roles {
                            let pre = crate::i18n::tr("You can give other people permission to create events in ");
                            let font = FontId::proportional(14.0);
                            let g1 = ui.painter().layout_no_wrap(pre.to_string(), font.clone(), t.text_normal);
                            let g2 = ui.painter().layout_no_wrap(crate::i18n::tr("Server Settings > Roles").to_string(), font, t.text_link);
                            let total = g1.size().x + g2.size().x;
                            let y = c.y + 28.0;
                            let x0 = c.x - total / 2.0;
                            let link = Rect::from_min_size(pos2(x0 + g1.size().x, y - g2.size().y / 2.0), g2.size());
                            ui.painter().galley(pos2(x0, y - g1.size().y / 2.0), g1, t.text_normal);
                            let lr = ui.interact(link, egui::Id::new("events_roles_link"), Sense::click());
                            if lr.hovered() {
                                ui.painter().hline(link.x_range(), link.bottom(), Stroke::new(1.0_f32, t.text_link));
                            }
                            ui.painter().galley(link.min, g2, t.text_link);
                            if lr.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                open_settings = true;
                            }
                        }
                    } else {
                        ui.add_space(16.0);
                        for e in &pop.cards {
                            Frame::none().inner_margin(Margin { left: 24.0, right: 24.0, top: 0.0, bottom: 16.0 }).show(ui, |ui| {
                                let id = e.id;
                                if let Some(a) = event_card(ui, &t, e, width - 48.0, may_manage(e), id.is_some() && copied == id) {
                                    card_act = Some(a);
                                }
                            });
                        }
                        ui.add_space(24.0);
                    }
                });
            }
            Some(d) => {
                // Steps: Location, Event Info, Review.
                let (bar, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
                let seg_w = (width - 32.0 - 16.0) / 3.0;
                for (i, label) in ["Location", "Event Info", "Review"].into_iter().enumerate() {
                    let x = bar.left() + 16.0 + i as f32 * (seg_w + 8.0);
                    let s = Rect::from_min_size(pos2(x, bar.top() + 16.0), vec2(seg_w, 4.0));
                    ui.painter().rect_filled(s, 2.0, if i as u8 <= d.step { t.accent } else { overlay(0.2) });
                    let c = if i as u8 == d.step { t.header_primary } else { t.text_muted };
                    ui.painter().text(pos2(x, bar.top() + 34.0), Align2::LEFT_CENTER, crate::i18n::tr(label), FontId::proportional(12.5), c);
                }
                Frame::none().inner_margin(Margin { left: 16.0, right: 16.0, top: 8.0, bottom: 16.0 }).show(ui, |ui| {
                    ui.set_width(width - 32.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let heading = |ui: &mut Ui, title: &str, sub: &str| {
                        ui.label(RichText::new(crate::i18n::tr(title)).font(bold_font(20.0)).color(t.header_primary));
                        ui.add_space(4.0);
                        ui.label(RichText::new(crate::i18n::tr(sub)).size(14.0).color(t.text_muted));
                        ui.add_space(18.0);
                    };
                    match d.step {
                        0 => {
                            heading(ui, "Where is your event?", "So no one gets lost on where to go.");
                            let has = |k: u8| chans.iter().any(|c| c.1 == k);
                            for (k, glyph, title, desc) in [
                                (1u8, icon::MIC, "Stage Channel", "For bigger audiences: speakers on stage, everyone else listens."),
                                (2, icon::SPEAK, "Voice Channel", "Hang out with voice, video, screen share and Go Live."),
                                (3, G_PIN, "Somewhere Else", "A text channel, an external link or an in-person place."),
                            ] {
                                let channel_kind_for = if k == 1 { channel_kind::GUILD_STAGE_VOICE } else { channel_kind::GUILD_VOICE };
                                let enabled = k == 3 || has(channel_kind_for);
                                let (row, resp) = ui.allocate_exact_size(vec2(width - 32.0, 54.0), if enabled { Sense::click() } else { Sense::hover() });
                                let sel = d.kind == k;
                                if enabled && (resp.hovered() || sel) {
                                    ui.painter().rect_filled(row, 8.0, if sel { overlay(0.12) } else { overlay(0.06) });
                                }
                                let c = pos2(row.left() + 18.0, row.top() + 18.0);
                                let ring = if !enabled { t.interactive_muted } else if sel { t.accent } else { t.interactive_normal };
                                ui.painter().circle_stroke(c, 9.0, Stroke::new(2.0_f32, ring));
                                if sel {
                                    ui.painter().circle_filled(c, 9.0, t.accent);
                                    ui.painter().circle_filled(c, 3.5, Color32::WHITE);
                                }
                                let fg = if enabled { t.header_primary } else { t.interactive_muted };
                                ui.painter().text(pos2(row.left() + 46.0, c.y), Align2::CENTER_CENTER, glyph, icon_font(15.0), fg);
                                ui.painter().text(pos2(row.left() + 60.0, c.y), Align2::LEFT_CENTER, crate::i18n::tr(title), bold_font(15.0), fg);
                                let desc = crate::i18n::tr(if enabled { desc } else { "There are no available channels." });
                                ui.painter_at(row).text(pos2(row.left() + 38.0, c.y + 21.0), Align2::LEFT_CENTER, desc, FontId::proportional(13.0), t.text_muted);
                                if enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && d.kind != k {
                                    d.kind = k;
                                    d.channel = chans.iter().find(|c| c.1 == channel_kind_for).map(|c| c.0).filter(|_| k != 3);
                                }
                                ui.add_space(4.0);
                            }
                            ui.add_space(14.0);
                            if d.kind == 3 {
                                field_label(ui, &t, "Enter a location", true);
                                form_input(ui, &t, &mut d.location, "Add a location, link or something.", 100, egui::Id::new("event_location"), false);
                            } else {
                                field_label(ui, &t, "Select a channel", true);
                                let want = if d.kind == 1 { channel_kind::GUILD_STAGE_VOICE } else { channel_kind::GUILD_VOICE };
                                let current = d.channel.and_then(|id| chans.iter().find(|c| c.0 == id)).map(|c| c.2.clone()).unwrap_or_else(|| crate::i18n::tr("Pick a channel").into());
                                ui.scope(|ui| {
                                    input_look(ui, &t);
                                    crate::ui::select::Select::from_id_salt("event_channel").width(width - 56.0).height(260.0).selected_text(RichText::new(current).size(14.5)).show_ui(ui, |ui| {
                                        for (id, _, name) in chans.iter().filter(|c| c.1 == want) {
                                            crate::ui::select::option_value(ui, &mut d.channel, Some(*id), name.as_str());
                                        }
                                    });
                                });
                            }
                        }
                        1 => {
                            heading(ui, "What's your event about?", "Fill in the details of your event.");
                            field_label(ui, &t, "Event Topic", true);
                            form_input(ui, &t, &mut d.name, "What's your event?", 100, egui::Id::new("event_name"), false);
                            ui.add_space(16.0);
                            let date_time = |ui: &mut Ui, label_d: &str, label_t: &str, date: &mut NaiveDate, mins: &mut u32, salt: &str| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    let half = (ui.available_width() - 12.0) / 2.0;
                                    ui.vertical(|ui| {
                                        ui.set_width(half);
                                        field_label(ui, &t, label_d, true);
                                        ui.scope(|ui| {
                                            input_look(ui, &t);
                                            ui.add_sized(
                                                vec2(half, 38.0),
                                                egui_extras::DatePickerButton::new(date).id_salt(&format!("{salt}_date")).calendar_week(false).show_icon(false).format("%-d %b %Y"),
                                            );
                                        });
                                    });
                                    ui.vertical(|ui| {
                                        ui.set_width(half);
                                        field_label(ui, &t, label_t, true);
                                        ui.scope(|ui| {
                                            input_look(ui, &t);
                                            crate::ui::select::Select::from_id_salt(format!("{salt}_time")).width(half - 24.0).height(260.0).selected_text(RichText::new(clock(*mins)).size(14.5)).show_ui(ui, |ui| {
                                                for m in (0..1440).step_by(15) {
                                                    crate::ui::select::option_value(ui, mins, m, clock(m));
                                                }
                                            });
                                        });
                                    });
                                });
                            };
                            date_time(ui, "Start Date", "Start Time", &mut d.start_date, &mut d.start_min, "event_start");
                            if d.kind == 3 {
                                ui.add_space(14.0);
                                date_time(ui, "End Date", "End Time", &mut d.end_date, &mut d.end_min, "event_end");
                            }
                            // Event Frequency: its labels follow the start ("Weekly on Tuesday"),
                            // and a start moved to a weekend drops "Every weekday".
                            if let Some(start) = d.start() {
                                let options = Repeat::options(start);
                                if !options.iter().any(|(r, _)| *r == d.repeat) {
                                    d.repeat = Repeat::None;
                                }
                                ui.add_space(14.0);
                                field_label(ui, &t, "Event Frequency", true);
                                let current = options.iter().find(|(r, _)| *r == d.repeat).map(|(_, l)| l.clone()).unwrap_or_default();
                                ui.scope(|ui| {
                                    input_look(ui, &t);
                                    crate::ui::select::Select::from_id_salt("event_repeat").width(width - 56.0).height(300.0).selected_text(RichText::new(current).size(14.5)).show_ui(ui, |ui| {
                                        for (r, label) in &options {
                                            crate::ui::select::option_value(ui, &mut d.repeat, *r, label.as_str());
                                        }
                                    });
                                });
                            }
                            ui.add_space(16.0);
                            field_label(ui, &t, "Description", false);
                            form_input(ui, &t, &mut d.description, "Tell people a little more about your event. Markdown, new lines and links work.", 1000, egui::Id::new("event_desc"), true);
                            // Cover Image: Discord's 2.5 : 1 banner.
                            ui.add_space(16.0);
                            field_label(ui, &t, "Cover Image", false);
                            ui.add(egui::Label::new(RichText::new(crate::i18n::tr("We recommend an image that\u{2019}s at least 800px wide and 320px tall.")).size(13.0).color(t.text_muted)).wrap());
                            ui.add_space(8.0);
                            if let Some(url) = d.cover_shown().map(String::from) {
                                let w = ui.available_width();
                                let (r, _) = ui.allocate_exact_size(vec2(w, w / 2.5), Sense::hover());
                                ui.painter().rect_filled(r, 8.0, overlay(0.08));
                                super::paint_cover(ui, r, &url, Rounding::same(8.0));
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if button(ui, &t, Look::Primary, "Change Image", true).clicked() {
                                        cover_act = Some(true);
                                    }
                                    if button(ui, &t, Look::Secondary, "Remove Image", true).clicked() {
                                        cover_act = Some(false);
                                    }
                                });
                            } else if button(ui, &t, Look::Primary, "Upload Cover Image", true).clicked() {
                                cover_act = Some(true);
                            }
                        }
                        _ => {
                            heading(ui, "Here's a preview of your event.", "Check it over, then create it.");
                            let place = if d.kind == 3 {
                                (G_PIN, d.location.trim().to_string())
                            } else {
                                let name = d.channel.and_then(|id| chans.iter().find(|c| c.0 == id)).map(|c| c.2.clone()).unwrap_or_default();
                                (if d.kind == 1 { icon::MIC } else { icon::SPEAK }, name)
                            };
                            let card = EventCard {
                                kind: d.kind,
                                name: d.name.trim().to_string(),
                                blurb: d.description.trim().to_string(),
                                when: d.start().map(|s| event_when(s.with_timezone(&Utc))).unwrap_or_default(),
                                place_glyph: place.0,
                                place: place.1,
                                interested: Some(1),
                                image: d.cover_shown().map(String::from),
                                repeats: d.start().and_then(|s| d.repeat.repeats(s)),
                                ..EventCard::default()
                            };
                            event_card(ui, &t, &card, width - 32.0, false, false);
                            if let Some(e) = &d.error {
                                ui.add_space(12.0);
                                ui.add(egui::Label::new(RichText::new(e).size(13.0).color(t.danger)).wrap());
                            }
                        }
                    }
                    ui.add_space(20.0);
                    let problem = d.problem(d.step);
                    if let Some(p) = problem.filter(|_| d.step > 0) {
                        ui.label(RichText::new(crate::i18n::tr(p)).size(12.5).color(t.text_muted));
                        ui.add_space(8.0);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if d.step > 0 && button(ui, &t, Look::Secondary, "Back", !creating).clicked() {
                            d.step -= 1;
                            d.error = None;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let last = d.step == 2;
                            let label = match (last, creating, d.editing.is_some()) {
                                (true, true, true) => "Saving…",
                                (true, true, false) => "Creating…",
                                (true, false, true) => "Save Event",
                                (true, false, false) => "Create Event",
                                _ => "Next",
                            };
                            if button(ui, &t, Look::Primary, label, problem.is_none() && !creating).clicked() {
                                if last {
                                    d.error = None;
                                    submit = d.body();
                                } else {
                                    d.step += 1;
                                }
                            }
                            if button(ui, &t, Look::Secondary, "Cancel", true).clicked() {
                                close = true;
                            }
                        });
                    });
                });
            }
        });
        if show_interested {
            self.show_event_interested(&mut pop);
        }
        match card_act {
            Some(CardAct::CopyLink(id)) => {
                self.ctx.copy_text(format!("https://discord.com/events/{gid}/{id}"));
                pop.copied = Some((id, now));
            }
            Some(CardAct::Confirm(id, start)) => pop.confirm = Some((id, start)),
            Some(CardAct::Open(url)) => self.ctx.open_url(egui::OpenUrl::new_tab(url)),
            Some(CardAct::Details(id)) => {
                pop.detail = Some(id);
                pop.from_list = true;
                pop.interested_tab = false;
                self.fetch_event_counts(gid, Some(id));
            }
            Some(CardAct::Rsvp(id, on)) => {
                // Discord web's create / deleteRsvpForGuildEvent (shown at once;
                // the gateway's USER_ADD / _REMOVE moves the count).
                if on {
                    self.store.my_rsvps.insert(id);
                    self.api("gp:event-rsvp", Method::PUT, format!("/guilds/{gid}/scheduled-events/{id}/users/@me"), Some(json!({ "response": 1 })));
                } else {
                    self.store.my_rsvps.remove(&id);
                    self.api("gp:event-rsvp", Method::DELETE, format!("/guilds/{gid}/scheduled-events/{id}/users/@me"), None);
                }
                self.store.events_version += 1;
            }
            Some(CardAct::More(id, at)) => {
                let again = pop.menu.is_some_and(|(m, ..)| m == id);
                pop.menu = (!again).then_some((id, at, ctx.cumulative_pass_nr()));
            }
            None => {}
        }
        self.event_menu_ui(ctx, &t, &mut pop);
        if let Some((id, start)) = pop.confirm {
            let name = pop.cards.iter().find(|c| c.id == Some(id)).map_or("", |c| c.name.as_str());
            match confirm_event(ctx, &t, start, name) {
                // Discord web's startEvent / endEvent.
                Some(true) => {
                    let body = json!({ "status": if start { 2 } else { 3 } });
                    self.api("gp:event-status", Method::PATCH, format!("/guilds/{gid}/scheduled-events/{id}"), Some(body));
                    pop.confirm = None;
                }
                Some(false) => pop.confirm = None,
                None => {}
            }
        }
        if let Some(id) = pop.cancel {
            let answer = super::button::Alert::new("event_cancel", crate::i18n::tr("Cancel Event?"), super::button::Button::critical("Cancel Event"))
                .subtitle(crate::i18n::tr("Are you sure you want to cancel this event?"))
                .cancel("Never Mind")
                .order(egui::Order::Tooltip)
                .show(ctx, &t, |_| {});
            if answer.confirm {
                // Discord web's deleteGuildEvent; GUILD_SCHEDULED_EVENT_DELETE follows.
                self.api("gp:event-status", Method::DELETE, format!("/guilds/{gid}/scheduled-events/{id}"), None);
            }
            if answer.confirm || answer.cancel {
                pop.cancel = None;
            }
        }
        if dim && pop.create.is_none() && pop.confirm.is_none() && pop.cancel.is_none() && ctx.cumulative_pass_nr() > pop.opened_frame + 1 {
            close = true;
        }
        // Event Details opened from the list closes back to it.
        if close && pop.detail.is_some() && pop.from_list {
            close = false;
            pop.detail = None;
            pop.interested = None;
            pop.interested_tab = false;
        }
        if let (Some(pick), Some(d)) = (cover_act, pop.create.as_mut()) {
            if pick {
                if let Some(path) = crate::file_dialog::new().set_title(crate::i18n::tr("Upload Cover Image")).add_filter(crate::i18n::tr("Images"), &super::server_settings::IMAGE_EXTS).pick_file() {
                    match super::server_settings::prepare_image(&path, 1920, 10 << 20) {
                        Ok(img) => {
                            forget_cover(ctx, d);
                            let uri = format!("bytes://event-cover-{}", super::server_settings::next_seq());
                            ctx.include_bytes(uri.clone(), img.bytes);
                            d.cover = Cover::New { data_uri: img.data_uri, uri };
                        }
                        Err(e) => self.toast(e, true),
                    }
                }
            } else {
                forget_cover(ctx, d);
                d.cover = if d.cover_url.is_some() { Cover::Removed } else { Cover::Keep };
            }
        }
        if let Some(body) = submit {
            match pop.create.as_ref().and_then(|d| d.editing) {
                // Discord web's saveEvent: the same fields, PATCHed.
                Some(id) => {
                    let mut body = body;
                    if body.get("description").is_none() {
                        body["description"] = json!("");
                    }
                    self.api("gp:event-create", Method::PATCH, format!("/guilds/{gid}/scheduled-events/{id}"), Some(body));
                }
                None => self.api("gp:event-create", Method::POST, format!("/guilds/{gid}/scheduled-events"), Some(body)),
            }
        }
        if open_settings {
            self.open_server_settings(gid);
            close = true;
        }
        if close {
            if let Some(d) = &pop.create {
                forget_cover(ctx, d);
            }
            self.api_results.retain(|tag, _| !tag.starts_with(EVENT_USERS_TAG));
        } else {
            self.guild_pages.events = Some(pop);
        }
    }

    /// Event Details' Interested tab: who's interested, asked for each time
    /// it's opened (as Discord web does).
    fn show_event_interested(&mut self, pop: &mut EventsPopup) {
        let Some(id) = pop.detail else { return };
        pop.interested_tab = true;
        pop.interested = None;
        let gid = pop.guild;
        self.api(&format!("{EVENT_USERS_TAG}{id}"), Method::GET, format!("/guilds/{gid}/scheduled-events/{id}/users?limit=100&with_member=true"), None);
    }

    /// A card's "…" menu, as Discord web's: Add to Calendar ▸, Start Event,
    /// Edit Event, End Event, Cancel Event (for whoever may manage it), Copy
    /// Event Link | Copy Event ID.
    fn event_menu_ui(&mut self, ctx: &egui::Context, t: &Theme, pop: &mut EventsPopup) {
        use super::guild_menu::{item, Row};
        let Some((id, at, opened)) = pop.menu else { return };
        let Some(e) = pop.cards.iter().find(|c| c.id == Some(id)) else {
            pop.menu = None;
            return;
        };
        let manage = self.store.has_perm(pop.guild, MANAGE_EVENTS)
            || (self.store.has_perm(pop.guild, CREATE_EVENTS) && e.creator.as_ref().map(|c| c.0.id) == self.store.me_id());
        let mut rows = Vec::new();
        if !e.live {
            let sub = vec![item(None, "Add to Google Calendar", EventMenuAct::Calendar(0)), item(None, "Download ICS file", EventMenuAct::Calendar(1)), item(None, "Add to Yahoo", EventMenuAct::Calendar(2)), item(None, "Add to Outlook", EventMenuAct::Calendar(3))];
            rows.push(Row::Sub { glyph: None, label: "Add to Calendar".into(), sub: None, rows: sub });
        }
        if manage && e.kind != 1 && !e.live && may_start(e) {
            rows.push(item(None, "Start Event", EventMenuAct::Start));
        }
        if manage {
            rows.push(item(None, "Edit Event", EventMenuAct::Edit));
        }
        // (Ending one somewhere else is the card's End Event; a stage ends
        // with its stage.)
        if manage && e.live && e.kind == 2 {
            rows.push(Row::Item { glyph: None, label: "End Event".into(), sub: None, act: EventMenuAct::End, danger: true, enabled: true });
        }
        if manage && !e.live {
            rows.push(Row::Item { glyph: None, label: "Cancel Event".into(), sub: None, act: EventMenuAct::Cancel, danger: true, enabled: true });
        }
        rows.push(item(Some(icon::LINK), "Copy Event Link", EventMenuAct::CopyLink));
        rows.push(Row::Sep);
        rows.push(item(Some(icon::ID), "Copy Event ID", EventMenuAct::CopyId));
        let mut picked = None;
        let mut rects = Vec::new();
        super::guild_menu::draw_menu(ctx, t, egui::Id::new("event_more_menu"), at, &rows, 0, &mut picked, &mut rects);
        let outside = ctx.cumulative_pass_nr() > opened + 1
            && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r: &Rect| r.contains(p))));
        if picked.is_some() || outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            pop.menu = None;
        }
        let event = self.store.guild_events(pop.guild).iter().find(|e| e.id == id).cloned();
        match picked {
            Some(EventMenuAct::Start) => pop.confirm = Some((id, true)),
            Some(EventMenuAct::End) => pop.confirm = Some((id, false)),
            Some(EventMenuAct::Cancel) => pop.cancel = Some(id),
            Some(EventMenuAct::Edit) => {
                if let Some(e) = &event {
                    pop.detail = None;
                    pop.create = Some(EventDraft::of(e));
                }
            }
            Some(EventMenuAct::Calendar(which)) => {
                if let Some(e) = &event {
                    self.add_event_to_calendar(pop.guild, e, which);
                }
            }
            Some(EventMenuAct::CopyLink) => {
                self.ctx.copy_text(format!("https://discord.com/events/{}/{id}", pop.guild));
                self.toast_success(crate::i18n::tr("Link Copied!"));
            }
            Some(EventMenuAct::CopyId) => self.ctx.copy_text(id.to_string()),
            None => {}
        }
    }

    /// Add to Calendar, as Discord web: Google's, Yahoo's or Outlook's "new
    /// event" page in the browser with the event filled in, or an ICS file
    /// saved where you pick.
    fn add_event_to_calendar(&mut self, guild: Id, e: &ScheduledEvent, which: u8) {
        let Some(start) = e.start else { return };
        let end = e.end.unwrap_or(start);
        let location = if e.entity_type == 3 {
            e.location.clone()
        } else {
            match (e.channel_id.and_then(|c| self.store.channels.get(&c)), self.store.guilds.get(&guild)) {
                (Some(c), Some(g)) => crate::i18n::trf("Discord: {guildName} server, {channelName}", &[("guildName", &g.guild.name), ("channelName", &Store::channel_label(c))]),
                _ => crate::i18n::tr("Discord").to_string(),
            }
        };
        let enc = discord::http::url_encode;
        // (Discord web writes local times without a zone; UTC is the same
        // moment for every calendar.)
        let compact = |t: DateTime<Utc>| t.format("%Y%m%dT%H%M%SZ").to_string();
        let dashed = |t: DateTime<Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let url = match which {
            0 => format!("https://calendar.google.com/calendar/render?text={}&dates={}%2F{}&details={}&action=TEMPLATE&location={}", enc(&e.name), compact(start), compact(end), enc(&e.description), enc(&location)),
            2 => format!("https://calendar.yahoo.com/?v=60&title={}&st={}&et={}&desc={}&in_loc={}", enc(&e.name), compact(start), compact(end), enc(&e.description), enc(&location)),
            3 => format!(
                "https://outlook.live.com/calendar/0/deeplink/compose?path=%2Fcalendar%2Faction%2Fcompose&rru=addevent&startdt={}&enddt={}&subject={}&body={}&location={}&allday=false",
                enc(&dashed(start)),
                enc(&dashed(end)),
                enc(&e.name),
                enc(&e.description),
                enc(&location)
            ),
            _ => {
                let Some(path) = crate::file_dialog::new().set_title(crate::i18n::tr("Download ICS file")).set_file_name("discord-event.ics").save_file() else { return };
                if let Err(err) = std::fs::write(&path, event_ics(e, start, end, &location)) {
                    self.toast(crate::i18n::trf("Couldn't save the file: {error}", &[("error", &err)]), true);
                }
                return;
            }
        };
        self.ctx.open_url(egui::OpenUrl::new_tab(url));
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_event_frequency_reads_back_as_itself() {
        // A Tuesday and a Saturday, at noon local time.
        for day in [15, 19] {
            let start = Local.with_ymd_and_hms(2026, 12, day, 12, 0, 0).single().expect("a local noon");
            for (repeat, _) in Repeat::options(start) {
                let rule = repeat.rule(start);
                assert_eq!(Repeat::of(&rule, start), repeat, "{repeat:?} on the {day}th: {rule}");
            }
        }
    }

    #[test]
    fn a_rule_is_shaped_as_discord_web_sends_it() {
        let start = Local.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).single().expect("a local noon");
        let utc = start.with_timezone(&Utc);
        let day = utc.weekday().num_days_from_monday();
        assert_eq!(Repeat::None.rule(start), Value::Null);
        let weekly = Repeat::Weekly.rule(start);
        assert_eq!((weekly["frequency"].as_u64(), weekly["interval"].as_u64()), (Some(2), Some(1)));
        assert_eq!(weekly["by_weekday"], json!([day]));
        assert!(weekly.get("by_n_weekday").is_none() && weekly.get("end").is_none());
        assert!(weekly["start"].as_str().is_some_and(|s| s.ends_with(":00.000Z")));
        let monthly = Repeat::Monthly.rule(start);
        assert_eq!(monthly["by_weekday"], Value::Null);
        assert_eq!(monthly["by_n_weekday"], json!([{ "n": utc.day().div_ceil(7), "day": day }]));
        let yearly = Repeat::Yearly.rule(start);
        assert_eq!((yearly["by_month"].clone(), yearly["by_month_day"].clone()), (json!([utc.month()]), json!([utc.day()])));
        // Saturday: no "Every weekday".
        let saturday = Local.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).single().expect("a local noon");
        assert!(!Repeat::options(saturday).iter().any(|(r, _)| *r == Repeat::Weekdays));
    }
}
