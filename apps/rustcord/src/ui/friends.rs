//! Home → Friends page (Online / All / Pending / Add Friend tabs, with the
//! Active Now column) and Home → Message Requests.

use super::{over, paint_avatar, paint_status_dot, paint_tag_chip, status_label, SubLine};
use crate::app::RustCord;
use crate::features::FriendsTab;
use crate::style::{bold_font, icon, icon_font, overlay, Theme};
use discord::model::{Activity, Id, Relationship, User};
use eframe::egui::{
    self, pos2, vec2, Align2, CentralPanel, Color32, FontId, Frame, Key, Margin, Rect, Response,
    RichText, Rounding, Sense, SidePanel, Stroke, TopBottomPanel, Ui,
};

/// Discord's ChatIcon, filled: a round speech bubble, its bottom-left corner square.
fn paint_chat_bubble(p: &egui::Painter, bubble: Rect, color: Color32) {
    let r = bubble.height() / 2.0;
    p.rect_filled(bubble, egui::Rounding { nw: r, ne: r, sw: r * 0.22, se: r }, color);
}

/// Discord's "Active Now" column: 30% of the page, 360 to 420 px (its
/// stylesheet, read 2026-12-28); the list beside it gets what is left.
fn active_now_width(page: f32) -> f32 {
    (page * 0.3).clamp(360.0, 420.0)
}
/// The column shows in windows wider than this, however wide the channel
/// list is.
const ACTIVE_NOW_MIN: f32 = 1200.0;

/// Add Friend's note: at most this many characters (Discord's limit).
const NOTE_MAX: usize = 120;

/// Discord's answer to the last friend request (sent, or why not), shown
/// under the Add Friend field until the username changes; and the pass
/// the Add Friend page was last drawn in. Both are updated in place.
const ADD_FRIEND_RESULT: &str = "add_friend_result";
const ADD_FRIEND_SEEN: &str = "add_friend_seen";
type AddFriendResult = Option<(bool, std::sync::Arc<str>)>;

/// Under the friend requests: Discord's small "View other requests".
fn other_requests_link(ui: &mut Ui, t: &Theme) {
    let text = ui.painter().layout_no_wrap(crate::i18n::tr("View other requests").to_string(), crate::style::medium(12.0), t.header_secondary);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let r = Rect::from_min_size(pos2(row.left() + 10.0, row.center().y - text.size().y / 2.0), text.size());
    let link = ui.interact(r.expand2(vec2(0.0, 4.0)), egui::Id::new("friends_view_others"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    super::a11y(&link, egui::WidgetType::Button, crate::i18n::tr("View other requests"));
    if link.hovered() {
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, t.header_secondary));
    }
    ui.painter().galley(r.min, text, t.header_secondary);
    if link.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(OTHER_REQUESTS), true));
    }
}

/// The note as Discord web sends it: one line, trimmed, none when empty.
pub(crate) fn request_note(typed: &str) -> Option<String> {
    let note = typed.replace('\n', " ").trim().to_string();
    (!note.is_empty()).then_some(note)
}

#[test]
fn a_request_note_is_one_trimmed_line_or_none() {
    assert_eq!(request_note("  hi\nthere "), Some("hi there".into()));
    assert_eq!(request_note(" \n "), None);
}

/// "just now", "20m", "3h", "1d": how long an activity has been going.
fn ago(ms: u64) -> String {
    let m = ms / 60_000;
    if m == 0 {
        crate::i18n::tr("just now").into()
    } else if m < 60 {
        crate::i18n::trf("{n}m", &[("n", &m)])
    } else if m < 24 * 60 {
        crate::i18n::trf("{n}h", &[("n", &(m / 60))])
    } else {
        crate::i18n::trf("{n}d", &[("n", &(m / (24 * 60)))])
    }
}

/// "22:59" / "03:30:27": the ticking "elapsed" timer (whole days are
/// dropped, as Discord does — the header says "1d").
fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600 % 24, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// A listening activity's artist line: Spotify sends "A; B", Discord shows
/// "A, B".
fn artists(a: &Activity) -> String {
    let s = a.state.clone().or_else(|| a.details.clone()).unwrap_or_else(|| a.name.clone());
    if a.name == "Spotify" {
        s.replace("; ", ", ")
    } else {
        s
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Pill {
    Normal,
    Selected,
    Brand,
    BrandSelected,
}

/// One of the header's pill tabs, with an optional red count badge.
fn pill(ui: &mut Ui, t: &Theme, label: &str, kind: Pill, badge: usize) -> Response {
    let galley = ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), crate::style::medium(16.0), Color32::PLACEHOLDER);
    let badge_g = (badge > 0).then(|| ui.painter().layout_no_wrap(badge.to_string(), bold_font(12.0), Color32::WHITE));
    let badge_w = badge_g.as_ref().map_or(0.0, |g| (g.size().x + 9.0).max(16.0));
    let w = 24.0 + galley.size().x + if badge_w > 0.0 { badge_w + 8.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let hovered = resp.hovered();
    let (fill, fg) = match kind {
        Pill::Selected => (overlay(0.2), t.header_primary),
        Pill::Normal if hovered => (overlay(0.12), t.interactive_hover),
        Pill::Normal => (Color32::TRANSPARENT, t.interactive_normal),
        Pill::Brand => (if hovered { t.accent_hover() } else { t.accent }, Color32::WHITE),
        Pill::BrandSelected => (t.accent_alpha(40), t.accent_text()),
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    let text_w = galley.size().x;
    ui.painter().galley(pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    if let Some(g) = badge_g {
        let b = Rect::from_min_size(pos2(rect.left() + 12.0 + text_w + 8.0, rect.center().y - 8.0), vec2(badge_w, 16.0));
        ui.painter().rect_filled(b, 8.0, Color32::from_rgb(0xf2, 0x3f, 0x43));
        ui.painter().galley(b.center() - g.size() / 2.0, g, Color32::WHITE);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A round 36px action button (message, more, accept, …) with a 20px icon,
/// like Discord's `actionButton`: --background-base-lower, and the darker
/// --background-base-lowest while its row is hovered. `tint` colours the
/// glyph on hover (green accept, red ignore).
#[allow(clippy::too_many_arguments)]
fn round_button(ui: &mut Ui, t: &Theme, center: egui::Pos2, id: egui::Id, glyph: Option<&str>, tip: &str, tint: Option<Color32>, row_hovered: bool) -> Response {
    let r = Rect::from_center_size(center, vec2(36.0, 36.0));
    let b = ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if row_hovered { t.bg_secondary } else { t.bg_primary };
    ui.painter().circle_filled(center, 18.0, fill);
    if b.is_pointer_button_down_on() {
        ui.painter().circle_filled(center, 18.0, t.controls.hover);
    }
    let color = match () {
        _ if b.is_pointer_button_down_on() && tint.is_none() => t.interactive_active,
        _ if b.hovered() => tint.unwrap_or(t.interactive_hover),
        _ => t.interactive_normal,
    };
    match glyph {
        // Discord's Message button is its filled bubble (17 × 16), not the font's outline.
        Some(g) if g == icon::MESSAGE => paint_chat_bubble(ui.painter(), Rect::from_center_size(center + vec2(0.0, 0.5), vec2(17.0, 16.0)), color),
        Some(g) => {
            ui.painter().text(center, Align2::CENTER_CENTER, g, icon_font(20.0), color);
        }
        // MoreVerticalIcon: three dots, r 2 at y 4/12/20 of 24.
        None => {
            for dy in [-1.0, 0.0, 1.0] {
                ui.painter().circle_filled(center + vec2(0.0, dy * 20.0 / 3.0), 20.0 / 12.0, color);
            }
        }
    }
    b.on_hover_text(crate::i18n::tr(tip))
}

/// A friend menu row.
#[derive(Clone, Copy)]
enum FriendAct {
    Profile,
    Message,
    /// Start a call in your DM with them: (with camera, ring others).
    Call(bool, bool),
    Ring(Id),
    AddNote,
    FakeMessage,
    Nickname,
    Look,
    Invite(Id),
    Remove,
    Ignore(bool),
    Block(bool),
    CopyId,
    CopyUrl,
    /// One of your labels for friends, on or off for them.
    Label(usize),
    NewLabel,
}

enum FriendAction {
    Message(Id),
    Accept(Id),
    /// Friends → Suggestions: send them a request, or hide the suggestion.
    AcceptSuggestion(Id),
    IgnoreSuggestion(Id),
    Remove(Id),
    Profile(Id, egui::Pos2),
    /// A friend's menu: right-click's full one, or the ⋮ button's short one.
    Menu(Id, egui::Pos2, bool),
    Guild(Id),
    Tab(FriendsTab),
    DismissNotice,
}

/// GET /friend-suggestions (asked for after READY when it counts some).
pub(crate) const SUGGESTIONS_TAG: &str = "friends:suggestions";
const IGNORE_SUGGESTION_TAG: &str = "friends:suggestion-ignore";
/// A row's `kind` for a friend suggestion (Discord's row type 99).
const SUGGESTION: u8 = 99;

/// "Other requests": open (a temporary flag of egui's), and "Clear all" on
/// its way.
const OTHER_REQUESTS: &str = "friends_other_requests";
const CLEAR_OTHERS_TAG: &str = "friends:clear-others";

struct Row {
    id: Id,
    kind: u8,
    user: User,
    name: String,
}

/// Active Now: friends hanging out in a voice channel.
struct VoiceCard {
    guild: Option<Id>,
    channel: Id,
    friends: Vec<Id>,
    members: Vec<Id>,
}

/// Active Now: a friend's game / app.
struct GameCard {
    user: Id,
    act: Activity,
    /// Friends playing the same thing (for activities without rich presence).
    party: Vec<Id>,
}

impl RustCord {
    fn friend_name(&self, id: Id) -> String {
        if let Some(n) = self.store.friend_nickname(id) {
            return n.to_string();
        }
        self.store.users.get(&id).map(|u| crate::streamer::name(u).into_owned()).unwrap_or_else(|| crate::i18n::tr("Unknown").into())
    }

    /// What a friend's row says under their name.
    fn row_sub(&self, user: &User, status: &str) -> SubLine {
        let ignored = self.store.relationships.get(&user.id).is_some_and(|r| r.user_ignored);
        let line = self.store.presences.get(&user.id).filter(|_| status != "offline").and_then(|p| SubLine::under(&self.store, user, p, None));
        line.unwrap_or_else(|| SubLine::Text(if ignored { crate::i18n::tr("Ignored").to_string() } else { status_label(status).to_string() }))
    }

    pub fn friends_ui(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        let pending = self.pending_friend_badge() as usize;
        match self.api_take(SUGGESTIONS_TAG) {
            Some(Ok(list)) => self.store.load_friend_suggestions(&list),
            Some(Err(e)) => {
                log::warn!("friends: suggestions didn't load: {e}");
                self.store.friend_suggestions.clear();
                self.store.friend_suggestion_count = 0;
            }
            None => {}
        }
        if let Some(Err(_)) = self.api_take(IGNORE_SUGGESTION_TAG) {
            self.toast(crate::i18n::tr("Something went wrong. Try again."), true);
        }
        // Discord's Pending tab is there only while you have requests, sent or received.
        let any_requests = self.store.relationships.values().any(|r| r.kind == 3 || r.kind == 4);
        if !any_requests && self.friends_tab == FriendsTab::Pending {
            self.friends_tab = FriendsTab::Online;
        }
        // And Suggestions while Discord has some.
        let suggestions = self.store.friend_suggestion_count;
        if suggestions == 0 && self.friends_tab == FriendsTab::Suggestions {
            self.friends_tab = FriendsTab::Online;
        }
        let mut action = None;
        let header = TopBottomPanel::top("friends_header")
            .exact_height(48.0)
            .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(16.0, 0.0)))
            .show_inside(ui, |ui| {
                let full = ui.max_rect().expand2(vec2(16.0, 0.0));
                ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(icon::FRIENDS).font(icon_font(20.0)).color(t.text_muted));
                    ui.label(RichText::new(crate::i18n::tr("Friends")).font(bold_font(16.0)).color(t.header_primary));
                    let (dot, _) = ui.allocate_exact_size(vec2(12.0, 32.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 2.0, t.interactive_muted);
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (tab, label, badge) in [(FriendsTab::Online, "Online", 0), (FriendsTab::All, "All", 0), (FriendsTab::Pending, "Pending", pending), (FriendsTab::Suggestions, "Suggestions", suggestions)] {
                        if tab == FriendsTab::Pending && !any_requests || tab == FriendsTab::Suggestions && suggestions == 0 {
                            continue;
                        }
                        let kind = if self.friends_tab == tab { Pill::Selected } else { Pill::Normal };
                        if pill(ui, &t, label, kind, badge).clicked() {
                            action = Some(FriendAction::Tab(tab));
                        }
                    }
                    let kind = if self.friends_tab == FriendsTab::AddFriend { Pill::BrandSelected } else { Pill::Brand };
                    if pill(ui, &t, crate::i18n::tr("Add Friend"), kind, 0).clicked() {
                        action = Some(FriendAction::Tab(FriendsTab::AddFriend));
                    }
                });
            });
        // Discord keeps toasts under the Friends page's header.
        self.toasts.keep_below(header.response.rect.bottom());

        if ui.ctx().screen_rect().width() > ACTIVE_NOW_MIN {
            SidePanel::right("active_now")
                .exact_width(active_now_width(ui.available_width()))
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 17.0, right: 16.0, top: 14.0, bottom: 0.0 }))
                .show_inside(ui, |ui| {
                    let full = ui.max_rect();
                    ui.painter().vline(full.left() - 17.0, ui.clip_rect().y_range(), Stroke::new(1.0_f32, t.border_subtle));
                    if let Some(a) = self.active_now_ui(ui, &t) {
                        action = Some(a);
                    }
                });
        }

        if self.friends_tab == FriendsTab::AddFriend {
            self.add_friend_ui(ui);
            self.apply_friend_action(action);
            return;
        }

        let tab = self.friends_tab;
        let query = self.friends_search.trim().to_lowercase();
        let suggested = (tab == FriendsTab::Suggestions).then(|| {
            // (Someone you've since sent a request to, or who's now a friend, isn't one.)
            self.store
                .friend_suggestions
                .values()
                .filter(|s| !self.store.relationships.contains_key(&s.user.id))
                .map(|s| Row { id: s.user.id, kind: SUGGESTION, name: crate::streamer::name(&s.user).into_owned(), user: s.user.clone() })
                .collect::<Vec<Row>>()
        });
        let mut rows: Vec<Row> = self
            .store
            .relationships
            .values()
            .filter(|r| match tab {
                FriendsTab::Online => r.kind == 1 && self.store.status_of(r.id) != "offline",
                FriendsTab::All => r.kind == 1,
                FriendsTab::Pending => r.kind == 3 && !r.is_other_request() || r.kind == 4,
                FriendsTab::Suggestions => false,
                FriendsTab::Blocked | FriendsTab::AddFriend => r.kind == 2,
            })
            .map(|r| self.relationship_row(r))
            .chain(suggested.into_iter().flatten())
            .filter(|r| query.is_empty() || r.name.to_lowercase().contains(&query) || r.user.username.to_lowercase().contains(&query))
            .filter(|r| r.kind != 1 || self.friend_shown(r.id))
            .collect();
        // Received before sent and the newest first, friends in the order
        // picked, then by name.
        rows.sort_by_cached_key(|r| (r.kind == 4, if r.kind == 1 { self.friend_rank(r.id) } else { (0, 0) }, self.request_age(r.id), r.name.to_lowercase()));
        // Dev aid: RUSTCORD_DUMP_FRIENDS=1 logs each row's text once (for
        // comparing with the web client).
        static DUMPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if crate::diagnostics::dev_var_os("RUSTCORD_DUMP_FRIENDS").is_some() && !rows.is_empty() && ui.ctx().input(|i| i.time) > 6.0 && !DUMPED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            for r in &rows {
                let status = self.store.status_of(r.id).to_string();
                log::info!("friend row: {} | {}", r.name, self.row_sub(&r.user, &status));
            }
        }

        let notice = self.blocked_notice && tab != FriendsTab::Blocked;
        CentralPanel::default()
            .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 14.0, right: 16.0, top: 16.0, bottom: 0.0 }))
            .show_inside(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if notice {
                    if let Some(a) = blocked_notice_ui(ui, &t) {
                        action = Some(a);
                    }
                    ui.add_space(20.0);
                }
                // Search field.
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    let w = ui.available_width();
                    Frame::none()
                        .fill(Color32::from_black_alpha(31))
                        .stroke(Stroke::new(1.0_f32, overlay(0.2)))
                        .rounding(8.0)
                        .inner_margin(Margin { left: 12.0, right: 12.0, top: 0.0, bottom: 0.0 })
                        .show(ui, |ui| {
                            ui.set_width(w - 26.0);
                            // 40px with the 1px border, like Discord's.
                            ui.set_height(38.0);
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new(icon::SEARCH).font(icon_font(16.0)).color(t.text_muted));
                                let field = egui::TextEdit::singleline(&mut self.friends_search)
                                    .id(egui::Id::new("friends_search_edit"))
                                    .frame(false)
                                    .margin(Margin::symmetric(2.0, 2.0))
                                    .hint_text(RichText::new(crate::i18n::tr("Search")).color(t.text_muted))
                                    .font(FontId::proportional(16.0))
                                    .desired_width(ui.available_width() - 24.0);
                                ui.add(field);
                                if !self.friends_search.is_empty() {
                                    let (r, b) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                                    let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(12.0), if b.hovered() { t.header_primary } else { t.text_muted });
                                    if b.clicked() {
                                        self.friends_search.clear();
                                    }
                                }
                            });
                        });
                });
                ui.add_space(8.0);

                let received = rows.iter().filter(|r| r.kind == 3).count();
                let title = |n: usize| match tab {
                    FriendsTab::Online => crate::i18n::trf("Online — {n}", &[("n", &n)]),
                    FriendsTab::All => crate::i18n::trf("All friends — {n}", &[("n", &n)]),
                    FriendsTab::Pending => crate::i18n::trf("Received — {n}", &[("n", &n)]),
                    FriendsTab::Suggestions => crate::i18n::trf("Friend Suggestions — {count}", &[("count", &n)]),
                    _ => crate::i18n::trf("Blocked — {n}", &[("n", &n)]),
                };
                let section = |ui: &mut Ui, text: String| {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
                    ui.painter().text(pos2(r.left() + 10.0, r.top() + 25.0), Align2::LEFT_CENTER, text, FontId::proportional(14.0), t.text_normal);
                };
                let friends = matches!(tab, FriendsTab::Online | FriendsTab::All);
                if rows.is_empty() && friends && self.friend_filter != Default::default() {
                    // Nobody the filter lets through: the way out of it stays.
                    let top = ui.cursor().min;
                    section(ui, title(0));
                    self.friend_list_button(ui, &t, pos2(top.x + ui.available_width() - 10.0, top.y + 25.0));
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::tr("No friends match this filter.")).size(15.0).color(t.text_muted)));
                    return;
                }
                if rows.is_empty() {
                    ui.add_space(60.0);
                    ui.vertical_centered(|ui| {
                        let msg = match tab {
                            _ if !query.is_empty() => crate::i18n::tr("Wumpus looked, but couldn't find anyone with that name."),
                            FriendsTab::Online => crate::i18n::tr("No one's around to play with Wumpus."),
                            FriendsTab::Pending => crate::i18n::tr("There are no pending friend requests. Here's Wumpus for now."),
                            FriendsTab::Suggestions => crate::i18n::tr("There are no pending friend suggestions. Click \u{201c}Add Friend\u{201d} to send friend requests."),
                            FriendsTab::Blocked => crate::i18n::tr("You can't unblock the Wumpus."),
                            _ => crate::i18n::tr("Wumpus is waiting on friends. You don't have to, though!"),
                        };
                        ui.label(RichText::new(msg).size(15.0).color(t.text_muted));
                        if tab == FriendsTab::Pending && query.is_empty() && self.has_other_requests() {
                            ui.add_space(16.0);
                            if super::button::Button::secondary("View other requests").size(super::button::Size::Sm).show(ui, &t).clicked() {
                                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(OTHER_REQUESTS), true));
                            }
                        }
                    });
                    return;
                }
                let mut clear_all = false;
                crate::ui::scroll::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if tab == FriendsTab::Pending && received > 0 || tab != FriendsTab::Pending {
                        let top = ui.cursor().min;
                        section(ui, title(if tab == FriendsTab::Pending { received } else { rows.len() }));
                        if friends {
                            self.friend_list_button(ui, &t, pos2(top.x + ui.available_width() - 10.0, top.y + 25.0));
                        }
                        // Five or more received: Discord's "Clear all" at the header's end.
                        if tab == FriendsTab::Pending && received >= 5 {
                            let head = ui.min_rect();
                            let g = ui.painter().layout_no_wrap(crate::i18n::tr("Clear all").to_string(), crate::style::medium(14.0), t.text_link);
                            let r = Rect::from_min_size(pos2(head.right() - 10.0 - g.size().x, head.top() + 25.0 - g.size().y / 2.0), g.size());
                            let resp = ui.interact(r.expand(4.0), egui::Id::new("friends_clear_all"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.hovered() {
                                ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, t.text_link));
                            }
                            ui.painter().galley(r.min, g, t.text_link);
                            clear_all = resp.clicked();
                        }
                    }
                    // Discord draws a divider above every row, the first one too.
                    let mut prev_hovered = false;
                    for (i, row) in rows.iter().enumerate() {
                        if tab == FriendsTab::Pending && row.kind == 4 && (i == 0 || rows[i - 1].kind != 4) {
                            if i > 0 {
                                ui.add_space(8.0);
                            }
                            section(ui, crate::i18n::trf("Sent — {n}", &[("n", &(rows.len() - received))]));
                            prev_hovered = false;
                        }
                        let (a, hovered) = self.friend_row(ui, &t, row, prev_hovered);
                        prev_hovered = hovered;
                        if a.is_some() {
                            action = a;
                        }
                    }
                    if tab == FriendsTab::Pending && self.has_other_requests() {
                        other_requests_link(ui, &t);
                    }
                    ui.add_space(12.0);
                });
                if clear_all {
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("friends_clear_confirm"), true));
                }
            });

        self.apply_friend_action(action);
        self.friend_list_menu_ui(ui.ctx());
        self.other_requests_ui(ui.ctx());
        self.friend_menu_ui(ui.ctx());
        self.clear_requests_ui(ui.ctx());
    }

    fn relationship_row(&self, r: &Relationship) -> Row {
        let user = self.store.users.get(&r.id).cloned().or_else(|| r.user.clone()).unwrap_or_default();
        Row { id: r.id, kind: r.kind, name: self.friend_name(r.id), user }
    }

    fn has_other_requests(&self) -> bool {
        self.store.relationships.values().any(|r| r.is_other_request())
    }

    /// Discord's "Other requests" window: friend requests from people you
    /// ignore, then what looks like spam, the newest first. "Clear all" is
    /// there from two of them on; the window goes with the last one.
    fn other_requests_ui(&mut self, ctx: &egui::Context) {
        match self.api_take(CLEAR_OTHERS_TAG) {
            Some(Ok(_)) => self.store.relationships.retain(|_, r| !r.is_other_request()),
            Some(Err(_)) => self.toast(crate::i18n::tr("There was an error clearing your incoming friend requests. Please try again later."), true),
            None => {}
        }
        let open = egui::Id::new(OTHER_REQUESTS);
        if !ctx.data(|d| d.get_temp::<bool>(open)).unwrap_or(false) {
            return;
        }
        let mut others: Vec<&Relationship> = self.store.relationships.values().filter(|r| r.is_other_request()).collect();
        others.sort_by_key(|r| (!r.user_ignored, std::cmp::Reverse(r.since.as_deref().unwrap_or(""))));
        let rows: Vec<Row> = others.into_iter().map(|r| self.relationship_row(r)).collect();
        let t = self.theme.clone();
        const W: f32 = 478.0;
        let mut action = None;
        let mut clear = false;
        // (A person's menu or card, open above the window, goes first.)
        let on_top = self.friend_menu.is_none() && self.profile.is_none();
        let mut close = rows.is_empty() || on_top && ctx.input(|i| i.key_pressed(Key::Escape));
        let outside = super::guild_pages::modal_frame(ctx, &t, "other_requests", W, |ui| {
            Frame::none().inner_margin(Margin { left: 24.0, right: 24.0, top: 24.0, bottom: 24.0 }).show(ui, |ui| {
                let corner = ui.max_rect().right_top() + vec2(-4.0, 4.0);
                close |= super::guild_pages::close_button(ui, &t, corner, "other_requests");
                ui.label(RichText::new(crate::i18n::tr("Other requests")).font(bold_font(20.0)).color(t.header_primary));
                ui.add_space(8.0);
                ui.label(RichText::new(crate::i18n::tr("These requests are from accounts you've ignored, or that appear to be spam")).size(16.0).color(t.header_secondary));
                ui.add_space(16.0);
                let room = (ctx.screen_rect().height() - 320.0).clamp(124.0, 434.0);
                crate::ui::scroll::vertical().max_height(room).auto_shrink([false, true]).show(ui, |ui| {
                    let mut prev_hovered = true;
                    for row in &rows {
                        let (a, hovered) = self.friend_row(ui, &t, row, prev_hovered);
                        prev_hovered = hovered;
                        action = a.or(action.take());
                    }
                });
                if rows.len() > 1 {
                    ui.add_space(16.0);
                    let sending = self.api_pending.contains(CLEAR_OTHERS_TAG);
                    clear = super::button::Button::secondary("Clear all").width(W - 48.0).loading(sending).show(ui, &t).clicked();
                }
            });
        });
        close |= on_top && outside;
        if clear {
            // (Discord's filters: 1 = spam, 2 = ignored.)
            self.api(CLEAR_OTHERS_TAG, reqwest::Method::DELETE, "/users/@me/relationships?relationship_type=3", Some(serde_json::json!({ "filters": [1, 2] })));
        }
        if close || clear {
            ctx.data_mut(|d| d.remove::<bool>(open));
        }
        self.apply_friend_action(action);
    }

    /// "Clear all": Discord's "Are you sure?", then every incoming friend
    /// request goes at once (DELETE /users/@me/relationships?relationship_type=3),
    /// the ones it keeps under "other requests" too, as on Discord.
    fn clear_requests_ui(&mut self, ctx: &egui::Context) {
        match self.api_take("friends:clear") {
            Some(Ok(_)) => self.store.relationships.retain(|_, r| r.kind != 3),
            Some(Err(_)) => self.toast(crate::i18n::tr("There was an error clearing your incoming friend requests. Please try again later."), true),
            None => {}
        }
        let id = egui::Id::new("friends_clear_confirm");
        if !ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
            return;
        }
        let n = self.store.incoming_requests();
        let body = crate::i18n::trf("This will clear {count} incoming friend requests. The {count} users who sent them won't be informed.", &[("count", &n)]);
        let answer = super::button::Alert::new("friends_clear", crate::i18n::tr("Are you sure?"), super::button::Button::critical("Confirm")).subtitle(&body).show(ctx, &self.theme.clone(), |_| {});
        if answer.confirm {
            self.api("friends:clear", reqwest::Method::DELETE, "/users/@me/relationships?relationship_type=3", None);
        }
        if answer.confirm || answer.cancel {
            ctx.data_mut(|d| d.remove::<bool>(id));
        }
    }

    /// One row of the friends list. Returns its action and whether it's hovered.
    fn friend_row(&self, ui: &mut Ui, t: &Theme, row: &Row, prev_hovered: bool) -> (Option<FriendAction>, bool) {
        let mut action = None;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !ui.is_rect_visible(rect) {
            return (None, false);
        }
        // Hovering the action buttons still counts as hovering the row.
        let hovered = eframe::pointer_over(ui, rect);
        if hovered {
            ui.painter().rect_filled(rect, 8.0, t.bg_hover);
        } else if !prev_hovered {
            ui.painter().hline(rect.left() + 16.0..=rect.right() - 10.0, rect.top() + 0.5, Stroke::new(1.0_f32, overlay(0.12)));
        }
        let status = self.store.status_of(row.id).to_string();
        let av = Rect::from_min_size(pos2(rect.left() + 10.0, rect.center().y - 16.0), vec2(32.0, 32.0));
        paint_avatar(ui, av, Some(super::avatar_uri(&row.user, 64, hovered)), &row.name);
        if let Some(deco) = super::decoration_uri(&row.user, hovered) {
            egui::Image::new(deco).paint_at(ui, av.expand(3.2));
        }
        if row.kind == 1 {
            let ring = if hovered { over(t.bg_primary, t.bg_hover) } else { t.bg_primary };
            paint_status_dot(ui, av.right_bottom() - vec2(4.0, 4.0), 5.0, self.store.dot_status(row.id), ring);
        }

        let buttons = match row.kind {
            1 | 3 | SUGGESTION => 2.0,
            _ => 1.0,
        };
        let text_right = rect.right() - 10.0 - buttons * 46.0;
        let painter = ui.painter_at(Rect::from_min_max(rect.min, pos2(text_right, rect.bottom())));
        let x = av.right() + 12.0;
        let name_y = rect.center().y - 9.0;
        let other = self.store.relationships.get(&row.id).filter(|r| r.is_other_request());
        let server_tag = row.user.server_tag();
        // Beside the name while the row is pointed at.
        let username = (row.kind == 1 || other.is_some()).then(|| painter.layout_no_wrap(crate::streamer::username(&row.user).into_owned(), FontId::proportional(14.0), t.text_muted));
        // What stands after the name keeps its room, the username also while it
        // is hidden: a long name ends in "…" before it, as in Discord.
        let after = super::bot_badge_width(&painter, &row.user).map_or(0.0, |w| w + 4.0)
            + server_tag.as_ref().map_or(0.0, |(tag, badge)| super::tag_chip_width(&painter, tag, badge.is_some()) + 4.0)
            + username.as_ref().map_or(0.0, |g| g.size().x + 5.0);
        let name = super::elide_text_emoji(ui, &row.name, &bold_font(16.0), (text_right - x - after).max(24.0));
        let mut right = super::paint_text_emoji(ui, &painter, pos2(x, name_y), &name, bold_font(16.0), t.header_primary).right();
        if let Some(r) = super::paint_bot_badge(&painter, right + 4.0, name_y, &row.user, t) {
            right = r;
        }
        if let Some((tag, badge)) = server_tag {
            right += 4.0 + paint_tag_chip(ui, &painter, right + 4.0, name_y, &tag, badge.as_deref(), t);
        }
        if let Some(username) = username.filter(|_| hovered) {
            painter.galley(pos2(right + 5.0, name_y + 1.0 - username.size().y / 2.0), username, t.text_muted);
        }
        let sub_pos = pos2(x, rect.center().y + 10.0);
        match row.kind {
            // Why the request is in "Other requests".
            3 if other.is_some() => {
                let why = if other.is_some_and(|r| r.user_ignored) { "Ignored" } else { "Potential spam" };
                painter.text(sub_pos, Align2::LEFT_CENTER, crate::i18n::tr(why), FontId::proportional(14.0), t.text_muted);
            }
            1 => {
                let line = self.row_sub(&row.user, &status);
                let doing = line.paint_within(ui, &painter, sub_pos, text_right - sub_pos.x, t.text_muted, super::LineSize::LARGE);
                line.tip(ui, doing, &resp);
            }
            // A suggestion: what you call them (a contact's name), as in Discord.
            SUGGESTION => {
                let username = crate::streamer::username(&row.user);
                let sub = self.store.friend_suggestions.get(&row.id).and_then(|s| s.name.as_deref()).unwrap_or(&username);
                painter.text(sub_pos, Align2::LEFT_CENTER, sub, FontId::proportional(14.0), t.text_muted);
            }
            _ => {
                painter.text(sub_pos, Align2::LEFT_CENTER, crate::streamer::username(&row.user), FontId::proportional(14.0), t.text_muted);
            }
        }

        // Round buttons on the right, right-most first.
        let center = |i: f32| pos2(rect.right() - 10.0 - 18.0 - i * 46.0, rect.center().y);
        let id = |i: u8| egui::Id::new(("friend_btn", row.id.0, i));
        let green = Some(Color32::from_rgb(0x23, 0xa5, 0x5a));
        // A change for this person is queued or on its way (friend-list changes
        // go out one at a time): a spinner where the buttons were, like
        // Discord's loading Accept button, and no second click.
        let busy = self.relationship_pending(row.id) && row.kind != 1;
        if busy {
            let c = center(if row.kind == 3 { 0.5 } else { 0.0 });
            ui.painter().circle_filled(c, 18.0, if hovered { t.bg_secondary } else { t.bg_primary });
            egui::Spinner::new().size(18.0).color(t.interactive_normal).paint_at(ui, Rect::from_center_size(c, vec2(18.0, 18.0)));
        }
        match row.kind {
            _ if busy => {}
            1 => {
                let more = round_button(ui, t, center(0.0), id(0), None, "More", None, hovered);
                if more.clicked() {
                    action = Some(FriendAction::Menu(row.id, more.rect.left_bottom() + vec2(0.0, 4.0), false));
                }
                if round_button(ui, t, center(1.0), id(1), Some(icon::CHAT), "Message", None, hovered).clicked() {
                    action = Some(FriendAction::Message(row.id));
                }
            }
            3 => {
                if round_button(ui, t, center(0.0), id(0), Some(icon::CLOSE), "Ignore", Some(t.danger), hovered).clicked() {
                    action = Some(FriendAction::Remove(row.id));
                }
                if round_button(ui, t, center(1.0), id(1), Some(icon::CHECK), crate::i18n::tr("Accept"), green, hovered).clicked() {
                    action = Some(FriendAction::Accept(row.id));
                }
            }
            SUGGESTION => {
                if round_button(ui, t, center(0.0), id(0), Some(icon::CLOSE), "Ignore", Some(t.danger), hovered).clicked() {
                    action = Some(FriendAction::IgnoreSuggestion(row.id));
                }
                if round_button(ui, t, center(1.0), id(1), Some(icon::CHECK), crate::i18n::tr("Accept"), green, hovered).clicked() {
                    action = Some(FriendAction::AcceptSuggestion(row.id));
                }
            }
            4 => {
                if round_button(ui, t, center(0.0), id(0), Some(icon::CLOSE), crate::i18n::tr("Cancel"), Some(t.danger), hovered).clicked() {
                    action = Some(FriendAction::Remove(row.id));
                }
            }
            _ => {
                if round_button(ui, t, center(0.0), id(0), Some(icon::CLOSE), "Unblock", Some(t.danger), hovered).clicked() {
                    action = Some(FriendAction::Remove(row.id));
                }
            }
        }
        if action.is_none() && resp.clicked() {
            // Like Discord: a friend's row opens your DM, others their profile.
            action = Some(match row.kind {
                1 => FriendAction::Message(row.id),
                _ => FriendAction::Profile(row.id, resp.interact_pointer_pos().unwrap_or(rect.center())),
            });
        }
        if action.is_none() && resp.secondary_clicked() {
            action = Some(FriendAction::Menu(row.id, resp.interact_pointer_pos().unwrap_or(rect.center()), true));
        }
        (action, hovered)
    }

    fn apply_friend_action(&mut self, action: Option<FriendAction>) {
        match action {
            Some(FriendAction::Message(id)) => self.open_dm_with(id, String::new()),
            Some(FriendAction::Accept(id)) => self.relationship(id, true, "Friends"),
            Some(FriendAction::Remove(id)) => self.relationship(id, false, "Friends"),
            Some(FriendAction::AcceptSuggestion(id)) => self.accept_suggestion(id),
            Some(FriendAction::IgnoreSuggestion(id)) => {
                // Gone at once (Discord's FRIEND_SUGGESTION_DELETE follows).
                self.store.friend_suggestion_remove(id);
                self.api(IGNORE_SUGGESTION_TAG, reqwest::Method::DELETE, format!("/friend-suggestions/{id}"), None);
            }
            Some(FriendAction::Profile(id, at)) => {
                if let Some(u) = self.store.users.get(&id).cloned() {
                    self.open_profile(u, None, at + vec2(12.0, -40.0));
                }
            }
            Some(FriendAction::Menu(id, at, full)) => {
                self.friend_menu = Some((id, at, self.ctx.cumulative_pass_nr(), full));
                self.ctx.data_mut(|d| d.remove::<Vec<usize>>(super::guild_menu::sub_path_id()));
            }
            Some(FriendAction::Guild(g)) => {
                self.friends_open = false;
                self.select_guild(Some(g));
            }
            Some(FriendAction::Tab(tab)) => {
                self.friends_tab = tab;
                self.friend_menu = None;
            }
            Some(FriendAction::DismissNotice) => {
                self.blocked_notice = false;
                if let Some(dir) = &self.config_dir {
                    let _ = std::fs::create_dir_all(dir);
                    let _ = std::fs::write(dir.join("blocked-notice-dismissed"), b"1");
                }
            }
            None => {}
        }
    }

    /// A friend row's menus, as Discord's: the ⋮ button's (calls and Remove
    /// Friend) and right-click's (its user menu).
    fn friend_menu_ui(&mut self, ctx: &egui::Context) {
        let Some((user, pos, opened, full)) = self.friend_menu else { return };
        let t = self.theme.clone();
        let rows = self.friend_menu_rows(user, full);
        let mut picked = None;
        let mut rects = Vec::new();
        super::guild_menu::draw_menu(ctx, &t, egui::Id::new(("friend_menu", full)), pos, &rows, 0, &mut picked, &mut rects);
        let outside = ctx.cumulative_pass_nr() > opened + 1 && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r: &Rect| r.contains(p))));
        if picked.is_some() || outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.friend_menu = None;
        }
        let Some(act) = picked else { return };
        let person = self.store.users.get(&user).cloned();
        match act {
            FriendAct::Profile => {
                if let Some(u) = person {
                    self.open_profile(u, None, pos + vec2(-320.0, -40.0));
                }
            }
            FriendAct::Message => self.open_dm_with(user, String::new()),
            FriendAct::Ring(channel) => self.ring_person(channel, user),
            FriendAct::Call(video, ring) => {
                let ring = ring && self.voice_ui.prefs.should_ring(ctx.input(|i| i.modifiers.shift));
                self.call_friend(user, video, ring);
            }
            // The full profile holds the note, as the other user menus' Add Note.
            FriendAct::AddNote => {
                if let Some(u) = person {
                    self.open_full_profile(u, None);
                }
            }
            FriendAct::FakeMessage => match self.viewport_channel().or(self.current_channel) {
                Some(ch) => {
                    if let Some(u) = person {
                        self.open_fake_modal(ch, Some(u), crate::ui::fake_message_ui::FakeMode::Message);
                    }
                }
                None => self.toast(crate::i18n::tr("Open a channel first."), true),
            },
            FriendAct::Nickname => self.open_friend_nickname(user),
            FriendAct::Look => {
                if let Some(u) = person {
                    self.open_person_look(u);
                }
            }
            FriendAct::Invite(server) => self.invite_from_profile(user, server),
            FriendAct::Remove => self.remove_friend = Some((user, person.map(|u| u.username).unwrap_or_default())),
            FriendAct::Ignore(on) => {
                // (Ignoring someone's request takes it off the list: no
                // RelationshipNotifier notice for that.)
                if on {
                    self.social_own(user);
                }
                self.backend.send(crate::backend::Command::Ignore { user, on, location: "ContextMenu" })
            }
            FriendAct::Block(on) => self.set_blocked(user, on, "ContextMenu"),
            // (Copied without a toast, as on Discord.)
            FriendAct::CopyId => ctx.copy_text(user.to_string()),
            FriendAct::CopyUrl => ctx.copy_text(rencord::plugins::copy_user_urls::profile_url(user)),
            FriendAct::Label(i) => self.toggle_friend_label(i, user),
            FriendAct::NewLabel => self.open_new_friend_label(user),
        }
    }

    /// Discord's friend menus (2026-12-05). The ⋮ button: Start Video Call,
    /// Start Voice Call, Remove Friend. Right-click: Profile, Message, Start a
    /// Call, Add Note, the nickname; Invite to Server, Remove Friend, Ignore,
    /// Block; Copy User ID.
    fn friend_menu_rows(&self, user: Id, full: bool) -> Vec<super::guild_menu::Row<FriendAct>> {
        use super::guild_menu::{item, Row};
        let red = |label: &str, act| Row::Item { glyph: None, label: label.into(), sub: None, act, danger: true, enabled: true };
        if !full {
            return vec![
                item(None, "Start Video Call", FriendAct::Call(true, true)),
                item(None, "Start Voice Call", FriendAct::Call(false, true)),
                item(None, "Start Silent Call", FriendAct::Call(false, false)),
                red("Remove Friend", FriendAct::Remove),
            ];
        }
        let rel = self.store.relationships.get(&user);
        let (friend, blocked, ignored) = (rel.is_some_and(|r| r.kind == 1), rel.is_some_and(|r| r.kind == 2), rel.is_some_and(|r| r.user_ignored));
        let mut rows = vec![
            item(None, "Profile", FriendAct::Profile),
            item(None, "Message", FriendAct::Message),
            self.ring_action(user).map_or_else(|| item(None, "Start a Call", FriendAct::Call(false, true)), |(ch, label)| item(None, label, FriendAct::Ring(ch))),
            item(None, "Start Silent Call", FriendAct::Call(false, false)),
            Row::Item { glyph: None, label: "Add Note".into(), sub: Some("Only visible to you".into()), act: FriendAct::AddNote, danger: false, enabled: true },
        ];
        if self.rencord.enabled(rencord::plugins::fake_message::ID).is_some() {
            rows.push(item(None, "Fake Message", FriendAct::FakeMessage));
        }
        if let Some(label) = self.friend_nickname_row(user) {
            rows.push(item(None, label, FriendAct::Nickname));
        }
        rows.push(item(None, super::person_look::LABEL, FriendAct::Look));
        rows.push(Row::Sep);
        // Servers you can invite them to that they aren't known to be in.
        let servers: Vec<Row<FriendAct>> = self
            .store
            .guild_order
            .iter()
            .filter(|g| !self.store.members.contains_key(&(**g, user)) && self.store.has_perm(**g, discord::model::permissions::CREATE_INSTANT_INVITE) && self.store.first_text_channel(Some(**g)).is_some())
            .filter_map(|g| Some(item(None, &self.store.guilds.get(g)?.guild.name, FriendAct::Invite(*g))))
            .collect();
        if !servers.is_empty() {
            rows.push(Row::Sub { glyph: None, label: "Invite to Server".into(), sub: None, rows: servers });
        }
        if friend {
            let mut labels: Vec<Row<FriendAct>> = self.friend_label_states(user).into_iter().enumerate().map(|(i, (label, on))| Row::Check { glyph: None, label, on, act: FriendAct::Label(i) }).collect();
            if !labels.is_empty() {
                labels.push(Row::Sep);
            }
            labels.push(item(None, "New Label…", FriendAct::NewLabel));
            rows.push(Row::Sub { glyph: None, label: "Labels".into(), sub: None, rows: labels });
            rows.push(item(None, "Remove Friend", FriendAct::Remove));
        }
        if !blocked {
            rows.push(item(None, if ignored { "Unignore" } else { "Ignore" }, FriendAct::Ignore(!ignored)));
        }
        rows.push(red(if blocked { "Unblock" } else { "Block" }, FriendAct::Block(!blocked)));
        rows.push(Row::Sep);
        rows.push(item(Some(icon::ID), "Copy User ID", FriendAct::CopyId));
        if self.rencord.enabled(rencord::plugins::copy_user_urls::ID).is_some() {
            rows.push(item(Some(icon::LINK), "Copy User URL", FriendAct::CopyUrl));
        }
        rows
    }

    /// The friend menus' calls, in your DM with them as Discord's.
    fn call_friend(&mut self, user: Id, video: bool, ring: bool) {
        let dm = self.store.channels.private().find(|c| c.kind == discord::model::channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == user)).map(|c| c.id);
        match dm {
            Some(ch) if video => self.start_dm_video_call(ch, ring),
            Some(ch) => self.start_dm_call(ch, ring),
            // No DM yet: open one, and the call starts once it's there.
            None => {
                self.open_dm_with(user, String::new());
                self.pending_dm_call = Some((user, video, ring));
            }
        }
    }

    // ---- Active Now -----------------------------------------------------------

    fn active_now_cards(&self) -> (Vec<VoiceCard>, Vec<GameCard>) {
        let friends: Vec<Id> = self.store.relationships.values().filter(|r| r.kind == 1).map(|r| r.id).collect();
        let mut voice: Vec<VoiceCard> = self
            .store
            .voice
            .iter()
            .filter_map(|(ch, users)| {
                let in_it: Vec<Id> = users.iter().copied().filter(|u| friends.contains(u)).collect();
                (!in_it.is_empty()).then(|| VoiceCard {
                    guild: self.store.channels.get(ch).and_then(|c| c.guild_id),
                    channel: *ch,
                    friends: in_it,
                    members: users.clone(),
                })
            })
            .collect();
        voice.sort_by_key(|v| std::cmp::Reverse(v.members.len()));

        let mut games: Vec<GameCard> = friends
            .iter()
            .filter(|id| self.store.status_of(**id) != "offline")
            .filter_map(|id| {
                let act = self.store.presences.get(id)?.activities.iter().find(|a| a.kind != 4)?.clone();
                Some(GameCard { user: *id, act, party: Vec::new() })
            })
            .collect();
        // Everyone playing the same plain (no rich presence) game shares a card.
        let names: Vec<(Id, String)> = games.iter().map(|g| (g.user, g.act.name.to_lowercase())).collect();
        for g in &mut games {
            let key = g.act.name.to_lowercase();
            g.party = names.iter().filter(|(_, n)| *n == key).map(|(u, _)| *u).collect();
        }
        games.sort_by_key(|g| std::cmp::Reverse(g.act.timestamps.as_ref().and_then(|t| t.start).unwrap_or(0)));
        (voice, games)
    }

    /// Discord's right-hand "Active Now" column.
    fn active_now_ui(&self, ui: &mut Ui, t: &Theme) -> Option<FriendAction> {
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, crate::i18n::tr("Active Now"), bold_font(20.0), t.header_primary);
        ui.add_space(12.0);
        let (voice, games) = self.active_now_cards();
        if voice.is_empty() && games.is_empty() {
            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(crate::i18n::tr("It's quiet for now...")).font(bold_font(16.0)).color(t.header_primary));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::i18n::tr("When a friend starts an activity—like playing a game or hanging out on voice—we'll show it here!"))
                            .size(14.0)
                            .color(t.text_muted),
                    )
                    .wrap(),
                );
            });
            return None;
        }
        let now = crate::app::now_ms();
        let mut ticking = false;
        let mut shown_parties: Vec<String> = Vec::new();
        crate::ui::scroll::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for v in &voice {
                if let Some(a) = self.voice_card(ui, t, v) {
                    action = Some(a);
                }
                ui.add_space(12.0);
            }
            for g in &games {
                let rich = g.act.details.is_some() || g.act.state.is_some() || g.act.assets.is_some();
                if !rich {
                    // One card per plain game, listing everyone in it.
                    let key = g.act.name.to_lowercase();
                    if shown_parties.contains(&key) {
                        continue;
                    }
                    shown_parties.push(key);
                }
                let (a, ticks) = self.game_card(ui, t, g, rich, now);
                ticking |= ticks;
                if a.is_some() {
                    action = a;
                }
                ui.add_space(12.0);
            }
        });
        if ticking {
            // Tick the "elapsed" timers once a second.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000 - now % 1000 + 5));
        }
        action
    }

    /// Card frame: rounded box with a tinted 68px header. Returns (card, header).
    fn card_frame(ui: &mut Ui, t: &Theme, body_h: f32) -> (Rect, Rect, Response) {
        let h = 68.0 + body_h + 2.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let fill = if resp.hovered() { over(t.bg_secondary_alt, overlay(0.06)) } else { t.bg_secondary_alt };
        ui.painter().rect(rect, 16.0, fill, Stroke::new(1.0_f32, overlay(0.12)));
        let header = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, 68.0));
        let round = if body_h > 0.0 { egui::Rounding { nw: 15.0, ne: 15.0, sw: 0.0, se: 0.0 } } else { egui::Rounding::same(15.0) };
        ui.painter().rect_filled(header, round, overlay(0.08));
        (rect, header, resp)
    }

    fn voice_card(&self, ui: &mut Ui, t: &Theme, v: &VoiceCard) -> Option<FriendAction> {
        let guild = v.guild.and_then(|g| self.store.guilds.get(&g)).map(|gs| &gs.guild);
        let body_h = if guild.is_some() { 66.0 } else { 0.0 };
        let (rect, header, resp) = Self::card_frame(ui, t, body_h);
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let first = v.friends[0];
        let user = self.store.users.get(&first).cloned().unwrap_or_default();
        let av = Rect::from_min_size(header.min + vec2(15.0, 18.0), vec2(32.0, 32.0));
        paint_avatar(ui, av, Some(user.avatar_or_default(64)), &self.friend_name(first));
        let painter = ui.painter_at(header.shrink2(vec2(16.0, 0.0)));
        // "Crumbo, CUTZBYLA and 1 other": names bold, the rest regular.
        let mut x = av.right() + 12.0;
        let y = header.top() + 25.0;
        for (i, u) in v.friends.iter().take(2).enumerate() {
            if i > 0 {
                x = painter.text(pos2(x, y), Align2::LEFT_CENTER, ", ", FontId::proportional(16.0), t.header_primary).right();
            }
            x = super::paint_text_emoji(ui, &painter, pos2(x, y), &self.friend_name(*u), bold_font(16.0), t.header_primary).right();
        }
        let others = v.friends.len().saturating_sub(2);
        if others > 0 {
            let more = if others == 1 { crate::i18n::tr(" and 1 other").to_string() } else { crate::i18n::trf(" and {n} others", &[("n", &others)]) };
            painter.text(pos2(x, y), Align2::LEFT_CENTER, more, FontId::proportional(16.0), t.header_primary);
        }
        painter.text(pos2(av.right() + 12.0, header.top() + 45.0), Align2::LEFT_CENTER, crate::i18n::tr("In a Voice Channel"), FontId::proportional(14.0), t.text_muted);

        let mut action = None;
        if let Some(guild) = guild {
            let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
            let icon_r = Rect::from_min_size(body.min + vec2(15.0, 17.0), vec2(32.0, 32.0));
            match guild.icon_url(64) {
                Some(url) => egui::Image::new(url).rounding(16.0).paint_at(ui, icon_r),
                None => {
                    ui.painter().circle_filled(icon_r.center(), 16.0, t.bg_primary);
                    ui.painter().with_clip_rect(icon_r).text(icon_r.center(), Align2::CENTER_CENTER, super::acronym(&guild.name), FontId::proportional(12.0), t.header_primary);
                }
            }
            let badge = icon_r.right_bottom() - vec2(6.0, 6.0);
            ui.painter().circle_filled(badge, 8.0, t.bg_secondary);
            ui.painter().text(badge, Align2::CENTER_CENTER, icon::SPEAK, icon_font(9.0), t.interactive_normal);
            let channel = self.store.channels.get(&v.channel).and_then(|c| c.name.clone()).unwrap_or_default();
            let avatars = v.members.len().min(3);
            let text_right = body.right() - 16.0 - avatars as f32 * 22.0 - 8.0;
            let p = ui.painter_at(Rect::from_min_max(body.min, pos2(text_right, body.bottom())));
            super::paint_text_emoji(ui, &p, pos2(icon_r.right() + 12.0, icon_r.top() + 8.0), &guild.name, bold_font(14.0), t.header_primary);
            super::paint_text_emoji(ui, &p, pos2(icon_r.right() + 12.0, icon_r.top() + 25.0), &channel, FontId::proportional(12.0), t.text_muted);
            // Who's in there, right-aligned and overlapping.
            for (i, u) in v.members.iter().take(3).enumerate() {
                let user = self.store.users.get(u).cloned().unwrap_or_default();
                let c = pos2(body.right() - 16.0 - 12.0 - (avatars - 1 - i) as f32 * 22.0, icon_r.center().y);
                ui.painter().circle_filled(c, 13.5, t.bg_secondary_alt);
                paint_avatar(ui, Rect::from_center_size(c, vec2(24.0, 24.0)), Some(user.avatar_or_default(48)), user.display_name());
            }
            if resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| body.contains(p)) {
                action = Some(FriendAction::Guild(guild.id));
            }
        }
        if action.is_none() && resp.clicked() {
            action = Some(FriendAction::Profile(first, resp.interact_pointer_pos().unwrap_or(rect.left_top()) - vec2(340.0, 0.0)));
        }
        action
    }

    /// Returns the action and whether it shows a ticking timer.
    fn game_card(&self, ui: &mut Ui, t: &Theme, g: &GameCard, rich: bool, now: u64) -> (Option<FriendAction>, bool) {
        let start = g.act.timestamps.as_ref().and_then(|t| t.start).filter(|s| *s <= now);
        let end = g.act.timestamps.as_ref().and_then(|t| t.end);
        let listening = g.act.kind == 2;
        // Music gets a progress bar where games get an "elapsed" timer.
        let bar = listening && start.is_some() && end.is_some_and(|e| Some(e) > start);
        let timer = start.is_some() && !listening;
        let lines = if rich { 1 + g.act.state.is_some() as usize + timer as usize } else { 2 };
        let body_h = 16.0 + (18.0 + (lines - 1) as f32 * 16.0 + if bar { 12.0 } else { 0.0 }).max(32.0) + 16.0;
        let (rect, header, resp) = Self::card_frame(ui, t, body_h);
        if !ui.is_rect_visible(rect) {
            return (None, rich && (timer || bar));
        }
        let user = self.store.users.get(&g.user).cloned().unwrap_or_default();
        let name = self.friend_name(g.user);
        let av = Rect::from_min_size(header.min + vec2(15.0, 18.0), vec2(32.0, 32.0));
        paint_avatar(ui, av, Some(user.avatar_or_default(64)), &name);
        if let Some(deco) = user.decoration_url() {
            egui::Image::new(deco).paint_at(ui, av.expand(3.2));
        }
        // Game icon in the header's corner.
        let app_icon = g.act.application_id.and_then(|a| match self.apps.get(&a) {
            Some(info) => info.icon_url(),
            None => {
                self.apps_wanted.borrow_mut().insert(a);
                None
            }
        });
        let mut text_right = header.right() - 16.0;
        if let Some(url) = &app_icon {
            let r = Rect::from_min_size(pos2(header.right() - 16.0 - 24.0, header.center().y - 12.0), vec2(24.0, 24.0));
            egui::Image::new(url.as_str()).rounding(4.0).paint_at(ui, r);
            text_right = r.left() - 8.0;
        }
        // What they're doing goes through the card where it's too long, its
        // lines together.
        let line = |ui: &Ui, x: std::ops::RangeInclusive<f32>, y: f32, text: &str, font: FontId, color: Color32| {
            super::marquee::paint(ui, egui::Id::new(("active_now", g.user.0, &g.act.name)), Rect::from_x_y_ranges(x, y - 10.0..=y + 10.0), text, font, color);
        };
        let x = av.right() + 12.0;
        let shown = super::elide_text_emoji(ui, &name, &bold_font(16.0), text_right - x);
        super::paint_text_emoji(ui, ui.painter(), pos2(x, header.top() + 25.0), &shown, bold_font(16.0), t.header_primary);
        let sub = match (g.act.kind, start) {
            (2, _) => crate::i18n::trf("Listening to {name}", &[("name", &g.act.name)]),
            (3, _) => crate::i18n::trf("Watching {name}", &[("name", &g.act.name)]),
            (1, _) => crate::i18n::trf("Streaming {name}", &[("name", &g.act.name)]),
            (_, Some(s)) => format!("{} – {}", g.act.name, ago(now - s)),
            _ => g.act.name.clone(),
        };
        line(ui, x..=text_right, header.top() + 45.0, &sub, FontId::proportional(14.0), t.text_muted);

        // Body: art, then what they're doing.
        let body = Rect::from_min_max(pos2(rect.left() + 1.0, header.bottom()), pos2(rect.right() - 1.0, rect.bottom() - 1.0));
        let art = Rect::from_min_size(body.min + vec2(15.0, 16.0), vec2(32.0, 32.0));
        match g.act.large_image_url().or(app_icon) {
            Some(url) => super::paint_cover(ui, art, &url, Rounding::same(4.0)),
            None => {
                ui.painter().rect_filled(art, 4.0, t.bg_primary);
                ui.painter().text(art.center(), Align2::CENTER_CENTER, icon::GAME, icon_font(16.0), t.interactive_normal);
            }
        }
        let party = if rich { 0 } else { g.party.len().min(3) };
        let p = ui.painter();
        let x = art.right() + 12.0;
        let across = x..=body.right() - 16.0 - party as f32 * 22.0 - 8.0;
        let mut y = art.top() + 9.0;
        let title = if rich { g.act.details.clone().unwrap_or_else(|| g.act.name.clone()) } else { g.act.name.clone() };
        line(ui, across.clone(), y, &title, bold_font(14.0), t.header_primary);
        y += 17.0;
        let small = FontId::proportional(12.0);
        if rich {
            if g.act.state.is_some() {
                let state = if listening { artists(&g.act) } else { g.act.state.clone().unwrap_or_default() };
                line(ui, across, y, &state, small.clone(), t.text_muted);
                y += 16.0;
            }
            if let (true, Some(s)) = (timer, start) {
                p.text(pos2(x, y), Align2::LEFT_CENTER, crate::i18n::trf("{time} elapsed", &[("time", &clock(now - s))]), small, t.text_muted);
            }
            if let (true, Some(s), Some(e)) = (bar, start, end) {
                let frac = ((now - s) as f32 / (e - s) as f32).clamp(0.0, 1.0);
                let track = Rect::from_min_max(pos2(x, y - 2.0), pos2(body.right() - 16.0, y + 2.0));
                ui.painter().rect_filled(track, 2.0, overlay(0.24));
                ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(track.left() + track.width() * frac, track.bottom())), 2.0, t.header_primary);
            }
        } else {
            let n = g.party.len();
            p.text(pos2(x, y), Align2::LEFT_CENTER, if n == 1 { crate::i18n::tr("1 Person").to_string() } else { crate::i18n::trf("{n} People", &[("n", &n)]) }, small, t.text_muted);
            for (i, u) in g.party.iter().take(3).enumerate() {
                let user = self.store.users.get(u).cloned().unwrap_or_default();
                let c = pos2(body.right() - 16.0 - 12.0 - (party - 1 - i) as f32 * 22.0, art.center().y);
                ui.painter().circle_filled(c, 13.5, t.bg_secondary_alt);
                paint_avatar(ui, Rect::from_center_size(c, vec2(24.0, 24.0)), Some(user.avatar_or_default(48)), user.display_name());
            }
        }
        let action = resp.clicked().then(|| FriendAction::Profile(g.user, resp.interact_pointer_pos().unwrap_or(rect.left_top()) - vec2(340.0, 0.0)));
        (action, rich && (timer || bar))
    }

    /// Discord's answer to a friend request: on the Add Friend page, under
    /// its field, like Discord's form; a toast if that page has been left.
    pub fn friend_request_result(&mut self, result: Result<String, String>) {
        let (sent, text) = match result {
            Ok(name) => {
                self.add_friend_input.clear();
                self.add_friend_note.clear();
                (true, crate::i18n::trf("Success! Your friend request to {name} was sent.", &[("name", &name)]))
            }
            Err(e) => (false, e),
        };
        let seen: u64 = self.ctx.data(|d| d.get_temp(egui::Id::new(ADD_FRIEND_SEEN))).unwrap_or(0);
        if seen + 1 < self.ctx.cumulative_pass_nr() {
            if sent {
                self.toast_success(text.clone());
            } else {
                self.toast_failure(text.clone());
            }
        }
        self.ctx.data_mut(|d| *d.get_temp_mut_or_default::<AddFriendResult>(egui::Id::new(ADD_FRIEND_RESULT)) = Some((sent, text.into())));
    }

    /// Friends → Add Friend: send a request by username.
    fn add_friend_ui(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        let mut send = false;
        let mut explore = false;
        let result_id = egui::Id::new(ADD_FRIEND_RESULT);
        let now = ui.ctx().cumulative_pass_nr();
        let mut result: AddFriendResult = ui.ctx().data_mut(|d| {
            let seen = std::mem::replace(d.get_temp_mut_or_default::<u64>(egui::Id::new(ADD_FRIEND_SEEN)), now);
            let stored = d.get_temp_mut_or_default::<AddFriendResult>(result_id);
            // (Like Discord's form, the page forgets the answer once it's left.)
            if seen + 1 < now {
                *stored = None;
            }
            stored.clone()
        });
        // Discord's field after a request: a green edge once it went out, a
        // red one on a red-tinted field when it didn't.
        let (fill, edge) = match &result {
            Some((true, _)) => (Color32::from_black_alpha(31), Color32::from_rgb(0x23, 0xa5, 0x5a)),
            Some((false, _)) => (t.toast.critical_tint.gamma_multiply(0.04), t.toast.critical),
            None => (Color32::from_black_alpha(31), overlay(0.2)),
        };
        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(30.0, 20.0))).show_inside(ui, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Add Friend")).font(bold_font(20.0)).color(t.header_primary));
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::tr("You can add friends with their Discord usernames.")).size(14.0).color(t.text_muted));
            ui.add_space(16.0);
            let full_w = ui.available_width();
            Frame::none()
                .fill(fill)
                .rounding(8.0)
                .stroke(Stroke::new(1.0_f32, edge))
                .inner_margin(Margin { left: 12.0, right: 8.0, top: 8.0, bottom: 8.0 })
                .show(ui, |ui| {
                    ui.set_width(full_w - 20.0);
                    ui.horizontal(|ui| {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut self.add_friend_input)
                                .frame(false)
                                .hint_text(RichText::new(crate::i18n::tr("Enter a username")).color(t.text_muted))
                                .desired_width(ui.available_width() - 170.0)
                                .font(FontId::proportional(16.0)),
                        );
                        send |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if field.changed() && result.take().is_some() {
                            ui.ctx().data_mut(|d| *d.get_temp_mut_or_default::<AddFriendResult>(result_id) = None);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ok = !self.add_friend_input.trim().is_empty();
                            send |= super::button::Button::primary("Send Friend Request").size(super::button::Size::Sm).enabled(ok).show(ui, &t).clicked();
                        });
                    });
                    // Discord's "Personalize your request" note, its characters left beside it.
                    ui.add_space(8.0);
                    ui.horizontal_top(|ui| {
                        let left = NOTE_MAX.saturating_sub(self.add_friend_note.chars().count());
                        let note = egui::TextEdit::multiline(&mut self.add_friend_note)
                            .frame(false)
                            .desired_rows(1)
                            .char_limit(NOTE_MAX)
                            .hint_text(RichText::new(crate::i18n::tr("Personalize your request (Optional)")).color(t.text_muted))
                            .desired_width(ui.available_width() - 40.0)
                            .font(FontId::proportional(14.0))
                            .return_key(None);
                        ui.add(note);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            ui.label(RichText::new(left.to_string()).size(14.0).color(if left == 0 { t.danger } else { t.text_muted }));
                        });
                    });
                });
            ui.add_space(8.0);
            // Discord's answer takes the hint's place.
            match &result {
                Some((sent, text)) => ui.label(RichText::new(text.as_ref()).size(14.0).color(if *sent { t.toast.positive } else { t.toast.critical })),
                None => ui.label(RichText::new(crate::i18n::tr("What you write here will also show up in your DM if you become friends.")).size(14.0).color(t.text_muted)),
            };
            ui.add_space(24.0);
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
            ui.add_space(24.0);
            ui.label(RichText::new(crate::i18n::tr("Other Places to Make Friends")).font(bold_font(20.0)).color(t.header_primary));
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::tr("Don’t have a username on hand? Check out our list of public servers that includes everything from gaming to cooking, music, anime and more.")).size(16.0).color(t.text_normal));
            ui.add_space(16.0);
            // "Explore Discoverable Servers" tile: green tile, label, chevron.
            let (rect, resp) = ui.allocate_exact_size(vec2(270.0, 56.0), Sense::click());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            ui.painter().rect(rect, 8.0, if resp.hovered() { t.bg_hover } else { t.bg_secondary }, Stroke::new(1.0_f32, t.border_subtle));
            let tile = Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), vec2(32.0, 32.0));
            ui.painter().rect_filled(tile, 8.0, Color32::from_rgb(0x23, 0xa5, 0x5a));
            ui.painter().text(tile.center(), Align2::CENTER_CENTER, icon::SEARCH, icon_font(16.0), Color32::WHITE);
            ui.painter().text(pos2(tile.right() + 12.0, rect.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Explore Discoverable Servers"), bold_font(15.0), t.header_primary);
            ui.painter().text(pos2(rect.right() - 16.0, rect.center().y), Align2::CENTER_CENTER, icon::CHEVRON, icon_font(12.0), t.interactive_normal);
            explore = resp.clicked();
        });
        if explore {
            self.open_discover();
            return;
        }
        let name = self.add_friend_input.trim().to_string();
        if send && !name.is_empty() {
            let note = request_note(&self.add_friend_note);
            self.did_risky(super::lock_window::Risky::FriendRequest);
            self.backend.send(crate::backend::Command::SendFriendRequest { name, note });
        }
    }

    /// Home → Message Requests: DMs from people you don't share a server or
    /// friendship with, waiting for you to accept or ignore them.
    pub fn message_requests_ui(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        let all: Vec<discord::model::Channel> = self.store.channels.private().filter(|c| c.is_message_request).cloned().collect();
        let spam = all.iter().filter(|c| c.is_spam).count();
        let spam_tab = self.requests_spam;
        let mut reqs: Vec<discord::model::Channel> = all.into_iter().filter(|c| c.is_spam == spam_tab).collect();
        reqs.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.unwrap_or(c.id)));
        let mut switch_tab = None;
        // The clicked request, opened in a panel on the right (like Discord).
        let preview = self.request_preview.and_then(|id| self.store.channels.get(&id).filter(|c| c.is_message_request).cloned());
        let mut preview_answer = None;
        if let Some(channel) = preview {
            let pid = channel.id;
            self.ensure_loaded(pid);
            let name = self.store.label(&channel);
            let user = channel.recipients.first().cloned().unwrap_or_default();
            let mut close = false;
            SidePanel::right("request_preview")
                .exact_width(462.0_f32.min(ui.available_width() * 0.55))
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)))
                .show_inside(ui, |ui| {
                    let full = ui.max_rect();
                    ui.painter().vline(full.left(), full.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                    TopBottomPanel::top("request_preview_header")
                        .exact_height(48.0)
                        .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(16.0, 0.0)))
                        .show_inside(ui, |ui| {
                            let full = ui.max_rect().expand2(vec2(16.0, 0.0));
                            ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
                            ui.horizontal_centered(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                                paint_avatar(ui, r, Some(user.avatar_or_default(48)), &name);
                                ui.label(RichText::new(&name).font(bold_font(16.0)).color(t.header_primary));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let (r, b) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                                    let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(14.0), if b.hovered() { t.header_primary } else { t.interactive_normal });
                                    close = b.on_hover_text(crate::i18n::tr("Close")).clicked();
                                });
                            });
                        });
                    TopBottomPanel::bottom("request_preview_bar")
                        .show_separator_line(false)
                        .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 16.0, right: 16.0, top: 4.0, bottom: 16.0 }))
                        .show_inside(ui, |ui| preview_answer = super::chat::request_bar(ui, &t).map(|a| (pid, a)));
                    CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
                        let mut actions = Vec::new();
                        let mut editing = None;
                        self.message_list(ui, &channel, &name, &mut editing, &mut actions);
                        for a in actions {
                            self.apply_action(a);
                        }
                    });
                });
            if close {
                self.request_preview = None;
            }
        }
        TopBottomPanel::top("requests_header")
            .exact_height(48.0)
            .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin::symmetric(16.0, 0.0)))
            .show_inside(ui, |ui| {
                let full = ui.max_rect().expand2(vec2(16.0, 0.0));
                ui.painter().hline(full.x_range(), full.bottom() - 0.5, Stroke::new(1.0_f32, t.border_subtle));
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(icon::MAIL).font(icon_font(18.0)).color(t.text_muted));
                    ui.label(RichText::new(crate::i18n::tr("Message Requests")).font(bold_font(16.0)).color(t.header_primary));
                    let (dot, _) = ui.allocate_exact_size(vec2(12.0, 32.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 2.0, t.interactive_muted);
                    ui.spacing_mut().item_spacing.x = 16.0;
                    let spam_label = if spam > 0 { crate::i18n::trf("Spam ({n})", &[("n", &spam)]) } else { crate::i18n::tr("Spam").into() };
                    for (label, on) in [(crate::i18n::tr("Requests").to_string(), false), (spam_label, true)] {
                        let kind = if spam_tab == on { Pill::Selected } else { Pill::Normal };
                        if pill(ui, &t, &label, kind, 0).clicked() {
                            switch_tab = Some(on);
                        }
                    }
                });
            });
        let mut action: Option<(Id, Option<bool>)> = None;
        let now = crate::app::now_ms();
        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 14.0, right: 16.0, top: 16.0, bottom: 0.0 })).show_inside(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let title = if spam_tab { crate::i18n::trf("Spam — {n}", &[("n", &reqs.len())]) } else { crate::i18n::trf("Pending requests — {n}", &[("n", &reqs.len())]) };
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(14.0), t.text_muted);
            if reqs.is_empty() {
                ui.add_space(60.0);
                ui.vertical_centered(|ui| {
                    let msg = if spam_tab { crate::i18n::tr("No spam here. Nice.") } else { crate::i18n::tr("There are no pending message requests. Here's Wumpus for now.") };
                    ui.label(RichText::new(msg).size(15.0).color(t.text_muted));
                });
                return;
            }
            crate::ui::scroll::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for c in &reqs {
                    let user = c.recipients.first().cloned().unwrap_or_default();
                    let name = crate::streamer::name(&user).into_owned();
                    let preview = self.request_previews.get(&c.id).map(|m| m.content.clone()).filter(|s| !s.is_empty());
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let hovered = eframe::pointer_over(ui, rect);
                    if self.request_preview == Some(c.id) {
                        ui.painter().rect_filled(rect, 8.0, t.bg_selected);
                    } else if hovered {
                        ui.painter().rect_filled(rect, 8.0, t.bg_hover);
                    }
                    let av = Rect::from_min_size(pos2(rect.left() + 10.0, rect.center().y - 16.0), vec2(32.0, 32.0));
                    paint_avatar(ui, av, Some(super::avatar_uri(&user, 64, hovered)), &name);
                    if let Some(deco) = super::decoration_uri(&user, hovered) {
                        egui::Image::new(deco).paint_at(ui, av.expand(3.2));
                    }
                    // Decline / Accept DM, right-aligned.
                    let accept_r = Rect::from_min_size(pos2(rect.right() - 10.0 - 100.0, rect.center().y - 16.0), vec2(100.0, 32.0));
                    let decline_r = Rect::from_min_size(pos2(accept_r.left() - 8.0 - 76.0, accept_r.top()), vec2(76.0, 32.0));
                    let p = ui.painter_at(Rect::from_min_max(rect.min, pos2(decline_r.left() - 8.0, rect.bottom())));
                    let name_y = rect.center().y - 9.0;
                    let mut x = av.right() + 12.0;
                    let mut after = vec![p.layout_no_wrap(crate::streamer::username(&user).into_owned(), FontId::proportional(14.0), t.text_muted)];
                    let since = c
                        .is_message_request_timestamp
                        .as_deref()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|d| d.timestamp_millis().max(0) as u64)
                        .or_else(|| c.last_message_id.map(|m| m.timestamp_ms()));
                    if let Some(at) = since.filter(|at| *at <= now) {
                        let ago = match ago(now - at).as_str() {
                            a if a == crate::i18n::tr("just now") => a.to_string(),
                            a => crate::i18n::trf("{time} ago", &[("time", &a)]),
                        };
                        after.push(p.layout_no_wrap(ago, FontId::proportional(12.0), t.text_muted));
                    }
                    // What stands after the name keeps its room, as in the friends
                    // list; but the name keeps half the line, which is short
                    // beside an open request.
                    let server_tag = user.server_tag();
                    let line = p.clip_rect().right() - x;
                    let room = line - server_tag.as_ref().map_or(0.0, |(tag, badge)| super::tag_chip_width(&p, tag, badge.is_some()) + 4.0) - after.iter().map(|g| g.size().x + 6.0).sum::<f32>();
                    let name = super::elide_text_emoji(ui, &name, &bold_font(16.0), room.max(line / 2.0));
                    x = super::paint_text_emoji(ui, &p, pos2(x, name_y), &name, bold_font(16.0), t.header_primary).right();
                    if let Some((tag, badge)) = server_tag {
                        x += 4.0 + paint_tag_chip(ui, &p, x + 4.0, name_y, &tag, badge.as_deref(), &t);
                    }
                    for g in after {
                        let size = g.size();
                        p.galley(pos2(x + 6.0, name_y + 1.0 - size.y / 2.0), g, t.text_muted);
                        x += 6.0 + size.x;
                    }
                    let sub = preview.as_deref().and_then(|s| s.lines().next()).unwrap_or(crate::i18n::tr("Sent you a message"));
                    super::paint_text_emoji(ui, &p, pos2(av.right() + 12.0, rect.center().y + 10.0), sub, FontId::proportional(14.0), t.text_muted);
                    let decline = ui.interact(decline_r, egui::Id::new(("req_decline", c.id.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().rect(decline_r, 8.0, if decline.hovered() { overlay(0.2) } else { overlay(0.12) }, Stroke::new(1.0_f32, overlay(0.04)));
                    ui.painter().text(decline_r.center(), Align2::CENTER_CENTER, crate::i18n::tr("Decline"), bold_font(14.0), t.header_primary);
                    let accept = ui.interact(accept_r, egui::Id::new(("req_accept", c.id.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().rect_filled(accept_r, 8.0, if accept.hovered() { t.accent_hover() } else { t.accent });
                    ui.painter().text(accept_r.center(), Align2::CENTER_CENTER, crate::i18n::tr("Accept DM"), bold_font(14.0), Color32::WHITE);
                    if decline.clicked() {
                        action = Some((c.id, Some(false)));
                    } else if accept.clicked() {
                        action = Some((c.id, Some(true)));
                    } else if resp.clicked() {
                        action = Some((c.id, None));
                    }
                }
            });
        });
        if let Some(on) = switch_tab {
            self.requests_spam = on;
        }
        match action.or(preview_answer.map(|(ch, a)| (ch, Some(a)))) {
            Some((ch, Some(accept))) => {
                self.request_preview = None;
                self.answer_request(ch, accept);
            }
            Some((ch, None)) => self.request_preview = Some(ch),
            None => {}
        }
    }
}

/// "Looking for accounts you've blocked or ignored? Go to settings" (×).
fn blocked_notice_ui(ui: &mut Ui, t: &Theme) -> Option<FriendAction> {
    let mut action = None;
    let w = ui.available_width() - 16.0 - 4.0;
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 52.0), Sense::hover());
        ui.painter().rect_filled(rect, 4.0, t.bg_secondary);
        let c = pos2(rect.left() + 16.0 + 10.0, rect.center().y);
        ui.painter().circle_filled(c, 9.0, t.interactive_normal);
        ui.painter().text(c, Align2::CENTER_CENTER, "i", bold_font(13.0), t.bg_secondary);
        let font = bold_font(14.0);
        let (left, room, question) = (rect.left() + 48.0, rect.width() - 92.0, crate::i18n::tr("Looking for accounts you’ve blocked or ignored? "));
        let g = ui.painter().layout_no_wrap(crate::i18n::tr("Go to settings").into(), font.clone(), t.text_link);
        let wide = ui.painter().layout_no_wrap(question.into(), font.clone(), t.header_primary).size().x + g.size().x;
        // (The link under the question, where both don't fit beside each other.)
        let under = if wide > room { 10.0 } else { 0.0 };
        let w = super::settings::text_line(ui, left, rect.center().y - under, question, font, t.header_primary, room);
        let x = if under > 0.0 { left } else { left + w };
        let link = Rect::from_min_size(pos2(x, rect.center().y + under - g.size().y / 2.0), g.size());
        let lr = ui.interact(link, egui::Id::new("blocked_notice_link"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if lr.hovered() {
            ui.painter().hline(link.x_range(), link.bottom(), Stroke::new(1.0_f32, t.text_link));
        }
        ui.painter().galley(link.min, g, t.text_link);
        if lr.clicked() {
            action = Some(FriendAction::Tab(FriendsTab::Blocked));
        }
        let x = Rect::from_center_size(pos2(rect.right() - 26.0, rect.center().y), vec2(24.0, 24.0));
        let xr = ui.interact(x, egui::Id::new("blocked_notice_close"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(13.0), if xr.hovered() { t.header_primary } else { t.interactive_normal });
        if xr.on_hover_text(crate::i18n::tr("Dismiss")).clicked() {
            action = Some(FriendAction::DismissNotice);
        }
    });
    action
}

/// What Discord's "Accept friend request?" says (its en-GB strings).
const STRANGER_TITLE: &str = "Accept friend request?";
const STRANGER_BODY: &str = "This may be someone you don\u{2019}t know. You don\u{2019}t share any mutual friends or small mutual servers with them.";

impl RustCord {
    /// Discord's "Accept friend request?" pop-up. Accepting a request from a
    /// stranger (no mutual friends or small mutual servers) is refused with
    /// error 80013 until it is confirmed; Accept sends it again with
    /// `confirm_stranger_request`. Measured on Discord web (2026-11-23): 400 px
    /// wide, 12 px corners, a 20/24 semibold title 24 px in, the 16/20 text
    /// 8 px under it, a 40 px close button 8 px from the corner, and Cancel /
    /// Accept (40 px tall, 8 px apart) sharing the width. Enter accepts; Esc,
    /// ✕ or a click on the dimmed window cancels.
    pub fn stranger_confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(user) = self.stranger_confirm else { return };
        let t = self.theme.clone();
        // The Accept button holds the keyboard focus: Enter presses it (and the
        // message box, which sends on Enter, doesn't have it meanwhile).
        let answer = super::button::Alert::new("stranger_confirm", crate::i18n::tr(STRANGER_TITLE), super::button::Button::primary("Accept")).subtitle(crate::i18n::tr(STRANGER_BODY)).enter_confirms().show(ctx, &t, |_| {});
        let (confirm, cancel) = (answer.confirm, answer.cancel);
        if confirm && crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").as_deref() == Ok("stranger-confirm") {
            self.stranger_confirm = None;
            self.toast(crate::i18n::tr("Accepted (test): nothing sent."), false);
        } else if confirm {
            self.stranger_confirm = None;
            log::info!("friends: accepting {user}'s request (confirmed as a stranger's)");
            self.relationship_busy.insert(user);
            self.show_relationship(user, true);
            self.did_risky(super::lock_window::Risky::FriendRequest);
            self.backend.send(crate::backend::Command::AcceptStranger { user });
        } else if cancel {
            self.stranger_confirm = None;
        }
    }
}
