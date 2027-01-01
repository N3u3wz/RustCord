//! Discord's voice option menus, drawn the way Discord draws them: the user
//! panel's mic / headphone chevrons ("Input Options", "Output Options"), the
//! call view's microphone chevron ("More Microphone Options") and "More
//! Options" (…), and the right-click menu on someone in a DM call (User
//! Volume, local Mute). In a server's voice channel that right-click opens
//! the member menu instead (moderation.rs), which has these rows too.
//!
//! One menu is open at a time (`VoiceUi::menu`). Rows with a chevron open a
//! submenu on hover (devices, input profile); sliders apply while dragged and
//! save when let go.

use super::SizedOffScreen;
use crate::app::{RustCord, SettingsTab};
use crate::style::{icon, icon_font, overlay, rgba, Theme};
use crate::voice_call::InputProfile;
use discord::model::{permissions, Id};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Frame, Margin, Order, Rect, Rounding, Sense, Stroke, Ui};

/// Discord's menu: 222 px wide, 8 px padding.
const MENU_W: f32 = 222.0;
const SUB_W: f32 = 188.0;
const PAD: f32 = 8.0;
/// Discord's red for muted / deafened controls.
pub const MUTED_RED: Color32 = Color32::from_rgb(218, 62, 68);
pub const CHEVRON_UP: &str = "\u{E70E}";
const ADD_PERSON: &str = "\u{E8FA}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceMenuKind {
    /// User panel mic chevron.
    Input,
    /// User panel headphones chevron.
    Output,
    /// Call view mic chevron.
    CallMic,
    /// Call view "More Options" (…).
    CallMore,
    /// Right-click on someone in voice: (user, the voice channel they were
    /// clicked in; a bot can be in a call in each server).
    User(Id, Id),
    /// Right-click on the stream you're watching (its streamer).
    Stream(Id),
    /// Right-click on your own stream, in its tile or on the stage.
    OwnStream,
    /// The channel header's bell: mute the channel, its notification level.
    Notify(Id),
    /// The user panel's Share Your Screen while you are live or watch streams: a
    /// "Stop Watching — name" for each of those, then your own stream's rows.
    ManageStreams,
    /// The same on the call bar's Share Your Screen.
    CallShare,
}

impl VoiceMenuKind {
    /// Menus that belong to the call view's control bar.
    fn in_call_view(self) -> bool {
        matches!(self, VoiceMenuKind::CallMic | VoiceMenuKind::CallMore | VoiceMenuKind::CallShare)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sub {
    InputDevice,
    InputProfile,
    OutputDevice,
    /// "Mute Channel" durations.
    MuteFor,
    /// "Move To" voice channels.
    MoveTo,
    /// Your stream's frame rate and resolution.
    StreamQuality,
    /// Separate output device for watched streams.
    StreamOutputDevice,
}

#[derive(Clone, Copy, Debug)]
pub struct VoiceMenu {
    pub kind: VoiceMenuKind,
    /// The button (group) it hangs from; for `User`, a point-sized rect at the click.
    pub anchor: Rect,
    /// Frame it opened (the opening click doesn't close it).
    pub opened: u64,
    /// The submenu shown, with the top of the row that opened it.
    pub sub: Option<(Sub, f32)>,
}

/// What a click in the menu asks for (applied after drawing).
enum Act {
    PickDevice { input: bool, id: Option<String>, name: Option<String> },
    PickStreamOutput { id: Option<String>, name: Option<String> },
    InputProfile(InputProfile),
    InputVolume(f32, bool),
    OutputVolume(f32, bool),
    ToggleDeafen,
    ListenToMic,
    Sensitivity(f32, bool),
    Settings,
    Invite,
    ShowNonVideo,
    ShowOwnCamera,
    MessagePreviews(Id),
    StreamSettings,
    UserVolume(Id, f32, bool),
    StreamVolume(Id, f32, bool),
    StreamMute(Id),
    StreamAttenuation,
    AttenuationStrength(f32, bool),
    ShareScreen,
    StopStreaming,
    StreamQuality(voice::StreamQuality),
    StreamAudio,
    StreamStatistics,
    StreamFullscreen(Id),
    PopStream(Id),
    /// Stream Zoom and Fit stream to container: (streamer, zoom, cover).
    StreamView(Id, f32, bool),
    WatchStream(Id),
    StopWatching(Id),
    LocalMute(Id),
    SoundboardMute(Id),
    DisableVideo(Id),
    /// "Focus This Person" / "Unfocus This Person".
    Focus(Id),
    MoveTo(Id, Id),
    Ring(Id, Id),
    Profile(Id),
    Mention(Id),
    Message(Id),
    ServerMute(Id, bool),
    ServerDeaf(Id, bool),
    Disconnect(Id),
    CopyId(Id),
    CopyUrl(Id),
    /// Mute a channel for this many seconds (-1: until unmuted), or unmute (None).
    MuteChannel(Id, Option<i64>),
    /// A channel's notification level (3: use the category / server default).
    ChannelNotify(Id, u8),
    Stage(crate::ui::stage::StageAct),
}

/// Your stream's rows in its own menu and in Share Your Screen's: what it shows, its
/// quality and its sound can be changed while it runs.
fn own_stream_rows(ui: &mut Ui, t: &Theme, own: &crate::golive::OwnStream, acts: &mut Vec<Act>, new_sub: &mut Option<(Sub, f32)>, clear_sub: &mut bool) {
    let mut on_quality = false;
    // (Nothing to change until it has started.)
    ui.add_enabled_ui(own.up, |ui| {
        if item_row(ui, t, Some(crate::golive::SCREEN), "Change Windows", false).clicked() {
            acts.push(Act::StreamSettings);
        }
        let r = item_row(ui, t, None, "Stream Quality", false);
        ui.painter().text(pos2(r.rect.right() - 14.0, r.rect.center().y), Align2::CENTER_CENTER, icon::CHEVRON, icon_font(10.0), t.text_muted);
        on_quality = r.hovered() || r.clicked();
        if on_quality {
            *new_sub = Some((Sub::StreamQuality, r.rect.top()));
        }
        if check_row(ui, t, "Share Stream Audio", own.audio).clicked() {
            acts.push(Act::StreamAudio);
        }
    });
    if !on_quality && eframe::pointer_over(ui, ui.min_rect()) {
        *clear_sub = true;
    }
}

fn label_font() -> FontId {
    crate::style::medium(14.0)
}

/// The menu card: floating background, hairline border, Discord's soft shadow.
pub fn menu_frame(t: &Theme) -> Frame {
    Frame::none()
        .fill(t.bg_floating)
        .rounding(8.0)
        .stroke(Stroke::new(1.0_f32, super::ctx_menu_border(t)))
        .shadow(egui::epaint::Shadow { offset: vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(61) })
        .inner_margin(Margin::same(PAD))
}

fn hover_fill() -> Color32 {
    overlay(0.16)
}

/// A row's hover background and text colour.
fn row_bg(ui: &Ui, t: &Theme, row: Rect, hovered: bool) -> Color32 {
    if hovered {
        ui.painter().rect_filled(row, 4.0, hover_fill());
        t.header_primary
    } else {
        t.text_normal
    }
}

/// "Input Device / Default ›": a two-line row that opens a submenu.
fn sub_row(ui: &mut Ui, t: &Theme, label: &str, sub: &str, open: bool) -> egui::Response {
    let (label, sub) = (crate::i18n::tr(label), crate::i18n::tr(sub));
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    super::a11y(&resp, egui::WidgetType::Button, label);
    let fg = row_bg(ui, t, row, resp.hovered() || open);
    if open && !resp.hovered() {
        ui.painter().rect_filled(row, 4.0, hover_fill());
    }
    let clip = ui.painter_at(row.with_max_x(row.right() - 28.0));
    clip.text(pos2(row.left() + 8.0, row.top() + 17.0), Align2::LEFT_CENTER, label, label_font(), if open { t.header_primary } else { fg });
    clip.text(pos2(row.left() + 8.0, row.top() + 35.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), t.text_muted);
    ui.painter().text(pos2(row.right() - 14.0, row.center().y), Align2::CENTER_CENTER, icon::CHEVRON, icon_font(11.0), if open { t.header_primary } else { fg });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A one-line row, with an optional icon on the left (Discord's "⚙ Voice Settings").
fn item_row(ui: &mut Ui, t: &Theme, glyph: Option<&str>, label: &str, danger: bool) -> egui::Response {
    let label = crate::i18n::tr(label);
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let fg = if danger {
        if resp.hovered() {
            ui.painter().rect_filled(row, 4.0, MUTED_RED);
            Color32::WHITE
        } else {
            MUTED_RED
        }
    } else {
        row_bg(ui, t, row, resp.hovered())
    };
    let mut x = row.left() + 8.0;
    if let Some(g) = glyph {
        ui.painter().text(pos2(x + 10.0, row.center().y), Align2::CENTER_CENTER, g, icon_font(17.0), fg);
        x += 28.0;
    }
    ui.painter_at(row).text(pos2(x, row.center().y), Align2::LEFT_CENTER, label, label_font(), fg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A row with Discord's checkbox on the right.
fn check_row(ui: &mut Ui, t: &Theme, label: &str, checked: bool) -> egui::Response {
    let label = crate::i18n::tr(label);
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let fg = row_bg(ui, t, row, resp.hovered());
    ui.painter_at(row.with_max_x(row.right() - 34.0)).text(pos2(row.left() + 8.0, row.center().y), Align2::LEFT_CENTER, label, label_font(), fg);
    let b = Rect::from_center_size(pos2(row.right() - 18.0, row.center().y), vec2(18.0, 18.0));
    if checked {
        ui.painter().rect_filled(b, 4.0, t.accent);
        ui.painter().text(b.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(11.0), Color32::WHITE);
    } else {
        ui.painter().rect_stroke(b.shrink(0.75), 4.0, Stroke::new(1.5_f32, t.interactive_normal));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// [`check_row`] with Discord's subtext under the label (wrapped, muted).
fn check_row_sub(ui: &mut Ui, t: &Theme, label: &str, sub: &str, checked: bool) -> egui::Response {
    let label = crate::i18n::tr(label);
    let width = ui.available_width();
    let mut job = egui::text::LayoutJob::single_section(
        crate::i18n::tr(sub).into(),
        egui::TextFormat { font_id: FontId::proportional(12.0), color: t.text_muted, line_height: Some(16.0), ..Default::default() },
    );
    job.wrap.max_width = width - 8.0 - 34.0;
    let galley = ui.fonts(|f| f.layout_job(job));
    let (row, resp) = ui.allocate_exact_size(vec2(width, 8.0 + 18.0 + 2.0 + galley.size().y + 8.0), Sense::click());
    let fg = row_bg(ui, t, row, resp.hovered());
    ui.painter_at(row.with_max_x(row.right() - 34.0)).text(pos2(row.left() + 8.0, row.top() + 17.0), Align2::LEFT_CENTER, label, label_font(), fg);
    ui.painter().galley(pos2(row.left() + 8.0, row.top() + 28.0), galley, t.text_muted);
    let b = Rect::from_center_size(pos2(row.right() - 18.0, row.center().y), vec2(18.0, 18.0));
    if checked {
        ui.painter().rect_filled(b, 4.0, t.accent);
        ui.painter().text(b.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(11.0), Color32::WHITE);
    } else {
        ui.painter().rect_stroke(b.shrink(0.75), 4.0, Stroke::new(1.5_f32, t.interactive_normal));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A row with Discord's radio on the right.
fn radio_row(ui: &mut Ui, t: &Theme, label: &str, selected: bool) -> egui::Response {
    radio_row_sub(ui, t, label, "", selected)
}

/// A radio row with a second, muted line under the label when `sub` isn't
/// empty (Discord's "Windows Default" over the device it stands for). Its
/// tooltip is the line a long name gets cut from.
fn radio_row_sub(ui: &mut Ui, t: &Theme, label: &str, sub: &str, selected: bool) -> egui::Response {
    let label = crate::i18n::tr(label);
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if sub.is_empty() { 36.0 } else { 52.0 }), Sense::click());
    let fg = row_bg(ui, t, row, resp.hovered());
    let clip = ui.painter_at(row.with_max_x(row.right() - 34.0));
    let color = if selected { t.header_primary } else { fg };
    if sub.is_empty() {
        clip.text(pos2(row.left() + 8.0, row.center().y), Align2::LEFT_CENTER, label, label_font(), color);
    } else {
        clip.text(pos2(row.left() + 8.0, row.top() + 17.0), Align2::LEFT_CENTER, label, label_font(), color);
        clip.text(pos2(row.left() + 8.0, row.top() + 35.0), Align2::LEFT_CENTER, sub, FontId::proportional(12.0), t.text_muted);
    }
    let c = pos2(row.right() - 18.0, row.center().y);
    if selected {
        ui.painter().circle_filled(c, 9.0, t.accent);
        ui.painter().circle_filled(c, 3.5, Color32::WHITE);
    } else {
        ui.painter().circle_stroke(c, 8.25, Stroke::new(1.5_f32, t.interactive_normal));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if sub.is_empty() { label } else { sub })
}

fn separator(ui: &mut Ui, t: &Theme) {
    ui.add_space(8.0);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().shrink2(vec2(4.0, 0.0)).x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
    ui.add_space(9.0);
}

/// "Input Volume": label over Discord's slider (4 px bar, blurple fill, white
/// 16 px grabber, the value in a bubble while hovered). Returns (changed, let go).
pub fn slider_row(ui: &mut Ui, t: &Theme, id: egui::Id, label: &str, value: &mut f32, max: f32) -> (bool, bool) {
    let label = crate::i18n::tr(label);
    slider_row_fmt(ui, t, id, label, value, max, |v| format!("{v:.0}%"))
}

/// [`slider_row`] with its own text for the bubble (decibels, say).
pub fn slider_row_fmt(ui: &mut Ui, t: &Theme, id: egui::Id, label: &str, value: &mut f32, max: f32, text: impl Fn(f32) -> String) -> (bool, bool) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    ui.painter().text(pos2(row.left() + 8.0, row.top() + 17.0), Align2::LEFT_CENTER, crate::i18n::tr(label), label_font(), t.text_normal);
    let track = Rect::from_min_max(pos2(row.left() + 8.0, row.top() + 30.0), pos2(row.right() - 8.0, row.top() + 54.0));
    paint_slider_fmt(ui, t, id, track, value, max, text)
}

/// The slider itself in `track` (24 px tall).
pub fn paint_slider(ui: &mut Ui, t: &Theme, id: egui::Id, track: Rect, value: &mut f32, max: f32) -> (bool, bool) {
    paint_slider_fmt(ui, t, id, track, value, max, |v| format!("{v:.0}%"))
}

pub fn paint_slider_fmt(ui: &mut Ui, t: &Theme, id: egui::Id, track: Rect, value: &mut f32, max: f32, text: impl Fn(f32) -> String) -> (bool, bool) {
    paint_slider_bar(ui, id, track, value, max, text, |p, bar, x| {
        // (Discord's --slider-track-background, within a few shades.)
        p.rect_filled(bar, 2.0, t.interactive_muted);
        p.rect_filled(bar.with_max_x(x), 2.0, t.accent);
    })
}

/// The quietest level the input sensitivity and its meters go to, in dBFS (Discord's).
pub const QUIETEST_DB: f32 = -100.0;

/// The input sensitivity (dBFS) on a slider that shows the microphone's `level` in its bar,
/// like Discord's: yellow is not sent, green is, bright up to the level right now.
pub fn paint_sensitivity(ui: &mut Ui, id: egui::Id, track: Rect, db: &mut f32, level: f32) -> (bool, bool) {
    let mut v = db.clamp(QUIETEST_DB, 0.0) - QUIETEST_DB;
    let done = paint_slider_bar(ui, id, track, &mut v, -QUIETEST_DB, |v| format!("{:.0} dB", v + QUIETEST_DB), |p, bar, x| {
        let bar = bar.expand2(vec2(0.0, 2.0));
        let travel = bar.shrink2(vec2(5.0, 0.0));
        let lit = travel.left() + ((level - QUIETEST_DB) / -QUIETEST_DB).clamp(0.0, 1.0) * travel.width();
        for (part, color) in [(bar.with_max_x(x), SENS_DROPPED), (bar.with_min_x(x), crate::voice_call::VOICE_GREEN)] {
            p.rect_filled(part, 4.0, color.gamma_multiply(0.35));
            if level > QUIETEST_DB && lit > part.left() {
                p.rect_filled(part.with_max_x(lit.min(part.right())), 4.0, color);
            }
        }
    });
    if done.0 {
        *db = v + QUIETEST_DB;
    }
    done
}

/// The part of the sensitivity slider that isn't sent (Discord's yellow).
const SENS_DROPPED: Color32 = Color32::from_rgb(0xf0, 0xb2, 0x32);

fn paint_slider_bar(ui: &mut Ui, id: egui::Id, track: Rect, value: &mut f32, max: f32, text: impl Fn(f32) -> String, paint: impl FnOnce(&egui::Painter, Rect, f32)) -> (bool, bool) {
    let resp = ui.interact(track, id, Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    // The grabber travels 5 px short of each end, like Discord's.
    let travel = track.shrink2(vec2(5.0, 0.0));
    let mut changed = false;
    if resp.is_pointer_button_down_on() || resp.clicked() {
        if let Some(p) = ui.ctx().pointer_interact_pos() {
            let v = (((p.x - travel.left()) / travel.width()).clamp(0.0, 1.0) * max).round();
            if (v - *value).abs() > f32::EPSILON {
                *value = v;
                changed = true;
            }
        }
    }
    if let Some(v) = super::slider_keys::moved(ui, &resp, *value, max) {
        *value = v;
        changed = true;
    }
    let frac = (*value / max).clamp(0.0, 1.0);
    let bar = Rect::from_center_size(track.center(), vec2(track.width(), 4.0));
    let x = travel.left() + frac * travel.width();
    let p = ui.painter();
    paint(p, bar, x);
    let knob = pos2(x, track.center().y);
    p.circle_filled(knob + vec2(0.0, 1.0), 8.5, Color32::from_black_alpha(70));
    p.circle_filled(knob, 8.0, Color32::WHITE);
    if resp.hovered() || resp.dragged() || super::slider_keys::held(&resp) {
        // The value in a dark bubble over the grabber.
        let tip = ui.ctx().layer_painter(egui::LayerId::new(Order::Tooltip, id.with("tip")));
        let g = tip.layout_no_wrap(text(*value), label_font(), Color32::WHITE);
        let bubble = Rect::from_center_size(pos2(knob.x, track.top() - 14.0), g.size() + vec2(16.0, 10.0));
        tip.rect_filled(bubble, 6.0, Color32::from_rgb(0x11, 0x12, 0x14));
        tip.galley(bubble.center() - g.size() / 2.0, g, Color32::WHITE);
    }
    (changed, super::slider_keys::let_go(&resp))
}

/// "Input Level": Discord's tick meter, green up to the microphone level.
/// Ticks below the input sensitivity are dimmer: that part is not sent.
fn level_row(ui: &mut Ui, t: &Theme, level_db: f32, threshold_db: f32) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    ui.painter().text(pos2(row.left() + 8.0, row.top() + 17.0), Align2::LEFT_CENTER, crate::i18n::tr("Input Level"), label_font(), t.text_normal);
    let meter = Rect::from_min_max(pos2(row.left() + 8.0, row.top() + 34.0), pos2(row.right() - 8.0, row.top() + 50.0));
    if level_db > QUIETEST_DB {
        ui.painter().text(pos2(row.right() - 8.0, row.top() + 17.0), Align2::RIGHT_CENTER, format!("{level_db:.0} dB"), label_font(), t.text_muted);
    }
    // -100 dBFS (silence) to 0 (full scale).
    let norm = |db: f32| ((db - QUIETEST_DB) / -QUIETEST_DB).clamp(0.0, 1.0);
    let frac = norm(level_db);
    let ticks = ((meter.width() + 2.0) / 4.0).floor() as usize;
    let lit = (frac * ticks as f32).round() as usize;
    let sent = (norm(threshold_db) * ticks as f32).round() as usize;
    for i in 0..ticks {
        let x = meter.left() + i as f32 * 4.0;
        let r = Rect::from_min_size(pos2(x, meter.top()), vec2(2.0, meter.height()));
        let c = if i >= lit {
            overlay(0.28)
        } else if i < sent {
            crate::voice_call::VOICE_GREEN.gamma_multiply(0.45)
        } else {
            crate::voice_call::VOICE_GREEN
        };
        ui.painter().rect_filled(r, 1.0, c);
    }
}

impl RustCord {
    /// Open `kind` (or close it if it's the one open): the chevrons call this.
    pub fn toggle_voice_menu(&mut self, kind: VoiceMenuKind, anchor: Rect) {
        // Someone in a server's voice channel: the member menu, which has the
        // voice rows too (volume, mute, server mute…) plus roles and moderation.
        if let VoiceMenuKind::User(uid, channel) = kind {
            let user = if Some(uid) == self.store.me_id() { self.store.me.clone() } else { self.store.users.get(&uid).cloned() };
            if let (Some(g), Some(user)) = (self.voice_guild(channel), user) {
                return self.open_member_menu(g, user, anchor.min);
            }
        }
        let frame = self.ctx.cumulative_pass_nr();
        self.voice_ui.menu = match self.voice_ui.menu {
            Some(m) if m.kind == kind => None,
            _ => Some(VoiceMenu { kind, anchor, opened: frame, sub: None }),
        };
    }

    pub fn voice_menu_open(&self, kind: VoiceMenuKind) -> bool {
        self.voice_ui.menu.is_some_and(|m| m.kind == kind)
    }

    /// Keep an open menu attached to its button (layouts move).
    pub fn voice_menu_anchor(&mut self, kind: VoiceMenuKind, anchor: Rect) {
        if let Some(m) = self.voice_ui.menu.as_mut().filter(|m| m.kind == kind) {
            m.anchor = anchor;
        }
    }

    /// The server of a voice channel (None for a DM or group call).
    fn voice_guild(&self, channel: Id) -> Option<Id> {
        self.store.channels.get(&channel).and_then(|c| c.guild_id)
    }

    /// Draw the open voice menu (every frame, after the panels that anchor it).
    pub fn voice_menu_ui(&mut self, ctx: &egui::Context) {
        match self.api_take("voice-mod") {
            Some(Err(e)) => self.toast(crate::i18n::trf("Couldn't do that: {e}", &[("e", &e)]), true),
            Some(Ok(_)) | None => {}
        }
        let Some(menu) = self.voice_ui.menu else { return };
        let frame = ctx.cumulative_pass_nr();
        // A stream's menu goes with the stream.
        if matches!(menu.kind, VoiceMenuKind::Stream(streamer) if self.watched_stream_volume(streamer).is_none())
            || (menu.kind == VoiceMenuKind::OwnStream && self.go_live.is_none())
            || (matches!(menu.kind, VoiceMenuKind::ManageStreams | VoiceMenuKind::CallShare) && !self.offers_stream_menu())
        {
            self.voice_ui.menu = None;
            return;
        }
        // The call bar's menus go with the call view.
        if menu.kind.in_call_view() && (self.voice_ui.menu_drawn + 1 < frame || self.voice.is_none()) {
            self.voice_ui.menu = None;
            return;
        }
        let t = self.theme.clone();
        let kind = menu.kind;
        let needs_devices = matches!(kind, VoiceMenuKind::Input | VoiceMenuKind::Output | VoiceMenuKind::CallMic);
        if needs_devices {
            self.voice_ui.want_devices(ctx);
        }
        let in_call = self.voice.as_ref().is_some_and(|v| v.connected);
        let level = if in_call && !self.mic_off() { voice::call_input_level_db() } else { -100.0 };
        if in_call && matches!(kind, VoiceMenuKind::Input | VoiceMenuKind::CallMic) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let in_sub = self.voice_ui.device_subtitle(true);
        let out_sub = self.voice_ui.device_subtitle(false);
        let input_profile = self.voice_ui.prefs.input_profile();
        let listen = self.voice_ui.prefs.listen_to_mic;
        let sens = self.voice_ui.prefs.input_sensitivity.clamp(QUIETEST_DB, 0.0);
        let (manual_sens, meter_mark) = (self.voice_ui.prefs.manual_sensitivity(), self.voice_ui.prefs.meter_mark());
        let mut in_vol = self.voice_ui.prefs.input_volume;
        let mut out_vol = self.voice_ui.prefs.output_volume;
        let deaf = self.self_deaf;
        let show_non_video = self.voice_ui.prefs.show_non_video;
        let can_change_stream = self.can_change_stream();
        let call_channel = self.voice.as_ref().map(|v| v.channel);
        let can_invite = call_channel
            .and_then(|c| self.store.channels.get(&c))
            .and_then(|c| c.guild_id)
            .is_some_and(|g| self.store.has_perm(g, permissions::CREATE_INSTANT_INVITE));
        // Someone in voice: what you may do to them.
        let me = self.store.me_id();
        let (user_ctx, mod_perms) = match kind {
            VoiceMenuKind::User(uid, channel) => {
                let gid = self.voice_guild(channel);
                let perm = |p: u64| gid.is_some_and(|g| self.store.has_perm(g, p));
                let flags = self.store.voice_flags_in(channel, uid);
                (
                    Some((uid, Some(uid) == me, self.voice_ui.user_volume(uid), self.voice_ui.locally_muted(uid), flags)),
                    (perm(permissions::MUTE_MEMBERS), perm(permissions::DEAFEN_MEMBERS), perm(permissions::MOVE_MEMBERS)),
                )
            }
            _ => (None, (false, false, false)),
        };
        // A Stage's own rows (Speak on Stage, Invite to Speak, Move to Audience…).
        let stage_rows = match kind {
            VoiceMenuKind::User(uid, channel) => self.stage_user_items(uid, channel),
            _ => Vec::new(),
        };
        let (soundboard_mute, video_disabled) = match kind {
            VoiceMenuKind::User(uid, _) => (self.voice_ui.soundboard_muted(uid), self.voice_ui.video_disabled(uid)),
            _ => (false, false),
        };
        // "Disable Video" is for someone in the call with you.
        let with_you = matches!(kind, VoiceMenuKind::User(uid, channel) if in_call && call_channel == Some(channel) && self.store.voice.get(&channel).is_some_and(|users| users.contains(&uid)));
        // "Focus This Person" (or "Unfocus"): someone in your call (you too)
        // while anyone in it has their camera on, as in Discord.
        let focus = match kind {
            VoiceMenuKind::User(uid, channel) if in_call && call_channel == Some(channel) && self.store.voice.get(&channel).is_some_and(|users| users.contains(&uid)) && self.call_has_camera(channel) => Some(self.camera.focused == Some(uid)),
            _ => None,
        };
        let move_rows: Vec<(Id, String)> = match kind {
            VoiceMenuKind::User(_, channel) => crate::ui::moderation::move_targets(&self.store, channel).into_iter().map(|c| (c, self.store.channel_name(c))).collect(),
            _ => Vec::new(),
        };
        let stream_volume = match kind {
            VoiceMenuKind::User(uid, _) | VoiceMenuKind::Stream(uid) => self.watched_stream_volume(uid),
            _ => None,
        };
        let fullscreen = matches!(kind, VoiceMenuKind::Stream(s) if self.watch_is_fullscreen(s));
        let view = match kind {
            VoiceMenuKind::Stream(s) => self.watch_view(s),
            _ => None,
        };
        let stream_muted = matches!(kind, VoiceMenuKind::Stream(s) if self.watch_muted(s));
        let (attenuate, mut strength) = (self.voice_ui.prefs.stream_attenuation, self.voice_ui.prefs.stream_attenuation_strength);
        let own_camera_shown = self.store.me_id().is_some_and(|me| !self.voice_ui.video_disabled(me));
        // "Show New Message Previews" is for a server voice channel's own chat.
        let previews = call_channel
            .filter(|c| self.store.channels.get(c).is_some_and(|ch| ch.guild_id.is_some() && discord::model::channel_kind::is_voice(ch.kind)))
            .map(|c| (c, !self.voice_ui.prefs.message_previews_off.contains(&c.0)));
        // Your Share Your Screen's menu: the streams you watch, by name.
        let manage_rows: Vec<(Id, String)> = match kind {
            VoiceMenuKind::ManageStreams | VoiceMenuKind::CallShare => self.stop_watching_rows(),
            _ => Vec::new(),
        };
        let statistics = self.voice_ui.prefs.stream_statistics;
        let own_stream = self.own_stream().filter(|_| matches!(kind, VoiceMenuKind::OwnStream | VoiceMenuKind::ManageStreams | VoiceMenuKind::CallShare));

        let (pivot, pos) = match kind {
            VoiceMenuKind::Input | VoiceMenuKind::Output => (Align2::LEFT_BOTTOM, pos2(menu.anchor.left(), menu.anchor.top() - 4.0)),
            VoiceMenuKind::CallMic => (Align2::CENTER_BOTTOM, pos2(menu.anchor.center().x, menu.anchor.top() - 8.0)),
            VoiceMenuKind::CallMore => (Align2::RIGHT_BOTTOM, pos2(menu.anchor.right(), menu.anchor.top() - 8.0)),
            VoiceMenuKind::User(..) | VoiceMenuKind::Stream(_) | VoiceMenuKind::OwnStream => (Align2::LEFT_TOP, menu.anchor.min),
            VoiceMenuKind::Notify(_) => (Align2::RIGHT_TOP, pos2(menu.anchor.right(), menu.anchor.bottom() + 8.0)),
            VoiceMenuKind::ManageStreams | VoiceMenuKind::CallShare => (Align2::CENTER_BOTTOM, pos2(menu.anchor.center().x, menu.anchor.top() - 8.0)),
        };
        let notify_state = match kind {
            VoiceMenuKind::Notify(ch) => {
                let level = if self.is_thread(ch) { self.thread_level(ch) } else { self.store.channel_notify.get(&ch).copied().unwrap_or(3) };
                let muted = self.store.muted_itself(ch);
                Some((ch, muted, level))
            }
            _ => None,
        };
        let mut acts: Vec<Act> = Vec::new();
        let mut new_sub: Option<(Sub, f32)> = None;
        let mut clear_sub = false;
        let open_sub = menu.sub.map(|(s, _)| s);
        // One area per kind of menu, each placed by its own size: sharing one,
        // a menu would open placed by the size of the last kind shown.
        let area = egui::Area::new(egui::Id::new(("voice_menu", std::mem::discriminant(&kind))))
            // Above the full-screen stream too.
            .order(if matches!(kind, VoiceMenuKind::Stream(_)) { Order::Tooltip } else { Order::Foreground })
            .pivot(pivot)
            .fixed_pos(pos)
            .constrain_to(ctx.screen_rect().shrink(8.0))
            .sized_off_screen(ctx)
            .show(ctx, |ui| {
                super::scroll::menu(ui, menu_frame(&t), |ui| {
                    // Discord's "More Options" is a little wider (its labels are long).
                    let width = if kind == VoiceMenuKind::CallMore { 256.0 } else { MENU_W };
                    ui.set_width(width - 2.0 * PAD);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let mut sub = |ui: &mut Ui, which: Sub, label: &str, subtitle: &str| {
                        let r = sub_row(ui, &t, label, subtitle, open_sub == Some(which));
                        if r.hovered() || r.clicked() {
                            new_sub = Some((which, r.rect.top()));
                        }
                    };
                    let profile = crate::i18n::tr(match input_profile {
                        Some(InputProfile::Custom) => "Custom",
                        Some(InputProfile::VoiceIsolation) => "Voice Isolation",
                        Some(InputProfile::Studio) => "Studio",
                        None => "Noise Suppression off",
                    });
                    match kind {
                        VoiceMenuKind::Input | VoiceMenuKind::CallMic => {
                            sub(ui, Sub::InputDevice, "Input Device", &in_sub);
                            sub(ui, Sub::InputProfile, "Input Profile", profile);
                            if kind == VoiceMenuKind::CallMic {
                                sub(ui, Sub::OutputDevice, "Output Device", &out_sub);
                            }
                        }
                        VoiceMenuKind::Output => {
                            sub(ui, Sub::OutputDevice, "Output Device", &out_sub);
                            let stream_out_sub = self.voice_ui.stream_device_label(false);
                            sub(ui, Sub::StreamOutputDevice, "Stream Output Device", &stream_out_sub);
                        }
                        VoiceMenuKind::Notify(_) => {
                            if let Some((ch, muted, _)) = notify_state {
                                if muted {
                                    let label = if self.is_post(ch) { "Unmute Post" } else if self.is_thread(ch) { "Unmute Thread" } else { "Unmute Channel" };
                                    let r = item_row(ui, &t, None, label, false);
                                    if r.hovered() {
                                        clear_sub = true;
                                    }
                                    if r.clicked() {
                                        acts.push(Act::MuteChannel(ch, None));
                                    }
                                } else {
                                    let label = if self.is_post(ch) { "Mute Post" } else if self.is_thread(ch) { "Mute Thread" } else { "Mute Channel" };
                                    sub(ui, Sub::MuteFor, label, "Stop notifications and unreads");
                                }
                            }
                        }
                        _ => {}
                    }
                    match kind {
                        VoiceMenuKind::Input | VoiceMenuKind::Output | VoiceMenuKind::CallMic => {
                            separator(ui, &t);
                            let top = ui.cursor().top();
                            if kind != VoiceMenuKind::Output {
                                let (changed, done) = slider_row(ui, &t, egui::Id::new("vm_in_vol"), "Input Volume", &mut in_vol, 100.0);
                                if changed || done {
                                    acts.push(Act::InputVolume(in_vol, done));
                                }
                                if in_call {
                                    level_row(ui, &t, level, meter_mark);
                                }
                                // Same scale as the meter above: -100 dB at the left, 0 at the
                                // right. (Hidden while automatic sensitivity decides, and with an open microphone.)
                                if manual_sens {
                                    let mut v = sens - QUIETEST_DB;
                                    let (changed, done) =
                                        slider_row_fmt(ui, &t, egui::Id::new("vm_in_sens"), "Input Sensitivity", &mut v, -QUIETEST_DB, |v| format!("{:.0} dB", v + QUIETEST_DB));
                                    if changed || done {
                                        acts.push(Act::Sensitivity(v + QUIETEST_DB, done));
                                    }
                                }
                            }
                            if kind != VoiceMenuKind::Input {
                                let (changed, done) = slider_row(ui, &t, egui::Id::new("vm_out_vol"), "Output Volume", &mut out_vol, 200.0);
                                if changed || done {
                                    acts.push(Act::OutputVolume(out_vol, done));
                                }
                            }
                            let sliders = Rect::from_min_max(pos2(ui.max_rect().left(), top), pos2(ui.max_rect().right(), ui.cursor().top()));
                            if eframe::pointer_over(ui, sliders) {
                                clear_sub = true;
                            }
                            separator(ui, &t);
                            if kind == VoiceMenuKind::CallMic {
                                let r = check_row(ui, &t, "Deafen", deaf);
                                if r.hovered() {
                                    clear_sub = true;
                                }
                                if r.clicked() {
                                    acts.push(Act::ToggleDeafen);
                                }
                            }
                            if kind != VoiceMenuKind::Output {
                                let r = check_row(ui, &t, "Listen to Microphone", listen)
                                    .on_hover_text(crate::i18n::tr("Hear your own microphone while you're in a call."));
                                if r.hovered() {
                                    clear_sub = true;
                                }
                                if r.clicked() {
                                    acts.push(Act::ListenToMic);
                                }
                            }
                            let r = item_row(ui, &t, Some(icon::SETTINGS), "Voice Settings", false);
                            if r.hovered() {
                                    clear_sub = true;
                                }
                            if r.clicked() {
                                acts.push(Act::Settings);
                            }
                        }
                        VoiceMenuKind::CallMore => {
                            if can_invite {
                                if item_row(ui, &t, Some(ADD_PERSON), "Invite to Voice", false).clicked() {
                                    acts.push(Act::Invite);
                                }
                                separator(ui, &t);
                            }
                            if can_change_stream && item_row(ui, &t, Some(crate::golive::SCREEN), "Stream Settings", false).clicked() {
                                acts.push(Act::StreamSettings);
                            }
                            if check_row(ui, &t, "Show My Own Camera", own_camera_shown).clicked() {
                                acts.push(Act::ShowOwnCamera);
                            }
                            if check_row(ui, &t, "Show Non-Video Participants", show_non_video).clicked() {
                                acts.push(Act::ShowNonVideo);
                            }
                            if let Some((channel, on)) = previews {
                                if check_row(ui, &t, "Show New Message Previews", on).clicked() {
                                    acts.push(Act::MessagePreviews(channel));
                                }
                            }
                            separator(ui, &t);
                            if item_row(ui, &t, Some(icon::SETTINGS), "Voice & Video Settings", false).clicked() {
                                acts.push(Act::Settings);
                            }
                        }
                        VoiceMenuKind::Stream(streamer) => {
                            // Discord's order: Stop Watching and Mute; Stream Volume; Stream
                            // Attenuation (its strength while on); Full Screen.
                            if item_row(ui, &t, None, "Stop Watching", false).clicked() {
                                acts.push(Act::StopWatching(streamer));
                            }
                            if check_row(ui, &t, "Show stream statistics", statistics).clicked() {
                                acts.push(Act::StreamStatistics);
                            }
                            if item_row(ui, &t, None, "Pop Out Stream", false).clicked() {
                                acts.push(Act::PopStream(streamer));
                            }
                            if check_row(ui, &t, "Mute", stream_muted).clicked() {
                                acts.push(Act::StreamMute(streamer));
                            }
                            separator(ui, &t);
                            let mut v = stream_volume.unwrap_or(100.0);
                            let (changed, done) = slider_row(ui, &t, egui::Id::new(("vm_stream_vol", streamer.0)), "Stream Volume", &mut v, f32::from(voice::volume_limit()));
                            if changed || done {
                                acts.push(Act::StreamVolume(streamer, v, done));
                            }
                            separator(ui, &t);
                            if check_row_sub(ui, &t, "Stream Attenuation", "Automatically reduce stream volume when people are talking.", attenuate).clicked() {
                                acts.push(Act::StreamAttenuation);
                            }
                            if attenuate {
                                let (changed, done) = slider_row(ui, &t, egui::Id::new("vm_stream_attenuation"), "Stream Attenuation Strength", &mut strength, 100.0);
                                if changed || done {
                                    acts.push(Act::AttenuationStrength(strength, done));
                                }
                            }
                            separator(ui, &t);
                            let stream_out_sub = self.voice_ui.stream_device_label(false);
                            sub(ui, Sub::StreamOutputDevice, "Stream Output Device", &stream_out_sub);
                            separator(ui, &t);
                            if item_row(ui, &t, None, if fullscreen { "Exit Full Screen" } else { "Full Screen" }, false).clicked() {
                                acts.push(Act::StreamFullscreen(streamer));
                            }
                            // Discord's Stream Zoom (100-300 %) and Fit stream to container.
                            if let Some((zoom, cover)) = view {
                                separator(ui, &t);
                                let mut v = (zoom - 1.0) * 100.0;
                                let (changed, _) = slider_row_fmt(ui, &t, egui::Id::new(("vm_stream_zoom", streamer.0)), "Stream Zoom", &mut v, 200.0, |v| format!("{:.0}%", v + 100.0));
                                if changed {
                                    acts.push(Act::StreamView(streamer, 1.0 + v / 100.0, cover));
                                }
                                if check_row(ui, &t, "Fit stream to container", cover).clicked() {
                                    acts.push(Act::StreamView(streamer, zoom, !cover));
                                }
                            }
                        }
                        VoiceMenuKind::OwnStream => {
                            let Some(own) = &own_stream else { return };
                            if item_row(ui, &t, Some(crate::golive::SCREEN), "Stop Streaming", true).clicked() {
                                acts.push(Act::StopStreaming);
                            }
                            if check_row(ui, &t, "Show stream statistics", statistics).clicked() {
                                acts.push(Act::StreamStatistics);
                            }
                            if let Some(uid) = me {
                                if item_row(ui, &t, None, "Pop Out Stream", false).clicked() {
                                    acts.push(Act::PopStream(uid));
                                }
                            }
                            own_stream_rows(ui, &t, own, &mut acts, &mut new_sub, &mut clear_sub);
                        }
                        VoiceMenuKind::ManageStreams | VoiceMenuKind::CallShare => {
                            for (streamer, name) in &manage_rows {
                                let label = crate::i18n::trf("Stop Watching — {username}", &[("username", name)]);
                                if item_row(ui, &t, Some(crate::golive::SCREEN), &label, false).clicked() {
                                    acts.push(Act::StopWatching(*streamer));
                                }
                            }
                            if !manage_rows.is_empty() {
                                separator(ui, &t);
                            }
                            match &own_stream {
                                Some(own) => {
                                    own_stream_rows(ui, &t, own, &mut acts, &mut new_sub, &mut clear_sub);
                                    separator(ui, &t);
                                    if item_row(ui, &t, Some(crate::golive::SCREEN), "Stop Streaming", true).clicked() {
                                        acts.push(Act::StopStreaming);
                                    }
                                }
                                None => {
                                    if item_row(ui, &t, Some(crate::golive::SCREEN), "Share Your Screen", false).clicked() {
                                        acts.push(Act::ShareScreen);
                                    }
                                }
                            }
                        }
                        VoiceMenuKind::Notify(_) => {
                            let Some((ch, _, level)) = notify_state else { return };
                            separator(ui, &t);
                            for (n, label) in [(3u8, "Use Category Default"), (0, "All Messages"), (1, "Only @mentions"), (2, "Nothing")] {
                                if n == 3 && self.is_thread(ch) {
                                    continue;
                                }
                                let r = radio_row(ui, &t, label, level == n);
                                if r.hovered() {
                                    clear_sub = true;
                                }
                                if r.clicked() && level != n {
                                    acts.push(Act::ChannelNotify(ch, n));
                                }
                            }
                        }
                        VoiceMenuKind::User(..) => {
                            let Some((uid, is_me, vol, local_mute, flags)) = user_ctx else { return };
                            if item_row(ui, &t, None, "Profile", false).clicked() {
                                acts.push(Act::Profile(uid));
                            }
                            if item_row(ui, &t, None, "Mention", false).clicked() {
                                acts.push(Act::Mention(uid));
                            }
                            if let Some((channel, label)) = self.ring_action(uid).filter(|(c, _)| kind == VoiceMenuKind::User(uid, *c)) {
                                if item_row(ui, &t, None, label, false).clicked() {
                                    acts.push(Act::Ring(channel, uid));
                                }
                            }
                            if !is_me && item_row(ui, &t, None, "Message", false).clicked() {
                                acts.push(Act::Message(uid));
                            }
                            if !is_me {
                                if flags.streaming {
                                    let watching_them = self.watching.iter().any(|w| w.streamer == uid);
                                    let label = if watching_them { "Stop Watching" } else { "Watch Stream" };
                                    if item_row(ui, &t, Some(crate::golive::SCREEN), label, false).clicked() {
                                        acts.push(if watching_them { Act::StopWatching(uid) } else { Act::WatchStream(uid) });
                                    }
                                }
                                separator(ui, &t);
                                let mut v = vol;
                                let (changed, done) = slider_row(ui, &t, egui::Id::new(("vm_user_vol", uid.0)), "User Volume", &mut v, f32::from(voice::volume_limit()));
                                if changed || done {
                                    acts.push(Act::UserVolume(uid, v, done));
                                }
                                if let Some(mut v) = stream_volume {
                                    let (changed, done) = slider_row(ui, &t, egui::Id::new(("vm_stream_vol", uid.0)), "Stream Volume", &mut v, f32::from(voice::volume_limit()));
                                    if changed || done {
                                        acts.push(Act::StreamVolume(uid, v, done));
                                    }
                                }
                                if check_row(ui, &t, "Mute", local_mute).clicked() {
                                    acts.push(Act::LocalMute(uid));
                                }
                                if check_row(ui, &t, "Mute Soundboard", soundboard_mute).clicked() {
                                    acts.push(Act::SoundboardMute(uid));
                                }
                                if with_you && check_row(ui, &t, "Disable Video", video_disabled).clicked() {
                                    acts.push(Act::DisableVideo(uid));
                                }
                                if let Some(focused) = focus {
                                    if item_row(ui, &t, None, if focused { "Unfocus This Person" } else { "Focus This Person" }, false).clicked() {
                                        acts.push(Act::Focus(uid));
                                    }
                                }
                            } else {
                                separator(ui, &t);
                                if can_change_stream && item_row(ui, &t, Some(crate::golive::SCREEN), "Stream Settings", false).clicked() {
                                    acts.push(Act::StreamSettings);
                                }
                                if check_row(ui, &t, "Deafen", deaf).clicked() {
                                    acts.push(Act::ToggleDeafen);
                                }
                                if let Some(focused) = focus {
                                    if item_row(ui, &t, None, if focused { "Unfocus This Person" } else { "Focus This Person" }, false).clicked() {
                                        acts.push(Act::Focus(uid));
                                    }
                                }
                            }
                            if !stage_rows.is_empty() {
                                separator(ui, &t);
                                for (label, act) in &stage_rows {
                                    if item_row(ui, &t, None, label, false).clicked() {
                                        acts.push(Act::Stage(*act));
                                    }
                                }
                            }
                            let (can_mute, can_deafen, can_move) = mod_perms;
                            if can_mute || can_deafen || can_move || is_me {
                                separator(ui, &t);
                            }
                            if can_mute && check_row(ui, &t, "Server Mute", flags.server_mute).clicked() {
                                acts.push(Act::ServerMute(uid, !flags.server_mute));
                            }
                            if can_deafen && check_row(ui, &t, "Server Deafen", flags.server_deaf).clicked() {
                                acts.push(Act::ServerDeaf(uid, !flags.server_deaf));
                            }
                            let mut on_move_to = false;
                            if !move_rows.is_empty() {
                                let r = item_row(ui, &t, None, "Move To", false);
                                ui.painter().text(pos2(r.rect.right() - 14.0, r.rect.center().y), Align2::CENTER_CENTER, icon::CHEVRON, icon_font(10.0), t.text_muted);
                                on_move_to = r.hovered() || r.clicked();
                                if on_move_to {
                                    new_sub = Some((Sub::MoveTo, r.rect.top()));
                                }
                            }
                            if (can_move || is_me) && item_row(ui, &t, None, "Disconnect", true).clicked() {
                                acts.push(Act::Disconnect(uid));
                            }
                            separator(ui, &t);
                            if item_row(ui, &t, Some(icon::ID), "Copy User ID", false).clicked() {
                                acts.push(Act::CopyId(uid));
                            }
                            if self.rencord.enabled(rencord::plugins::copy_user_urls::ID).is_some() && item_row(ui, &t, Some(icon::LINK), "Copy User URL", false).clicked() {
                                acts.push(Act::CopyUrl(uid));
                            }
                            if !on_move_to && eframe::pointer_over(ui, ui.min_rect()) {
                                clear_sub = true;
                            }
                        }
                    }
                });
            });
        let main_rect = area.response.rect;

        // The submenu, to the right of its row (left if there's no room).
        let mut sub_state = menu.sub;
        if let Some(s) = new_sub {
            sub_state = Some(s);
        } else if clear_sub {
            sub_state = None;
        }
        let mut sub_rect = None;
        if let Some((which, row_top)) = sub_state {
            let screen = ctx.screen_rect();
            let right = main_rect.right() - 5.0 + 300.0 <= screen.right();
            let (pivot, at) = if right { (Align2::LEFT_TOP, pos2(main_rect.right() - 5.0, row_top - PAD - 1.0)) } else { (Align2::RIGHT_TOP, pos2(main_rect.left() + 5.0, row_top - PAD - 1.0)) };
            let choices = match which {
                Sub::InputDevice => Some(self.voice_ui.device_choices(true)),
                Sub::OutputDevice => Some(self.voice_ui.device_choices(false)),
                Sub::StreamOutputDevice => Some(self.voice_ui.stream_device_choices(false)),
                Sub::InputProfile | Sub::MuteFor | Sub::MoveTo | Sub::StreamQuality => None,
            };
            let loading = self.voice_ui.devices.is_none();
            // The default device's row as Discord's: "Windows Default" over the device's name.
            let default_sub = self.voice_ui.default_device_name(which == Sub::InputDevice).unwrap_or("");
            let default_label = crate::voice_call::system_default_name();
            // Wide enough for the longest device name (Discord's grows too).
            let text_width = |text: &str, font: FontId| ctx.fonts(|f| f.layout_no_wrap(text.to_owned(), font, Color32::WHITE).size().x);
            let widest = choices
                .iter()
                .flatten()
                .map(|c| if c.id.is_none() { text_width(default_label, label_font()).max(text_width(default_sub, FontId::proportional(12.0))) } else { text_width(&c.label, label_font()) })
                .fold(0.0_f32, f32::max);
            let sub_w = (widest + 8.0 + 34.0 + 2.0 * PAD + 4.0).clamp(SUB_W, 420.0);
            let sub_area = egui::Area::new(egui::Id::new("voice_submenu")).order(Order::Tooltip).pivot(pivot).fixed_pos(at).constrain(true).show(ctx, |ui| {
                menu_frame(&t).show(ui, |ui| {
                    ui.set_width(sub_w - 2.0 * PAD);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    match &choices {
                        Some(list) => {
                            for c in list {
                                let row = if which == Sub::StreamOutputDevice {
                                    radio_row(ui, &t, &c.label, c.selected)
                                } else if c.id.is_none() {
                                    radio_row_sub(ui, &t, default_label, default_sub, c.selected)
                                } else {
                                    radio_row(ui, &t, &c.label, c.selected)
                                };
                                if row.clicked() {
                                    if which == Sub::StreamOutputDevice {
                                        acts.push(Act::PickStreamOutput { id: c.id.clone(), name: c.name.clone() });
                                    } else {
                                        acts.push(Act::PickDevice { input: which == Sub::InputDevice, id: c.id.clone(), name: c.name.clone() });
                                    }
                                }
                            }
                            if loading {
                                ui.label(egui::RichText::new(crate::i18n::tr("  Looking for devices…")).size(13.0).color(t.text_muted));
                            }
                        }
                        None if which == Sub::MuteFor => {
                            let ch = notify_state.map(|(c, _, _)| c);
                            for (secs, label) in super::guild_menu::MUTE_TIMES {
                                if item_row(ui, &t, None, label, false).clicked() {
                                    if let Some(ch) = ch {
                                        acts.push(Act::MuteChannel(ch, Some(secs)));
                                    }
                                }
                            }
                        }
                        None if which == Sub::MoveTo => {
                            if let VoiceMenuKind::User(uid, _) = kind {
                                for (id, name) in &move_rows {
                                    if crate::ui::moderation::channel_pick_row(ui, &t, name).clicked() {
                                        acts.push(Act::MoveTo(uid, *id));
                                    }
                                }
                            }
                        }
                        None if which == Sub::StreamQuality => {
                            use crate::golive::{menu_heading, menu_radio, resolution_label};
                            let Some(own) = &own_stream else { return };
                            let mut row = |ui: &mut Ui, label: &str, on: bool, nitro: bool, quality: voice::StreamQuality| {
                                let needs = own.needs(quality);
                                if menu_radio(ui, &t, label, None, on, nitro, needs).clicked() && needs.is_none() && !on {
                                    acts.push(Act::StreamQuality(quality));
                                }
                            };
                            menu_heading(ui, &t, crate::i18n::tr("Frame Rate"));
                            for fps in [15u32, 30, 60] {
                                row(ui, &format!("{fps} FPS"), own.quality.fps == fps, fps == 60, voice::StreamQuality { fps, ..own.base });
                            }
                            separator(ui, &t);
                            menu_heading(ui, &t, crate::i18n::tr("Screen Resolution"));
                            for max_height in [720u32, 1080, 1440, 0] {
                                row(ui, &resolution_label(max_height), own.quality.max_height == max_height, max_height != 720, voice::StreamQuality { max_height, ..own.base });
                            }
                        }
                        None => {
                            // (Custom, as in Discord's menu and the settings page: the switches you set yourself.)
                            for (pick, title, hover) in [
                                (InputProfile::VoiceIsolation, "Voice Isolation", "Cuts background noise (RNNoise)."),
                                (InputProfile::Studio, "Studio", "No processing: your microphone as it is."),
                                (InputProfile::Custom, "Custom", "Your own processing switches (Settings → Voice & Video)."),
                            ] {
                                if radio_row(ui, &t, title, input_profile == Some(pick)).on_hover_text(crate::i18n::tr(hover)).clicked() {
                                    acts.push(Act::InputProfile(pick));
                                }
                            }
                        }
                    }
                });
            });
            sub_rect = Some(sub_area.response.rect);
        }

        // Click elsewhere (not on the button that opened it) or Escape closes it.
        let inside = |p: egui::Pos2| main_rect.contains(p) || sub_rect.is_some_and(|r| r.contains(p)) || menu.anchor.contains(p);
        let outside = frame > menu.opened && ctx.input(|i| (i.pointer.any_pressed()) && i.pointer.interact_pos().is_some_and(|p| !inside(p)));
        let mut close = outside || ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if let Some(m) = self.voice_ui.menu.as_mut() {
            m.sub = sub_state;
        }

        // The call the person was clicked in, and its server (moderator actions).
        let place = match kind {
            VoiceMenuKind::User(_, channel) => Some((self.voice_guild(channel), channel)),
            _ => None,
        };
        let place_guild = place.and_then(|(g, _)| g);
        for act in acts {
            match act {
                Act::PickDevice { input, id, name } => {
                    self.voice_ui.choose_device(input, id, name);
                    close = true;
                }
                Act::PickStreamOutput { id, name } => {
                    self.voice_ui.choose_stream_device(false, id, name);
                    close = true;
                }
                Act::InputProfile(pick) => {
                    self.voice_ui.prefs.set_input_profile(pick);
                    self.voice_ui.changed();
                    close = true;
                }
                Act::InputVolume(v, done) => {
                    self.voice_ui.prefs.input_volume = v;
                    if done {
                        self.voice_ui.changed();
                    } else {
                        self.voice_ui.apply();
                    }
                }
                Act::OutputVolume(v, done) => {
                    self.voice_ui.prefs.output_volume = v;
                    if done {
                        self.voice_ui.changed();
                    } else {
                        self.voice_ui.apply();
                    }
                }
                Act::Sensitivity(db, done) => {
                    self.voice_ui.prefs.set_input_sensitivity(db);
                    if done {
                        self.voice_ui.changed();
                    } else {
                        self.voice_ui.apply();
                    }
                }
                Act::ToggleDeafen => self.toggle_self_deaf(),
                Act::ListenToMic => {
                    self.voice_ui.prefs.listen_to_mic = !self.voice_ui.prefs.listen_to_mic;
                    self.voice_ui.changed();
                }
                Act::Settings => {
                    self.settings_tab = SettingsTab::VoiceVideo;
                    self.settings_open = true;
                    close = true;
                }
                Act::Invite => {
                    if let Some(c) = call_channel {
                        self.open_invite(c, "Voice Channel Call Menu Item");
                    }
                    close = true;
                }
                Act::StreamSettings => {
                    self.open_share_picker();
                    close = true;
                }
                Act::ShowNonVideo => {
                    self.voice_ui.prefs.show_non_video = !self.voice_ui.prefs.show_non_video;
                    self.voice_ui.changed();
                }
                Act::ShowOwnCamera => {
                    // Hiding it asks first, as Discord does, unless told not to.
                    if own_camera_shown && !self.voice_ui.prefs.skip_hide_own_video_alert {
                        self.voice_ui.hide_own_video_alert = Some(false);
                        close = true;
                    } else if let Some(me) = self.store.me_id() {
                        self.toggle_user_video(me);
                    }
                }
                Act::MessagePreviews(channel) => {
                    let off = &mut self.voice_ui.prefs.message_previews_off;
                    if !off.remove(&channel.0) {
                        off.insert(channel.0);
                    }
                    self.voice_ui.changed();
                }
                Act::StreamMute(uid) => self.toggle_watch_mute(uid),
                Act::StreamAttenuation => {
                    self.voice_ui.prefs.stream_attenuation = !self.voice_ui.prefs.stream_attenuation;
                    self.voice_ui.changed();
                }
                Act::AttenuationStrength(v, done) => {
                    self.voice_ui.prefs.stream_attenuation_strength = v.clamp(0.0, 100.0);
                    if done {
                        self.voice_ui.changed();
                    } else {
                        self.voice_ui.apply();
                    }
                }
                Act::ShareScreen => {
                    self.open_share_picker();
                    close = true;
                }
                Act::StopStreaming => {
                    self.stop_go_live();
                    close = true;
                }
                Act::StreamQuality(quality) => self.set_own_stream_quality(quality),
                Act::StreamAudio => self.toggle_own_stream_audio(),
                Act::StreamStatistics => {
                    self.voice_ui.prefs.stream_statistics = !statistics;
                    self.voice_ui.changed();
                }
                Act::UserVolume(uid, v, done) => self.set_user_volume(uid, v, done),
                Act::StreamVolume(uid, v, done) => self.set_watch_volume(uid, v / 100.0, done),
                Act::StreamView(uid, zoom, cover) => self.set_watch_view(uid, zoom, cover),
                Act::PopStream(uid) => {
                    self.pop_stream(uid);
                    close = true;
                }
                Act::StreamFullscreen(uid) => {
                    self.toggle_watch_fullscreen(uid);
                    close = true;
                }
                Act::WatchStream(uid) => {
                    if let Some((_, ch)) = place {
                        self.watch_from_list(uid, ch);
                    }
                    close = true;
                }
                Act::StopWatching(uid) => {
                    self.stop_watch(uid);
                    close = true;
                }
                Act::LocalMute(uid) => self.toggle_local_mute(uid),
                Act::SoundboardMute(uid) => self.toggle_soundboard_mute(uid),
                Act::DisableVideo(uid) => self.toggle_user_video(uid),
                Act::Focus(uid) => self.focus_camera(uid),
                Act::MoveTo(uid, to) => {
                    if let Some((Some(g), from)) = place {
                        self.move_member(g, uid, from, to);
                    }
                    close = true;
                }
                Act::Ring(channel, uid) => {
                    self.ring_person(channel, uid);
                    close = true;
                }
                Act::Profile(uid) => {
                    let gid = place_guild;
                    let user = if Some(uid) == me { self.store.me.clone() } else { self.store.users.get(&uid).cloned() };
                    if let Some(u) = user {
                        self.open_profile(u, gid, menu.anchor.min);
                    }
                    close = true;
                }
                Act::Mention(uid) => {
                    // Into the chat you're looking at (the call's own chat in the call view).
                    if let Some(ch) = self.viewport_channel() {
                        let draft = self.drafts.entry(ch).or_default();
                        if !draft.is_empty() && !draft.ends_with(' ') {
                            draft.push(' ');
                        }
                        draft.push_str(&format!("<@{uid}> "));
                        self.compose.focus_composer = true;
                    }
                    close = true;
                }
                Act::Message(uid) => {
                    self.open_dm_with(uid, String::new());
                    close = true;
                }
                Act::ServerMute(uid, on) => {
                    if let Some(g) = place_guild {
                        self.api("voice-mod", reqwest::Method::PATCH, format!("/guilds/{g}/members/{uid}"), Some(serde_json::json!({ "mute": on })));
                    }
                }
                Act::ServerDeaf(uid, on) => {
                    if let Some(g) = place_guild {
                        self.api("voice-mod", reqwest::Method::PATCH, format!("/guilds/{g}/members/{uid}"), Some(serde_json::json!({ "deaf": on })));
                    }
                }
                Act::Disconnect(uid) => {
                    if Some(uid) == me {
                        self.leave_voice();
                    } else if let Some(g) = place_guild {
                        self.api("voice-mod", reqwest::Method::PATCH, format!("/guilds/{g}/members/{uid}"), Some(serde_json::json!({ "channel_id": null })));
                    }
                    close = true;
                }
                Act::CopyUrl(uid) => {
                    ctx.copy_text(rencord::plugins::copy_user_urls::profile_url(uid));
                    close = true;
                }
                Act::CopyId(uid) => {
                    ctx.copy_text(uid.to_string());
                    close = true;
                }
                Act::Stage(act) => {
                    self.stage_act(act);
                    close = true;
                }
                Act::MuteChannel(ch, until) => {
                    self.mute_channel(ch, until);
                    close = true;
                }
                Act::ChannelNotify(ch, n) => {
                    self.set_channel_notify(ch, n);
                    close = true;
                }
            }
        }
        if close {
            self.voice_ui.menu = None;
        }
    }
}

/// Fill for a muted / deafened control (Discord's red tint), and its hover.
pub fn muted_fill(hovered: bool) -> Color32 {
    if hovered {
        rgba(218, 62, 68, 56)
    } else {
        rgba(218, 62, 68, 31)
    }
}

/// Which way a control's chevron points: up while its menu is open.
pub fn chevron(open: bool) -> &'static str {
    if open {
        CHEVRON_UP
    } else {
        icon::CHEVRON_DOWN
    }
}

/// Rounded left / right halves of a split button.
pub fn left_half(r: f32) -> Rounding {
    Rounding { nw: r, sw: r, ne: 0.0, se: 0.0 }
}

pub fn right_half(r: f32) -> Rounding {
    Rounding { nw: 0.0, sw: 0.0, ne: r, se: r }
}
