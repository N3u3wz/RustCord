//! Server bar (folders, badges), channel list, Home (Friends + DMs) and the user panel.

use super::guild_menu::{draw_menu, item, mute_until_label, Row, MUTE_TIMES};
use super::{acronym, paint_avatar, paint_status_dot};
use crate::app::{ConnState, RailDrag, RustCord};
use crate::mcp::arrow::{self, Place};
use crate::store::{ChannelRow, ForumNews, Store};
use crate::style::{bold, bold_font, icon, icon_font, overlay, Theme};
use discord::model::{channel_kind, Id};
use eframe::egui::{
    self, pos2, scroll_area::ScrollBarVisibility, vec2, Align2, CentralPanel, Color32, FontId, Frame, Label, Margin,
    Rect, Response, ScrollArea, Sense, Stroke, TopBottomPanel, Ui,
};

/// DM menu actions past the plain rows: Unmute, and Mute for each of
/// [`MUTE_TIMES`] (from `DM_MUTE_FOR` on).
const DM_UNMUTE: u16 = 13;
const DM_FAKE_MESSAGE: u16 = 15;
const DM_SOUND: u16 = 16;
const DM_EXPORT: u16 = 17;
const DM_GALLERY: u16 = 18;
const DM_LOOK: u16 = 19;
const DM_MUTE_FOR: u16 = 20;
const DM_CLEAR_LOG: u16 = 29;
const DM_COPY_USER: u16 = 30;
const DM_RING: u16 = 31;
const DM_SILENT_CALL: u16 = 32;
const DM_CHAT_TAB: u16 = 33;
/// The DM menu's Favorites rows (after the mute lengths).
const DM_FAV_ADD: u16 = 40;
const DM_FAV_REMOVE: u16 = 41;
const DM_FAV_NICKNAME: u16 = 42;
const DM_FAV_FIRST: u16 = 43;
const DM_FAV_LAST: u16 = 44;
const DM_FAV_UNCATEGORISED: u16 = 45;
/// "Add to Favorites ▸ <category>" and "Move to… ▸ Category ▸ <category>":
/// these plus the category's place, for up to this many categories.
const DM_FAV_ADD_TO: u16 = 50;
const DM_FAV_MOVE: u16 = 150;
const DM_FAV_SLOTS: usize = 90;
/// PinDMs' rows: the fixed ones, then each group.
const DM_GROUP: u16 = 300;
const DM_GROUP_INTO: u16 = 310;

fn dm_group_code(act: super::pin_dms::DmAct) -> u16 {
    use super::pin_dms::DmAct::*;
    match act {
        New => DM_GROUP,
        Out => DM_GROUP + 1,
        Up => DM_GROUP + 2,
        Down => DM_GROUP + 3,
        Import => DM_GROUP + 4,
        Into(i) => DM_GROUP_INTO + i as u16,
    }
}

fn dm_group_act(code: u16) -> Option<super::pin_dms::DmAct> {
    use super::pin_dms::DmAct::*;
    Some(match code.checked_sub(DM_GROUP)? {
        0 => New,
        1 => Out,
        2 => Up,
        3 => Down,
        4 => Import,
        _ => Into(usize::from(code.checked_sub(DM_GROUP_INTO)?)),
    })
}

/// Discord's permission to set a voice channel's status.
const SET_VOICE_CHANNEL_STATUS: u64 = 1 << 48;

impl RustCord {
    /// Rencord's TypingIndicator: who's typing in `channel` ("Name is
    /// typing…"), when the plugin is on and its settings let this channel
    /// show, and how long until the first of them stops counting. Like
    /// Vencord's, people you've blocked don't count.
    fn typing_indicator(&self, channel: Id, selected: bool, muted: bool) -> Option<(String, std::time::Duration)> {
        let plugin = self.rencord.enabled(rencord::plugins::ui_plugins::TYPING_INDICATOR_ID)?;
        if (muted && !plugin.settings.bool("includeMutedChannels")) || (selected && !plugin.settings.bool("includeCurrentChannel")) {
            return None;
        }
        let me = self.store.me_id();
        let mut ends = TYPING_FOR;
        let names: Vec<&str> = self
            .store
            .typing
            .get(&channel)?
            .iter()
            .filter(|t| Some(t.user) != me && !self.store.relationships.get(&t.user).is_some_and(|r| r.kind == 2))
            .filter_map(|t| {
                ends = ends.min(TYPING_FOR.checked_sub(t.since.elapsed())?);
                Some(t.name.as_str())
            })
            .collect();
        let tip = match names.as_slice() {
            [] => return None,
            [one] => format!("{one} is typing…"),
            [a, b] => format!("{a} and {b} are typing…"),
            _ => "Several people are typing…".into(),
        };
        Some((tip, ends))
    }

    /// Whether `user` (anyone, for a group's own picture) is typing in
    /// `channel`, and for how long that still counts. Not you, and nobody
    /// you've blocked.
    pub(super) fn typing_in(&self, channel: Id, user: Option<Id>) -> Option<std::time::Duration> {
        let typists = self.store.typing.get(&channel)?;
        let me = self.store.me_id();
        typists
            .iter()
            .filter(|t| user.is_none_or(|u| t.user == u) && Some(t.user) != me && !self.store.relationships.get(&t.user).is_some_and(|r| r.kind == 2))
            .filter_map(|t| TYPING_FOR.checked_sub(t.since.elapsed()))
            .max()
    }
}

/// How long someone counts as typing after Discord last said so.
const TYPING_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// Discord's server-rail tooltip: a dark bubble with an arrow, right of the
/// icon (under it, with the server list along the top), shown straight away
/// on hover (egui's own tooltips wait and follow the pointer).
fn rail_tip(resp: Response, t: &Theme, text: &str) -> Response {
    rail_tip_rows(resp, t, text, &[], None, &[])
}

/// A row under a server's name in its rail tooltip: an icon, then who is
/// there (avatar URL, name), like Discord's voice / stage / streaming rows.
struct TipRow {
    icon: &'static str,
    users: Vec<(Option<String>, String)>,
    /// Avatars shown before the rest become "+N" (Discord's `max`).
    max: usize,
}

/// The rows of a server's tooltip: who is on stage, in voice, and streaming.
fn voice_tip_rows(store: &Store, guild: Id) -> Vec<TipRow> {
    let v = store.guild_voice_users(guild);
    let people = |ids: Vec<Id>| -> Vec<(Option<String>, String)> {
        ids.into_iter()
            .map(|u| match store.users.get(&u) {
                Some(user) => (Some(user.avatar_or_default(48)), crate::streamer::name(user).into_owned()),
                None => (None, String::new()),
            })
            .collect()
    };
    [(icon::STAGE, v.stage, 3), (icon::VOICE, v.voice, 6), (crate::golive::SCREEN, v.streaming, 6)]
        .into_iter()
        .filter(|(_, users, _)| !users.is_empty())
        .map(|(icon, users, max)| TipRow { icon, users: people(users), max })
        .collect()
}

/// One [`TipRow`]: a 20 px icon, then 24 px avatars overlapping by 6 px, each
/// cut out where the next one sits (Discord's UserSummaryItem), and "+N"
/// for those past the row's `max`.
fn tip_row(ui: &mut Ui, t: &Theme, bg: Color32, row: &TipRow) {
    const AV: f32 = 24.0;
    const STEP: f32 = AV - 6.0;
    let n = row.users.len();
    let shown = if n <= row.max { n } else { row.max - 1 };
    let more = (n > shown).then(|| {
        let text = format!("+{}", (n - shown).min(99));
        ui.painter().layout_no_wrap(text, bold_font(12.0), t.text_normal)
    });
    let pill_w = more.as_ref().map_or(0.0, |g| (g.size().x + 16.0).max(AV));
    let avatars_w = if more.is_some() { shown as f32 * STEP + pill_w } else { (shown as f32 * STEP + 6.0).max(0.0) };
    let (rect, _) = ui.allocate_exact_size(vec2(20.0 + 8.0 + avatars_w, AV), Sense::hover());
    let p = ui.painter();
    p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::CENTER_CENTER, row.icon, icon_font(20.0), t.interactive_normal);
    let mut x = rect.left() + 28.0;
    for (i, (url, name)) in row.users.iter().take(shown).enumerate() {
        let av = Rect::from_min_size(pos2(x, rect.top()), vec2(AV, AV));
        if i > 0 {
            // The cut in the avatar before: a 2 px gap around this one.
            p.circle_filled(av.center(), AV / 2.0 + 2.0, bg);
        }
        super::paint_avatar(ui, av, url.clone(), name);
        x += STEP;
    }
    if let Some(g) = more {
        let pill = Rect::from_min_size(pos2(x, rect.top()), vec2(pill_w, AV));
        if shown > 0 {
            p.rect_filled(pill.expand(2.0), AV / 2.0 + 2.0, bg);
        }
        p.rect_filled(pill, AV / 2.0, t.bg_tertiary);
        p.galley(pill.center() - g.size() / 2.0, g, t.text_normal);
    }
}

/// Rencord's MemberCount in a server's tooltip: (online, everyone). The
/// online count comes with the server's member list, so until that has been
/// opened it is 0 and only the total shows.
fn guild_counts_for_tip(store: &Store, gid: Id) -> Option<(u64, u64)> {
    match store.member_lists.iter().find(|((g, _), l)| *g == gid && l.member_count > 0) {
        Some((_, l)) => Some((l.online_count as u64, l.member_count as u64)),
        None => store.guilds.get(&gid)?.guild.member_count.filter(|n| *n > 0).map(|n| (0, n)),
    }
}

/// Rencord's ServerDetails: the lines in a server's tooltip.
fn server_details(store: &Store, gid: Id) -> Vec<String> {
    use crate::i18n::{tr, trf};
    use super::popups::long_date;
    let Some(state) = store.guilds.get(&gid) else { return Vec::new() };
    let g = &state.guild;
    let mut lines = Vec::new();
    if let Some(owner) = g.owner_id.and_then(|id| store.users.get(&id)) {
        lines.push(format!("{}: {}", tr("Server Owner"), crate::streamer::name(owner)));
    }
    lines.push(trf("Created on {date}", &[("date", &long_date(gid.timestamp_ms()))]));
    if let Some(me) = store.my_member.get(&gid).filter(|m| m.joined_ms > 0) {
        lines.push(trf("Joined on {date}", &[("date", &long_date(me.joined_ms as u64))]));
    }
    let channels = state.channels.iter().filter_map(|id| store.channels.get(id)).filter(|c| c.kind != channel_kind::GUILD_CATEGORY).count();
    // (@everyone is a role too, but not one Discord counts.)
    let roles = g.roles.iter().filter(|r| r.id != gid).count();
    lines.push(format!("{} · {}", trf("{n} channels", &[("n", &channels)]), trf("{n} roles", &[("n", &roles)])));
    let level = trf("Level {n}", &[("n", &g.premium_tier.unwrap_or(0))]);
    lines.push(format!("{} · {level}", trf("{n} Boosts", &[("n", &g.premium_subscription_count.unwrap_or(0))])));
    if let Some(locale) = &g.preferred_locale {
        lines.push(format!("{}: {locale}", tr("Primary Language")));
    }
    lines
}

/// [`rail_tip`] with rows under the name (see [`TipRow`]).
fn rail_tip_rows(resp: Response, t: &Theme, text: &str, rows: &[TipRow], counts: Option<(u64, u64)>, details: &[String]) -> Response {
    super::a11y(&resp, egui::WidgetType::Button, text);
    if !resp.hovered() || text.is_empty() {
        return resp;
    }
    // (The names are dark in a light theme, so the bubble is light.)
    let bg = if t.light { t.bg_floating } else { Color32::from_rgb(0x11, 0x12, 0x14) };
    let id = egui::Id::new("rail_tip");
    // (A rail row answers where it's drawn: beside the icon wherever the
    // macOS theme's Dock has moved it.)
    let horizontal = RailAxis::current().horizontal;
    let anchor = resp.rect.center() + if horizontal { vec2(0.0, 42.0) } else { vec2(38.0, 0.0) };
    let area = egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .fixed_pos(anchor)
        .pivot(if horizontal { Align2::CENTER_TOP } else { Align2::LEFT_CENTER })
        .interactable(false)
        .show(&resp.ctx, |ui| {
            Frame::none()
                .fill(bg)
                .rounding(8.0)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .inner_margin(Margin::symmetric(12.0, 8.0))
                .shadow(egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 12.0, spread: 0.0, color: Color32::from_black_alpha(90) })
                .show(ui, |ui| {
                    ui.set_max_width(220.0);
                    ui.add(Label::new(bold(text).size(16.0).color(t.header_primary)).wrap());
                    if let Some((online, total)) = counts {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if online > 0 {
                                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 3.5, super::status_color("online"));
                                ui.label(egui::RichText::new(crate::i18n::trf("{n} Online", &[("n", &super::popups::group_digits(online))])).size(12.0).color(t.text_muted));
                            }
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, t.text_muted);
                            ui.label(egui::RichText::new(crate::i18n::trf("{n} Members", &[("n", &super::popups::group_digits(total))])).size(12.0).color(t.text_muted));
                        });
                    }
                    for (i, line) in details.iter().enumerate() {
                        ui.add_space(if i == 0 { 4.0 } else { 2.0 });
                        ui.label(egui::RichText::new(line).size(12.0).color(t.text_muted));
                    }
                    for row in rows {
                        ui.add_space(8.0);
                        tip_row(ui, t, bg, row);
                    }
                });
        });
    let r = area.response.rect;
    let painter = resp.ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
    let arrow = if horizontal {
        let x = anchor.x.max(r.left() + 8.0).min(r.right() - 8.0);
        vec![pos2(x, r.top() - 5.0), pos2(x - 6.0, r.top() + 1.0), pos2(x + 6.0, r.top() + 1.0)]
    } else {
        vec![pos2(r.left() - 5.0, r.center().y), pos2(r.left() + 1.0, r.center().y - 6.0), pos2(r.left() + 1.0, r.center().y + 6.0)]
    };
    painter.add(egui::Shape::convex_polygon(arrow, bg, Stroke::NONE));
    resp
}

/// A drag on a row begins only once the pointer, held down on it, has moved
/// a few pixels: a plain click still selects the channel. (The row must
/// sense drags: egui drops a click-only press once it moves that far.)
fn drag_began(ui: &Ui, resp: &Response) -> bool {
    resp.dragged()
        && ui.input(|i| match (i.pointer.press_origin(), i.pointer.interact_pos()) {
            (Some(a), Some(b)) => a.distance(b) > 6.0,
            _ => false,
        })
}

/// A random id for a new server folder, in the range Discord's client uses.
pub(crate) fn new_folder_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    u64::from(std::collections::hash_map::RandomState::new().build_hasher().finish() as u32)
}

/// A drag near the top or bottom of a list scrolls it.
pub(super) fn drag_scroll(ui: &Ui, pos: egui::Pos2) {
    let clip = ui.clip_rect();
    let (top_edge, bottom_edge) = (clip.top() + 40.0, clip.bottom() - 30.0);
    if pos.y < top_edge {
        ui.scroll_with_delta(vec2(0.0, ((top_edge - pos.y) * 0.35).min(18.0)));
    } else if pos.y > bottom_edge {
        ui.scroll_with_delta(vec2(0.0, -((pos.y - bottom_edge) * 0.35).min(18.0)));
    }
}

/// The name of what's being dragged, following the pointer.
pub(super) fn drag_label(layer: &egui::Painter, t: &Theme, pos: egui::Pos2, label: String) {
    let g = layer.layout_no_wrap(label, bold_font(14.0), t.header_primary);
    let bubble = Rect::from_min_size(pos + vec2(14.0, 6.0), g.size() + vec2(16.0, 8.0));
    layer.rect(bubble, 6.0, t.bg_floating, Stroke::new(1.0_f32, t.border_subtle));
    layer.galley(bubble.min + vec2(8.0, 4.0), g, t.header_primary);
}

/// Red "N" mention badge in a list row (Discord's: no ring).
pub fn mention_badge(ui: &Ui, anchor: egui::Pos2, count: u32) {
    if count == 0 {
        return;
    }
    let text = if count > 99 { "99+".to_string() } else { count.to_string() };
    let galley = ui.painter().layout_no_wrap(text, bold_font(12.0), Color32::WHITE);
    let w = (galley.size().x + 8.0).max(16.0);
    let r = Rect::from_center_size(anchor, vec2(w, 16.0));
    // (In lists Discord's badge has no ring.)
    ui.painter().rect_filled(r, 8.0, BADGE_RED);
    ui.painter().galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

/// Where a server dragged on the rail can land.
#[derive(Clone, Copy)]
enum RailDrop {
    Server(Id),
    /// A closed folder: above it, into it, or below it.
    Folder(u64),
    /// An open folder's header: above the folder, or first inside it.
    FolderHeader(u64, Id),
}

/// The BetterFolders column's list rect and drop places, left in egui's
/// memory for the rail's drag (see `folder_bar`).
type ColumnDrops = (Rect, Vec<(Rect, RailDrop)>);

fn folder_bar_drops_id() -> egui::Id {
    egui::Id::new("better_folders_drops")
}

#[derive(Default)]
struct IconArgs<'a> {
    /// The server's (or DM's) id, which its pill goes by as it grows and shrinks.
    key: u64,
    /// As much of its row as shows while its folder opens or closes.
    cut: Option<f32>,
    /// Home: RustCord's logo (see `home_button.rs`).
    home: bool,
    selected: bool,
    unread: bool,
    mentions: u32,
    url: Option<String>,
    label: &'a str,
    /// Someone is in one of its voice channels (Discord's speaker badge).
    voice: bool,
    /// One of its events is on now (Discord's calendar badge; voice comes first).
    event: bool,
}

/// Discord's grey tile behind Favourites and icon-less servers (Home has its own, see `home_button.rs`).
fn rail_tile() -> Color32 {
    crate::style::rgba(150, 150, 160, 51)
}

/// Rail geometry uses the vertical list's coordinates. Swapping the axes
/// converts either way, keeping the same gaps, drop zones and folder bounds.
#[derive(Clone, Copy)]
struct RailAxis {
    horizontal: bool,
}

impl RailAxis {
    fn current() -> Self {
        Self { horizontal: super::ui_theme::current().horizontal() }
    }

    // The top panel lays out vertically too. Use the right edge of the
    // occupied space as the cursor, avoiding an extra child Ui per frame.
    fn cursor(self, ui: &Ui) -> egui::Pos2 {
        if self.horizontal { ui.min_rect().right_top() } else { ui.cursor().min }
    }

    fn allocate(self, ui: &mut Ui, size: egui::Vec2) -> (egui::Id, Rect) {
        if self.horizontal {
            let rect = Rect::from_min_size(self.cursor(ui), size.yx());
            (ui.advance_cursor_after_rect(rect), rect)
        } else {
            ui.allocate_space(size)
        }
    }

    fn scroll_area(self, ui: &mut Ui, list_h: f32) -> ScrollArea {
        // No drag-to-scroll (Discord's rail has none): a drag moves a server or folder.
        let scroll = if self.horizontal {
            ui.style_mut().always_scroll_the_only_direction = true;
            crate::ui::scroll::horizontal()
        } else {
            crate::ui::scroll::vertical()
        };
        scroll
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .max_height(list_h)
    }

    fn gap(self, ui: &mut Ui, length: f32) {
        if self.horizontal {
            ui.expand_to_include_rect(Rect::from_min_size(self.cursor(ui), vec2(length, 0.0)));
        } else {
            ui.add_space(length);
        }
    }

    fn vec(self, v: egui::Vec2) -> egui::Vec2 {
        if self.horizontal { v.yx() } else { v }
    }

    fn point(self, p: egui::Pos2) -> egui::Pos2 {
        self.vec(p.to_vec2()).to_pos2()
    }

    fn rect(self, r: Rect) -> Rect {
        Rect::from_min_max(self.point(r.min), self.point(r.max))
    }

    fn icon(self, row: Rect) -> Rect {
        let r = self.rect(row);
        self.rect(Rect::from_min_size(pos2(r.center().x - 20.0, r.top()), vec2(40.0, 40.0)))
    }

    /// The pill on the row's leading edge (left, or top across), centred
    /// on the icon and `h` long for a 40 px one.
    fn pill(self, row: Rect, icon: Rect, h: f32) -> Rect {
        let icon = self.rect(icon);
        let center = pos2(self.rect(row).left(), icon.center().y);
        self.rect(Rect::from_center_size(center, vec2(h.min(8.0), h * icon.height() / 40.0)))
    }

    fn folder(self, row: Rect, cursor: egui::Pos2, dock: Option<super::dock::Dock>) -> (Rect, Rect) {
        let mut span = self.rect(row);
        span.max.y = self.point(cursor).y;
        let x = span.center().x;
        let mut bg = Rect::from_min_max(pos2(x - 24.0, span.top() - 4.0), pos2(x + 24.0, span.bottom() - 4.0));
        if let Some(d) = dock {
            let half = 4.0 + 20.0 * d.scale(d.nearest(bg.y_range()));
            bg = Rect::from_min_max(pos2(x - half, d.map(bg.top())), pos2(x + half, d.map(bg.bottom())));
        }
        (self.rect(span), self.rect(bg))
    }
}

/// Room for a rail row `size` big, answering the pointer where the row is
/// drawn: where the list lays it out, or where the macOS theme's Dock has
/// moved it (so what's under the pointer is what a click picks).
fn rail_row(ui: &mut Ui, size: egui::Vec2, sense: Sense) -> (Rect, Response) {
    let axis = RailAxis::current();
    let (id, rect) = axis.allocate(ui, size);
    let hit = super::dock::Dock::current(ui.ctx()).map_or(rect, |d| d.row(rect));
    (rect, ui.interact(hit, id, sense))
}

/// Discord's white pill at the rail's left edge (top edge, along the top)
/// beside an icon: `h` tall
/// for a 40 px icon (selected 40, hovered 20, unread 8, else none), taller
/// with an icon the Dock has grown. `key`: whose it is, to grow from its last height.
fn rail_pill(ui: &Ui, t: &Theme, key: impl std::hash::Hash, row: Rect, icon: Rect, h: f32) {
    let h = super::motion::glide(ui.ctx(), egui::Id::new(("rail_pill", key)), h, 0.15);
    if h <= 0.0 {
        return;
    }
    ui.painter().rect_filled(RailAxis::current().pill(row, icon, h), 4.0, t.header_primary);
}

/// A server's picture at `icon`. Grown by the Dock it is the bigger picture
/// Discord's CDN has, once loaded (the 40 px one until then), so it stays sharp.
/// An animated one moves while `playing`: pointed at, as on Discord.
fn paint_rail_picture(ui: &Ui, icon: Rect, url: &str, playing: bool) -> bool {
    let playing = playing && super::animating();
    if icon.width() > 40.5 {
        let big = super::cdn_size(40.0 * super::dock::MAX * ui.ctx().pixels_per_point());
        if super::paint_squircle_image(ui, icon, &super::anim_if(&super::sized(url, big), playing)) {
            return true;
        }
    }
    super::paint_squircle_image(ui, icon, &super::anim_if(url, playing))
}

/// The red count in a server icon's bottom-right corner (Discord: 16 px tall,
/// flush with the corner, growing left), ringed in the rail's colour.
fn rail_badge(ui: &Ui, t: &Theme, icon: Rect, count: u32) {
    if count == 0 {
        return;
    }
    let text = if count > 99 { "99+".to_string() } else { count.to_string() };
    let galley = ui.painter().layout_no_wrap(text, bold_font(12.0), Color32::WHITE);
    let w = (galley.size().x + 8.0).max(16.0);
    let r = Rect::from_min_max(pos2(icon.right() - w, icon.bottom() - 16.0), icon.right_bottom());
    let ring = super::theme_surface_color(ui.ctx(), r.center(), super::surface::FRAME, t, t.bg_tertiary);
    ui.painter().rect_filled(r.expand(3.0), 11.0, ring);
    ui.painter().rect_filled(r, 8.0, BADGE_RED);
    ui.painter().galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

/// Discord's calendar for an event that is on, in white.
const EVENT_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none"><path fill="#fff" fill-rule="evenodd" clip-rule="evenodd" d="M7 1a1 1 0 0 1 1 1v.75c0 .14.11.25.25.25h7.5c.14 0 .25-.11.25-.25V2a1 1 0 1 1 2 0v.75c0 .14.11.25.25.25H19a3 3 0 0 1 3 3 1 1 0 0 1-1 1H3a1 1 0 0 1-1-1 3 3 0 0 1 3-3h.75c.14 0 .25-.11.25-.25V2a1 1 0 0 1 1-1ZM2 10a1 1 0 0 1 1-1h18a1 1 0 0 1 1 1v9a3 3 0 0 1-3 3H5a3 3 0 0 1-3-3v-9Zm3.5 2a.5.5 0 0 0-.5.5v3c0 .28.22.5.5.5h3a.5.5 0 0 0 .5-.5v-3a.5.5 0 0 0-.5-.5h-3Z"/></svg>"##;

/// Discord's mention-badge red (--status-danger in the refresh).
const BADGE_RED: Color32 = Color32::from_rgb(210, 45, 57);

/// Whether a rail row is drawn: only those in view, and the five or so just
/// above and below it, so their pictures have loaded before they scroll in.
/// (A long rail has well over a hundred rows, drawn again every frame; the
/// rest still take their place and answer the pointer.)
fn rail_row_shown(ui: &Ui, rect: Rect) -> bool {
    ui.clip_rect().expand2(RailAxis::current().vec(vec2(0.0, 240.0))).intersects(rect)
}

/// A server (or Home / Favourites) in the rail: Discord's 40 px squircle,
/// flush with the row's top, 8 px to the next one.
fn server_icon(ui: &mut Ui, t: &Theme, a: IconArgs) -> Response {
    let (rect, resp) = rail_row(ui, vec2(72.0, a.cut.unwrap_or(48.0)), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !rail_row_shown(ui, rect) {
        return resp;
    }
    let everything = ui.clip_rect();
    if a.cut.is_some() {
        ui.set_clip_rect(everything.intersect(rect));
    }
    let rest = RailAxis::current().icon(rect);
    // The macOS theme's Dock grows and moves it (see dock.rs).
    let icon_rect = super::dock::Dock::current(ui.ctx()).map_or(rest, |d| d.icon(rest));
    // (Pressed, the icon shrinks; its selection pill stays.)
    super::press::target(resp.id, icon_rect);
    let hot = a.selected || resp.hovered();
    let drawn = a.url.as_deref().is_some_and(|url| paint_rail_picture(ui, icon_rect, url, resp.hovered()));
    if !drawn {
        super::dock::scaled(ui, rest, icon_rect, |ui| {
            if a.home {
                super::home_button::paint(ui, t, rest, icon_rect.width() / rest.width(), hot);
                return;
            }
            super::fill_squircle(ui.painter(), rest, if hot { t.accent } else { rail_tile() });
            let color = if hot { Color32::WHITE } else { t.text_normal };
            if a.url.is_some() {
                // Still loading: just the tile.
            } else {
                // Icon-font glyphs (private use area) for things like Favourites.
                let is_glyph = a.label.chars().next().is_some_and(|c| ('\u{E000}'..='\u{F8FF}').contains(&c));
                // A server's letters get smaller the more there are (Discord's
                // guild bar: 18, 18, 16, 16, 14, 12, then 10 px), cut off at the tile.
                const SIZES: [f32; 7] = [18.0, 18.0, 16.0, 16.0, 14.0, 12.0, 10.0];
                let font = if is_glyph { icon_font(20.0) } else { crate::style::medium(SIZES[a.label.chars().count().clamp(1, SIZES.len()) - 1]) };
                ui.painter().with_clip_rect(rest).text(rest.center(), Align2::CENTER_CENTER, a.label, font, color);
            }
        });
    }
    let pill = if a.selected {
        40.0
    } else if resp.hovered() {
        20.0
    } else if a.unread {
        8.0
    } else {
        0.0
    };
    rail_pill(ui, t, a.key, rect, icon_rect, pill);
    rail_badge(ui, t, icon_rect, a.mentions);
    if a.voice || a.event {
        // 16 px dark circle in the top-right corner, cut out of the icon.
        let c = pos2(icon_rect.right() - 8.0, icon_rect.top() + 8.0);
        let ring = super::theme_surface_color(ui.ctx(), c, super::surface::FRAME, t, t.bg_tertiary);
        ui.painter().circle_filled(c, 10.0, ring);
        ui.painter().circle_filled(c, 8.0, Color32::from_rgb(28, 27, 29));
        if a.voice {
            ui.painter().text(c, Align2::CENTER_CENTER, icon::VOICE, icon_font(11.0), Color32::WHITE);
        } else {
            egui::Image::new(egui::ImageSource::Bytes { uri: "bytes://rail-event.svg".into(), bytes: EVENT_SVG.as_bytes().into() })
                .fit_to_exact_size(vec2(12.0, 12.0))
                .paint_at(ui, Rect::from_center_size(c, vec2(12.0, 12.0)));
        }
    }
    ui.set_clip_rect(everything);
    resp
}

/// One of the round buttons under the servers ("Add a Server", "Discover"):
/// Discord's --background-mod-subtle tile, brand-coloured on hover or while
/// `on` (its page is open, with a full-height pill), a 20 px icon.
fn rail_button(ui: &mut Ui, t: &Theme, svg: &'static [u8], key: &str, on: bool) -> Response {
    let (rect, resp) = rail_row(ui, vec2(72.0, 48.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let tile = RailAxis::current().icon(rect);
    let drawn = super::dock::Dock::current(ui.ctx()).map_or(tile, |d| d.icon(tile));
    super::press::target(resp.id, drawn);
    let fill = if on || resp.hovered() { t.accent } else { crate::style::rgba(151, 151, 159, 31) };
    // (Made at the size the Dock shows it, so it's sharp there too.)
    let made = vec2(20.0, 20.0) * super::dock::sharp_step(drawn.width() / tile.width());
    super::dock::scaled(ui, tile, drawn, |ui| {
        super::fill_squircle(ui.painter(), tile, fill);
        // (Discord keeps the icon's colour on hover; only the tile changes.)
        egui::Image::new(super::add_server::tinted_svg(key, svg, t.text_normal)).fit_to_exact_size(made).paint_at(ui, Rect::from_center_size(tile.center(), vec2(20.0, 20.0)));
    });
    rail_pill(ui, t, key, rect, drawn, if on { 40.0 } else if resp.hovered() { 20.0 } else { 0.0 });
    resp
}

/// What a closed folder's tile shows: up to four mini server icons, or an icon of your own
/// (`own`, see `folder_icon.rs`), or (`plain`) only a folder.
struct FolderFace<'a> {
    color: Color32,
    icons: Vec<(Option<String>, String)>,
    own: Option<&'a str>,
    plain: bool,
}

/// Collapsed folder: a tinted tile with its face.
fn folder_tile(ui: &mut Ui, t: &Theme, folder: u64, face: &FolderFace, unread: bool, mentions: u32) -> Response {
    let (rect, resp) = rail_row(ui, vec2(72.0, 48.0), Sense::click_and_drag());
    if !rail_row_shown(ui, rect) {
        return resp;
    }
    let tile = RailAxis::current().icon(rect);
    let drawn = super::dock::Dock::current(ui.ctx()).map_or(tile, |d| d.icon(tile));
    super::press::target(resp.id, drawn);
    folder_face(ui, t, tile, drawn, face);
    let pill = if resp.hovered() {
        20.0
    } else if unread {
        8.0
    } else {
        0.0
    };
    rail_pill(ui, t, folder, rect, drawn, pill);
    rail_badge(ui, t, drawn, mentions);
    resp
}

/// The closed folder's tile itself, at `tile` (and as big as `drawn` with the Dock).
fn folder_face(ui: &mut Ui, t: &Theme, tile: Rect, drawn: Rect, face: &FolderFace) {
    let FolderFace { color, icons, own, plain } = face;
    let (color, plain) = (*color, *plain);
    let mini_px = super::cdn_size(15.0 * ui.ctx().pixels_per_point());
    super::dock::scaled(ui, tile, drawn, |ui| {
        super::fill_squircle(ui.painter(), tile, color.gamma_multiply(0.4));
        if let Some(own) = own {
            if !super::folder_icon::paint(ui, tile, own) {
                super::folder_icon::stand_in(ui, tile, color);
            }
        } else if plain {
            ui.painter().text(tile.center(), Align2::CENTER_CENTER, icon::FOLDER, icon_font(22.0), color);
        }
        for (i, (url, label)) in icons.iter().take(if plain { 0 } else { 4 }).enumerate() {
            let (cx, cy) = ((i % 2) as f32, (i / 2) as f32);
            let r = Rect::from_min_size(tile.min + vec2(4.0 + cx * 17.0, 4.0 + cy * 17.0), vec2(15.0, 15.0));
            match url {
                // (On whole pixels, like the full-size icons: sharp after any scroll.)
                Some(u) => egui::Image::new(super::sized(u, mini_px)).texture_options(super::SMOOTH).rounding(7.5).paint_at(ui, ui.painter().round_rect_to_pixels(r)),
                None => {
                    ui.painter().circle_filled(r.center(), 7.5, t.bg_primary);
                    let c: String = label.chars().take(1).collect();
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, c, FontId::proportional(9.0), t.header_primary);
                }
            }
        }
    });
}

/// What a channel row's hover buttons asked for.
#[derive(Default)]
struct RowExtras {
    /// Hidden from @everyone: a lock on the #.
    private: bool,
    /// A voice channel you can see but not join: Discord's padlock in place
    /// of the speaker, and a "not allowed" pointer.
    no_entry: bool,
    can_invite: bool,
    can_edit: bool,
    /// A voice channel whose chat you can open without joining the call.
    can_chat: bool,
    /// A voice channel with a user limit: (people in it, the limit).
    users: Option<(usize, u32)>,
    /// Room kept after the name for Rencord marks (BetterNsfwTag's badge,
    /// TypingIndicator's dots).
    marks_w: f32,
    /// When the call going on in a voice channel began (Unix seconds):
    /// Discord's green speaker, and the time since then.
    since: Option<u64>,
    fold: Option<Fold>,
    /// A forum's posts since you last looked at it.
    news: ForumNews,
    /// See [`RowRight::tail`].
    tail: f32,
}

/// The threads listed under a channel (a forum's posts). Its icon turns into
/// an arrow when pointed at, and a click there folds them away.
#[derive(Clone, Copy)]
pub(super) struct Fold {
    /// How far they are out: 1 all, 0 none.
    out: f32,
    /// How many are folded away, and whether there is something new in them.
    hidden: usize,
    unread: bool,
}

/// Room Rencord's marks take after a channel's name.
const NSFW_TAG_W: f32 = 40.0;
const TYPING_DOTS_W: f32 = 22.0;

/// What sits at a channel row's right end, besides a mention badge.
#[derive(Clone, Copy, Default)]
pub(super) struct RowRight {
    id: Option<egui::Id>,
    /// How many hover buttons (chat, invite, edit) the caller draws while the row
    /// is hovered or selected; they replace the badge and the user count.
    buttons: u8,
    /// A voice channel's "people / limit" pill.
    users: Option<(usize, u32)>,
    /// Room kept after the name for Rencord marks.
    marks_w: f32,
    /// See [`RowExtras::since`].
    since: Option<u64>,
    fold: Option<Fold>,
    news: ForumNews,
    /// Room at the very end for what always stays there: a voice channel's
    /// region pill, which must not slip away as the pointer comes for it.
    tail: f32,
}

impl RowRight {
    /// The hover buttons show. (In the open channel they stay, unless it has a
    /// call's time to show.)
    fn show_buttons(&self, selected: bool, hovered: bool) -> bool {
        self.buttons > 0 && (hovered || selected && self.since.is_none())
    }
}

/// One of a row's hover buttons has the keyboard.
fn button_focused(ui: &Ui, row: egui::Id) -> bool {
    ui.memory(|m| m.focused().is_some_and(|f| (0..3).any(|i| f == row.with(("chan_btn", i)))))
}

struct RowOut {
    resp: Response,
    invite: bool,
    edit: bool,
    chat: bool,
    /// Its threads fold away, or out again.
    fold: bool,
    /// Where the marks go: after the name, before the mention badge, the
    /// user count or the hover buttons.
    marks: Rect,
}

fn channel_row_ex(ui: &mut Ui, id: egui::Id, t: &Theme, selected: bool, unread: bool, muted: bool, mentions: u32, icon_text: &str, name: &str, ex: RowExtras) -> RowOut {
    // Private channels get Discord's locked icon (# / speaker with a padlock).
    let icon_text = if ex.no_entry {
        icon::LOCK
    } else if ex.private {
        super::locked_icon(icon_text)
    } else {
        icon_text
    };
    let buttons = ex.can_edit as u8 + ex.can_invite as u8 + ex.can_chat as u8;
    let right = RowRight { id: Some(id), buttons, users: ex.users, marks_w: ex.marks_w, since: ex.since, fold: ex.fold, news: ex.news, tail: ex.tail };
    let (mut resp, marks, fold) = channel_row(ui, t, selected, unread, muted, mentions, icon_text, name, right);
    if ex.no_entry {
        resp = resp.on_hover_cursor(egui::CursorIcon::NotAllowed);
    }
    let r = resp.rect;
    let inner = Rect::from_min_max(pos2(r.left() + 8.0, r.top() + 1.0), pos2(r.right() - 8.0, r.bottom() - 1.0));
    let (mut invite, mut edit, mut chat) = (false, false, false);
    let hovered = eframe::pointer_over(ui, r);
    if right.show_buttons(selected, hovered || button_focused(ui, resp.id)) {
        // Discord: 16 px icons, the gear 8 px in from the right, 4 px apart.
        let mut x = inner.right() - right.tail - 16.0;
        for (glyph, tip, which, shown, pressed) in [
            (icon::SETTINGS, "Edit Channel", 1, ex.can_edit, &mut edit),
            (icon::INVITE, "Create Invite", 0, ex.can_invite, &mut invite),
            (icon::CHAT, "Open Chat", 2, ex.can_chat, &mut chat),
        ] {
            if !shown {
                continue;
            }
            let b = Rect::from_center_size(pos2(x, inner.center().y), vec2(18.0, 18.0));
            x -= 20.0;
            let br = ui.interact(b, resp.id.with(("chan_btn", which)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let c = if br.hovered() || selected { t.header_primary } else { t.interactive_normal };
            ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, icon_font(16.0), c);
            *pressed = br.on_hover_text(crate::i18n::tr(tip)).clicked();
        }
    }
    RowOut { resp, invite, edit, chat, fold, marks }
}

/// A channel link. `right`: what its right end shows; the name is cut with
/// "…" before it, like Discord's. Also gives where Rencord marks go: after
/// the name, before the badge, the user count or the hover buttons; and
/// whether its threads are to fold away, or out again.
pub(super) fn channel_row(ui: &mut Ui, t: &Theme, selected: bool, unread: bool, muted: bool, mentions: u32, icon_text: &str, name: &str, right: RowRight) -> (Response, Rect, bool) {
    let (rect, resp) = sidebar_slot(ui, right.id.unwrap_or_else(|| ui.next_auto_id()), super::dense(34.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    super::a11y(&resp, egui::WidgetType::Button, name);
    let inner = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 1.0), pos2(rect.right() - 8.0, rect.bottom() - 1.0));
    let icon_at = Rect::from_center_size(pos2(inner.left() + 18.0, inner.center().y), vec2(20.0, 20.0));
    let arrow = right.fold.map(|fold| {
        let r = ui.interact(icon_at.expand2(vec2(5.0, 6.0)), resp.id.with("fold"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let label = crate::i18n::tr(if fold.out > 0.5 { "Collapse" } else { "Expand" });
        super::a11y(&r, egui::WidgetType::CollapsingHeader, label);
        (fold, r.on_hover_text(label))
    });
    let hovered = resp.hovered() || arrow.as_ref().is_some_and(|(_, r)| r.hovered());
    let bg = if selected {
        t.bg_selected
    } else if hovered {
        t.bg_hover
    } else {
        Color32::TRANSPARENT
    };
    // Discord's channel link: 32 px tall, 8 px corners, a 20 px icon 8 px in,
    // the name at 36 px in 16 px medium, all in --channels-default.
    ui.painter().rect_filled(inner, 8.0, bg);
    let fg = if selected {
        t.interactive_active
    } else if muted {
        t.interactive_muted
    } else if unread {
        t.header_primary
    } else if hovered {
        t.interactive_hover
    } else {
        t.channel_default
    };
    let icon_c = if right.since.is_some() {
        text_positive(t)
    } else if selected || unread || hovered {
        fg
    } else if muted {
        t.interactive_muted
    } else {
        t.channel_default
    };
    let painter = ui.painter_at(inner.shrink2(vec2(0.0, 0.0)));
    let turned = arrow.as_ref().map_or(0.0, |(_, r)| super::motion::follow(ui.ctx(), r.id.with("arrow"), r.hovered() || r.has_focus(), 0.15));
    if let Some((fold, _)) = arrow.as_ref().filter(|_| turned > 0.0) {
        // The icon shrinks away while the arrow grows in its place: it points
        // down at the threads, and aside while they are folded away.
        if turned < 1.0 {
            paint_icon_turned(&painter, icon_at.center(), icon_text, 1.0 - 0.4 * turned, 0.0, icon_c.gamma_multiply(1.0 - turned));
        }
        paint_icon_turned(&painter, icon_at.center(), icon::CHEVRON_SMALL_RIGHT, 0.6 + 0.4 * turned, fold.out, t.interactive_hover.gamma_multiply(turned));
    } else if icon_text.chars().next().is_some_and(super::is_icon_char) {
        super::paint_icon(&painter, icon_at, icon_text, icon_c);
    } else {
        painter.text(pos2(inner.left() + 10.0, inner.center().y), Align2::LEFT_CENTER, icon_text, FontId::proportional(16.0), icon_c);
    }
    let font = if unread && !muted {
        bold_font(16.0)
    } else {
        crate::style::medium(16.0)
    };
    let show_buttons = right.show_buttons(selected, eframe::pointer_over(ui, rect) || button_focused(ui, resp.id));
    let mentions = if show_buttons { 0 } else { mentions };
    // Discord shows the user count only where nothing else sits.
    let users = right.users.filter(|_| !show_buttons && mentions == 0 && !selected).map(|(n, limit)| UserLimitPill::new(ui, t, n, limit));
    let clock = right.since.filter(|_| !show_buttons && mentions == 0 && users.is_none()).map(|since| call_clock(ui, t, since));
    // Discord's "3 New" for a forum, or in grey how many of its posts go on.
    let count = |n: u32| if n < 1000 { n.to_string() } else { format!("{}k+", (n / 1000).min(9)) };
    let news = match right.news {
        _ if show_buttons || mentions > 0 || muted => None,
        ForumNews { new: n @ 1.., .. } => Some((crate::i18n::trf("{count} New", &[("count", &count(n))]).to_uppercase(), t.brand_shade(t.controls.brand_text))),
        ForumNews { active: n @ 1.., .. } => Some((count(n), t.text_muted)),
        _ => None,
    };
    let news = news.map(|(text, color)| ui.painter().layout_no_wrap(text, bold_font(12.0), color));
    // How many threads are folded away, brighter with something new in them.
    let away = right.fold.filter(|f| f.hidden > 0 && !show_buttons && mentions == 0 && news.is_none()).map(|f| {
        let color = if f.unread { t.header_primary } else { t.channel_default };
        ui.painter().layout_no_wrap(f.hidden.to_string(), crate::style::medium(12.0), color)
    });
    let reserve = if show_buttons {
        right.buttons as f32 * 20.0 + 9.0
    } else if mentions > 0 {
        30.0
    } else if let Some(p) = &users {
        p.width() + 12.0
    } else if let Some(c) = &clock {
        c.size().x + 28.0
    } else if let Some(n) = &news {
        n.size().x + 12.0
    } else if let Some(n) = &away {
        n.size().x + 24.0
    } else {
        4.0
    };
    let name_x = inner.left() + 36.0;
    let end = inner.right() - right.tail;
    let marks = Rect::from_min_max(pos2(end - reserve - right.marks_w, inner.top()), pos2(end - reserve, inner.bottom()));
    let max_x = marks.left();
    let name = super::elide_text_emoji(ui, name, &font, max_x - name_x);
    super::paint_text_emoji(ui, &painter.with_clip_rect(inner.with_max_x(max_x)), pos2(name_x, inner.center().y), &name, font, fg);
    if unread && !selected && !muted {
        ui.painter()
            .rect_filled(Rect::from_center_size(pos2(rect.left(), rect.center().y), vec2(8.0, 8.0)), 4.0, t.header_primary);
    }
    mention_badge(ui, pos2(end - 16.0, inner.center().y), mentions);
    if let Some(p) = users {
        p.paint(ui.painter(), t, pos2(end - 8.0, inner.center().y));
    }
    for n in [clock, news].into_iter().flatten() {
        ui.painter().galley(pos2(end - 8.0 - n.size().x, inner.center().y - n.size().y / 2.0), n, Color32::PLACEHOLDER);
    }
    if let Some(n) = away {
        let size = vec2(n.size().x + 12.0, 16.0);
        let pill = Rect::from_min_size(pos2(end - 8.0 - size.x, inner.center().y - size.y / 2.0), size);
        ui.painter().rect_filled(pill, 8.0, t.bg_hover);
        ui.painter().galley(pill.center() - n.size() / 2.0, n, Color32::PLACEHOLDER);
    }
    (resp, marks, arrow.is_some_and(|(_, r)| r.clicked()))
}

/// A 20 px icon at `center`, `scale` times its size and `quarter` turns of
/// 90° clockwise. (Laid out at 20 px and then changed, so that no other
/// sizes are added to the font atlas.)
pub(super) fn paint_icon_turned(painter: &egui::Painter, center: egui::Pos2, glyph: &str, scale: f32, quarter: f32, color: Color32) {
    let galley = painter.layout_no_wrap(glyph.to_owned(), icon_font(20.0), color);
    let angle = quarter * std::f32::consts::FRAC_PI_2;
    // (Text turns around its top left corner.)
    let corner = center - egui::emath::Rot2::from_angle(angle) * (galley.size() / 2.0);
    let mut shape = egui::Shape::from(egui::epaint::TextShape::new(corner, galley, color).with_angle(angle));
    shape.transform(egui::emath::TSTransform::new(center.to_vec2() * (1.0 - scale), scale));
    painter.add(shape);
}

/// How long the call that began `since` (Unix seconds) has been going on, as
/// Discord shows it on a voice channel, whether you are in it or not. It
/// counts every second, but only every 15 behind other windows or with
/// reduced motion, like Discord's.
fn call_clock(ui: &Ui, t: &Theme, since: u64) -> std::sync::Arc<egui::Galley> {
    let now = crate::app::now_ms();
    let every = if ui.input(|i| i.focused) && super::motion::enabled() { 1000 } else { 15_000 };
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(every - now % every + 5));
    let time = super::call::elapsed(std::time::Duration::from_secs((now / 1000).saturating_sub(since)));
    ui.painter().layout_no_wrap(time, FontId::monospace(12.0), text_positive(t))
}

/// Discord's `--text-feedback-positive` (the speaker of a voice channel with
/// a call going on): #7dcc94 in the dark themes, #01703b in the light one.
fn text_positive(t: &Theme) -> Color32 {
    if t.light {
        Color32::from_rgb(0x01, 0x70, 0x3b)
    } else {
        Color32::from_rgb(0x7d, 0xcc, 0x94)
    }
}

/// Discord's user-limit pill on a voice channel: the number of people in it,
/// then the limit on a darker tab with a slanted left edge, both two digits
/// at least ("02 / 05").
struct UserLimitPill {
    users: std::sync::Arc<egui::Galley>,
    limit: std::sync::Arc<egui::Galley>,
    users_w: f32,
    limit_w: f32,
}

impl UserLimitPill {
    fn new(ui: &Ui, t: &Theme, users: usize, limit: u32) -> Self {
        let text = |n: String| ui.painter().layout_no_wrap(n, crate::style::medium(12.0), super::badges::subtle(t));
        let (users, limit) = (text(format!("{users:02}")), text(format!("{limit:02}")));
        // 28 and 20 px wide, growing for three digits (4 px padding each side
        // on the count, 2 and 4 on the limit).
        let users_w = (users.size().x + 8.0).max(28.0);
        let limit_w = (limit.size().x + 6.0).max(20.0);
        Self { users, limit, users_w, limit_w }
    }

    /// Its width, 1 px border included.
    fn width(&self) -> f32 {
        self.users_w + self.limit_w + 2.0
    }

    /// Paints it with its right edge's middle at `right`.
    fn paint(self, p: &egui::Painter, t: &Theme, right: egui::Pos2) {
        let outer = Rect::from_min_max(pos2(right.x - self.width(), right.y - 10.0), pos2(right.x, right.y + 10.0));
        let inner = outer.shrink(1.0);
        let split = inner.left() + self.users_w;
        p.rect_filled(outer, 10.0, t.bg_secondary_alt);
        p.rect_filled(inner.with_min_x(split), egui::Rounding { ne: 9.0, se: 9.0, ..egui::Rounding::ZERO }, t.controls.active);
        let slant = vec![pos2(split, inner.top()), pos2(split, inner.bottom()), pos2(split - 6.0, inner.bottom())];
        p.add(egui::Shape::convex_polygon(slant, t.controls.active, Stroke::NONE));
        p.rect_stroke(outer.shrink(0.5), 10.0, Stroke::new(1.0_f32, t.controls.active));
        let users_c = pos2(inner.left() + self.users_w / 2.0, inner.center().y);
        let limit_c = pos2(split + 2.0 + (self.limit_w - 6.0) / 2.0, inner.center().y);
        p.galley(users_c - self.users.size() / 2.0, self.users, Color32::PLACEHOLDER);
        p.galley(limit_c - self.limit.size() / 2.0, self.limit, Color32::PLACEHOLDER);
    }
}

/// A thread under its channel: Discord's "spine" down the left with a branch
/// into the row, the name in the channel font. `last`: the spine ends here.
/// `height`: how much of the row shows, from its top, while it folds away.
fn thread_row(ui: &mut Ui, id: egui::Id, t: &Theme, selected: bool, unread: bool, muted: bool, mentions: u32, name: &str, last: bool, height: f32) -> Response {
    let (shown, resp) = sidebar_slot(ui, id, height, Sense::click());
    let rect = shown.with_max_y(shown.top() + super::dense(34.0));
    let clip = ui.clip_rect();
    if height < rect.height() {
        ui.set_clip_rect(clip.intersect(shown));
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    super::a11y(&resp, egui::WidgetType::Button, name);
    let inner = Rect::from_min_max(pos2(rect.left() + 36.0, rect.top() + 1.0), pos2(rect.right() - 8.0, rect.bottom() - 1.0));
    let hovered = resp.hovered();
    if selected || hovered {
        ui.painter().rect_filled(inner, 8.0, if selected { t.bg_selected } else { t.bg_hover });
    }
    super::spine::thread(ui, rect, last, t.interactive_muted);
    let fg = if selected {
        t.interactive_active
    } else if muted {
        t.interactive_muted
    } else if unread {
        t.header_primary
    } else if hovered {
        t.interactive_hover
    } else {
        t.channel_default
    };
    let font = if unread && !muted { bold_font(16.0) } else { crate::style::medium(16.0) };
    let name_x = inner.left() + 8.0;
    let max_x = inner.right() - if mentions > 0 { 30.0 } else { 4.0 };
    let name = super::elide_text_emoji(ui, name, &font, max_x - name_x);
    super::paint_text_emoji(ui, &ui.painter_at(inner.with_max_x(max_x)), pos2(name_x, inner.center().y), &name, font, fg);
    if unread && !selected && !muted {
        ui.painter().rect_filled(Rect::from_center_size(pos2(rect.left(), rect.center().y), vec2(8.0, 8.0)), 4.0, t.header_primary);
    }
    mention_badge(ui, pos2(inner.right() - 16.0, inner.center().y), mentions);
    ui.set_clip_rect(clip);
    resp
}

/// Extra height above and below the scroll viewport whose rows are still
/// drawn, so a frame of scrolling has its neighbours ready.
const CHANNEL_ROW_OVERSCAN: f32 = 120.0;

/// Where a server's list keeps the channel it last showed as open.
fn selection_key(guild: Id) -> egui::Id {
    egui::Id::new(("sidebar_selection", guild))
}

/// The channels that were open when the lists' places were saved: one opened
/// since then is gone to, instead of the saved place.
pub fn keep_selections(ctx: &egui::Context, last_channel: &std::collections::HashMap<Option<Id>, Id>) {
    ctx.data_mut(|d| {
        for (guild, channel) in last_channel {
            if let Some(guild) = guild {
                d.insert_temp(selection_key(*guild), *channel);
            }
        }
    });
}

// In egui 0.29 a child Ui's automatic ids still depend on how many
// siblings came before it. Give the actual widgets persistent ids.
fn sidebar_slot(ui: &mut Ui, id: egui::Id, height: f32, sense: Sense) -> (Rect, Response) {
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    (rect, ui.interact(rect, id, sense))
}

/// A header of the channel list that doesn't fold: 16 px above a 24 px row
/// with its name.
fn plain_header(ui: &mut Ui, id: egui::Id, t: &Theme, name: &str) {
    ui.add_space(16.0);
    let (r, _) = sidebar_slot(ui, id, 24.0, Sense::hover());
    let font = crate::style::medium(14.0);
    let name = super::elide_text_emoji(ui, name, &font, r.width() - 52.0);
    super::paint_text_emoji(ui, ui.painter(), pos2(r.left() + 16.0, r.center().y), &name, font, t.channel_default);
}

#[derive(Default)]
struct ChannelLayout {
    height: f32,
    unread: bool,
    mentions: u32,
    detail: bool,
    avatars: bool,
}

/// The line above the voice channels you didn't pick, with the room under it.
const VOICE_PART_LINE: f32 = 9.0;

fn channel_layout(store: &Store, row: &ChannelRow, base: Option<u64>, selected: bool, folded: bool, hide_names: bool, in_call: bool) -> ChannelLayout {
    let height = |height: f32| ChannelLayout { height, ..Default::default() };
    let (id, kind) = match *row {
        ChannelRow::Category { .. } | ChannelRow::Pinned | ChannelRow::Suggested | ChannelRow::VoiceCategory { .. } => return height(16.0 + 24.0),
        // The line, then "Active Now", or a gap when no category's name follows.
        ChannelRow::VoicePart { all: false, .. } => return height(VOICE_PART_LINE + 16.0 + 24.0),
        ChannelRow::VoicePart { all: true, bare } => return height(VOICE_PART_LINE + if bare { 16.0 } else { 0.0 }),
        ChannelRow::VoiceButton { .. } => return height(44.0),
        ChannelRow::Channel { id, kind, .. } => (id, Some(kind)),
        ChannelRow::Thread { id, .. } => (id, None),
    };
    let ch = store.channels.get(&id);
    let unread = ch.is_some_and(|c| store.row_unread_with(c, base));
    let mentions = store.mentions(id);
    let members = if kind.is_some_and(channel_kind::is_voice) { store.voice.get(&id).map_or(0, Vec::len) } else { 0 };
    // (In a folded category only what isn't muted with it stays.)
    if folded && !selected && mentions == 0 && members == 0 && !(unread && ch.is_some_and(|c| store.is_unread_with(c, base))) {
        return ChannelLayout::default();
    }
    let detail = match kind {
        Some(channel_kind::GUILD_STAGE_VOICE) => store.stage_instances.contains_key(&id),
        Some(channel_kind::GUILD_VOICE) => ch.is_some_and(|c| store.voice_status_of(c).is_some()
            || (in_call && base.and_then(|b| store.channel_perms_from(c, b)).is_some_and(|p| p & SET_VOICE_CHANNEL_STATUS != 0))),
        _ => false,
    };
    let avatars = members > 0 && (folded || hide_names);
    let lines = if avatars { 1 } else { members };
    let extra = if detail { super::dense(18.0) } else { 0.0 };
    let height = super::dense(34.0) + extra + lines as f32 * super::dense(32.0);
    ChannelLayout { height, unread, mentions, detail, avatars }
}

impl RustCord {
    /// Incoming friend requests for the badges: none while Rencord's
    /// NoPendingCount hides them.
    pub(super) fn pending_friend_badge(&self) -> u32 {
        use rencord::plugins::no_pending_count::{HIDE_FRIEND_REQUESTS, ID};
        if self.rencord.enabled(ID).is_some_and(|e| e.settings.bool(HIDE_FRIEND_REQUESTS)) {
            return 0;
        }
        self.store.incoming_requests() as u32
    }

    /// Message requests (spam left out) for the badges: none while
    /// Rencord's NoPendingCount hides them.
    pub(super) fn pending_message_request_badge(&self) -> u32 {
        use rencord::plugins::no_pending_count::{HIDE_MESSAGE_REQUESTS, ID};
        // (Nor is there one for a row you have hidden.)
        if !self.prefs.home_rows.requests || self.rencord.enabled(ID).is_some_and(|e| e.settings.bool(HIDE_MESSAGE_REQUESTS)) {
            return 0;
        }
        self.store.message_requests() as u32
    }

    /// Rencord's ServerListIndicators: the lines under Home.
    fn server_list_indicators(&self) -> Vec<String> {
        use rencord::plugins::vencord_ui::{indicators, SERVER_LIST_INDICATORS_ID};
        let Some(plugin) = self.rencord.enabled(SERVER_LIST_INDICATORS_ID) else { return Vec::new() };
        let (friends, servers) = indicators(&plugin.settings);
        let mut lines = Vec::new();
        if friends {
            let online = self.store.relationships.values().filter(|r| r.kind == 1 && self.store.status_of(r.id) != "offline").count();
            lines.push(crate::i18n::trf("{n} online", &[("n", &online)]));
        }
        if servers {
            lines.push(crate::i18n::trf("{n} servers", &[("n", &self.store.guilds.len())]));
        }
        lines
    }

    /// Whether this click on a voice channel joins it: always, unless
    /// Rencord's VoiceChatDoubleClick waits for a second one. It doesn't in
    /// the channel you're in (that only opens the call), nor for the keyboard
    /// or a screen reader, which have no double click.
    fn voice_click_joins(&self, row: &Response, channel: Id) -> bool {
        use rencord::plugins::voice_chat_double_click::{is_second, ID};
        if self.rencord.enabled(ID).is_none() || self.voice.as_ref().is_some_and(|v| v.channel == channel) || !row.clicked_by(egui::PointerButton::Primary) {
            return true;
        }
        let (clicked_at, now) = (egui::Id::new(("voice_click", channel.0)), row.ctx.input(|i| i.time));
        row.ctx.data_mut(|d| {
            let second = is_second(d.get_temp(clicked_at), now);
            if second {
                d.remove::<f64>(clicked_at);
            } else {
                d.insert_temp(clicked_at, now);
            }
            second
        })
    }

    /// Discord's Pending Applications folder, under Favourites: an hourglass
    /// tile that opens on the servers you applied to and aren't in (each
    /// once its name and icon have loaded; a denied one marked with a red
    /// ✕). The server clicked, if one was.
    fn pending_applications_folder(&mut self, ui: &mut Ui, t: &Theme, dock: Option<super::dock::Dock>) -> Option<Id> {
        let pending = self.store.pending_applications();
        if pending.is_empty() {
            return None;
        }
        let open = self.applications.open;
        let axis = RailAxis::current();
        let (rect, r) = rail_row(ui, vec2(72.0, 48.0), Sense::click());
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        let tile = axis.icon(rect);
        let drawn = dock.map_or(tile, |d| d.icon(tile));
        super::press::target(r.id, drawn);
        self.applications.folder = Some(drawn);
        let bg_idx = ui.painter().add(egui::Shape::Noop);
        super::dock::scaled(ui, tile, drawn, |ui| {
            // --background-mod-subtle, --background-mod-normal on hover.
            ui.painter().rect_filled(tile, 12.0, crate::style::rgba(151, 151, 159, if r.hovered() { 41 } else { 31 }));
            ui.painter().text(tile.center(), Align2::CENTER_CENTER, icon::HOURGLASS, icon_font(18.0), t.text_normal);
        });
        let selected = !open && self.current_guild.is_some_and(|g| pending.contains(&g));
        rail_pill(ui, t, "pending", rect, drawn, if selected { 40.0 } else if r.hovered() { 20.0 } else { 0.0 });
        if rail_tip(r, t, crate::i18n::tr("Pending Applications")).clicked() {
            self.applications.open = !open;
            self.applications.coachmark = None;
        }
        if !open {
            return None;
        }
        let mut clicked = None;
        let icon_px = super::cdn_size(40.0 * ui.ctx().pixels_per_point());
        for g in pending {
            // (Discord shows one once /users/@me/join-request-guilds has named it.)
            let Some(j) = self.store.join_request_guilds.get(&g) else { continue };
            let url = j.icon.as_ref().map(|h| {
                format!(
                    "https://cdn.discordapp.com/icons/{g}/{h}.{}?size={icon_px}",
                    discord::model::image_extension(h)
                )
            });
            let name = j.name.clone();
            let r = server_icon(ui, t, IconArgs { key: g.0, selected: self.current_guild == Some(g), url, label: &acronym(&name), ..Default::default() });
            if self.store.join_requests.get(&g).is_some_and(|q| q.status == "REJECTED") {
                // Discord's lower badge: a red ✕ in the icon's corner.
                let rest = axis.icon(r.rect);
                let icon_rect = dock.map_or(rest, |d| d.icon(rest));
                let c = pos2(icon_rect.right() - 8.0, icon_rect.bottom() - 8.0);
                let ring = super::theme_surface_color(ui.ctx(), c, super::surface::FRAME, t, t.bg_tertiary);
                ui.painter().circle_filled(c, 11.0, ring);
                ui.painter().circle_filled(c, 8.0, super::applications::RED_400);
                ui.painter().text(c, Align2::CENTER_CENTER, icon::X_SMALL, icon_font(12.0), Color32::WHITE);
            }
            let r = rail_tip(r, t, &name);
            if r.clicked() {
                clicked = Some(g);
            }
            if r.secondary_clicked() {
                self.applications.menu = Some((g, r.interact_pointer_pos().unwrap_or(r.rect.right_top()), ui.ctx().cumulative_pass_nr()));
            }
        }
        // The open folder's background, as the saved folders draw theirs.
        let (_, bg) = axis.folder(rect, axis.cursor(ui), dock);
        ui.painter().set(bg_idx, egui::Shape::rect_filled(bg, 16.0, crate::style::rgba(151, 151, 159, 31)));
        clicked
    }

    pub fn guild_bar(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        let mut clicked: Option<Option<Id>> = None;
        let mut toggle_folder: Option<u64> = None;
        let mut open_dm: Option<Id> = None;
        let mut add_server = false;
        let mut open_discover = false;
        let mut read_all = false;
        // A server icon right-clicked: Discord's server context menu.
        let mut guild_menu_at: Option<(Id, egui::Pos2)> = None;
        let mut folder_menu_at: Option<(u64, egui::Pos2)> = None;
        let mut dm_menu_at: Option<(Id, egui::Pos2)> = None;
        let mut favorites_menu_at: Option<egui::Pos2> = None;
        // Dragging a server to move it: each icon's place, for the drop.
        let mut drops: Vec<(Rect, RailDrop)> = Vec::new();
        // Each folder's rows and what it looks like there (its tile, or the open
        // folder's background), for dragging a folder.
        let mut spans: Vec<(Rect, Rect, u64)> = Vec::new();
        let mut drag_start: Option<RailDrag> = None;
        // No tooltips while a server or folder is being dragged.
        let dragging = self.rail_drag.is_some();
        // BetterFolders: with the column on, an open folder's servers move out
        // of the rail into it (`folder_bar`), unless told to keep them here.
        // The top rail keeps folders inline to preserve the extra chat width.
        let axis = RailAxis::current();
        let bf_column = !axis.horizontal && self
            .rencord
            .enabled(rencord::plugins::better_folders::ID)
            .is_some_and(|p| rencord::plugins::better_folders::shows_column(&p.settings));
        let bf_inline = !bf_column || self.rencord.enabled(rencord::plugins::better_folders::ID).is_some_and(|p| rencord::plugins::better_folders::keeps_icons(&p.settings));

        let rows = self.store.rail_rows();
        let indicators = self.server_list_indicators();

        // Like Discord's, the list ends 16 px under the user panel's top edge
        // (hidden behind it), so no icon shows beside or below the panel.
        let list_h = if axis.horizontal { super::GUILD_BAR } else { (ui.available_height() - self.lists_bottom_gap()).max(0.0) };
        // Icons that carry a mention badge (for Discord's red "NEW" pill when
        // one is scrolled out of view).
        let mut mention_rects: Vec<Rect> = Vec::new();
        // The macOS theme's Dock (or the Dock plugin's), for every row drawn
        // below (not while a server or folder is dragged: the drop marks
        // follow the layout).
        let rail = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), list_h));
        let docked = super::ui_theme::current().dock() || self.rencord.enabled(rencord::plugins::ui_plugins::DOCK_ID).is_some();
        let dock = super::dock::Dock::update(ui, rail, docked && !dragging);
        super::dock::Dock::set_current(ui.ctx(), dock);
        let scroll = axis.scroll_area(ui, list_h)
            .show(ui, |ui| {
                if axis.horizontal {
                    axis.gap(ui, 8.0);
                } else {
                    ui.spacing_mut().item_spacing.y = 0.0;
                }
                // Discord's rail starts flush under the title bar. Home's count is
                // incoming friend requests + message requests (DM pings get
                // their own icons below it).
                let home_badge = self.pending_friend_badge() + self.pending_message_request_badge();
                let home = server_icon(
                    ui,
                    &t,
                    IconArgs {
                        home: true,
                        selected: self.current_guild.is_none() && self.discover.is_none(),
                        mentions: home_badge,
                        ..Default::default()
                    },
                );
                if rail_tip(home, &t, crate::i18n::tr("Direct Messages")).clicked() {
                    clicked = Some(None);
                }
                // Rencord's ServerListIndicators, under Home (beside it, along the top).
                if !indicators.is_empty() {
                    let size = vec2(72.0, if axis.horizontal { 60.0 } else { 16.0 * indicators.len() as f32 });
                    let (rect, _) = rail_row(ui, size, Sense::hover());
                    let drawn = dock.map_or(rect, |d| d.icon(rect));
                    super::dock::scaled(ui, rect, drawn, |ui| {
                        let top = rect.center().y - 8.0 * (indicators.len() - 1) as f32;
                        for (i, line) in indicators.iter().enumerate() {
                            ui.painter().text(pos2(rect.center().x, top + 16.0 * i as f32), Align2::CENTER_CENTER, line, crate::style::medium(11.0), t.text_muted);
                        }
                    });
                    axis.gap(ui, 6.0);
                }
                // DMs with unread mentions, newest first, each with its count.
                for id in self.store.dm_list().iter().copied().filter(|c| self.store.mentions(*c) > 0) {
                    let Some(c) = self.store.channels.get(&id) else { continue };
                    let name = self.store.label(c);
                    let r = server_icon(
                        ui,
                        &t,
                        IconArgs {
                            key: id.0,
                            mentions: self.store.mentions(id),
                            url: if c.kind == channel_kind::GROUP_DM {
                                Some(super::group_dm_icon(ui.ctx(), c, 96))
                            } else {
                                c.recipients.first().map(|u| u.avatar_or_default(96))
                            },
                            label: &acronym(&name),
                            ..Default::default()
                        },
                    );
                    let r = rail_tip(r, &t, &name);
                    if r.clicked() {
                        open_dm = Some(id);
                    }
                    if r.secondary_clicked() {
                        dm_menu_at = Some((id, r.interact_pointer_pos().unwrap_or(r.rect.right_top())));
                    }
                }
                // Favourites server (your favourited channels), right under Home.
                if self.store.has_favorites_server() {
                    let favs: Vec<Id> = self.store.favorite_channels().iter().filter(|f| !f.category).map(|f| f.id).collect();
                    let fav = server_icon(
                        ui,
                        &t,
                        IconArgs {
                            key: crate::app::FAVORITES.0,
                            selected: self.current_guild == Some(crate::app::FAVORITES),
                            // (Favorites muted: only mentions show.)
                            unread: !self.store.favorites.muted && favs.iter().any(|c| self.store.is_unread(*c)),
                            mentions: favs.iter().map(|c| self.store.mentions(*c)).sum(),
                            label: icon::STAR,
                            ..Default::default()
                        },
                    );
                    let fav = rail_tip(fav, &t, crate::i18n::tr("Favourites"));
                    if fav.clicked() {
                        clicked = Some(Some(crate::app::FAVORITES));
                    }
                    if fav.secondary_clicked() {
                        favorites_menu_at = fav.interact_pointer_pos();
                    }
                }
                if let Some(g) = self.pending_applications_folder(ui, &t, dock) {
                    clicked = Some(Some(g));
                }
                if self.rencord.enabled(rencord::plugins::ui_plugins::READ_ALL_ID).is_some() {
                    // Rencord's ReadAllNotificationsButton (Vencord's): "Read All"
                    // under Home, in the separator's place, always there like Vencord's.
                    let (rect, resp) = rail_row(ui, vec2(72.0, if axis.horizontal { 56.0 } else { 22.0 }), Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Mark all servers as read");
                    let drawn = dock.map_or(rect, |d| d.icon(rect));
                    super::dock::scaled(ui, rect, drawn, |ui| {
                        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Read All", crate::style::medium(12.0), if resp.hovered() { t.header_primary } else { t.text_muted });
                    });
                    read_all |= resp.clicked();
                    axis.gap(ui, 4.0);
                } else {
                    // Separator: a 32 px hairline, then 9 px to the first server.
                    let (rect, _) = rail_row(ui, vec2(72.0, 9.0), Sense::hover());
                    let rect = axis.rect(rect);
                    let (y, half) = dock.map_or((rect.top() + 0.5, 16.0), |d| (d.map(rect.top() + 0.5), 16.0 * d.scale(rect.top())));
                    let ends = [pos2(rect.center().x - half, y), pos2(rect.center().x + half, y)];
                    ui.painter().line_segment(ends.map(|p| axis.point(p)), Stroke::new(1.0_f32, t.border_subtle));
                }

                // Icons at the size they're drawn (40 px squircles): sharp, like Discord's.
                let icon_px = super::cdn_size(40.0 * ui.ctx().pixels_per_point());
                let icon_for = |store: &Store, g: Id| {
                    store
                        .guilds
                        .get(&g)
                        .map(|gs| (gs.guild.icon_animated_url(icon_px), gs.guild.name.clone()))
                        .unwrap_or((None, String::new()))
                };
                let in_voice = self.store.guilds_in_voice();
                let mentions_of = self.store.mentions_by_guild();
                let guild_mentions = |g: &Id| mentions_of.get(g).copied().unwrap_or(0);
                // Where the next row goes. A row out of view isn't drawn (see
                // `rail_row_shown`), so its picture, name, unread dot and voice
                // mark aren't looked up; its mentions are, for the "NEW" pill.
                // Nor can the pointer get at it: it has no tooltip, and no drag
                // starts there.
                let tip_counts = self
                    .rencord
                    .enabled("MemberCount")
                    .is_some_and(|e| e.settings.bool("toolTip"));
                let tip_details = self.rencord.enabled(rencord::plugins::server_details::ID).is_some();
                let next_row = |ui: &Ui| rail_row_shown(ui, Rect::from_min_size(axis.cursor(ui), axis.vec(vec2(72.0, 48.0))));
                for (folder_id, name, color, ids) in rows.iter() {
                    // Like Discord: any saved folder (even with one server) is a folder;
                    // loose servers are stored without an id.
                    let is_folder = folder_id.is_some();
                    if !is_folder {
                        for g in ids {
                            let shown = next_row(ui);
                            let (url, gname) = if shown { icon_for(&self.store, *g) } else { (None, String::new()) };
                            let letters = if shown && url.is_none() { acronym(&gname) } else { String::new() };
                            let mentions = guild_mentions(g);
                            let r = server_icon(
                                ui,
                                &t,
                                IconArgs {
                                    key: g.0,
                                    cut: None,
                                    home: false,
                                    selected: self.current_guild == Some(*g),
                                    unread: shown && self.store.guild_unread(*g),
                                    mentions,
                                    url,
                                    label: &letters,
                                    voice: shown && in_voice.contains(g),
                                    event: shown && self.store.event_on(*g),
                                },
                            );
                            arrow::drawn(ui, Place::Server(*g), r.rect);
                            if mentions > 0 {
                                mention_rects.push(r.rect);
                            }
                            // A server you only preview isn't in your saved list
                            // (Discord's isn't draggable): it can't be moved, and
                            // nothing dropped on it would save it there.
                            let r = if self.store.lurking.contains(g) {
                                r
                            } else {
                                let r = if shown { r.interact(Sense::drag()) } else { r };
                                drops.push((r.rect, RailDrop::Server(*g)));
                                if drag_began(ui, &r) {
                                    drag_start = Some(RailDrag::Server(*g));
                                }
                                r
                            };
                            let rows = if r.hovered() { voice_tip_rows(&self.store, *g) } else { Vec::new() };
                            let counts = if r.hovered() && tip_counts { guild_counts_for_tip(&self.store, *g) } else { None };
                            let details = if r.hovered() && tip_details { server_details(&self.store, *g) } else { Vec::new() };
                            let r = if dragging || !shown { r } else { rail_tip_rows(r, &t, &gname, &rows, counts, &details) };
                            if r.clicked() {
                                clicked = Some(Some(*g));
                            }
                            if r.secondary_clicked() {
                                guild_menu_at = Some((*g, r.interact_pointer_pos().unwrap_or(r.rect.right_top())));
                            }
                        }
                        continue;
                    }
                    let fid = folder_id.unwrap_or_default();
                    let fcolor = color
                        .map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))
                        .unwrap_or(t.accent);
                    let fname = name.clone().unwrap_or_else(|| crate::i18n::tr("Server Folder").into());
                    // (BetterFolders shows what's in it in a column of its own.)
                    let expanded = self.expanded_folders.contains(&fid);
                    let open = if expanded { 1.0 } else { 0.0 };
                    let out = if bf_inline { super::motion::glide(ui.ctx(), egui::Id::new(("folder_out", fid)), open, 0.2) } else { open };
                    let plain = self.rencord.enabled(rencord::plugins::plain_folder_icon::ID).is_some();
                    let own = self.prefs.folder_icons.get(&fid).map(String::as_str);
                    let face = |drawn: bool| {
                        let icon = |g: &Id| self.store.guilds.get(g).map(|gs| (gs.guild.icon_url(icon_px), gs.guild.name.clone())).unwrap_or((None, String::new()));
                        let icons = if drawn && !plain && own.is_none() { ids.iter().take(4).map(icon).collect() } else { Vec::new() };
                        FolderFace { color: fcolor, icons, own, plain }
                    };
                    if expanded || out > 0.0 {
                        let (rect, r) = rail_row(ui, vec2(72.0, 48.0), Sense::click_and_drag());
                        let header = axis.icon(rect);
                        let drawn = dock.map_or(header, |d| d.icon(header));
                        super::press::target(r.id, drawn);
                        let bg_idx = ui.painter().add(egui::Shape::Noop);
                        super::dock::scaled(ui, header, drawn, |ui| {
                            ui.painter().text(header.center(), Align2::CENTER_CENTER, icon::FOLDER, icon_font(22.0), fcolor.gamma_multiply(out));
                        });
                        // (On its way in or out, the closed tile fades into the open one.)
                        if out < 1.0 {
                            let mut closed = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                            closed.set_opacity(1.0 - out);
                            folder_face(&mut closed, &t, header, drawn, &face(true));
                        }
                        if let Some(first) = ids.first() {
                            drops.push((r.rect, RailDrop::FolderHeader(fid, *first)));
                        }
                        if drag_began(ui, &r) {
                            drag_start = Some(RailDrag::Folder(fid));
                        }
                        let r = if dragging { r } else { rail_tip(r, &t, &fname) };
                        if r.clicked() {
                            toggle_folder = Some(fid);
                        }
                        if r.secondary_clicked() {
                            folder_menu_at = Some((fid, r.interact_pointer_pos().unwrap_or(r.rect.right_top())));
                        }
                        // Drawn in the BetterFolders column instead, when it's on.
                        let mut room = if out < 1.0 { ids.len() as f32 * 48.0 * out } else { f32::INFINITY };
                        for g in ids.iter().filter(|_| bf_inline) {
                            let length = room.min(48.0);
                            if length < 0.5 {
                                break;
                            }
                            room -= length;
                            let shown = next_row(ui);
                            let (url, gname) = if shown { icon_for(&self.store, *g) } else { (None, String::new()) };
                            let letters = if shown && url.is_none() { acronym(&gname) } else { String::new() };
                            let mentions = guild_mentions(g);
                            let r = server_icon(
                                ui,
                                &t,
                                IconArgs {
                                    key: g.0,
                                    cut: (length < 48.0).then_some(length),
                                    home: false,
                                    selected: self.current_guild == Some(*g),
                                    unread: shown && self.store.guild_unread(*g),
                                    mentions,
                                    url,
                                    label: &letters,
                                    voice: shown && in_voice.contains(g),
                                    event: shown && self.store.event_on(*g),
                                },
                            );
                            arrow::drawn(ui, Place::Server(*g), r.rect);
                            if mentions > 0 {
                                mention_rects.push(r.rect);
                            }
                            let r = if shown { r.interact(Sense::drag()) } else { r };
                            drops.push((r.rect, RailDrop::Server(*g)));
                            if drag_began(ui, &r) {
                                drag_start = Some(RailDrag::Server(*g));
                            }
                            let rows = if r.hovered() { voice_tip_rows(&self.store, *g) } else { Vec::new() };
                            let counts = if r.hovered() && tip_counts { guild_counts_for_tip(&self.store, *g) } else { None };
                            let details = if r.hovered() && tip_details { server_details(&self.store, *g) } else { Vec::new() };
                            let r = if dragging || !shown { r } else { rail_tip_rows(r, &t, &gname, &rows, counts, &details) };
                            if r.clicked() {
                                clicked = Some(Some(*g));
                            }
                            if r.secondary_clicked() {
                                guild_menu_at = Some((*g, r.interact_pointer_pos().unwrap_or(r.rect.right_top())));
                            }
                        }
                        let (span, bg) = axis.folder(rect, axis.cursor(ui), dock);
                        ui.painter().set(bg_idx, egui::Shape::rect_filled(bg, 16.0, fcolor.gamma_multiply(0.18 * out)));
                        spans.push((span, bg, fid));
                    } else {
                        let shown = next_row(ui);
                        let unread = shown && ids.iter().any(|g| self.store.guild_unread(*g));
                        let mentions: u32 = ids.iter().map(guild_mentions).sum();
                        let r = folder_tile(ui, &t, fid, &face(shown), unread, mentions);
                        if mentions > 0 {
                            mention_rects.push(r.rect);
                        }
                        drops.push((r.rect, RailDrop::Folder(fid)));
                        spans.push((r.rect, axis.icon(r.rect), fid));
                        if drag_began(ui, &r) {
                            drag_start = Some(RailDrag::Folder(fid));
                        }
                        let r = if dragging { r } else { rail_tip(r, &t, &fname) };
                        if r.clicked() {
                            toggle_folder = Some(fid);
                        }
                        if r.secondary_clicked() {
                            folder_menu_at = Some((fid, r.interact_pointer_pos().unwrap_or(r.rect.right_top())));
                        }
                    }
                }
                // Discord's "Add a Server" and "Discover" under the servers.
                if rail_tip(rail_button(ui, &t, super::add_server::RAIL_ADD, "rail-add", false), &t, crate::i18n::tr("Add a Server")).clicked() {
                    add_server = true;
                }
                let discovering = self.discover.is_some();
                if rail_tip(rail_button(ui, &t, super::add_server::RAIL_DISCOVER, "rail-discover", discovering), &t, crate::i18n::tr("Discover")).clicked() {
                    open_discover = true;
                }
                // Discord's bottom padding: the last icon ends 8 px above the panel.
                // The Dock keeps room for the list to grow into, so the last
                // rows can still be scrolled to while it's magnified.
                axis.gap(ui, 24.0 + if docked { super::dock::GROWTH } else { 0.0 });
            });
        // Discord's "NEW" pill (2026-11-22): a server with mentions out of view
        // shows a red 56 x 24 pill (12 px corners, 1 px border-subtle, "NEW"
        // 12 px semibold) 8 px in, 8 px under the list's top or 24 px above its
        // bottom; a click scrolls that server into view.
        // Compare scroll positions and drop targets in vertical coordinates.
        let view = axis.rect(scroll.inner_rect);
        let inset = if axis.horizontal { 0.0 } else { 16.0 };
        let visible_bottom = view.bottom() - inset;
        let below = mention_rects.iter().map(|r| axis.rect(*r)).filter(|r| r.top() > visible_bottom - 8.0).map(|r| r.top()).reduce(f32::min);
        let above = mention_rects.iter().map(|r| axis.rect(*r)).filter(|r| r.bottom() < view.top() + 8.0).map(|r| r.top()).reduce(f32::max);
        let mut jump: Option<f32> = None;
        for (target, top) in [(above, true), (below, false)] {
            let Some(y) = target else { continue };
            let pill = if axis.horizontal {
                let x = if top { view.top() + 36.0 } else { view.bottom() - 36.0 };
                Rect::from_center_size(pos2(x, view.center().x), vec2(56.0, 24.0))
            } else if top {
                Rect::from_min_size(pos2(view.left() + 8.0, view.top() + 8.0), vec2(56.0, 24.0))
            } else {
                Rect::from_min_size(pos2(view.left() + 8.0, view.bottom() - 24.0 - 24.0), vec2(56.0, 24.0))
            };
            let resp = ui.interact(pill, egui::Id::new(("rail_new_pill", top)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let p = ui.painter();
            p.add(egui::Shape::rect_filled(pill.translate(vec2(0.0, 4.0)).expand(2.0), 14.0, Color32::from_black_alpha(26)));
            p.rect(pill, 12.0, Color32::from_rgb(210, 45, 57), Stroke::new(1.0_f32, t.border_subtle));
            p.text(pill.center(), Align2::CENTER_CENTER, "NEW", bold_font(12.0), Color32::WHITE);
            if resp.clicked() {
                // Bring the icon to the middle of the list.
                jump = Some(y - view.center().y + 20.0);
            }
        }
        if let Some(d) = drag_start.filter(|_| self.rail_drag.is_none()) {
            self.rail_drag = Some(d);
        }
        // The BetterFolders column's places from its last frame (gone once
        // it isn't drawn).
        let column = ui
            .ctx()
            .data_mut(|d| {
                let id = folder_bar_drops_id();
                let places = d.get_temp::<ColumnDrops>(id);
                d.remove::<ColumnDrops>(id);
                places
            })
            .filter(|_| bf_column);
        if let Some(dy) = self.rail_drag_ui(ui, &drops, &spans, view, column.as_ref(), &t) {
            jump = Some(jump.unwrap_or(0.0) + dy);
        }
        if let Some(dy) = jump {
            let mut state = scroll.state;
            let d = usize::from(!axis.horizontal);
            state.offset[d] = (state.offset[d] + dy).clamp(0.0, (scroll.content_size[d] - view.height()).max(0.0));
            state.store(ui.ctx(), scroll.id);
        }
        if let Some(f) = toggle_folder {
            self.toggle_folder_state(f);
        }
        if let Some(g) = clicked {
            self.pick_guild(g);
        }
        if let Some((g, at)) = guild_menu_at {
            self.open_guild_menu(g, at);
        }
        if let Some((f, at)) = folder_menu_at {
            self.open_folder_menu(f, at);
        }
        if let Some(at) = favorites_menu_at {
            self.open_favorites_menu(crate::ui::favorites::FavMenu::Header, at);
        }
        if let Some((dm, at)) = dm_menu_at {
            self.open_dm_menu(dm, at);
        }
        if let Some(dm) = open_dm {
            self.select_guild(None);
            self.select_channel(Some(dm));
        }
        if add_server {
            self.open_add_server();
        }
        if open_discover {
            self.open_discover();
        }
        if read_all {
            let guilds = self.store.guilds_to_read();
            self.mark_guilds_read(&guilds);
        }
    }

    /// Vencord's BetterFolders column: the servers of every open folder, in a
    /// list of their own beside the server list. Each open folder keeps a tile
    /// above its servers unless the setting says otherwise.
    pub fn folder_bar(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        let mut clicked: Option<Option<Id>> = None;
        let mut toggle_folder: Option<u64> = None;
        let mut guild_menu_at: Option<(Id, egui::Pos2)> = None;
        // Its servers drag like the rail's (see `rail_drag_ui`): out of the
        // folder onto the rail, or to another place in the column.
        let mut drops: Vec<(Rect, RailDrop)> = Vec::new();
        let mut drag_start: Option<Id> = None;
        let dragging = self.rail_drag.is_some();

        // The open folders, in the order the server list shows them.
        let folders: Vec<(u64, String, Option<u32>, Vec<Id>)> = self
            .store
            .folders
            .iter()
            .filter(|f| f.id.is_some_and(|id| self.expanded_folders.contains(&id)))
            .map(|f| {
                (
                    f.id.unwrap_or_default(),
                    f.name.clone().unwrap_or_else(|| crate::i18n::tr("Server Folder").into()),
                    f.color,
                    f.guild_ids.iter().copied().filter(|g| self.store.guilds.contains_key(g)).collect::<Vec<Id>>(),
                )
            })
            .filter(|f| !f.3.is_empty())
            .collect();
        let tiles = self
            .rencord
            .enabled(rencord::plugins::better_folders::ID)
            .is_some_and(|p| rencord::plugins::better_folders::folder_icon_for(&p.settings, folders.len()));

        let list_h = (ui.available_height() - self.lists_bottom_gap()).max(0.0);
        let in_voice = self.store.guilds_in_voice();
        let tip_counts = self.rencord.enabled("MemberCount").is_some_and(|e| e.settings.bool("toolTip"));
        let tip_details = self.rencord.enabled(rencord::plugins::server_details::ID).is_some();
        let icon_px = super::cdn_size(40.0 * ui.ctx().pixels_per_point());

        let scroll = crate::ui::scroll::vertical()
            .id_salt("better_folders_scroll")
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .max_height(list_h)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (fid, fname, color, ids) in &folders {
                    let fcolor = color
                        .map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8))
                        .unwrap_or(t.accent);
                    if tiles {
                        // The folder's own tile, over its servers.
                        let (rect, r) = ui.allocate_exact_size(vec2(72.0, 48.0), Sense::click());
                        let tile = Rect::from_min_size(pos2(rect.center().x - 20.0, rect.top()), vec2(40.0, 40.0));
                        super::fill_squircle(ui.painter(), tile, fcolor.gamma_multiply(0.18));
                        ui.painter().text(tile.center(), Align2::CENTER_CENTER, icon::FOLDER, icon_font(22.0), fcolor);
                        if let Some(first) = ids.first() {
                            drops.push((rect, RailDrop::FolderHeader(*fid, *first)));
                        }
                        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let r = if dragging { r } else { r.on_hover_text(fname.clone()) };
                        if r.clicked() {
                            toggle_folder = Some(*fid);
                        }
                    }
                    for g in ids {
                        let (url, gname) = self
                            .store
                            .guilds
                            .get(g)
                            .map(|gs| (gs.guild.icon_animated_url(icon_px), gs.guild.name.clone()))
                            .unwrap_or((None, String::new()));
                        let letters = if url.is_none() { acronym(&gname) } else { String::new() };
                        let mentions = self.store.guild_mentions(*g);
                        let r = server_icon(
                            ui,
                            &t,
                            IconArgs {
                                key: g.0,
                                cut: None,
                                home: false,
                                selected: self.current_guild == Some(*g),
                                unread: self.store.guild_unread(*g),
                                mentions,
                                url,
                                label: &letters,
                                voice: in_voice.contains(g),
                                event: self.store.event_on(*g),
                            },
                        );
                        let r = r.interact(Sense::drag());
                        drops.push((r.rect, RailDrop::Server(*g)));
                        if drag_began(ui, &r) {
                            drag_start = Some(*g);
                        }
                        let rows = if r.hovered() { voice_tip_rows(&self.store, *g) } else { Vec::new() };
                        let counts = if r.hovered() && tip_counts { guild_counts_for_tip(&self.store, *g) } else { None };
                        let details = if r.hovered() && tip_details { server_details(&self.store, *g) } else { Vec::new() };
                        let r = if dragging { r } else { rail_tip_rows(r, &t, &gname, &rows, counts, &details) };
                        if r.clicked() {
                            clicked = Some(Some(*g));
                        }
                        if r.secondary_clicked() {
                            guild_menu_at = Some((*g, r.interact_pointer_pos().unwrap_or(r.rect.right_top())));
                        }
                    }
                }
            });
        // For the rail's drag, which draws the drop marks (next frame: the
        // rail is laid out before this column).
        ui.ctx().data_mut(|d| d.insert_temp(folder_bar_drops_id(), (scroll.inner_rect, drops)));
        if let Some(g) = drag_start.filter(|_| self.rail_drag.is_none()) {
            self.rail_drag = Some(RailDrag::Server(g));
        }

        if let Some(f) = toggle_folder {
            self.toggle_folder_state(f);
        }
        if let Some(g) = clicked {
            self.pick_guild(g);
        }
        if let Some((g, at)) = guild_menu_at {
            self.open_guild_menu(g, at);
        }
    }

    /// Opening or closing a folder: after an open, Vencord's `closeOthers` runs,
    /// then the open folders are saved.
    fn toggle_folder_state(&mut self, f: u64) {
        if !self.expanded_folders.remove(&f) {
            self.expanded_folders.insert(f);
            if let Some(p) = self.rencord.enabled(rencord::plugins::better_folders::ID) {
                rencord::plugins::better_folders::on_open(&p.settings, &mut self.expanded_folders, f);
            }
        }
        crate::features::save_open_folders(self.config_dir.as_deref(), &self.expanded_folders);
    }

    /// Another server is open, by any route (a click, Ctrl+K, a key, a link):
    /// BetterFolders' rules that open its folder or close them all.
    pub fn better_folders_switched(&mut self) {
        self.folders_last_guild = self.current_guild;
        let Some(g) = self.current_guild.filter(|g| *g != crate::app::FAVORITES) else { return };
        let Some(p) = self.rencord.enabled(rencord::plugins::better_folders::ID) else { return };
        let before = self.expanded_folders.len();
        rencord::plugins::better_folders::on_switch(&p.settings, &mut self.expanded_folders, self.store.folder_of(g));
        if self.expanded_folders.len() != before {
            crate::features::save_open_folders(self.config_dir.as_deref(), &self.expanded_folders);
        }
    }

    /// A server (or Home) clicked in the server list or the folder column: the
    /// switch, then BetterFolders' click rules (close that server's folder; Home
    /// closes them all).
    fn pick_guild(&mut self, g: Option<Id>) {
        self.select_guild(g);
        self.better_folders_switched();
        let Some(p) = self.rencord.enabled(rencord::plugins::better_folders::ID) else { return };
        let before = self.expanded_folders.len();
        match g {
            Some(g) => {
                let folder = self.store.folder_of(g);
                rencord::plugins::better_folders::on_click(&p.settings, &mut self.expanded_folders, folder);
            }
            None if rencord::plugins::better_folders::closes_on_home(&p.settings) => self.expanded_folders.clear(),
            None => {}
        }
        if self.expanded_folders.len() != before {
            crate::features::save_open_folders(self.config_dir.as_deref(), &self.expanded_folders);
        }
    }

    /// While a server or folder is dragged on the rail: it follows the pointer, a line
    /// shows where it lands (or the folder a server drops into lights up), and releasing
    /// it saves the new order to your account. Esc or a release off the rail cancels.
    /// `column`: the BetterFolders column's list and places, when it's shown: a
    /// server lands there too (its servers are all in folders).
    /// Returns how far to scroll the rail when the pointer is held near its top or
    /// bottom edge.
    fn rail_drag_ui(&mut self, ui: &mut Ui, drops: &[(Rect, RailDrop)], spans: &[(Rect, Rect, u64)], view: Rect, column: Option<&ColumnDrops>, t: &Theme) -> Option<f32> {
        use discord::settings_proto::GuildMove;
        let dragged = self.rail_drag?;
        // What follows the pointer: the server's icon, or the folder's tile.
        let ghost = match dragged {
            RailDrag::Server(g) => self.store.guilds.get(&g).map(|gs| {
                let url = gs.guild.icon_animated_url(super::cdn_size(40.0 * ui.ctx().pixels_per_point()));
                (url, acronym(&gs.guild.name), None)
            }),
            RailDrag::Folder(f) => self.store.folders.iter().find(|x| x.id == Some(f)).map(|x| {
                let color = x.color.map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)).unwrap_or(t.accent);
                (None, String::new(), Some(color))
            }),
        };
        let Some((url, label, folder_color)) = ghost else {
            self.rail_drag = None;
            return None;
        };
        let (pos, down, escape) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.key_pressed(egui::Key::Escape)));
        let Some(pos) = pos.filter(|_| !escape) else {
            self.rail_drag = None;
            return None;
        };
        ui.ctx().request_repaint();
        // The landing place: the row under the pointer, above or below its middle, as
        // (what to mark, the move).
        let axis = RailAxis::current();
        let pointer = pos;
        let pos = axis.point(pointer);
        // Over the BetterFolders column (only ever beside a vertical rail):
        // its servers are the places instead of the rail's.
        let column = column.filter(|(r, _)| !axis.horizontal && r.contains(pointer));
        let drops = column.map_or(drops, |(_, d)| d.as_slice());
        let drops = || drops.iter().map(move |&(r, drop)| (axis.rect(r), drop));
        let mut spans = spans.iter().map(|&(r, look, f)| (axis.rect(r), axis.rect(look), f));
        let on_rail = column.is_some() || ((view.left() - 24.0..=view.right() + 24.0).contains(&pos.x) && view.contains(pos2(view.center().x, pos.y)));
        let icon_of = |r: Rect| Rect::from_min_size(pos2(r.center().x - 20.0, r.top()), vec2(40.0, 40.0));
        let target: Option<(Rect, Option<GuildMove>)> = match dragged {
            _ if !on_rail => None,
            // A folder isn't put inside the column's folders.
            RailDrag::Folder(_) if column.is_some() => None,
            RailDrag::Server(dragged) => drops().find(|(r, _)| (r.top()..r.bottom()).contains(&pos.y)).map(|(r, drop)| {
                let upper = pos.y < r.top() + 20.0;
                let mv = match drop {
                    RailDrop::Server(g) if g == dragged => None,
                    // The middle of a server in no folder: the two make one.
                    RailDrop::Server(g)
                        if (10.0..=30.0).contains(&(pos.y - r.top())) && !self.store.folders.iter().any(|f| f.id.is_some() && f.guild_ids.contains(&g)) =>
                    {
                        Some(GuildMove::Combine(g, new_folder_id()))
                    }
                    RailDrop::Server(g) => Some(if upper { GuildMove::Before(g) } else { GuildMove::After(g) }),
                    RailDrop::Folder(f) if pos.y < r.top() + 10.0 => Some(GuildMove::BeforeFolder(f)),
                    RailDrop::Folder(f) if pos.y > r.top() + 30.0 => Some(GuildMove::AfterFolder(f)),
                    RailDrop::Folder(f) => Some(GuildMove::Folder(f)),
                    RailDrop::FolderHeader(f, _) if upper => Some(GuildMove::BeforeFolder(f)),
                    RailDrop::FolderHeader(_, first) if first == dragged => None,
                    RailDrop::FolderHeader(_, first) => Some(GuildMove::Before(first)),
                };
                (icon_of(r), mv)
            }),
            // A folder lands between folders and loose servers, never inside a folder.
            RailDrag::Folder(dragged) => match spans.find(|(r, _, _)| (r.top()..r.bottom()).contains(&pos.y)) {
                Some((r, look, f)) => {
                    let upper = pos.y < r.center().y;
                    let mv = (f != dragged).then_some(if upper { GuildMove::BeforeFolder(f) } else { GuildMove::AfterFolder(f) });
                    Some((Rect::from_center_size(look.center(), vec2(40.0, look.height())), mv))
                }
                None => drops().find(|(r, _)| (r.top()..r.bottom()).contains(&pos.y)).and_then(|(r, drop)| match drop {
                    RailDrop::Server(g) => Some((icon_of(r), Some(if pos.y < r.top() + 20.0 { GuildMove::Before(g) } else { GuildMove::After(g) }))),
                    _ => None,
                }),
            },
        };
        let layer = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("guild_drag_layer")));
        if let Some((mark, Some(mv))) = target {
            let line = |y: f32| Rect::from_center_size(pos2(mark.center().x, y), vec2(40.0, 4.0));
            match mv {
                GuildMove::Folder(_) | GuildMove::Combine(..) => {
                    layer.rect_stroke(axis.rect(mark.expand(4.0)), 16.0, Stroke::new(2.0_f32, t.accent));
                }
                GuildMove::Before(_) | GuildMove::BeforeFolder(_) => {
                    layer.rect_filled(axis.rect(line(mark.top() - 4.0)), 2.0, t.accent);
                }
                _ => {
                    layer.rect_filled(axis.rect(line(mark.bottom() + 4.0)), 2.0, t.accent);
                }
            }
        }
        // The dragged server or folder, under the pointer.
        let ghost = Rect::from_center_size(pointer, vec2(40.0, 40.0));
        egui::Area::new(egui::Id::new("guild_drag_ghost"))
            .order(egui::Order::Tooltip)
            .fixed_pos(ghost.min)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                ui.set_opacity(0.8);
                let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                if let Some(color) = folder_color {
                    super::fill_squircle(ui.painter(), rect, color.gamma_multiply(0.4));
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::FOLDER, icon_font(22.0), color);
                } else if !url.as_deref().is_some_and(|url| super::paint_squircle_image(ui, rect, &super::anim_if(url, false))) {
                    super::fill_squircle(ui.painter(), rect, t.accent);
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, crate::style::medium(16.0), Color32::WHITE);
                }
            });
        if !down {
            self.rail_drag = None;
            if let Some((_, Some(mv))) = target {
                match dragged {
                    RailDrag::Server(g) => self.move_guild(g, mv),
                    RailDrag::Folder(f) => self.move_folder(f, mv),
                }
            }
            return None;
        }
        // Held near an edge of the rail: scroll it, faster closer to the edge.
        let edge = 40.0;
        let end = view.bottom() - if axis.horizontal { 0.0 } else { 16.0 };
        if column.is_some() || !(view.left() - 24.0..=view.right() + 24.0).contains(&pos.x) {
            None
        } else if pos.y < view.top() + edge {
            Some(-(view.top() + edge - pos.y).min(edge) / 4.0)
        } else if pos.y > end - edge {
            Some((pos.y - (end - edge)).min(edge) / 4.0)
        } else {
            None
        }
    }

    pub fn channel_sidebar(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        let home = self.current_guild.is_none();
        let title = match self.current_guild {
            Some(crate::app::FAVORITES) => crate::i18n::tr("Favourites").to_string(),
            Some(g) => self.store.guilds.get(&g).map(|g| g.guild.name.clone()).unwrap_or_default(),
            None => String::new(),
        };
        let mut open_switcher = false;
        let mut toggle_menu = false;
        let mut header_invite = false;
        let (mut fav_header_menu, mut fav_plus_menu) = (None, None);
        let real_guild = self.current_guild.filter(|g| *g != crate::app::FAVORITES);
        let menu_open = self.server_menu.is_some_and(|(g, _)| Some(g) == real_guild);
        // The server banner sits behind the name and scrolls away with the list.
        self.guild_pages_follow_navigation();
        let banner = real_guild.and_then(|g| self.sidebar_banner(g));
        // Each server's list keeps its own place (saved in nav.json): one shared
        // scroller opened every server as far down as the last one was.
        let list_of = self.current_guild;
        let saved_y = self.channel_scroll.get(&list_of).copied().unwrap_or(0.0);
        // The first time a list shows this run it goes back to its saved
        // place, re-applied while the rows load in (until it's tall enough,
        // you scroll, or a few seconds pass) so it isn't cut short.
        if self.channel_scroll_restored.insert(list_of) && saved_y > 0.5 {
            self.channel_scroll_pending = Some((list_of, saved_y, std::time::Instant::now()));
        }
        let restore_y = self.channel_scroll_pending.filter(|p| p.0 == list_of).map(|p| p.1);
        let scroll_key = egui::Id::new(("chan_list_scroll_y", list_of));
        let scroll_y: f32 = ui.ctx().data(|d| d.get_temp(scroll_key)).unwrap_or(saved_y);
        // Discord: the banner lies behind the header and the list's top; the
        // header itself stays clear over it (a soft shadow behind the name),
        // and a frosted bar fades in once the list scrolls.
        let column = ui.max_rect();
        if let Some(url) = &banner {
            super::guild_pages::paint_sidebar_banner(ui, column, url, scroll_y);
        }
        let banner_shown = banner.as_ref().map_or(0.0, |_| super::guild_pages::banner_visibility(scroll_y));
        let glass = if banner.is_some() { (scroll_y / 14.67).clamp(0.0, 1.0) } else { 1.0 };
        let badge_traits = real_guild.and_then(|g| self.store.guilds.get(&g)).map(|g| super::guild_badge::Traits::of(&g.guild));
        let guild_badge = badge_traits.and_then(|b| b.badge());
        let header = TopBottomPanel::top("sidebar_header")
            .exact_height(48.0)
            .show_separator_line(false)
            .frame(Frame::none().fill(if banner.is_some() { Color32::TRANSPARENT } else { t.page(t.bg_secondary) }).inner_margin(Margin::symmetric(8.0, 0.0)))
            .show_inside(ui, |ui| {
                let hr = ui.max_rect().expand2(vec2(8.0, 0.0));
                if banner.is_some() {
                    super::guild_pages::paint_header_shadow(&ui.painter().with_clip_rect(column), hr, banner_shown);
                    if glass > 0.0 {
                        // (egui has no backdrop blur: the sidebar's own surface.)
                        match super::theme_surface_shapes(ui.ctx(), hr, 0.0, super::surface::SIDEBAR, &t) {
                            Some(shapes) => {
                                for s in shapes {
                                    ui.painter().add(super::fade_shape(s, glass * 0.92));
                                }
                            }
                            None => {
                                ui.painter().rect_filled(hr, 0.0, t.bg_secondary.gamma_multiply(glass * 0.92));
                            }
                        }
                    }
                }
                // Hairline under the header (over a banner, only with the glass).
                ui.painter().hline(hr.x_range(), hr.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle.gamma_multiply(glass)));
                ui.horizontal_centered(|ui| {
                    // Widths below are exact; item spacing would push the row
                    // (and the resizable sidebar) wider than the panel.
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if home && self.discover.is_some() {
                        // Discord's "Discover", 20 px bold, in the header.
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), super::dense(32.0)), Sense::hover());
                        ui.painter().text(pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Discover"), bold_font(20.0), t.header_primary);
                    } else if home {
                        // Discord's grey button, label centred in 14 px medium.
                        let (r, b) = ui.allocate_exact_size(vec2(ui.available_width(), super::dense(32.0)), Sense::click());
                        let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let fill = crate::style::rgba(148, 148, 156, if b.hovered() { 51 } else { 31 });
                        ui.painter().rect(r, 8.0, fill, Stroke::new(1.0_f32, crate::style::rgba(153, 153, 153, 10)));
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::i18n::tr("Find or start a conversation"), crate::style::medium(14.0), t.header_primary);
                        open_switcher = b.clicked();
                    } else if real_guild.is_some() {
                        // Server name with its chevron (Discord's server menu), then
                        // "Invite People" on the right, like Discord's refreshed header.
                        let can_invite = real_guild.is_some_and(|g| self.store.has_perm(g, discord::model::permissions::CREATE_INSTANT_INVITE));
                        let invite_w = if can_invite { 40.0 } else { 0.0 };
                        // Discord: 16 px semibold, the chevron 2 px after it; over a
                        // banner white with a soft drop shadow. A server badge
                        // (verified / partnered / community) comes first.
                        let font = bold_font(16.0);
                        let name_w = super::text_emoji_width(ui, &title, &font);
                        let badge_w = if guild_badge.is_some() { 28.0 } else { 0.0 };
                        let full = ui.available_width();
                        let w = (badge_w + name_w + 8.0 + 22.0 + 6.0).min(full - invite_w);
                        let (r, b) = ui.allocate_exact_size(vec2(w, super::dense(34.0)), Sense::click());
                        if b.hovered() || menu_open {
                            ui.painter().rect_filled(r, 6.0, overlay(0.12));
                        }
                        let fg = if banner_shown > 0.0 { Color32::WHITE } else { t.header_primary };
                        let shadow = Color32::from_black_alpha((150.0 * banner_shown) as u8);
                        if let (Some(badge), Some(traits)) = (guild_badge, badge_traits) {
                            let at = pos2(r.left() + 18.0, r.center().y);
                            super::guild_badge::paint(ui.painter(), &t, at, badge, banner_shown > 0.5);
                            // Discord's tooltip on the badge (below it).
                            let spot = Rect::from_center_size(at, vec2(super::guild_badge::SIZE, super::guild_badge::SIZE));
                            if b.hovered() && ui.ctx().pointer_hover_pos().is_some_and(|p| spot.contains(p)) {
                                super::guild_badge::tooltip_below(ui, spot, &t, &traits, badge);
                            }
                        }
                        let name_pos = pos2(r.left() + 8.0 + badge_w, r.center().y);
                        let title = super::elide_text_emoji(ui, &title, &font, r.right() - 24.0 - name_pos.x);
                        if banner_shown > 0.0 {
                            super::paint_text_emoji(ui, ui.painter(), name_pos + vec2(0.0, 1.0), &title, font.clone(), shadow);
                        }
                        let drawn = super::paint_text_emoji(ui, ui.painter(), name_pos, &title, font, fg);
                        let chevron = if menu_open { icon::CLOSE } else { icon::CHEVRON_DOWN };
                        let cx = (drawn.right() + 10.0).min(r.right() - 12.0);
                        if banner_shown > 0.0 {
                            ui.painter().text(pos2(cx, r.center().y + 1.0), Align2::CENTER_CENTER, chevron, icon_font(12.0), shadow);
                        }
                        ui.painter().text(pos2(cx, r.center().y), Align2::CENTER_CENTER, chevron, icon_font(12.0), fg);
                        toggle_menu = b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                        if can_invite {
                            ui.add_space((full - w - 32.0).max(0.0));
                            let (ir, ib) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                            if ib.hovered() {
                                ui.painter().rect_filled(ir, 8.0, overlay(0.12));
                            }
                            if banner_shown > 0.0 {
                                ui.painter().text(ir.center() + vec2(0.0, 1.0), Align2::CENTER_CENTER, "\u{E8FA}", icon_font(20.0), shadow);
                            }
                            ui.painter().text(ir.center(), Align2::CENTER_CENTER, "\u{E8FA}", icon_font(20.0), fg);
                            if ib.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Invite People")).clicked() {
                                header_invite = true;
                            }
                        }
                    } else if self.current_guild == Some(crate::app::FAVORITES) {
                        // Discord's Favorites header: a star, the name and its
                        // chevron (Thread Settings, Hide Favorites), and "+" on
                        // the right (Add to Favorites, Create Category).
                        let font = bold_font(16.0);
                        let name_w = ui.painter().layout_no_wrap(title.clone(), font.clone(), t.header_primary).size().x;
                        let full = ui.available_width();
                        let w = (28.0 + name_w + 8.0 + 16.0).min(full - 40.0);
                        let (r, b) = ui.allocate_exact_size(vec2(w, super::dense(34.0)), Sense::click());
                        let fav_menu = self.favorites_menu.is_some_and(|m| m.0 == crate::ui::favorites::FavMenu::Header);
                        if b.hovered() || fav_menu {
                            ui.painter().rect_filled(r, 6.0, overlay(0.12));
                        }
                        ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::CENTER_CENTER, icon::STAR, icon_font(18.0), t.header_primary);
                        let drawn = ui.painter().text(pos2(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, &title, font, t.header_primary);
                        ui.painter().text(pos2((drawn.right() + 10.0).min(r.right() - 8.0), r.center().y), Align2::CENTER_CENTER, icon::CHEVRON_DOWN, icon_font(12.0), t.header_primary);
                        let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if b.clicked() || b.secondary_clicked() {
                            fav_header_menu = Some(pos2(r.left(), r.bottom() + 4.0));
                        }
                        ui.add_space((full - w - 32.0).max(0.0));
                        let (pr, pb) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                        if pb.hovered() {
                            ui.painter().rect_filled(pr, 8.0, overlay(0.12));
                        }
                        ui.painter().text(pr.center(), Align2::CENTER_CENTER, icon::ADD, icon_font(16.0), t.header_primary);
                        if pb.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            fav_plus_menu = Some(pos2(pr.left(), pr.bottom() + 4.0));
                        }
                    } else {
                        ui.add(Label::new(bold(title).size(15.0).color(t.header_primary)).truncate());
                    }
                });
            });
        if let Some(at) = fav_header_menu {
            self.open_favorites_menu(crate::ui::favorites::FavMenu::Header, at);
        }
        if let Some(at) = fav_plus_menu {
            self.open_favorites_menu(crate::ui::favorites::FavMenu::Plus, at);
        }
        if let (true, Some(g)) = (toggle_menu, real_guild) {
            self.toggle_server_menu(g);
        }
        if header_invite {
            // Invite to the channel you're in, or the server's first one you can see.
            let target = self.current_channel.filter(|c| self.store.channels.get(c).is_some_and(|ch| ch.guild_id == real_guild)).or_else(|| {
                real_guild.and_then(|g| {
                    self.store.channel_rows_shared(g).iter().find_map(|r| match r {
                        ChannelRow::Channel { id, .. } if self.store.channels.get(id).is_some_and(|c| !self.store.is_hidden(c)) => Some(*id),
                        _ => None,
                    })
                })
            });
            if let Some(c) = target {
                self.open_invite(c, "Guild Header Invite Button");
            }
        }
        let header_rect = header.response.rect;
        // Discord's channel scroller stops 12 px under the user panel's top edge
        // (behind the panel) with 16 px of padding after the last row, so no
        // channel ever shows beside or below the panel.
        let list_gap = self.lists_bottom_gap() + 4.0;
        let (new_scroll_y, list_rect, held) = CentralPanel::default()
            .frame(Frame::none().fill(if banner.is_some() { Color32::TRANSPARENT } else { t.page(t.bg_secondary) }))
            .show_inside(ui, |ui| {
                let mut area = crate::ui::scroll::vertical()
                    .id_salt(("channel_list", list_of))
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - list_gap).max(0.0));
                if let Some(y) = restore_y {
                    area = area.vertical_scroll_offset(y);
                }
                let mut pushed = 0.0;
                let out = area.show_viewport(ui, |ui, viewport| {
                    super::motion::page(ui, "channel_list", (list_of, self.discover.is_some()));
                    match self.current_guild {
                        Some(crate::app::FAVORITES) => self.favorites_list(ui, &t),
                        Some(g) => {
                            // Right-click on the list's empty space (registered
                            // first, so every row and button above it wins).
                            let empty = ui.interact(ui.clip_rect(), egui::Id::new(("channel_list_empty", g)), Sense::click());
                            if empty.secondary_clicked() && !self.store.lurking.contains(&g) {
                                if let Some(p) = empty.interact_pointer_pos() {
                                    self.open_channel_list_menu(g, p);
                                }
                            }
                            // Discord: 12 px, then rows exactly 34 px apart.
                            ui.add_space(12.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            // Banner, Boost Goal, Events / Server Shop / Members / Server Boosts.
                            self.guild_list_header(ui, g, &t, banner.as_deref());
                            pushed = self.guild_channels(ui, g, &t, viewport, restore_y.is_some());
                        }
                        None if self.discover.is_some() => {
                            ui.add_space(8.0);
                            self.discover_nav(ui, &t);
                        }
                        None => {
                            ui.add_space(8.0);
                            open_switcher |= self.home_list(ui, &t)
                        }
                    }
                    ui.add_space(16.0);
                });
                (super::steady::hold(ui.ctx(), &out, pushed), out.inner_rect, pushed != 0.0)
            })
            .inner;
        if let Some(y) = restore_y {
            let reached = (new_scroll_y - y).abs() <= 0.5;
            let scrolled = ui.ctx().input(|i| i.raw_scroll_delta.y != 0.0 && i.pointer.hover_pos().is_some_and(|p| list_rect.contains(p)));
            let gave_up = self.channel_scroll_pending.is_some_and(|p| p.2.elapsed() > std::time::Duration::from_secs(5));
            if reached || scrolled || gave_up {
                self.channel_scroll_pending = None;
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        // The new place is kept, unless it's only the saved one not reached yet.
        if (new_scroll_y - saved_y).abs() > 0.5 && self.channel_scroll_pending.is_none_or(|p| p.0 != list_of) {
            self.channel_scroll.insert(list_of, new_scroll_y);
            // (Written to disk once you scroll, not for everybody who joins a call.)
            if !held {
                self.nav_dirty.set(Some(std::time::Instant::now()));
            }
        }
        if (new_scroll_y - scroll_y).abs() > 0.5 {
            ui.ctx().data_mut(|d| d.insert_temp(scroll_key, new_scroll_y));
            if banner.is_some() {
                ui.ctx().request_repaint();
            }
        }
        if open_switcher {
            self.open_switcher(ui.ctx());
        }
        if self.server_menu.is_some_and(|(g, _)| Some(g) != real_guild) {
            self.server_menu = None;
        }
        self.server_menu_ui(&ui.ctx().clone(), header_rect);
        self.events_popup_ui(&ui.ctx().clone());
    }

    /// While a channel or category is dragged: a line shows where it lands,
    /// a label follows the pointer, and letting go moves it on Discord.
    fn channel_drag_ui(&mut self, ui: &mut Ui, gid: Id, targets: &[(Rect, Id, bool)], t: &Theme) {
        let Some(dragged) = self.channel_drag else { return };
        let Some(dc) = self.store.channels.get(&dragged).cloned().filter(|c| c.guild_id == Some(gid)) else {
            self.channel_drag = None;
            return;
        };
        let is_cat = dc.kind == channel_kind::GUILD_CATEGORY;
        let (pos, released, down, escape) =
            ui.input(|i| (i.pointer.interact_pos(), i.pointer.any_released(), i.pointer.primary_down(), i.key_pressed(egui::Key::Escape)));
        if escape || (!down && !released) {
            self.channel_drag = None;
            return;
        }
        let Some(pos) = pos else { return };
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let layer = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("chan_drag_layer")));
        // The row it's over (none beside the list, or above or below what of it
        // shows). Categories move as blocks (header + channels) and only land
        // next to other categories.
        let clip = ui.clip_rect();
        let target = if !clip.contains(pos) {
            None
        } else if is_cat {
            let mut blocks: Vec<(Rect, Id, bool)> = Vec::new();
            for (r, id, cat) in targets {
                if *cat {
                    blocks.push((*r, *id, true));
                } else if let Some(b) = blocks.last_mut() {
                    b.0 = b.0.union(*r);
                }
            }
            blocks
                .into_iter()
                .filter(|(r, id, _)| *id != dragged && (r.top() - 8.0..=r.bottom() + 8.0).contains(&pos.y))
                .min_by(|a, b| (a.0.center().y - pos.y).abs().total_cmp(&(b.0.center().y - pos.y).abs()))
        } else {
            targets
                .iter()
                .filter(|(r, id, _)| *id != dragged && clip.intersects(*r))
                .filter(|(r, _, _)| (r.top() - 6.0..=r.bottom() + 6.0).contains(&pos.y))
                .min_by(|a, b| (a.0.center().y - pos.y).abs().total_cmp(&(b.0.center().y - pos.y).abs()))
                .copied()
        };
        drag_scroll(ui, pos);
        let brand = t.accent;
        if let Some((r, _, tcat)) = target {
            let after = pos.y > r.center().y;
            let y = if !is_cat && tcat { r.bottom() + 1.0 } else if after { r.bottom() + 1.0 } else { r.top() - 1.0 };
            layer.line_segment([pos2(r.left() + 8.0, y), pos2(r.right() - 8.0, y)], Stroke::new(2.0_f32, brand));
            layer.circle_filled(pos2(r.left() + 8.0, y), 3.0, brand);
        }
        let label = format!("{}{}", if is_cat { "" } else { "# " }, dc.name.clone().unwrap_or_default());
        drag_label(&layer, t, pos, label);
        ui.ctx().request_repaint();
        if released {
            self.channel_drag = None;
            if let Some((r, tid, tcat)) = target {
                self.move_channel(gid, dragged, tid, tcat, pos.y > r.center().y);
            }
        }
    }

    /// While someone is dragged: the voice channel they'd move to lights up, their
    /// name follows the pointer, and letting go moves them.
    fn member_drag_ui(&mut self, ui: &mut Ui, gid: Id, targets: &[(Rect, Id)], t: &Theme) {
        let Some((user, from)) = self.member_drag else { return };
        // They left, or you switched server.
        let there = self.store.channels.get(&from).is_some_and(|c| c.guild_id == Some(gid)) && self.store.voice.get(&from).is_some_and(|u| u.contains(&user));
        let (pos, released, down, escape) =
            ui.input(|i| (i.pointer.interact_pos(), i.pointer.any_released(), i.pointer.primary_down(), i.key_pressed(egui::Key::Escape)));
        if !there || escape || (!down && !released) {
            self.member_drag = None;
            return;
        }
        let Some(pos) = pos else { return };
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let layer = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("member_drag_layer")));
        let over = targets.iter().find(|(r, _)| r.contains(pos) && ui.clip_rect().contains(pos));
        let target = over.filter(|(_, id)| super::moderation::move_targets(&self.store, from).contains(id)).copied();
        drag_scroll(ui, pos);
        if let Some((r, _)) = target {
            let brand = Color32::from_rgb(0x58, 0x65, 0xf2);
            layer.rect(r.shrink2(vec2(8.0, 1.0)), 4.0, brand.gamma_multiply(0.2), Stroke::new(2.0_f32, brand));
        }
        let nick = self.store.nick_in(Some(gid), None, user);
        if let Some(name) = nick.or_else(|| self.store.users.get(&user).map(|u| crate::streamer::name(u).into_owned())) {
            drag_label(&layer, t, pos, name);
        }
        ui.ctx().request_repaint();
        if released {
            self.member_drag = None;
            if let Some((_, to)) = target {
                self.move_member(gid, user, from, to);
            }
        }
    }

    /// Put `dragged` before / after `target` (or first inside a category),
    /// renumbering its siblings like Discord: PATCH /guilds/{id}/channels.
    pub(super) fn move_channel(&mut self, gid: Id, dragged: Id, target: Id, target_is_cat: bool, after: bool) {
        let ids = self.store.guilds.get(&gid).map(|g| g.channels.clone()).unwrap_or_default();
        let chans: Vec<discord::model::Channel> = ids.iter().filter_map(|c| self.store.channels.get(c)).cloned().collect();
        let Some(dc) = chans.iter().find(|c| c.id == dragged).cloned() else { return };
        let voice = |c: &discord::model::Channel| channel_kind::is_voice(c.kind);
        let order = |a: &&discord::model::Channel, b: &&discord::model::Channel| (a.position, a.id).cmp(&(b.position, b.id));
        let mut new_parent = dc.parent_id;
        let mut list: Vec<&discord::model::Channel>;
        if dc.kind == channel_kind::GUILD_CATEGORY {
            list = chans.iter().filter(|c| c.kind == channel_kind::GUILD_CATEGORY && c.id != dragged).collect();
            list.sort_by(order);
            let idx = list.iter().position(|c| c.id == target).map(|i| if after { i + 1 } else { i }).unwrap_or(list.len());
            list.insert(idx, &dc);
        } else {
            let tc = chans.iter().find(|c| c.id == target);
            new_parent = if target_is_cat { Some(target) } else { tc.and_then(|c| c.parent_id) };
            list = chans
                .iter()
                .filter(|c| c.kind != channel_kind::GUILD_CATEGORY && c.parent_id == new_parent && c.id != dragged && voice(c) == voice(&dc))
                .collect();
            list.sort_by(order);
            let idx = match tc {
                _ if target_is_cat => 0,
                Some(tc) if voice(tc) == voice(&dc) => list.iter().position(|c| c.id == target).map(|i| if after { i + 1 } else { i }).unwrap_or(list.len()),
                // Text and voice keep their own groups (text first).
                _ if voice(&dc) => 0,
                _ => list.len(),
            };
            list.insert(idx, &dc);
        }
        let order: Vec<Id> = list.iter().map(|c| c.id).collect();
        self.apply_channel_order(gid, dragged, new_parent, &order);
    }

    /// Number `order` (a category's channels of one kind, or the server's
    /// categories) from 0 with `moved` now under `new_parent`: shown straight
    /// away, sent to Discord, and put back if Discord refuses.
    pub(super) fn apply_channel_order(&mut self, gid: Id, moved: Id, new_parent: Option<Id>, order: &[Id]) {
        if !self.offer_permission_sync(gid, moved, new_parent, order) {
            self.send_channel_order(gid, moved, new_parent, order, false);
        }
    }

    /// Discord's "Sync permissions?" when a channel moves into another
    /// category: asked when you may manage roles on both, the channel's
    /// permissions differ from the category's, and it was in no category or
    /// in step with its old one. True when asked (the move waits for it).
    fn offer_permission_sync(&mut self, gid: Id, moved: Id, new_parent: Option<Id>, order: &[Id]) -> bool {
        let Some(c) = self.store.channels.get(&moved) else { return false };
        if c.kind == channel_kind::GUILD_CATEGORY || c.parent_id == new_parent {
            return false;
        }
        let Some(cat) = new_parent.and_then(|p| self.store.channels.get(&p)) else { return false };
        let may = |ch: &discord::model::Channel| self.store.channel_perms(ch).unwrap_or(0) & discord::model::permissions::MANAGE_ROLES != 0;
        if !may(c) || !may(cat) || super::server_settings::overwrites_synced(&c.permission_overwrites, &cat.permission_overwrites) {
            return false;
        }
        let was_synced = c.parent_id.and_then(|p| self.store.channels.get(&p)).is_none_or(|p| super::server_settings::overwrites_synced(&c.permission_overwrites, &p.permission_overwrites));
        if !was_synced {
            return false;
        }
        self.permission_sync = Some((gid, moved, new_parent, order.to_vec()));
        true
    }

    /// The "Sync permissions?" dialog: either answer (or closing it) moves
    /// the channel, syncing its permissions only on "Sync Permissions".
    pub fn permission_sync_ui(&mut self, ctx: &egui::Context) {
        let Some((gid, moved, parent, order)) = self.permission_sync.clone() else { return };
        let (Some(c), Some(cat)) = (self.store.channels.get(&moved), parent.and_then(|p| self.store.channels.get(&p))) else {
            self.permission_sync = None;
            return;
        };
        let body = crate::i18n::trf("Would you like to sync {channelName} permissions with {categoryName}?", &[("channelName", &Store::channel_label(c)), ("categoryName", &Store::channel_label(cat))]);
        let t = self.theme.clone();
        let answer = super::button::Alert::new("permission_sync", crate::i18n::tr("Sync permissions?"), super::button::Button::primary("Sync Permissions")).subtitle(&body).cancel("Keep Current Permissions").order(egui::Order::Tooltip).show(ctx, &t, |_| {});
        if answer.confirm || answer.cancel {
            self.permission_sync = None;
            self.send_channel_order(gid, moved, parent, &order, answer.confirm);
        }
    }

    /// PATCH /guilds/{id}/channels with the new order; `lock`: the moved
    /// channel takes its new category's permissions.
    fn send_channel_order(&mut self, gid: Id, moved: Id, new_parent: Option<Id>, order: &[Id], lock: bool) {
        let Some(dc) = self.store.channels.get(&moved).cloned() else { return };
        let mut body = Vec::new();
        let mut local: Vec<(Id, i32)> = Vec::new();
        for (i, &id) in order.iter().enumerate() {
            let mut v = serde_json::json!({ "id": id.to_string(), "position": i });
            if id == moved && dc.kind != channel_kind::GUILD_CATEGORY {
                v["parent_id"] = new_parent.map_or(serde_json::Value::Null, |p| serde_json::Value::String(p.to_string()));
                v["lock_permissions"] = serde_json::Value::Bool(lock);
            }
            body.push(v);
            local.push((id, i as i32));
        }
        // Show it moved straight away; the gateway confirms (and a refusal
        // puts the old order back, see `guild_channels`).
        self.guild_pages.reorder_undo = local
            .iter()
            .filter_map(|(id, _)| self.store.channels.get(id).map(|c| (*id, c.position, c.parent_id)))
            .collect();
        for (id, p) in local {
            if let Some(c) = self.store.channels.get_mut(&id) {
                c.position = p;
                if id == moved && dc.kind != channel_kind::GUILD_CATEGORY {
                    c.parent_id = new_parent;
                }
            }
        }
        self.api("chan-reorder", reqwest::Method::PATCH, format!("/guilds/{gid}/channels"), Some(serde_json::Value::Array(body)));
    }

    /// "Clear" on the Suggested channels of a server where you pick your
    /// channels: they're read and gone from there, on every device, and if
    /// you were in one of them the server's first channel opens.
    fn clear_suggested(&mut self, gid: Id, ids: Vec<Id>) {
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
        match self.account_proto.clear_suggested(gid, now) {
            Ok(patch) => self.api("us:proto", reqwest::Method::PATCH, "/users/@me/settings-proto/1", Some(serde_json::json!({ "settings": patch }))),
            Err(e) => log::warn!("channel list: couldn't keep the suggestions cleared: {e}"),
        }
        self.store.suggested_cleared.insert(gid, now);
        let left = self.current_channel.is_some_and(|c| ids.contains(&c));
        self.mark_channels_read(ids);
        if left {
            self.store.open_channel = None;
            let next = self.store.first_text_channel(Some(gid));
            self.select_channel(next);
        }
    }

    /// Whether the channel list has threads (posts) under `channel`.
    pub(super) fn lists_threads(&self, gid: Id, channel: Id) -> bool {
        let rows = self.store.channel_rows_shared(gid);
        let open = self.current_channel.and_then(|c| self.store.channels.get(&c)).is_some_and(|c| channel_kind::is_thread(c.kind) && c.parent_id == Some(channel));
        open || rows.windows(2).any(|pair| matches!(pair, [ChannelRow::Channel { id, .. }, ChannelRow::Thread { .. }] if *id == channel))
    }

    /// Fold a channel's threads away in the list, or out again.
    pub(super) fn fold_threads(&mut self, channel: Id) {
        if !self.threads_hidden.remove(&channel) {
            self.threads_hidden.insert(channel);
        }
        self.nav_dirty.set(Some(std::time::Instant::now()));
    }

    /// A server's channels. Gives how far those in sight have been pushed by what came and went
    /// further up, for [`super::steady::hold`].
    fn guild_channels(&mut self, ui: &mut Ui, gid: Id, t: &Theme, viewport: Rect, restoring: bool) -> f32 {
        match self.api_take("chan-reorder") {
            Some(Err(e)) => {
                for (id, pos, parent) in std::mem::take(&mut self.guild_pages.reorder_undo) {
                    if let Some(c) = self.store.channels.get_mut(&id) {
                        c.position = pos;
                        c.parent_id = parent;
                    }
                }
                self.toast(crate::i18n::trf("Couldn't move the channel: {error}", &[("error", &e)]), true);
            }
            Some(Ok(_)) => self.guild_pages.reorder_undo.clear(),
            None => {}
        }
        let rows = self.store.channel_rows_shared(gid);
        // An open forum post can be absent from the joined threads. Splice
        // just that row into the iterator without copying the whole guild.
        let extra = self.current_channel.and_then(|id| self.store.channels.get(&id)).and_then(|th| {
            if !channel_kind::is_thread(th.kind) || th.guild_id != Some(gid) || rows.iter().any(|r| matches!(r, ChannelRow::Thread { id, .. } if *id == th.id)) {
                return None;
            }
            let (at, category) = rows.iter().enumerate().find_map(|(i, row)| match row {
                ChannelRow::Channel { id, parent, .. } if Some(*id) == th.parent_id => Some((i + 1, *parent)),
                _ => None,
            })?;
            Some((at, ChannelRow::Thread { id: th.id, name: Store::channel_label(th).into(), category }))
        });
        let (before, after) = rows.split_at(extra.as_ref().map_or(rows.len(), |(at, _)| *at));
        let mut select = None;
        let mut toggle = None;
        let mut voice_profile: Option<(discord::model::User, egui::Pos2)> = None;
        let mut voice_menu: Option<(Id, Id, egui::Pos2)> = None;
        let mut stream_hover: Option<(Id, Id, egui::Pos2, Rect)> = None;
        let mut join_voice: Option<Id> = None;
        let mut channel_menu: Option<(Id, egui::Pos2)> = None;
        let mut region_menu: Option<(Id, egui::Pos2)> = None;
        // A voice channel's status editor to open, and whether a voice channel
        // row is listed (Discord then asks for the statuses, op 43).
        let mut edit_status: Option<Id> = None;
        let mut voice_listed = false;
        // Names for people in voice RustCord hasn't seen yet (op 8).
        let unknown = self.store.unknown_voice_members(gid);
        if !unknown.is_empty() {
            for chunk in unknown.chunks(100) {
                for u in chunk {
                    self.store.members_requested.insert((gid, *u));
                }
                self.backend.send(crate::backend::Command::RequestMembers { guild: gid, users: chunk.to_vec(), presences: false });
            }
        }
        let can_manage = self.store.has_perm(gid, discord::model::permissions::MANAGE_CHANNELS);
        // While Members / Server Boosts / Server Shop shows, no channel is selected.
        let page_open = self.guild_page_active();
        let can_invite = self.store.has_perm(gid, discord::model::permissions::CREATE_INSTANT_INVITE);
        let (mut invite, mut edit, mut create_in, mut open_chat) = (None, None, None, None);
        // "Clear" on the Suggested header, and "Show All" / "Hide Voice
        // Channels" at the end of a list of channels you pick.
        let (mut clear_suggested, mut switch_voice) = (false, false);
        // Someone's stream picked in the list: (who, in which channel).
        let mut watch: Option<(Id, Id)> = None;
        let mut hovered_channel = None;
        // Drag to move (with Manage Channels): where each row is, for the drop.
        let mut targets: Vec<(Rect, Id, bool)> = Vec::new();
        let mut drag_start: Option<Id> = None;
        // Drag someone to another voice channel (with Move Members): each voice
        // channel with the people listed under it, for the drop.
        let mut voice_targets: Vec<(Rect, Id)> = Vec::new();
        let mut member_drag_start: Option<(Id, Id)> = None;
        let base = self.store.base_perms(gid);
        let view = viewport.translate(ui.max_rect().min.to_vec2());
        let selected = self.current_channel.filter(|_| !page_open);
        let selection_key = selection_key(gid);
        let previous = ui.data(|d| d.get_temp::<Id>(selection_key));
        let mut place_given_up = false;
        if selected.is_none() {
            ui.data_mut(|d| d.remove::<Id>(selection_key));
        }
        // The nearest unread row out of view each way, one with mentions first.
        let (mut above, mut below) = (None::<(Rect, bool)>, None::<(Rect, bool)>);
        let dragging = self.channel_drag.is_some() || self.member_drag.is_some();
        let focused = ui.memory(|m| m.focused());
        // Tab onto a row out of view brings it into view, and the rows after
        // it with it.
        let focus_key = egui::Id::new("sidebar_focus");
        let focus_moved = focused != ui.data(|d| d.get_temp::<egui::Id>(focus_key));
        if focus_moved {
            ui.data_mut(|d| match focused {
                Some(f) => {
                    d.insert_temp(focus_key, f);
                }
                None => d.remove::<egui::Id>(focus_key),
            });
        }
        // A screen reader hears every row, not only those on screen.
        let read_out = ui.ctx().accesskit_node_builder(egui::Id::new(("channel_list_empty", gid)), |_| ()).is_some();
        let collect_targets = can_manage && (self.channel_drag.is_some() || ui.input(|i| i.pointer.primary_down()));
        // A channel can fold its threads away, but for the open one and those
        // that mention you. `room`: the height left for the others, which they
        // slide away into one after the other (without end while all show).
        let folds = |store: &Store, thread: Id| selected != Some(thread) && store.mentions(thread) == 0;
        let (mut room, mut fold_threads) = (f32::INFINITY, None);
        // A category on its way in or out (1: all of it shows): the height left for the channels
        // it shows only while it's open.
        let (mut folding, mut category_out) = (None::<(Id, f32)>, 1.0);
        let mut listed = before.iter().chain(extra.iter().map(|(_, row)| row)).chain(after).peekable();
        let hold = !restoring && self.channel_drag.is_none();
        let mut steady = super::steady::Steady::new(ui, egui::Id::new(("channel_list_steady", gid)), viewport, hold);
        while let Some(row) = listed.next() {
            let (id, parent) = match *row {
                ChannelRow::Channel { id, parent, .. } => (id, parent),
                ChannelRow::Thread { id, category, .. } => (id, category),
                ChannelRow::Category { id, .. } | ChannelRow::VoiceCategory { id, .. } => (id, None),
                // (No channel has these.)
                ChannelRow::Pinned => (Id(0), None),
                ChannelRow::Suggested => (Id(1), None),
                ChannelRow::VoicePart { .. } => (Id(2), None),
                ChannelRow::VoiceButton { .. } => (Id(3), None),
            };
            let own = matches!(row, ChannelRow::Channel { own: true, .. });
            steady.row(ui, (std::mem::discriminant(row), id, own), || {
                // (A thread's place goes by its last message.)
                let thread = |c: &discord::model::Channel| channel_kind::is_thread(c.kind);
                self.store.channels.get(&id).map(|c| (c.position, c.parent_id, c.last_message_id.filter(|_| thread(c))))
            });
            let folded = parent.is_some_and(|p| self.collapsed.contains(&p));
            let chosen = selected == Some(id);
            let voice = matches!(row, ChannelRow::Channel { kind, .. } if channel_kind::is_voice(*kind));
            let hide_names = voice && self.voice_names_hidden.contains(&id);
            let in_call = self.voice.as_ref().is_some_and(|v| v.channel == id);
            let moves = folding.is_some_and(|(category, _)| parent == Some(category))
                && channel_layout(&self.store, row, base, chosen, true, hide_names, in_call).height <= 0.0;
            let mut layout = channel_layout(&self.store, row, base, chosen, folded && !moves, hide_names, in_call);
            let mut threads = listed.clone().map_while(|r| if let ChannelRow::Thread { id, .. } = r { Some((*id, r)) } else { None }).peekable();
            let mut fold = None;
            match row {
                ChannelRow::Thread { .. } => {
                    if room.is_finite() && folds(&self.store, id) {
                        layout.height = layout.height.min(room);
                        room -= layout.height;
                    }
                }
                ChannelRow::Channel { .. } if threads.peek().is_some() => {
                    let out = super::motion::follow(ui.ctx(), egui::Id::new(("threads_out", id)), !self.threads_hidden.contains(&id), 0.2);
                    let mut away = Fold { out, hidden: 0, unread: false };
                    room = f32::INFINITY;
                    if out < 1.0 {
                        room = 0.0;
                        for (thread, row) in threads.clone().filter(|(thread, _)| folds(&self.store, *thread)) {
                            let l = channel_layout(&self.store, row, base, false, folded, false, false);
                            if l.height > 0.0 {
                                room += l.height * out;
                                away.hidden += 1;
                                away.unread |= l.unread && !self.store.row_muted(thread);
                            }
                        }
                    }
                    fold = Some(away);
                }
                ChannelRow::Category { .. } | ChannelRow::VoiceCategory { .. } => {
                    let open = if self.collapsed.contains(&id) { 0.0 } else { 1.0 };
                    category_out = super::motion::glide(ui.ctx(), egui::Id::new(("category_out", id)), open, 0.2);
                    folding = None;
                    if category_out != open {
                        let (mut all, mut under) = (0.0, None);
                        for row in listed.clone() {
                            let (child, category) = match *row {
                                ChannelRow::Channel { id, parent, .. } => {
                                    under = Some(id);
                                    (id, parent)
                                }
                                ChannelRow::Thread { id, category, .. } => (id, category),
                                _ => break,
                            };
                            if category != Some(id) {
                                break;
                            }
                            let away = matches!(row, ChannelRow::Thread { .. }) && under.is_some_and(|c| self.threads_hidden.contains(&c)) && folds(&self.store, child);
                            let height = |folded| channel_layout(&self.store, row, base, selected == Some(child), folded, false, false).height;
                            if !away && height(true) <= 0.0 {
                                all += height(false);
                            }
                        }
                        folding = Some((id, all * category_out));
                    }
                }
                _ => {}
            }
            let whole = layout.height;
            if let Some((_, left)) = folding.as_mut().filter(|_| moves) {
                layout.height = whole.min(*left);
                *left -= layout.height;
            }
            if layout.height <= 0.0 {
                continue;
            }
            let top = ui.cursor().top();
            let header = !matches!(row, ChannelRow::Channel { .. } | ChannelRow::Thread { .. });
            let rect = Rect::from_min_size(pos2(ui.cursor().left(), top + if header { 16.0 } else { 0.0 }),
                vec2(ui.available_width(), if header { 24.0 } else { super::dense(34.0) }));
            if chosen && previous != selected {
                ui.data_mut(|d| d.insert_temp(selection_key, id));
                // (The list's saved place wins, unless another channel has been
                // opened since it was saved.)
                let opened = previous.is_some();
                if (!restoring || opened) && !dragging && (rect.bottom() <= view.top() || rect.top() >= view.bottom()) {
                    ui.scroll_to_rect(rect, Some(egui::Align::Center));
                    place_given_up = restoring;
                }
            }
            let ChannelLayout { unread, mentions, .. } = layout;
            if unread || mentions > 0 {
                let mention = mentions > 0;
                if rect.bottom() <= view.top() {
                    if mention || above.is_none_or(|(_, m)| !m) {
                        above = Some((rect, mention));
                    }
                } else if rect.top() >= view.bottom() && below.is_none_or(|(_, m)| mention && !m) {
                    below = Some((rect, mention));
                }
            }
            // A category's midpoint depends on its entire block, even if
            // only the last few channels in it are on screen.
            if collect_targets {
                match row {
                    ChannelRow::Category { .. } => targets.push((rect, id, true)),
                    ChannelRow::Channel { own: true, .. } => targets.push((rect, id, false)),
                    _ => {}
                }
            }
            voice_listed |= matches!(row, ChannelRow::Channel { kind: channel_kind::GUILD_VOICE, .. });
            let row_id = || egui::Id::new(("guild_row", gid, id));
            // egui drops focus when a widget disappears for a frame.
            let offscreen = top + layout.height <= view.top() - CHANNEL_ROW_OVERSCAN || top >= view.bottom() + CHANNEL_ROW_OVERSCAN;
            let mut focus_here = false;
            if let Some(f) = focused.filter(|_| offscreen || focus_moved) {
                let row_id = row_id();
                let on_row = f == row_id || f == row_id.with("status") || f == row_id.with("plus") || f == row_id.with("fold") || (0..3).any(|i| f == row_id.with(("chan_btn", i)));
                if on_row && focus_moved && (rect.bottom() <= view.top() || rect.top() >= view.bottom()) {
                    ui.scroll_to_rect(rect, None);
                }
                let on_avatar = layout.avatars && self.store.voice.get(&id).is_some_and(|users| users.iter().any(|u| f == row_id.with(("avatar", *u))));
                let bottom = top + layout.height;
                if on_avatar && focus_moved && (bottom <= view.top() || bottom - super::dense(32.0) >= view.bottom()) {
                    ui.scroll_to_rect(rect.with_max_y(bottom), None);
                }
                focus_here = on_row || on_avatar || (voice && self.store.voice.get(&id).is_some_and(|users| users.iter().any(|u| f == row_id.with(*u) || f == row_id.with(("live", *u)))));
            }
            if offscreen && !focus_here && !read_out {
                ui.add_space(layout.height);
                continue;
            }
            let row_id = row_id();
            // (A thread's row draws as much of itself as there is room for.)
            let cut = layout.height < whole && !matches!(row, ChannelRow::Thread { .. });
            let everything = ui.clip_rect();
            if cut {
                ui.set_clip_rect(everything.intersect(Rect::everything_above(top + layout.height)));
            }
            match row {
                ChannelRow::Category { id, name } => {
                    // Discord: 16 px above a 24 px row, 14 px medium in --channels-default.
                    ui.add_space(16.0);
                    let collapsed = self.collapsed.contains(id);
                    let (r, resp) = sidebar_slot(ui, row_id, 24.0, Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    super::a11y(&resp, egui::WidgetType::CollapsingHeader, name);
                    let resp = if can_manage { resp.interact(Sense::drag()) } else { resp };
                    if can_manage && drag_began(ui, &resp) {
                        drag_start = Some(*id);
                    }
                    // A muted category: name and chevron in text-muted at half
                    // opacity (hovering still brightens them).
                    let muted = self.store.muted_itself(*id);
                    let c = if resp.hovered() {
                        t.interactive_hover
                    } else if muted {
                        t.text_muted
                    } else {
                        t.channel_default
                    };
                    let c = if muted { c.gamma_multiply(0.5) } else { c };
                    // Discord's refresh: the category name as written (no capitals
                    // forced), the chevron after it.
                    let chevron = if collapsed { icon::CHEVRON } else { icon::CHEVRON_DOWN };
                    // (Up to the "+", where there is one.)
                    let end = r.right() - if can_manage { 44.0 } else { 28.0 };
                    let font = crate::style::medium(14.0);
                    let name = super::elide_text_emoji(ui, name, &font, end - r.left() - 16.0);
                    let drawn = super::paint_text_emoji(ui, ui.painter(), pos2(r.left() + 16.0, r.center().y), &name, font, c);
                    let at = pos2((drawn.right() + 10.0).min(end + 8.0), r.center().y + 1.0);
                    if folding.is_some() {
                        paint_icon_turned(ui.painter(), at, icon::CHEVRON_DOWN, 0.4, category_out - 1.0, c);
                    } else {
                        ui.painter().text(at, Align2::CENTER_CENTER, chevron, icon_font(8.0), c);
                    }
                    // "+": create a channel in this category (16 px, 16 px from the right).
                    let mut plus_clicked = false;
                    if can_manage {
                        let p = Rect::from_center_size(pos2(r.right() - 25.0, r.center().y), vec2(18.0, 18.0));
                        let pr = ui.interact(p, row_id.with("plus"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        ui.painter().text(p.center(), Align2::CENTER_CENTER, icon::ADD, icon_font(12.0), if pr.hovered() { t.header_primary } else { t.channel_default });
                        if pr.on_hover_text(crate::i18n::tr("Create Channel")).clicked() {
                            create_in = Some(*id);
                            plus_clicked = true;
                        }
                    }
                    if resp.clicked() && !plus_clicked {
                        toggle = Some(*id);
                    }
                    if resp.secondary_clicked() {
                        channel_menu = resp.interact_pointer_pos().map(|p| (*id, p));
                    }
                }
                // Discord's "Pinned Channels" and "Suggested": a category's
                // header without the chevron or "+" (it doesn't fold, nothing
                // is made in it).
                ChannelRow::Pinned => plain_header(ui, row_id, t, crate::i18n::tr("Pinned Channels")),
                ChannelRow::Suggested => {
                    let name = crate::i18n::tr("Suggested");
                    plain_header(ui, row_id, t, name);
                    let x = Rect::from_center_size(pos2(rect.right() - 25.0, rect.center().y), vec2(20.0, 20.0));
                    let xr = ui.interact(x, row_id.with("plus"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    super::a11y(&xr, egui::WidgetType::Button, &crate::i18n::trf("Clear {name}", &[("name", &name)]));
                    let c = if xr.hovered() { t.interactive_hover } else { t.channel_default };
                    let (p, line) = (ui.painter(), Stroke::new(1.4_f32, c));
                    p.circle_stroke(x.center(), 7.0, line);
                    for d in [vec2(2.6, 2.6), vec2(2.6, -2.6)] {
                        p.line_segment([x.center() - d, x.center() + d], line);
                    }
                    clear_suggested |= xr.on_hover_text(crate::i18n::tr("Clear")).clicked();
                }
                ChannelRow::VoicePart { all, .. } => {
                    let (r, _) = sidebar_slot(ui, row_id, VOICE_PART_LINE, Sense::hover());
                    ui.painter().hline(r.x_range().shrink(16.0), r.top() + 8.5, Stroke::new(1.0_f32, t.border_subtle));
                    if *all {
                        ui.add_space(layout.height - VOICE_PART_LINE);
                    } else {
                        plain_header(ui, row_id.with("name"), t, crate::i18n::tr("Active Now"));
                    }
                }
                ChannelRow::VoiceCategory { name, .. } => plain_header(ui, row_id.with("voice"), t, name),
                ChannelRow::VoiceButton { all } => {
                    let (r, _) = sidebar_slot(ui, row_id, layout.height, Sense::hover());
                    let label = crate::i18n::tr(if *all { "Hide Voice Channels" } else { "Show All" });
                    let at = Rect::from_min_size(pos2(r.left() + 16.0, r.top() + 8.0), vec2(r.width() - 32.0, super::button::Size::Sm.height()));
                    let button = super::button::Button::secondary(label).size(super::button::Size::Sm).icon(icon::VOICE).width(at.width());
                    switch_voice |= button.show_at(ui, t, at, row_id.with("button")).clicked();
                }
                ChannelRow::Thread { id, name, .. } => {
                    let muted = self.store.row_muted(*id);
                    // (The line beside them ends at the last one that shows.)
                    let last = !threads.any(|(thread, row)| {
                        (room > 0.0 || !folds(&self.store, thread)) && channel_layout(&self.store, row, base, selected == Some(thread), folded && !moves, false, false).height > 0.0
                    });
                    let resp = thread_row(ui, row_id, t, chosen, unread, muted, mentions, name, last, layout.height);
                    arrow::drawn(ui, Place::Channel(*id), resp.rect);
                    if resp.secondary_clicked() {
                        channel_menu = resp.interact_pointer_pos().map(|p| (*id, p));
                    }
                    if resp.clicked() {
                        select = Some(*id);
                    }
                }
                ChannelRow::Channel { id, name, kind, own, .. } => {
                    let selected = chosen;
                    let glyph = super::channel_icon(*kind);
                    let muted = self.store.row_muted(*id);
                    let ch = self.store.channels.get(id);
                    // Discord's user-limit pill: voice channels with a limit
                    // (10000 means none) that you may join.
                    let users = ch
                        .filter(|c| channel_kind::is_voice(c.kind) && (1..10_000).contains(&c.user_limit))
                        .filter(|c| self.store.can_connect(c))
                        .map(|c| (self.store.voice.get(id).map_or(0, Vec::len), c.user_limit));
                    let typing = if channel_kind::is_voice(*kind) { None } else { self.typing_indicator(*id, selected, muted) };
                    // Rencord's BetterNsfwTag: a badge after an age-restricted channel's name.
                    let nsfw_tag = ch.is_some_and(|c| c.nsfw) && self.rencord.enabled("BetterNsfwTag").is_some();
                    // (Where you already are, you may stay: a moderator can
                    // move you into a channel you couldn't join.)
                    let no_entry = channel_kind::is_voice(*kind)
                        && self.voice.as_ref().is_none_or(|v| v.channel != *id)
                        && ch.is_some_and(|c| !self.store.can_connect(c) && !self.store.is_hidden(c));
                    let hidden = ch.is_some_and(|c| self.store.is_hidden(c));
                    let region = ch.filter(|c| channel_kind::is_voice(c.kind) && !hidden).and_then(|c| self.region_pill(c));
                    let here = ch.zip(base).and_then(|(c, base)| self.store.channel_perms_from(c, base));
                    let may = |perm: u64, in_server: bool| !no_entry && !hidden && here.map_or(in_server, |p| p & perm != 0);
                    let ex = RowExtras {
                        // Lock icon on anything hidden, not only what a
                        // @everyone deny overwrite locks (ShowHiddenChannels).
                        private: hidden || ch.is_some_and(|c| self.store.draws_lock(c)),
                        no_entry,
                        can_invite: may(discord::model::permissions::CREATE_INSTANT_INVITE, can_invite),
                        can_edit: may(discord::model::permissions::MANAGE_CHANNELS, can_manage) || !no_entry && !hidden && ch.is_some_and(|c| self.channel_has_integrations(c)),
                        can_chat: channel_kind::is_voice(*kind) && !no_entry && !hidden && ch.is_some(),
                        users,
                        marks_w: if nsfw_tag { NSFW_TAG_W } else { 0.0 } + if typing.is_some() { TYPING_DOTS_W } else { 0.0 },
                        since: ch.and_then(|c| self.store.voice_started_at(c)),
                        fold,
                        news: ch.map_or_else(ForumNews::default, |c| self.store.forum_news(c)),
                        tail: if region.is_some() { super::region::ROOM } else { 0.0 },
                    };
                    let mut out = channel_row_ex(ui, row_id, t, selected, unread, muted, mentions, glyph, name, ex);
                    arrow::drawn(ui, Place::Channel(*id), out.resp.rect);
                    // (A pinned or suggested channel isn't dragged: Discord's list doesn't move it either.)
                    if can_manage && *own {
                        out.resp = out.resp.interact(Sense::drag());
                        if drag_began(ui, &out.resp) {
                            drag_start = Some(*id);
                        }
                    }
                    if out.resp.hovered() && !selected {
                        hovered_channel = Some(*id);
                    }
                    if out.resp.secondary_clicked() {
                        channel_menu = out.resp.interact_pointer_pos().map(|p| (*id, p));
                    }
                    if let Some(region) = &region {
                        let (pill, below) = self.region_pill_ui(ui, t, out.resp.rect, *id, region);
                        if pill.clicked() {
                            region_menu = Some((*id, below));
                        } else if pill.secondary_clicked() {
                            channel_menu = pill.interact_pointer_pos().map(|p| (*id, p));
                        }
                    }
                    if out.fold {
                        fold_threads = Some(*id);
                    } else if out.invite {
                        invite = Some(*id);
                    } else if out.edit {
                        edit = Some(*id);
                    } else if out.chat {
                        open_chat = Some(*id);
                    } else if out.resp.clicked() && channel_kind::is_voice(*kind) && ch.is_some_and(|c| self.store.is_hidden(c)) {
                        // A hidden voice channel (ShowHiddenChannels port):
                        // selecting it shows the lock screen; never connect.
                        select = Some(*id);
                    } else if no_entry {
                        // (Discord does nothing on a click here.)
                    } else if out.resp.clicked() && channel_kind::is_voice(*kind) {
                        if self.voice_click_joins(&out.resp, *id) {
                            join_voice = Some(*id);
                        }
                    } else if out.resp.clicked() {
                        select = Some(*id);
                    }
                    // Rencord's TypingIndicator (Vencord's): dots after the name while
                    // someone types here, who in the tooltip.
                    let mut marks = out.marks;
                    if nsfw_tag {
                        let tag = Rect::from_min_size(pos2(marks.left() + 4.0, marks.center().y - 8.0), vec2(NSFW_TAG_W - 6.0, 16.0));
                        ui.painter().rect_filled(tag, 4.0, t.danger.gamma_multiply(0.2));
                        ui.painter().text(tag.center(), Align2::CENTER_CENTER, "NSFW", bold_font(9.5), t.danger);
                        marks.min.x += NSFW_TAG_W;
                    }
                    if let Some((tip, ends)) = typing {
                        let c = marks.center();
                        for k in -1..=1 {
                            ui.painter().circle_filled(pos2(c.x + k as f32 * 6.0, c.y), 2.2, t.interactive_normal);
                        }
                        ui.interact(marks, egui::Id::new(("typing_dots", id.0)), Sense::hover()).on_hover_text(tip);
                        ui.ctx().request_repaint_after(ends);
                    }
                    // Discord's status line under a voice channel: its status (which
                    // opens the editor if you may set it), or "Set a channel status"
                    // while you're in the call and may.
                    // A live Stage: its topic.
                    if *kind == channel_kind::GUILD_STAGE_VOICE {
                        if let Some(topic) = self.store.stage_instances.get(id).map(|s| s.topic.clone()) {
                            let (r, _) = sidebar_slot(ui, row_id.with("topic"), super::dense(18.0), Sense::hover());
                            let font = crate::style::medium(12.0);
                            let (x, max_x) = (r.left() + 44.0, r.right() - 16.0);
                            let text = super::elide_text_emoji(ui, &topic, &font, max_x - x);
                            let painter = ui.painter_at(r.with_max_x(max_x));
                            super::paint_text_emoji(ui, &painter, pos2(x, r.center().y), &text, font, crate::voice_call::VOICE_GREEN);
                        }
                    }
                    if *kind == channel_kind::GUILD_VOICE {
                        let status = ch.and_then(|c| self.store.voice_status_of(c));
                        let may_set = ch.and_then(|c| self.store.channel_perms(c)).is_some_and(|p| p & SET_VOICE_CHANNEL_STATUS != 0);
                        if layout.detail {
                            let (r, sr) = sidebar_slot(ui, row_id.with("status"), super::dense(18.0), if may_set { Sense::click() } else { Sense::hover() });
                            let hot = may_set && sr.hovered();
                            let color = if hot { t.interactive_hover } else { t.channel_default };
                            let font = crate::style::medium(12.0);
                            let (x, max_x) = (r.left() + 44.0, r.right() - 16.0);
                            let text = match status {
                                Some(s) => super::elide_text_emoji(ui, s, &font, max_x - x),
                                None => {
                                    let label = crate::i18n::tr("Set a channel status");
                                    super::elide_text_emoji(ui, label, &font, max_x - x - 16.0)
                                }
                            };
                            let painter = ui.painter_at(r.with_max_x(max_x));
                            let drawn = super::paint_text_emoji(ui, &painter, pos2(x, r.center().y), &text, font, color);
                            if status.is_none() {
                                painter.text(pos2(drawn.right() + 4.0, r.center().y), Align2::LEFT_CENTER, icon::EDIT, icon_font(12.0), color);
                            }
                            if may_set && sr.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                edit_status = Some(*id);
                            }
                        }
                    }
                    // Who's in this voice channel: avatar, server nickname,
                    // and Discord's mute / deafen / LIVE / camera marks.
                    if channel_kind::is_voice(*kind) {
                        let mut area = out.resp.rect;
                        if self.store.voice.get(id).is_some_and(|v| !v.is_empty()) {
                            area.max.y = top + layout.height;
                        }
                        voice_targets.push((area, *id));
                        // (Only where someone is in it: the permission check scans roles.)
                        let movable = self.store.voice.get(id).is_some_and(|u| !u.is_empty())
                            && self.store.channels.get(id).is_some_and(|c| super::moderation::can_move_members(&self.store, c));
                        let in_voice = self.store.voice_order(*id);
                        // "Hide Names" (or a folded category): one row of
                        // avatars, six at most then "+N" (Discord's collapsedMax).
                        if layout.avatars {
                            const MAX: usize = 6;
                            let (r, _) = sidebar_slot(ui, row_id.with("avatars"), super::dense(32.0), Sense::hover());
                            let shown = if in_voice.len() > MAX + 1 { MAX } else { in_voice.len() };
                            let mut x = r.left() + 56.0;
                            for &uid in &in_voice[..shown] {
                                let user = self.store.users.get(&uid);
                                let av = Rect::from_min_size(pos2(x, r.center().y - 12.0), vec2(24.0, 24.0));
                                if av.right() > r.right() - 8.0 {
                                    break;
                                }
                                let name = user.map(|u| crate::streamer::name(u).into_owned()).unwrap_or_default();
                                let resp = ui.interact(av, row_id.with(("avatar", uid)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                super::a11y(&resp, egui::WidgetType::Button, &name);
                                paint_avatar(ui, av, user.map(|u| u.avatar_or_default(48)), &name);
                                if self.is_speaking(uid) {
                                    super::speaking_ring::circle(ui.painter(), av.center(), 12.0, 2.0, 1.0);
                                }
                                let resp = resp.on_hover_text(&name);
                                if resp.secondary_clicked() {
                                    voice_menu = Some((uid, *id, resp.interact_pointer_pos().unwrap_or(av.center())));
                                }
                                if resp.clicked() {
                                    if let Some(u) = user.cloned() {
                                        voice_profile = Some((u, resp.interact_pointer_pos().unwrap_or(av.center())));
                                    }
                                }
                                x += 28.0;
                            }
                            if shown < in_voice.len() {
                                let more = format!("+{}", in_voice.len() - shown);
                                ui.painter().text(pos2(x + 2.0, r.center().y), Align2::LEFT_CENTER, more, crate::style::medium(14.0), t.text_muted);
                            }
                            debug_assert!((ui.cursor().top() - top - layout.height).abs() < 0.1);
                            continue;
                        }
                        for uid in in_voice {
                            let y = ui.cursor().top();
                            let on_them = focused.is_some_and(|f| f == row_id.with(uid) || f == row_id.with(("live", uid)));
                            if on_them && focus_moved && (y + super::dense(32.0) <= view.top() || y >= view.bottom()) {
                                ui.scroll_to_rect(Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), super::dense(32.0))), None);
                            }
                            if (y + super::dense(32.0) <= view.top() - CHANNEL_ROW_OVERSCAN || y >= view.bottom() + CHANNEL_ROW_OVERSCAN) && !on_them && !read_out {
                                ui.add_space(super::dense(32.0));
                                continue;
                            }
                            let user = self.store.users.get(&uid).cloned();
                            let nick = self.store.nick_in(Some(gid), None, uid);
                            // (Empty until their name arrives: a stand-in bar meanwhile.)
                            let uname = nick.or_else(|| user.as_ref().map(|u| crate::streamer::name(u).into_owned())).unwrap_or_default();
                            let (r, vresp) = sidebar_slot(ui, row_id.with(uid), super::dense(32.0), Sense::click());
                            let vresp = vresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                            super::a11y(&vresp, egui::WidgetType::Button, &uname);
                            let vresp = if movable { vresp.interact(Sense::drag()) } else { vresp };
                            if movable && drag_began(ui, &vresp) {
                                member_drag_start = Some((uid, *id));
                            }
                            let row = Rect::from_min_max(pos2(r.left() + 36.0, r.top() + 1.0), pos2(r.right() - 8.0, r.bottom() - 1.0));
                            if vresp.hovered() {
                                ui.painter().rect_filled(row, 4.0, t.bg_hover);
                            }
                            let av = Rect::from_center_size(pos2(row.left() + 16.0, r.center().y), vec2(24.0, 24.0));
                            paint_avatar(ui, av, user.as_ref().map(|u| u.avatar_or_default(48)), &uname);
                            // Green ring while they talk (in the call you are in).
                            if self.is_speaking(uid) {
                                super::speaking_ring::circle(ui.painter(), av.center(), av.width() / 2.0, 2.0, 1.0);
                            }
                            self.call_effects(ui, *id, uid, av, true, true);
                            let mut flags = self.store.voice_flags_in(*id, uid);
                            if Some(uid) == self.store.me_id() && self.voice.as_ref().is_some_and(|v| v.channel == *id) {
                                flags.muted = self.mic_off() || flags.server_mute;
                                flags.deafened = self.self_deaf || flags.server_deaf;
                            }
                            // Marks on the right, right-most first.
                            let mut right = row.right() - 6.0;
                            let mut marks: Vec<(&str, Color32)> = Vec::new();
                            // Like Discord: the mic when muted, the headphones
                            // when deafened (deafening mutes too, so both),
                            // each red when a moderator did it.
                            if flags.deafened {
                                marks.push((icon::DEAFENED, if flags.server_deaf { t.danger } else { t.interactive_normal }));
                            }
                            if flags.muted {
                                marks.push((icon::MIC_OFF, if flags.server_mute { t.danger } else { t.interactive_normal }));
                            }
                            if flags.video {
                                marks.push(("\u{E714}", t.interactive_normal));
                            }
                            for (glyph, color) in marks {
                                ui.painter().text(pos2(right - 8.0, r.center().y), Align2::CENTER_CENTER, glyph, icon_font(14.0), color);
                                right -= 20.0;
                            }
                            if self.voice_ui.soundboard_muted(uid) {
                                let mark = Rect::from_center_size(pos2(right - 8.0, r.center().y), vec2(16.0, 16.0));
                                let p = ui.painter();
                                p.text(mark.center(), Align2::CENTER_CENTER, super::soundboard::SOUNDBOARD, icon_font(14.0), t.interactive_normal);
                                p.line_segment([mark.left_bottom() + vec2(1.0, -1.0), mark.right_top() + vec2(-1.0, 1.0)], Stroke::new(1.5_f32, t.interactive_normal));
                                ui.interact(mark, egui::Id::new(("soundboard_muted", id.0, uid.0)), Sense::hover()).on_hover_text(crate::i18n::tr("Soundboard Muted"));
                                right -= 20.0;
                            }
                            if flags.streaming {
                                let g = ui.painter().layout_no_wrap("LIVE".into(), bold_font(10.0), Color32::WHITE);
                                let pill = Rect::from_min_max(pos2(right - g.size().x - 10.0, r.center().y - 8.0), pos2(right, r.center().y + 8.0));
                                ui.painter().rect_filled(pill, 8.0, t.danger);
                                ui.painter().galley(pill.center() - g.size() / 2.0, g, Color32::WHITE);
                                right = pill.left() - 4.0;
                                // A click on it watches the stream, as a double
                                // click on the row does (#491).
                                let live = ui.interact(pill, row_id.with(("live", uid)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                live.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::i18n::tr("Watch Stream")));
                                if live.on_hover_text(crate::i18n::tr("Watch Stream")).clicked() || vresp.double_clicked() {
                                    watch = Some((uid, *id));
                                }
                            }
                            // Rencord's StaffTag.
                            if let Some(staff) = user.as_ref().and_then(|u| self.staff_tag(Some(gid), Some(*id), u, &[])) {
                                let center = pos2(right - 8.0, r.center().y);
                                ui.painter().text(center, Align2::CENTER_CENTER, staff.icon, icon_font(14.0), staff.color);
                                if eframe::pointer_over(ui, Rect::from_center_size(center, vec2(16.0, 16.0))) {
                                    vresp.clone().on_hover_text(staff.label);
                                }
                                right -= 20.0;
                            }
                            let fg = if vresp.hovered() { t.interactive_hover } else { t.channel_default };
                            let fg = self.role_color_in(Some(gid), uid, "voiceUsers").unwrap_or(fg);
                            let name_pos = pos2(av.right() + 8.0, r.center().y);
                            if uname.is_empty() {
                                super::chat_placeholder::name_bar(ui, name_pos, 72.0, t.text_normal);
                            } else {
                                let font = FontId::proportional(14.0);
                                let shown = super::elide_text_emoji(ui, &uname, &font, right - name_pos.x);
                                super::paint_text_emoji(ui, ui.painter(), name_pos, &shown, font, fg);
                            }
                            if flags.streaming && vresp.contains_pointer() && self.member_drag.is_none() && self.profile.is_none() {
                                stream_hover = Some((uid, *id, pos2(ui.max_rect().right() + 8.0, row.top() - 40.0), r));
                            }
                            if vresp.secondary_clicked() {
                                voice_menu = Some((uid, *id, vresp.interact_pointer_pos().unwrap_or(row.center())));
                            }
                            if vresp.clicked() && watch.is_none() {
                                // (A streamer too: Watch Stream is on their card.)
                                if let Some(u) = user {
                                    voice_profile = Some((u, vresp.interact_pointer_pos().unwrap_or(row.center())));
                                }
                            }
                        }
                    }
                }
            }
            if cut {
                ui.add_space(layout.height - whole);
                ui.set_clip_rect(everything);
            }
            debug_assert!((ui.cursor().top() - top - layout.height).abs() < 0.1);
        }
        let pushed = steady.end(ui);
        if place_given_up {
            self.channel_scroll_pending = None;
        }
        if !dragging {
            for (target, up) in [(above, true), (below, false)] {
                let Some((target, mention)) = target else { continue };
                let (label, fill) = if mention { (crate::i18n::tr("New Mentions"), t.danger) } else { (crate::i18n::tr("New Unreads"), t.accent) };
                let y = if up { view.top() + 18.0 } else { view.bottom() - 18.0 };
                let pill = Rect::from_center_size(pos2(view.center().x, y), vec2(view.width() - 24.0, 24.0));
                let resp = ui.interact(pill, egui::Id::new(("channel_unreads", gid, up)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                super::a11y(&resp, egui::WidgetType::Button, label);
                ui.painter().rect_filled(pill, 12.0, fill);
                ui.painter().text(pill.center(), Align2::CENTER_CENTER, label, bold_font(12.0), Color32::WHITE);
                if resp.clicked() {
                    ui.scroll_to_rect(target, Some(egui::Align::Center));
                }
            }
        }
        if let Some(id) = toggle {
            self.set_category_collapsed(id, !self.collapsed.contains(&id));
        }
        if let Some(id) = fold_threads {
            self.fold_threads(id);
        }
        if clear_suggested {
            let ids = rows.iter().skip_while(|r| !matches!(r, ChannelRow::Suggested)).skip(1).map_while(|r| match r {
                ChannelRow::Channel { id, own: false, .. } | ChannelRow::Thread { id, .. } => Some(*id),
                _ => None,
            });
            self.clear_suggested(gid, ids.collect());
        }
        if switch_voice {
            if !self.voice_all_shown.remove(&gid) {
                self.voice_all_shown.insert(gid);
            }
            self.nav_dirty.set(Some(std::time::Instant::now()));
        }
        if let Some((u, at)) = voice_profile {
            // (Their profile opens where a streamer's card is.)
            self.golive_ui.card = None;
            self.open_profile(u, Some(gid), at + vec2(16.0, -40.0));
        }
        if let Some((uid, channel, at)) = voice_menu {
            self.toggle_voice_menu(super::voice_menu::VoiceMenuKind::User(uid, channel), Rect::from_min_size(at, vec2(1.0, 1.0)));
        }
        if let Some((uid, channel, at, row)) = stream_hover {
            let seen = self.ctx.input(|i| i.time);
            // A newly hovered streamer moves the card; the same one just keeps it.
            match self.golive_ui.card.as_mut() {
                Some(c) if c.streamer == uid => {
                    c.seen = seen;
                    c.row = row;
                }
                _ => self.golive_ui.card = Some(crate::golive::StreamCard { streamer: uid, channel, at, row, seen, shown: None }),
            }
        }
        if let Some(id) = drag_start.filter(|_| self.channel_drag.is_none()) {
            self.channel_drag = Some(id);
        }
        if let Some(drag) = member_drag_start.filter(|_| self.member_drag.is_none()) {
            self.member_drag = Some(drag);
        }
        if let Some(id) = join_voice {
            // Discord web opens the call you switch to when you were looking at the one
            // you're in; otherwise the page you're on stays (clicking the channel you're
            // already in opens it, in `join_voice`).
            let watching_call = self.voice.as_ref().is_some_and(|v| self.current_channel == Some(v.channel));
            self.join_voice(id);
            if watching_call {
                self.open_call_view();
            }
        }
        if let Some((id, at)) = channel_menu {
            self.open_channel_menu(id, at);
        }
        if let Some((id, at)) = region_menu {
            self.open_region_menu(id, at);
        }
        if let Some(id) = edit_status {
            self.open_voice_status(id);
        }
        // Discord asks for a server's voice channel statuses and call start
        // times once per connection, when one of its voice channels shows.
        if voice_listed && self.conn == ConnState::Online && self.store.channel_info_asked.insert(gid) {
            let ask = serde_json::json!({ "op": 43, "d": { "guild_id": gid.to_string(), "fields": ["status", "voice_start_time"] } });
            self.backend.send(crate::backend::Command::GatewaySend(ask));
        }
        self.channel_drag_ui(ui, gid, &targets, t);
        self.member_drag_ui(ui, gid, &voice_targets, t);
        if let Some(id) = select {
            // Picking a channel leaves Members / Server Boosts / Server Shop.
            self.guild_pages.open = None;
            self.select_channel(Some(id));
        }
        if let Some(id) = open_chat {
            self.open_voice_chat(id);
        }
        if let Some((uid, channel)) = watch {
            self.profile = None;
            self.watch_from_list(uid, channel);
        }
        if let Some(id) = hovered_channel {
            self.hover_prefetch(id);
        }
        if let Some(id) = invite {
            self.open_invite(id, "Guild Channels");
        }
        if let Some(id) = edit {
            self.open_channel_settings(id);
        }
        if let Some(cat) = create_in {
            self.open_create_channel(gid, Some(cat), 0);
        }
        pushed
    }

    /// Home: Friends + the DM list. The "+" opens the New Message dialog;
    /// returns true only when the quick switcher should open.
    fn home_list(&mut self, ui: &mut Ui, t: &Theme) -> bool {
        // Discord's rows sit exactly 40 (pages) / 44 (DMs) px apart.
        ui.spacing_mut().item_spacing.y = 0.0;
        // Friends row: 20 px icon 8 px in, 16 px medium label at 40 px, 8 px corners.
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), super::dense(40.0)), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let inner = rect.shrink2(vec2(8.0, 1.0));
        let sel = self.friends_open && !self.requests_open && self.store_page.is_none();
        if sel || resp.hovered() {
            ui.painter().rect_filled(inner, 8.0, if sel { t.bg_selected } else { t.bg_hover });
        }
        let fg = if sel { t.text_normal } else if resp.hovered() { t.interactive_hover } else { t.text_muted };
        super::paint_icon(ui.painter(), Rect::from_center_size(pos2(inner.left() + 18.0, inner.center().y), vec2(20.0, 20.0)), icon::FRIENDS, fg);
        ui.painter().text(pos2(inner.left() + 40.0, inner.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Friends"), crate::style::medium(16.0), fg);
        mention_badge(ui, pos2(inner.right() - 24.0, inner.center().y), self.pending_friend_badge());
        super::home_rows::on_right_click(&resp);
        if resp.clicked() {
            self.friends_open = true;
            self.requests_open = false;
            self.store_page = None;
            self.current_channel = None;
            // Home (and the next start) comes back to Friends, as in Discord.
            self.last_channel.remove(&None);
        }
        // Message Requests, Nitro, Shop and Quests: in-app pages. (Discord
        // calls Nitro "Nitro Home" for those who have it, not Basic.)
        // Message Requests is only there while someone's request (or one
        // filtered as spam) waits, as in Discord, and stays while its page
        // is open, so accepting the last one doesn't pull the row away.
        // Each of them can be hidden (`home_rows`).
        use crate::features::StorePage;
        let requests = self.pending_message_request_badge();
        let any_request = requests > 0 || self.requests_open || self.store.channels.private().any(|c| c.is_message_request);
        let nitro = if self.has_tier2() { "Nitro Home" } else { "Nitro" };
        let mut open: Option<Option<StorePage>> = None;
        let rows = self.prefs.home_rows;
        for (shown, glyph, label, page, badge) in [
            (rows.requests && any_request, icon::MAIL, crate::i18n::tr("Message Requests"), None, requests),
            (rows.nitro, icon::NITRO, crate::i18n::tr(nitro), Some(StorePage::Nitro), 0),
            (rows.shop, icon::SHOP, crate::i18n::tr("Shop"), Some(StorePage::Shop), 0),
            (rows.quests, icon::QUESTS, crate::i18n::tr("Quests"), Some(StorePage::Quests), 0),
        ] {
            if !shown {
                continue;
            }
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), super::dense(40.0)), Sense::click());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let inner = rect.shrink2(vec2(8.0, 1.0));
            let selected = self.friends_open
                && match page {
                    None => self.requests_open,
                    Some(p) => !self.requests_open && self.store_page == Some(p),
                };
            if selected || resp.hovered() {
                ui.painter().rect_filled(inner, 8.0, if selected { t.bg_selected } else { t.bg_hover });
            }
            let fg = if selected { t.text_normal } else if resp.hovered() { t.interactive_hover } else { t.text_muted };
            ui.painter().text(pos2(inner.left() + 18.0, inner.center().y), Align2::CENTER_CENTER, glyph, icon_font(20.0), fg);
            // Discord cuts the label with "…" before the badge (room for "99+") or the row's end.
            let font = crate::style::medium(16.0);
            let end = if badge > 0 { inner.right() - 44.0 } else { inner.right() - 8.0 };
            let label = super::elide_text_emoji(ui, label, &font, end - (inner.left() + 40.0));
            ui.painter().text(pos2(inner.left() + 40.0, inner.center().y), Align2::LEFT_CENTER, label, font, fg);
            mention_badge(ui, pos2(inner.right() - 24.0, inner.center().y), badge);
            super::home_rows::on_right_click(&resp);
            if resp.clicked() {
                open = Some(page);
            }
        }
        self.home_rows_menu(&ui.ctx().clone());
        match open {
            Some(None) => self.open_message_requests(),
            Some(Some(p)) => self.open_store_page(p),
            None => {}
        }

        // Divider 12 px under the pages, then "Direct Messages" (14 px medium).
        ui.add_space(12.0);
        let y = ui.cursor().top() + 0.5;
        let x = ui.max_rect().x_range();
        ui.painter().hline((x.min + 8.0)..=x.max, y, Stroke::new(1.0_f32, t.border_subtle));
        ui.add_space(13.0);

        let mut plus = false;
        let mut select = None;
        let mut menu_at: Option<(Id, egui::Pos2)> = None;
        let mut hovered_dm = None;
        let mut close_dm: Option<(Id, bool)> = None;
        let mut leave_group: Option<Id> = None;
        let mut wave_dm: Option<Id> = None;
        // PinDMs' groups, then "Direct Messages": pinned DMs first (Discord:
        // its own group, newest message first like the rest).
        use super::pin_dms::Entry;
        let groups = self.dm_groups().unwrap_or_default();
        let mut drops = Vec::new();
        let dragging = !groups.is_empty() && egui::DragAndDrop::has_payload_of_type::<Entry>(ui.ctx());
        for entry in self.dm_entries(&groups) {
            let id = match entry {
                Entry::Dm(id) => id,
                Entry::Group(i) => {
                    if let Some(rect) = self.dm_group_header(ui, t, i, &groups) {
                        if dragging { drops.push((entry, rect)); }
                    }
                    continue;
                }
                Entry::DirectMessages => {
                    if !groups.is_empty() {
                        ui.add_space(8.0);
                    }
                    let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    if dragging { drops.push((entry, hr)); }
                    ui.painter().text(pos2(hr.left() + 16.0, hr.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Direct Messages"), crate::style::medium(14.0), t.channel_default);
                    let pr = Rect::from_center_size(pos2(hr.right() - 24.0, hr.center().y), vec2(18.0, 18.0));
                    let pb = ui.interact(pr, ui.id().with("dm_plus"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().text(pr.center(), Align2::CENTER_CENTER, icon::ADD, icon_font(12.0), if pb.hovered() { t.header_primary } else { t.channel_default });
                    plus = pb.on_hover_text(crate::i18n::tr("Create Message")).clicked();
                    continue;
                }
            };
            let is_pinned = self.store.pinned_dms.contains(&id);
            let Some(c) = self.store.channels.get(&id) else { continue };
            let name = self.store.label(c);
            let is_group = c.kind == channel_kind::GROUP_DM;
            let recipient = (c.kind == channel_kind::DM).then(|| c.recipients.first()).flatten();
            let selected = self.current_channel == Some(id) && !self.friends_open;
            let unread = self.store.is_unread(id);
            let mentions = self.store.mentions(id);
            // Discord dims a muted DM, and a 1:1 DM with someone you ignored or
            // blocked, while it isn't open or hovered.
            let rel = recipient.and_then(|u| self.store.relationships.get(&u.id));
            let quiet = self.store.channel_muted(id) || rel.is_some_and(|r| r.kind == 2 || r.user_ignored);

            // Sub line: game / custom status, or member count for groups.
            let sub: Option<super::SubLine> = match recipient {
                Some(u) => self.store.presences.get(&u.id).and_then(|p| super::SubLine::under(&self.store, u, p, None)),
                None => Some(super::SubLine::Text(crate::i18n::trf("{n} Members", &[("n", &(c.recipients.len() + 1))]))),
            };
            let tag = recipient.and_then(|u| u.server_tag());

            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), super::dense(44.0)), if groups.is_empty() { Sense::click() } else { Sense::click_and_drag() });
            arrow::drawn(ui, Place::Channel(id), rect);
            if !groups.is_empty() { resp.dnd_set_drag_payload(entry); }
            if dragging { drops.push((entry, rect)); }
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            super::a11y(&resp, egui::WidgetType::Button, &name);
            let inner = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 1.0), pos2(rect.right() - 8.0, rect.bottom() - 1.0));
            let bg = if selected {
                t.bg_selected
            } else if resp.hovered() {
                t.bg_hover
            } else {
                Color32::TRANSPARENT
            };
            // Nameplate under everything; filled in once the name's width is known.
            let plate_slot = ui.painter().add(egui::Shape::Noop);
            ui.painter().rect_filled(inner, 8.0, bg);
            let av = Rect::from_center_size(pos2(inner.left() + 24.0, inner.center().y), vec2(32.0, 32.0));
            // Animated avatars and decorations play while the row is hovered.
            // A group: its picture, or Discord's default one (rows on screen only).
            let avatar = match recipient {
                Some(u) => Some(super::avatar_uri(u, 64, resp.hovered())),
                None if is_group && ui.is_rect_visible(av) => Some(super::group_dm_icon(ui.ctx(), c, 64)),
                None => None,
            };
            paint_avatar(ui, av, avatar, &name);
            if let Some(deco) = recipient.and_then(|u| super::decoration_uri(u, resp.hovered())) {
                egui::Image::new(deco).paint_at(ui, av.expand(av.width() * 0.1));
            }
            let ring = super::over(t.bg_secondary, bg);
            if let Some(left) = self.typing_in(id, recipient.map(|u| u.id)) {
                // (In a group Discord's pill is the green of someone online.)
                let status = recipient.map_or("online", |u| self.store.status_of(u.id));
                super::typing_dots::paint_status(ui, av.right_bottom() - vec2(4.0, 4.0), status, ring, left);
            } else if let Some(u) = recipient {
                paint_status_dot(ui, av.right_bottom() - vec2(4.0, 4.0), 5.0, self.store.dot_status(u.id), ring);
            }
            // Discord: 16 px medium at 52 px (12 past the avatar), white when
            // hovered, selected or unread.
            let dim = quiet && !selected && !resp.hovered();
            let unread = unread && !dim;
            let fg = if selected || unread || resp.hovered() {
                t.header_primary
            } else if dim {
                t.interactive_muted
            } else {
                t.text_muted
            };
            // Discord's "👋 Wave" on a new DM with a friend: a small secondary
            // button 5 px from the row's end, in place of the ✕.
            let wave = mentions == 0 && self.dm_row_wave(c);
            let wave_w = if wave { 24.0 + 14.0 * 1.15 + 2.0 + ui.painter().layout_no_wrap(format!("  {}", crate::i18n::tr("Wave")), crate::style::medium(14.0), Color32::WHITE).size().x } else { 0.0 };
            let right_pad = if wave {
                5.0 + wave_w + 4.0
            } else if mentions > 0 || is_pinned || selected || resp.hovered() {
                30.0
            } else {
                4.0
            };
            let painter = ui.painter_at(inner.with_max_x(inner.right() - right_pad));
            let name_font = if unread {
                bold_font(16.0)
            } else {
                crate::style::medium(16.0)
            };
            let name_y = if sub.is_some() { inner.center().y - 7.0 } else { inner.center().y };
            let name_pos = pos2(inner.left() + 52.0, name_y);
            // Rencord's PlatformIndicators: after the name and its tag, or (if
            // set) lined up at the row's end, left of the pin's and the ✕'s place.
            let devices = recipient.and_then(|u| self.store.presences.get(&u.id)).map(|p| &p.client_status);
            let devices = self.rencord.enabled("PlatformIndicators").filter(|e| e.settings.bool("list")).zip(devices);
            let devices = devices.map(|(e, client)| (client, super::platform_indicators_width(client), e.settings.bool("atEnd"), e.settings.bool("colorMobileIndicator"))).filter(|d| d.1 > 0.0);
            // (What stands after the name keeps its room, as on Discord.)
            let after = match (recipient.and_then(|u| super::bot_badge_width(&painter, u)), &tag) {
                (Some(badge), _) => 6.0 + badge,
                (None, Some((tag, badge))) => 6.0 + super::tag_chip_width(&painter, tag, badge.is_some()),
                (None, None) => 0.0,
            } + devices.map_or(0.0, |(_, wide, at_end, _)| wide + if at_end { (30.0 - right_pad).max(0.0) } else { 0.0 });
            let shown = super::elide_name(ui, &name, &name_font, recipient, (painter.clip_rect().right() - name_pos.x - after).max(24.0));
            let name_rect = match recipient {
                Some(u) => super::paint_styled_name(&painter, name_pos, Align2::LEFT_CENTER, &shown, name_font, u, fg),
                None => painter.text(name_pos, Align2::LEFT_CENTER, &shown, name_font, fg),
            };
            // Discord: hovering a DM (or having it open) swaps the pin / badge
            // slot for a small x that closes the DM (it stays in your history).
            let close_slot = Rect::from_center_size(pos2(inner.right() - 16.0, inner.center().y), vec2(24.0, 24.0));
            let closable = mentions == 0 && (eframe::pointer_over(ui, rect) || selected);
            if wave {
                let b = Rect::from_min_size(pos2(inner.right() - 5.0 - wave_w, inner.center().y - 16.0), vec2(wave_w, 32.0));
                let br = ui.interact(b, egui::Id::new(("dm_wave", id.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                ui.painter().rect(b, 8.0, overlay(if br.hovered() { 0.2 } else { 0.12 }), Stroke::new(1.0_f32, crate::style::rgba(151, 151, 159, 10)));
                super::paint_text_emoji(ui, ui.painter(), pos2(b.left() + 12.0, b.center().y), &format!("\u{1f44b}  {}", crate::i18n::tr("Wave")), crate::style::medium(14.0), t.header_primary);
                if br.on_hover_text(crate::i18n::trf("Wave to {name}", &[("name", &name)])).clicked() {
                    wave_dm = Some(id);
                }
            } else if closable {
                let x = ui.interact(close_slot, egui::Id::new(("dm_close", id.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let c = if x.hovered() { t.header_primary } else { t.interactive_normal };
                ui.painter().text(close_slot.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(12.0), c);
                let tip = if is_group { crate::i18n::tr("Leave Group") } else { crate::i18n::tr("Close DM") };
                if x.on_hover_text(crate::i18n::tr(tip)).clicked() {
                    if is_group {
                        leave_group = Some(id);
                    } else {
                        close_dm = Some((id, selected));
                    }
                }
            } else if is_pinned && mentions == 0 {
                let c = if resp.hovered() { t.header_primary } else { t.interactive_normal };
                ui.painter().text(pos2(inner.right() - 16.0, inner.center().y), Align2::CENTER_CENTER, icon::PIN, icon_font(14.0), c);
            }
            let (mut x, mut right_edge) = (name_rect.right() + 6.0, name_rect.right());
            // (Discord's DM rows carry the OFFICIAL tag, but no APP tag. Here
            // they do: a bot shouldn't pass for a person.)
            if let Some(right) = recipient.and_then(|u| super::paint_bot_badge(&painter, x, name_y, u, t)) {
                (x, right_edge) = (right + 4.0, right);
            }
            if let Some((tag, badge)) = &tag {
                right_edge = x + super::paint_tag_chip(ui, &painter, x, name_y, tag, badge.as_deref(), t);
            }
            if let Some(u) = recipient {
                if let Some((client, wide, at_end, colored)) = devices {
                    let at = if at_end { inner.right() - right_pad.max(30.0) - wide } else { right_edge } + 5.0;
                    let w = super::paint_platform_indicators(ui, &painter, at, name_y, client, colored, t.text_muted, &resp);
                    if !at_end {
                        right_edge += 5.0 + w;
                    }
                }
                if let Some(channel) = self.shown_voice(u.id, "showInDms") {
                    self.paint_speaker(ui, &painter, right_edge + 5.0, name_y, channel, t, &resp);
                    right_edge += super::vencord_extras::SPEAKER;
                }
                if super::Worn::Nameplate.shown() {
                    let shapes = super::nameplate_shapes(ui, inner, 8.0, u, super::Plate::Channel, resp.hovered(), selected, Some(right_edge));
                    ui.painter().set(plate_slot, egui::Shape::Vec(shapes));
                }
            }
            if let Some(sub) = &sub {
                let at = pos2(inner.left() + 52.0, inner.center().y + 9.0);
                let doing = sub.paint_within(ui, &painter, at, painter.clip_rect().right() - at.x, t.text_muted, super::LineSize::SMALL);
                sub.tip(ui, doing, &resp);
            }
            mention_badge(ui, pos2(inner.right() - 16.0, inner.center().y), mentions);
            if resp.hovered() && !selected {
                hovered_dm = Some(id);
            }
            if resp.clicked() {
                select = Some(id);
            }
            if resp.secondary_clicked() {
                menu_at = Some((id, resp.interact_pointer_pos().unwrap_or(rect.center())));
            }
        }
        if dragging {
            self.dm_drop(ui, t, groups, &drops);
        }
        if let Some((id, at)) = menu_at {
            self.open_dm_menu(id, at);
        }
        if let Some(id) = hovered_dm {
            self.hover_prefetch(id);
        }
        if let Some(id) = leave_group {
            self.open_leave_group(id);
        }
        if let Some((id, was_open)) = close_dm {
            self.close_dm_channel(id, was_open);
        }
        if let Some(id) = wave_dm.filter(|_| self.dev_wave.is_some()) {
            self.toast(crate::i18n::tr("Wave (test): nothing sent."), false);
            select = Some(id);
        } else if let Some(id) = wave_dm {
            // Like Discord: the wave sticker as a message, and the DM opens.
            let nonce = crate::app::new_nonce().to_string();
            let body = serde_json::json!({ "content": "", "tts": false, "sticker_ids": [super::chat::WAVE_STICKER.to_string()], "nonce": nonce });
            self.api_context("dm:wave", reqwest::Method::POST, format!("/channels/{id}/messages"), Some(body), serde_json::json!({ "location": "send_wave" }));
            select = Some(id);
        }
        if let Some(Err(e)) = self.api_take("dm:wave") {
            self.toast(crate::i18n::trf("Couldn't send the wave: {error}", &[("error", &e)]), true);
        }
        if let Some(id) = select {
            self.select_channel(Some(id));
        }
        if plus {
            self.open_create_dm();
        }
        false
    }

    /// Right-click on a DM or group DM (in the DM list or on the server rail).
    pub fn open_dm_menu(&mut self, channel: Id, at: egui::Pos2) {
        self.server_menu = None;
        self.guild_menu = None;
        self.channel_menu = None;
        self.channel_list_menu = None;
        self.ctx.data_mut(|d| d.remove::<Vec<usize>>(super::guild_menu::sub_path_id()));
        self.folder_menu = None;
        self.dm_menu = Some((channel, at, self.ctx.cumulative_pass_nr()));
    }

    /// Close a 1:1 DM from the sidebar (stays in history).
    fn close_dm_channel(&mut self, id: Id, was_open: bool) {
        // Discord's "Close DM": the channel leaves the list (the gateway's
        // CHANNEL_DELETE removes it); an open one drops back to Friends.
        self.api("dm:close", reqwest::Method::DELETE, format!("/channels/{id}?silent=false"), None);
        if was_open {
            self.friends_open = true;
            self.requests_open = false;
            self.store_page = None;
            self.current_channel = None;
        }
        // A closed DM isn't where Home goes back to.
        if self.last_channel.get(&None) == Some(&id) {
            self.last_channel.remove(&None);
        }
    }

    /// The DM / group DM right-click menu.
    pub fn dm_menu_ui(&mut self, ctx: &egui::Context) {
        if let Some(Err(e)) = self.api_take("dm-pin") {
            self.toast(crate::i18n::trf("Couldn't save the pin: {error}", &[("error", &e)]), true);
        }
        if let Some(Err(e)) = self.api_take("dm-mute") {
            self.toast(crate::i18n::trf("Couldn't save that setting: {e}", &[("e", &e)]), true);
        }
        let Some((id, at, opened)) = self.dm_menu else { return };
        let Some(chan) = self.store.channels.get(&id) else {
            self.dm_menu = None;
            return;
        };
        let t = self.theme.clone();
        let is_pinned = self.store.pinned_dms.contains(&id);
        let is_group = chan.kind == channel_kind::GROUP_DM;
        let person = (!is_group).then(|| chan.recipients.first().cloned()).flatten();
        let last_msg = chan.last_message_id;
        let can_invite = is_group && chan.recipients.len() + 1 < self.group_limit();
        let unread = self.store.is_unread(id);
        let nickname_row = person.as_ref().and_then(|u| self.friend_nickname_row(u.id));
        // The person's relationship rows, as on their profile.
        let rel = person.as_ref().and_then(|u| self.store.relationships.get(&u.id));
        let (friend, blocked, ignored) = (rel.is_some_and(|r| r.kind == 1), rel.is_some_and(|r| r.kind == 2), rel.is_some_and(|r| r.user_ignored));
        let bot = person.as_ref().is_some_and(|u| u.bot);
        // Discord's mute item: "Mute @name" (a group: "Mute Conversation") with
        // its lengths (clicked itself: the last one, until you turn it back
        // on), or "Unmute …" with when the mute ends.
        let muted = self.store.channel_muted(id);
        let mute_row = {
            let at_name = format!("@{}", self.store.label(chan));
            let label = match (is_group, muted) {
                (true, false) => crate::i18n::tr("Mute Conversation").to_string(),
                (true, true) => crate::i18n::tr("Unmute Conversation").to_string(),
                (false, false) => crate::i18n::trf("Mute {name}", &[("name", &at_name)]),
                (false, true) => crate::i18n::trf("Unmute {name}", &[("name", &at_name)]),
            };
            if muted {
                let sub = self.store.channel_mute_until.get(&id).and_then(|end| mute_until_label(end));
                Row::Item { glyph: None, label, sub, act: DM_UNMUTE, danger: false, enabled: true }
            } else {
                let times = MUTE_TIMES.iter().enumerate().map(|(i, (_, l))| item(None, crate::i18n::tr(l), DM_MUTE_FOR + i as u16)).collect();
                Row::SubAct { label, act: DM_MUTE_FOR + MUTE_TIMES.len() as u16 - 1, rows: times }
            }
        };
        // Discord's DM menu (2026-11-22): "Mark As Read" alone, then Pin, the
        // person's / group's rows, mute, and the ID row with its icon on the left.
        let row = |glyph: Option<&'static str>, label: &str, danger: bool, enabled: bool, act: u16| Row::Item { glyph, label: crate::i18n::tr(label).into(), sub: None, act, danger, enabled };
        let mut rows: Vec<Row<u16>> = Vec::new();
        // Discord: "Mark As Read" while unread, else "Mark Unread" (its newest
        // message becomes the first unread one).
        if unread {
            rows.push(row(None, "Mark As Read", false, true, 0));
        } else {
            rows.push(row(None, "Mark Unread", false, last_msg.is_some(), 6));
        }
        rows.extend(self.clear_log_row(id, DM_CLEAR_LOG));
        // Favorites (Discord's): in the Favorites server Move to… and a group's
        // nickname; elsewhere Add to Favorites (never for your own DM), with
        // Favorites categories a submenu to pick where.
        let favorite = self.store.is_favorite(id);
        let fav_cats: Vec<(Id, String)> = self.store.favorites.channels.iter().filter(|f| f.category).map(|f| (f.id, f.nickname.clone().unwrap_or_default())).collect();
        let in_favorites = favorite && self.current_guild == Some(crate::app::FAVORITES);
        if in_favorites {
            let moves = self.favorite_move_row(id, |cat| cat.and_then(|c| fav_cats.iter().position(|(x, _)| *x == c)).map_or(DM_FAV_UNCATEGORISED, |i| DM_FAV_MOVE + i as u16), |first| if first { DM_FAV_FIRST } else { DM_FAV_LAST });
            if moves.is_some() || is_group {
                rows.push(Row::Sep);
            }
            rows.extend(moves);
            if is_group {
                rows.push(row(None, "Change Nickname", false, true, DM_FAV_NICKNAME));
            }
        } else if !favorite && person.as_ref().is_none_or(|u| Some(u.id) != self.store.me_id()) {
            rows.push(Row::Sep);
            if fav_cats.is_empty() {
                rows.push(row(Some(icon::STAR), "Add to Favourites", false, true, DM_FAV_ADD));
            } else {
                let mut sub = vec![row(None, "Favourites", false, true, DM_FAV_ADD), Row::Sep];
                sub.extend(fav_cats.iter().take(DM_FAV_SLOTS).enumerate().map(|(i, (_, name))| Row::Item { glyph: None, label: name.clone(), sub: None, act: DM_FAV_ADD_TO + i as u16, danger: false, enabled: true }));
                rows.push(Row::Sub { glyph: Some(icon::STAR), label: crate::i18n::tr("Add to Favourites").into(), sub: None, rows: sub });
            }
        }
        rows.push(Row::Sep);
        rows.push(row(Some(icon::PIN), if is_pinned { "Unpin" } else { "Pin" }, false, true, 1));
        rows.push(row(None, if self.has_chat_tab(id) { "Remove chat tab" } else { "Add as a chat tab" }, false, true, DM_CHAT_TAB));
        rows.extend(self.dm_group_rows(id, dm_group_code));
        rows.push(Row::Sep);
        if person.is_some() {
            rows.push(row(None, "Profile", false, true, 2));
        }
        let call_running = self.dm_call_running(id);
        rows.push(row(None, if call_running { "Join Call" } else { "Call" }, false, true, 3));
        if !call_running {
            rows.push(row(None, "Start Silent Call", false, true, DM_SILENT_CALL));
        }
        let ring = person.as_ref().and_then(|u| self.ring_action(u.id).map(|(ch, label)| (ch, u.id, label)));
        if let Some((_, _, label)) = ring {
            rows.push(row(None, label, false, true, DM_RING));
        }
        if person.is_some() {
            rows.push(row(None, "Add Note", false, true, 9));
            if self.rencord.enabled(rencord::plugins::fake_message::ID).is_some() {
                rows.push(row(None, "Fake Message", false, true, DM_FAKE_MESSAGE));
            }
        }
        if let Some(label) = nickname_row {
            rows.push(row(None, label, false, true, 7));
        }
        if person.is_some() {
            rows.push(row(None, super::person_look::LABEL, false, true, DM_LOOK));
        }
        if is_group {
            if can_invite {
                rows.push(row(None, "Invite to Group DM", false, true, 8));
            }
            rows.push(row(Some(icon::EDIT), "Edit Group", false, true, 14));
            rows.push(Row::Sep);
            rows.push(mute_row);
            rows.push(row(None, "Notification Sound…", false, true, DM_SOUND));
            rows.push(Row::Sep);
            rows.push(row(None, "Leave Group", true, true, 4));
        } else {
            rows.push(row(None, "Close DM", false, true, 4));
            // Discord's Remove Friend, Ignore and Block.
            rows.push(Row::Sep);
            if friend {
                rows.push(row(None, "Remove Friend", false, true, 10));
            }
            if !bot && !blocked {
                rows.push(row(None, if ignored { "Unignore" } else { "Ignore" }, false, true, 11));
            }
            rows.push(row(None, if blocked { "Unblock" } else { "Block" }, true, true, 12));
            rows.push(Row::Sep);
            rows.push(mute_row);
            rows.push(row(None, "Notification Sound…", false, true, DM_SOUND));
        }
        if favorite {
            rows.push(Row::Sep);
            rows.push(row(None, "Remove from Favourites", true, true, DM_FAV_REMOVE));
        }
        rows.push(Row::Sep);
        rows.push(row(Some(icon::FOLDER), "Media, Files and Links", false, true, DM_GALLERY));
        rows.push(row(Some(icon::DOWNLOAD), "Export Chat…", false, true, DM_EXPORT));
        if person.is_some() {
            rows.push(row(Some(icon::ID), "Copy User ID", false, true, DM_COPY_USER));
        }
        rows.push(row(Some(icon::ID), "Copy Channel ID", false, true, 5));
        let mut pick: Option<u16> = None;
        let mut rects = Vec::new();
        draw_menu(ctx, &t, egui::Id::new("dm_menu"), at, &rows, 0, &mut pick, &mut rects);
        let now = ctx.cumulative_pass_nr();
        let outside = now > opened + 1 && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r: &Rect| r.contains(p))));
        if pick.is_some() || outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.dm_menu = None;
        }
        match pick {
            Some(0) => self.mark_read_from_menu(id),
            Some(6) => {
                if let Some(m) = last_msg {
                    self.mark_unread(id, m);
                }
            }
            Some(1) => {
                // Flip Discord's FAVORITED bit on this DM's override, here and on the account.
                let flags = self.store.dm_flags.get(&id).copied().unwrap_or(0) ^ crate::store::DM_PINNED;
                self.store.dm_flags.insert(id, flags);
                if flags & crate::store::DM_PINNED != 0 {
                    self.store.pinned_dms.insert(id);
                } else {
                    self.store.pinned_dms.remove(&id);
                }
                let patch = serde_json::json!({ "channel_overrides": { id.to_string(): { "flags": flags } } });
                self.api("dm-pin", reqwest::Method::PATCH, "/users/@me/guilds/@me/settings", Some(patch));
            }
            Some(2) => {
                if let Some(user) = person {
                    self.open_profile(user, None, at + vec2(196.0, 0.0));
                }
            }
            Some(3) => {
                let ring = self.voice_ui.prefs.should_ring(ctx.input(|i| i.modifiers.shift));
                self.start_dm_call(id, ring);
            }
            Some(DM_SILENT_CALL) => self.start_dm_call(id, false),
            Some(DM_CHAT_TAB) => {
                if self.has_chat_tab(id) {
                    self.close_chat_tab(id);
                } else {
                    self.add_chat_tab(id);
                }
            }
            Some(DM_RING) => {
                if let Some((channel, user, _)) = ring {
                    self.ring_person(channel, user);
                }
            }
            // (A person's goes with them: their mentions in servers too.)
            Some(DM_SOUND) => self.open_sound_dialog(person.map_or(super::notify_sounds::SoundFor::Channel(id), |u| super::notify_sounds::SoundFor::User(u.id))),
            Some(DM_LOOK) => {
                if let Some(user) = person {
                    self.open_person_look(user);
                }
            }
            // The full profile holds the note, as the member menu's Add Note.
            Some(9) => {
                if let Some(user) = person {
                    self.open_full_profile(user, None);
                }
            }
            Some(DM_FAKE_MESSAGE) => {
                if let Some(user) = person {
                    self.open_fake_modal(id, Some(user), crate::ui::fake_message_ui::FakeMode::Message);
                }
            }
            // Asked first, as from the profile.
            Some(10) => {
                if let Some(user) = person {
                    self.remove_friend = Some((user.id, user.username.clone()));
                }
            }
            Some(11) => {
                if let Some(user) = &person {
                    self.backend.send(crate::backend::Command::Ignore { user: user.id, on: !ignored, location: "ContextMenu" });
                }
            }
            Some(12) => {
                if let Some(user) = &person {
                    self.set_blocked(user.id, !blocked, "ContextMenu");
                }
            }
            Some(7) => {
                if let Some(user) = &person {
                    self.open_friend_nickname(user.id);
                }
            }
            Some(8) => self.open_group_invite(id),
            Some(14) => self.open_group_edit(id),
            Some(4) if is_group => self.open_leave_group(id),
            Some(4) => {
                let was_open = self.current_channel == Some(id) && !self.friends_open;
                self.close_dm_channel(id, was_open);
            }
            Some(DM_EXPORT) => self.open_chat_export(id),
            Some(DM_GALLERY) => self.show_gallery(id),
            Some(DM_COPY_USER) => {
                if let Some(user) = &person {
                    ctx.copy_text(user.id.to_string());
                }
            }
            Some(5) => ctx.copy_text(id.to_string()),
            Some(DM_UNMUTE) => self.mute_channel(id, None),
            Some(n) if n >= DM_GROUP => {
                if let Some(act) = dm_group_act(n) {
                    self.dm_group_act(id, act);
                }
            }
            Some(DM_FAV_ADD) => self.add_to_favorites(&[id], discord::settings_proto::FavoriteTarget::Top),
            Some(DM_FAV_REMOVE) => self.remove_from_favorites(id),
            Some(DM_CLEAR_LOG) => self.clear_message_log(id),
            Some(DM_FAV_NICKNAME) => self.open_favorite_nickname(id),
            Some(DM_FAV_FIRST) => self.move_favorite_place(id, true),
            Some(DM_FAV_LAST) => self.move_favorite_place(id, false),
            Some(DM_FAV_UNCATEGORISED) => self.move_favorite_to(id, None),
            Some(n) if (DM_FAV_ADD_TO..DM_FAV_ADD_TO + DM_FAV_SLOTS as u16).contains(&n) => {
                if let Some((cat, _)) = fav_cats.get((n - DM_FAV_ADD_TO) as usize) {
                    self.add_to_favorites(&[id], discord::settings_proto::FavoriteTarget::Category(*cat));
                }
            }
            Some(n) if (DM_FAV_MOVE..DM_FAV_MOVE + DM_FAV_SLOTS as u16).contains(&n) => {
                if let Some((cat, _)) = fav_cats.get((n - DM_FAV_MOVE) as usize) {
                    self.move_favorite_to(id, Some(*cat));
                }
            }
            Some(n) if (DM_MUTE_FOR..DM_MUTE_FOR + MUTE_TIMES.len() as u16).contains(&n) => {
                self.mute_channel(id, Some(MUTE_TIMES[(n - DM_MUTE_FOR) as usize].0));
            }
            _ => {}
        }
    }

    /// The account row at the bottom of the floating panel, laid out like
    /// Discord's (`row` is the 58 px row including the panel's border): avatar
    /// + name button on the left, mic / headphones split buttons and the gear on
    /// the right, all over your nameplate.
    pub(crate) fn user_panel(&mut self, ui: &mut Ui, row: Rect, t: &Theme) {
        let me = self.store.me.clone();
        let (name, avatar) = match &me {
            Some(me) => (crate::streamer::name(me).into_owned(), Some(me.avatar_or_default(64))),
            None => (crate::i18n::tr("Connecting…").to_string(), None),
        };
        let status = if self.store.my_status.is_empty() { "online".to_string() } else { self.store.my_status.clone() };
        let sub = match &self.conn {
            ConnState::Online => match &self.store.my_custom {
                Some(cs) if !cs.text.is_empty() => cs.text.clone(),
                _ => crate::ui::status_label(&status).to_string(),
            },
            ConnState::Connecting => crate::i18n::tr("Connecting…").into(),
            ConnState::Reconnecting(_) => crate::i18n::tr("Reconnecting…").into(),
            ConnState::Failed(_) => crate::i18n::tr("Connection failed").into(),
            ConnState::Offline => crate::i18n::tr("Offline").into(),
        };
        let mut open_menu: Option<egui::Pos2> = None;
        let (mut toggle_mute, mut toggle_deaf) = (false, false);
        let mut menu_toggle: Option<(super::voice_menu::VoiceMenuKind, Rect)> = None;
        let status_emoji = self.my_status_emoji().filter(|_| self.conn == ConnState::Online);
        // What you're doing (a song, a game), then your custom status, as Discord shows it here.
        let doing = (self.conn == ConnState::Online).then(|| self.my_line(status_emoji.clone())).flatten();
        let show_game_toggle = self.rencord.enabled("GameActivityToggle").is_some();
        let mut toggle_game = false;
        let cy = row.center().y;
        // Discord's geometry: 12 px in from the border on both sides; the
        // buttons are 32 + 1 + 16, 8, 32 + 1 + 16, 8, 32 wide (and Rencord's
        // GameActivityToggle adds 32 and 8 more before Settings).
        let buttons_left = row.right() - 13.0 - if show_game_toggle { 186.0 } else { 146.0 };
        let area = Rect::from_min_max(pos2(row.left() + 8.0, cy - 23.5), pos2(buttons_left - 8.0, cy + 23.5));
        let resp = ui.interact(area, ui.id().with("panel_account"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        match &doing {
            Some(doing) => super::a11y(&resp, egui::WidgetType::Button, format_args!("{name}, {doing}")),
            None => super::a11y(&resp, egui::WidgetType::Button, format_args!("{name}, {sub}")),
        }
        let wearer = me.as_ref().filter(|m| super::Worn::Nameplate.shown() && m.nameplate_url().is_some());
        let palette = wearer.and_then(|m| m.nameplate_color()).map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
        let plated = wearer.is_some();
        if let Some(me) = wearer {
            super::paint_nameplate(ui, row, 8.0, me, super::Plate::Account, resp.hovered(), false, None);
        }
        // Hover: the nameplate's colour at 20 % over a plate, else Discord's mod overlay.
        let plate_hover = palette.map(|c| crate::style::rgba(c.r(), c.g(), c.b(), 0x33));
        if resp.hovered() {
            ui.painter().rect_filled(area, 4.0, if plated { plate_hover.unwrap_or(t.bg_hover) } else { t.bg_hover });
        }
        let av = Rect::from_min_size(pos2(area.left() + 4.0, cy - 16.0), vec2(32.0, 32.0));
        let avatar = me.as_ref().map(|m| super::avatar_uri(m, 64, resp.hovered())).or(avatar.clone());
        paint_avatar(ui, av, avatar, &name);
        if let Some(deco) = me.as_ref().and_then(|m| super::decoration_uri(m, resp.hovered())) {
            egui::Image::new(deco).paint_at(ui, av.expand(av.width() * 0.1));
        }
        // Green ring while you talk in a call, like the channel list's.
        if self.store.me_id().is_some_and(|id| self.is_speaking(id)) {
            ui.painter().circle_stroke(av.center(), av.width() / 2.0 + 1.0, Stroke::new(2.0_f32, Color32::from_rgb(0x23, 0xa5, 0x5a)));
        }
        // The ring is Discord's cut-out: the panel's own colour under the dot.
        let dot = av.right_bottom() - vec2(5.0, 5.0);
        let ring = super::theme_surface_color(ui.ctx(), dot, super::surface::PANEL, t, t.bg_secondary_alt);
        let ring = match palette {
            Some(c) => ring.lerp_to_gamma(c, 0.1 + 0.3 * ((dot.x - row.left()) / row.width().max(1.0))),
            None => ring,
        };
        paint_status_dot(ui, dot, 5.0, if status == "invisible" { "offline" } else { &status }, ring);
        let painter = ui.painter_at(area);
        // 16 px medium name over a 12 px medium status line (Discord's body-md / body-xs).
        let (name_pos, name_font) = (pos2(av.right() + 8.0, cy - 8.5), crate::style::medium(16.0));
        let shown = super::elide_name(ui, &name, &name_font, me.as_ref(), area.right() - name_pos.x);
        match &me {
            Some(me) => super::paint_styled_name(&painter, name_pos, Align2::LEFT_CENTER, &shown, name_font, me, t.header_primary),
            None => painter.text(name_pos, Align2::LEFT_CENTER, &shown, name_font, t.header_primary),
        };
        // Like Discord: the status line shows your username while hovered. It
        // rolls up from below while the line leaves upwards, each fading, and
        // back when you leave (Discord's `hoverRoll`, read from the web app
        // 2026-12-21: `transition: all .22s ease`, only with full motion).
        let sub_y = cy + 11.5;
        let small = crate::style::medium(12.0);
        let left = av.right() + 8.0;
        let showing_username = me.is_some() && resp.hovered();
        let rolled = if super::motion::enabled() {
            ui.ctx().animate_bool_with_time_and_easing(ui.id().with("panel_account_line"), showing_username, 0.22, super::motion::ease)
        } else {
            f32::from(showing_username)
        };
        let (line_dy, username_dy) = account_line_slide(rolled);
        let clipped = painter.with_clip_rect(Rect::from_min_max(pos2(area.left(), sub_y - 8.0), pos2(area.right(), sub_y + 8.0)));
        if rolled < 1.0 {
            let mut line = clipped.clone();
            line.set_opacity(1.0 - rolled);
            let y = sub_y + line_dy;
            match doing {
                Some(doing) => {
                    doing.paint_within(ui, &line, pos2(left, y), area.right() - left, t.interactive_normal, super::LineSize::SMALL);
                }
                None => {
                    let mut x = left;
                    if let Some(url) = &status_emoji {
                        super::paint_line_emoji(ui, &line, url, pos2(x + 7.0, y), 14.0);
                        x += 18.0;
                    }
                    line.text(pos2(x, y), Align2::LEFT_CENTER, super::elide_text_emoji(ui, &sub, &small, area.right() - x), small.clone(), t.interactive_normal);
                }
            }
        }
        if let Some(me) = me.as_ref().filter(|_| rolled > 0.0) {
            let mut line = clipped;
            line.set_opacity(rolled);
            let username = crate::streamer::username(me);
            line.text(pos2(left, sub_y + username_dy), Align2::LEFT_CENTER, super::elide_text_emoji(ui, &username, &small, area.right() - left), small, t.interactive_normal);
        }
        // (Your card is there by the time you click.)
        if let Some(me) = self.store.me_id().filter(|_| resp.hovered()) {
            self.profiles_wanted.borrow_mut().push((me, None, discord::http::ProfilePlace::Account));
        }
        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            open_menu = Some(area.left_top());
        }

        // Mic and headphones, each a split button like Discord's: the icon
        // toggles, the chevron opens "Input Options" / "Output Options".
        use super::voice_menu::{chevron, left_half, muted_fill, right_half, VoiceMenuKind, MUTED_RED};
        // Over a nameplate the icons are white (90 %) and the buttons are
        // "plated": clear until hovered (the nameplate's colour at 20 %), or
        // black at 22 % (33 % hovered) while muted.
        let icon_c = |hovered: bool| if plated { if t.light { Color32::from_black_alpha(230) } else { crate::style::rgba(255, 255, 255, 230) } } else if hovered { t.header_primary } else { t.interactive_normal };
        let fill = |on: bool, hovered: bool| match (plated, on) {
            (true, true) => Color32::from_black_alpha(if hovered { 84 } else { 56 }),
            (true, false) if hovered => plate_hover.unwrap_or(t.bg_hover),
            (false, true) => muted_fill(hovered),
            (false, false) if hovered => t.bg_hover,
            _ => Color32::TRANSPARENT,
        };
        let (server_mute, server_deaf) = self.server_muted_me();
        for (which, glyph, on, tip, kind, more) in [
            (0, icon::MIC, self.mic_off() || server_mute, self.mic_button_tip(), VoiceMenuKind::Input, "Input Options"),
            (1, icon::HEADPHONES, self.self_deaf || server_deaf, if server_deaf { "Server Deafened" } else if self.self_deaf { "Undeafen" } else { "Deafen" }, VoiceMenuKind::Output, "Output Options"),
        ] {
            let r = Rect::from_min_size(pos2(buttons_left + which as f32 * 57.0, cy - 16.0), vec2(49.0, 32.0));
            let main = Rect::from_min_size(r.min, vec2(32.0, 32.0));
            let nub = Rect::from_min_max(pos2(r.left() + 33.0, r.top()), r.max);
            let open = self.voice_menu_open(kind);
            let mr = ui.interact(main, ui.id().with(("panel_toggle", which)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let nr = ui.interact(nub, ui.id().with(("panel_more", which)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            super::a11y(&mr, egui::WidgetType::Button, crate::i18n::tr(tip));
            super::a11y(&nr, egui::WidgetType::Button, crate::i18n::tr(more));
            ui.painter().rect_filled(main, left_half(8.0), fill(on, mr.hovered()));
            ui.painter().rect_filled(nub, right_half(8.0), fill(on, nr.hovered() || open));
            let c = if on { MUTED_RED } else { icon_c(mr.hovered()) };
            // Discord's slashed mic / headset while muted / deafened.
            let glyph = match (which, on) {
                (0, true) => icon::MIC_OFF,
                (_, true) => icon::DEAFENED,
                _ => glyph,
            };
            super::paint_icon(ui.painter(), Rect::from_center_size(main.center(), vec2(20.0, 20.0)), glyph, c);
            // The chevrons stay Discord's grey (red while muted).
            let cc = if on { MUTED_RED } else if nr.hovered() || open { t.header_primary } else { t.interactive_normal };
            ui.painter().text(nub.center(), Align2::CENTER_CENTER, chevron(open), icon_font(12.0), cc);
            if mr.on_hover_text(crate::i18n::tr(tip)).clicked() {
                if which == 0 {
                    toggle_mute = true;
                } else {
                    toggle_deaf = true;
                }
            }
            self.voice_menu_anchor(kind, r);
            let nr = if open { nr } else { nr.on_hover_text(crate::i18n::tr(more)) };
            if nr.clicked() {
                menu_toggle = Some((kind, r));
            }
        }
        if show_game_toggle {
            let game_on = self.discord_setting("show_current_game", true);
            let gr = Rect::from_min_size(pos2(row.right() - 13.0 - 72.0, cy - 16.0), vec2(32.0, 32.0));
            let gb = ui.interact(gr, ui.id().with("panel_game_activity"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.painter().rect_filled(gr, 8.0, fill(!game_on, gb.hovered()));
            let gc = if !game_on { MUTED_RED } else { icon_c(gb.hovered()) };
            super::paint_icon(ui.painter(), Rect::from_center_size(gr.center(), vec2(20.0, 20.0)), icon::GAME_CONTROLLER, gc);
            if !game_on {
                ui.painter().line_segment([gr.center() + vec2(-8.0, -8.0), gr.center() + vec2(8.0, 8.0)], Stroke::new(2.0_f32, gc));
            }
            let tip = if game_on { "Sharing your activity (click to stop)" } else { "Not sharing your activity (click to share)" };
            if gb.on_hover_text(tip).clicked() {
                toggle_game = true;
            }
        }
        let g = Rect::from_min_size(pos2(row.right() - 13.0 - 32.0, cy - 16.0), vec2(32.0, 32.0));
        let b = ui.interact(g, ui.id().with("panel_settings"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        super::a11y(&b, egui::WidgetType::Button, crate::i18n::tr("User Settings"));
        ui.painter().rect_filled(g, 8.0, fill(false, b.hovered()));
        super::paint_icon(ui.painter(), Rect::from_center_size(g.center(), vec2(20.0, 20.0)), icon::SETTINGS, icon_c(b.hovered()));
        let open_settings = b.on_hover_text(crate::i18n::tr("User Settings")).clicked();
        if let Some((kind, anchor)) = menu_toggle {
            self.toggle_voice_menu(kind, anchor);
        }
        if toggle_mute {
            self.toggle_self_mute();
        }
        if toggle_deaf {
            self.toggle_self_deaf();
        }
        if toggle_game {
            let cur = self.discord_setting("show_current_game", true);
            self.set_discord_setting("show_current_game", serde_json::Value::Bool(!cur));
        }
        if open_settings {
            self.settings_open = true;
        }
        if let Some(at) = open_menu {
            self.toggle_account_menu(at);
        }
    }
}

/// Where the account panel's two lines sit while its hover animation is `p`
/// of the way (0 at rest, 1 hovered), as offsets from the line's place: the
/// status line leaves upwards while your username comes up from below.
fn account_line_slide(p: f32) -> (f32, f32) {
    // Discord's `hoverRoll`: translate3d(0, ±107%, 0) of the 16 px line.
    const TRAVEL: f32 = 16.0 * 1.07;
    (-p * TRAVEL, (1.0 - p) * TRAVEL)
}

#[cfg(test)]
mod account_line_tests {
    use super::account_line_slide;

    /// Discord's `hoverRoll`: each line travels 107 % of the 16 px line. At
    /// rest the status line is in place and the username waits below;
    /// hovered, the username is in place and the status line above; halfway,
    /// each is halfway there.
    #[test]
    fn hovering_slides_the_username_up_into_the_status_line() {
        let near = |(line, username): (f32, f32), want: (f32, f32)| (line - want.0).abs() < 0.001 && (username - want.1).abs() < 0.001;
        assert!(near(account_line_slide(0.0), (0.0, 17.12)), "{:?}", account_line_slide(0.0));
        assert!(near(account_line_slide(0.5), (-8.56, 8.56)), "{:?}", account_line_slide(0.5));
        assert!(near(account_line_slide(1.0), (-17.12, 0.0)), "{:?}", account_line_slide(1.0));
    }
}

#[cfg(test)]
mod rail_tests {
    use super::*;

    #[test]
    fn vertical_rail_keeps_its_geometry_and_horizontal_swaps_it() {
        let down = RailAxis { horizontal: false };
        let row = Rect::from_min_size(pos2(0.0, 100.0), vec2(72.0, 48.0));
        // Down the side nothing moves: the default theme's layout.
        assert_eq!(down.rect(row), row);
        assert_eq!(down.icon(row), Rect::from_min_size(pos2(16.0, 100.0), vec2(40.0, 40.0)));
        let icon = down.icon(row);
        assert_eq!(down.pill(row, icon, 40.0), Rect::from_center_size(pos2(0.0, 120.0), vec2(8.0, 40.0)));
        let (span, bg) = down.folder(row, pos2(0.0, 300.0), None);
        assert_eq!(span, Rect::from_min_max(pos2(0.0, 100.0), pos2(72.0, 300.0)));
        assert_eq!(bg, Rect::from_min_max(pos2(12.0, 96.0), pos2(60.0, 296.0)));

        // Across the top the same row is 48 wide and 72 tall: the icon sits
        // 16 px down, and the pill lies flat along the top edge.
        let across = RailAxis { horizontal: true };
        let row = Rect::from_min_size(pos2(100.0, 0.0), vec2(48.0, 72.0));
        let icon = across.icon(row);
        assert_eq!(icon, Rect::from_min_size(pos2(100.0, 16.0), vec2(40.0, 40.0)));
        assert_eq!(across.pill(row, icon, 20.0), Rect::from_center_size(pos2(120.0, 0.0), vec2(20.0, 8.0)));
        let (span, bg) = across.folder(row, pos2(300.0, 0.0), None);
        assert_eq!(span, Rect::from_min_max(pos2(100.0, 0.0), pos2(300.0, 72.0)));
        assert_eq!(bg, Rect::from_min_max(pos2(96.0, 12.0), pos2(296.0, 60.0)));
    }

    #[test]
    fn horizontal_folders_and_wheel_scroll_share_one_row() {
        let axis = RailAxis { horizontal: true };
        let ctx = egui::Context::default();
        for wheel in [false, true] {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(320.0, 480.0))),
                ..Default::default()
            };
            input.events.push(egui::Event::PointerMoved(pos2(120.0, 36.0)));
            if wheel {
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -48.0),
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::TopBottomPanel::top("rail").exact_height(72.0).frame(Frame::none()).show(ctx, |ui| {
                    let scroll = axis.scroll_area(ui, 72.0).show(ui, |ui| {
                        axis.gap(ui, 8.0);
                        let (_, first) = axis.allocate(ui, vec2(72.0, 48.0));
                        for _ in 1..10 {
                            axis.allocate(ui, vec2(72.0, 48.0));
                        }
                        let (span, bg) = axis.folder(first, axis.cursor(ui), None);
                        assert_eq!(span.size(), vec2(480.0, 72.0));
                        assert_eq!(bg.size(), vec2(480.0, 48.0));
                        assert_eq!(bg.left(), axis.icon(first).left() - 4.0);
                    });
                    assert_eq!(scroll.content_size, vec2(488.0, 72.0));
                    assert_eq!(scroll.state.offset.x > 0.0, wheel);
                    assert_eq!(scroll.state.offset.y, 0.0);
                });
            });
        }
    }

    /// (As in Discord. An open channel without a call has its buttons there.)
    #[test]
    fn an_open_channel_shows_its_calls_time_until_you_point_at_it() {
        let row = |since| RowRight { buttons: 3, since, ..Default::default() };
        assert!(row(None).show_buttons(true, false) && !row(Some(1)).show_buttons(true, false));
        assert!(row(Some(1)).show_buttons(true, true) && row(Some(1)).show_buttons(false, true));
        assert!(!RowRight::default().show_buttons(true, true));
    }

    #[test]
    fn sidebar_slots_keep_ids_and_scroll_extent() {
        let ctx = egui::Context::default();
        let mut first = None;
        for skip in [0, 45, 49] {
            let _ = ctx.run(Default::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let scroll = crate::ui::scroll::vertical().show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add_space(12.0 + skip as f32 * 34.0);
                        for n in skip..50 {
                            let id = egui::Id::new(("guild_row", Id(1), Id(n)));
                            let (r, resp) = sidebar_slot(ui, id, 34.0, Sense::click());
                            if n == 49 {
                                let slot = (resp.id, r.top() - ui.max_rect().top());
                                assert_eq!(*first.get_or_insert(slot), slot);
                            }
                        }
                        ui.add_space(50.0 * 34.0 + 16.0);
                    });
                    assert_eq!(scroll.content_size.y, 3428.0);
                });
            });
        }
    }

    #[test]
    fn channel_layout_follows_folded_thread_state() {
        let mut store = Store::default();
        let id = Id(12);
        // (A thread is listed under its channel, or not at all.)
        store.upsert_channel(&serde_json::json!({"id":"11", "guild_id":"500", "type":0, "parent_id":"10"}));
        store.upsert_channel(&serde_json::json!({"id":"12", "guild_id":"500", "type":11, "parent_id":"11", "last_message_id":"99"}));
        store.joined_threads.insert(id);
        let thread = ChannelRow::Thread { id, name: "post".into(), category: Some(Id(10)) };
        let height = |s: &Store, selected| channel_layout(s, &thread, None, selected, true, false, false).height;
        let h = super::super::dense(34.0);
        assert_eq!(height(&store, false), h);
        store.muted_channels.insert(id);
        assert_eq!(height(&store, false), 0.0);
        assert_eq!(height(&store, true), h);
        store.read_states.entry(id).or_default().mentions = 1;
        assert_eq!(height(&store, false), h);
        assert_eq!(height_for_header(&store, &ChannelRow::Pinned), 40.0);
        assert_eq!(height_for_header(&store, &ChannelRow::Category { id: Id(10), name: "cat".into() }), 40.0);

        fn height_for_header(store: &Store, row: &ChannelRow) -> f32 {
            channel_layout(store, row, None, false, false, false, false).height
        }
    }

    #[test]
    fn channel_layout_counts_stage_and_voice_members() {
        let mut store = Store::default();
        let id = Id(10);
        let row = |kind| ChannelRow::Channel { id, name: "call".into(), kind, parent: Some(Id(30)), own: true };
        let stage = row(channel_kind::GUILD_STAGE_VOICE);
        let voice = row(channel_kind::GUILD_VOICE);
        let height = |store: &Store, row, folded, hidden| channel_layout(store, row, None, false, folded, hidden, false).height;
        let (h, member, detail) = (super::super::dense(34.0), super::super::dense(32.0), super::super::dense(18.0));
        assert_eq!(height(&store, &stage, true, false), 0.0);
        store.stage_instances.insert(id, Default::default());
        assert_eq!(height(&store, &stage, false, false), h + detail);
        store.voice.insert(id, vec![Id(1), Id(2)]);
        for (row, header) in [(&stage, h + detail), (&voice, h)] {
            assert_eq!(height(&store, row, false, false), header + member * 2.0);
            assert_eq!(height(&store, row, true, false), header + member);
            assert_eq!(height(&store, row, false, true), header + member);
        }
        store.voice.remove(&id);
        assert_eq!(height(&store, &voice, false, false), h);
        store.upsert_channel(&serde_json::json!({"id":"10", "guild_id":"500", "type":2, "name":"call"}));
        store.voice_status_update(&serde_json::json!({"guild_id":"500", "id":"10", "status":"Live"}));
        assert_eq!(height(&store, &voice, false, false), h + detail);
        store.voice_status_update(&serde_json::json!({"guild_id":"500", "id":"10", "status":null}));
        assert_eq!(height(&store, &voice, false, false), h);
    }
}
