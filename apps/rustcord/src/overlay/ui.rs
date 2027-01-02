//! The overlay's interface, drawn with egui on the overlay's own thread:
//! Discord's overlay (v3) as its web code builds it. Unlocked, the game is
//! dimmed behind the widgets, with Widgets / Hide All / Reset Default
//! Layout and the close button at the top right; widgets can be dragged
//! (they stick to the nearest edges), pinned to show in game, and hidden.
//! Locked, only the pinned widgets show, and clicks go through them (but
//! for the ones made clickable in game).

use super::model::{Action, Browse, Chat, Emoji, ImageKey, Line, Member, Model, Notice, NoticeKind, Person, Voice};
use crate::i18n::{tr, trf};
use crate::style::{bold_font, icon, icon_font, medium};
use crate::voice_call::{OverlayLayout, OverlayNames, OverlayWidget, OverlayWidgetKind as Kind, HANG_UP, VOICE_GREEN};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Id, Layout, Order, Pos2, Rect, Sense, Stroke, TextureId, Ui, Vec2};
use std::time::{Duration, Instant};

/// How long a notification shows in game.
pub const NOTICE_TIME: Duration = Duration::from_secs(5);

// Discord's overlay colours (dark themes).
/// --background-scrim.
const SCRIM: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 184);
/// The overlay's pills and round buttons: rgba(19, 19, 24, .8), hovered rgba(28, 29, 35, .8).
const SHADE: Color32 = premul(19, 19, 24, 204);
const SHADE_HOVER: Color32 = premul(28, 29, 35, 204);
/// Title pills: rgba(19, 19, 24, .9).
const SHADE_STRONG: Color32 = premul(19, 19, 24, 230);
/// --border-subtle.
const BORDER: Color32 = premul(151, 151, 160, 31);
const WHITE_4: Color32 = premul(255, 255, 255, 10);
const WHITE_8: Color32 = premul(255, 255, 255, 20);
const WHITE_16: Color32 = premul(255, 255, 255, 41);
/// Overlay buttons: "overlay-secondary" is black 56 % (64 % hovered) with a white 16 % border.
const SECONDARY: Color32 = premul(0, 0, 0, 143);
const SECONDARY_HOVER: Color32 = premul(0, 0, 0, 163);
/// Onyx's --background-surface-high and --background-surface-higher.
const SURFACE: Color32 = Color32::from_rgb(0x0a, 0x0a, 0x0c);
const SURFACE_HIGHER: Color32 = Color32::from_rgb(0x12, 0x12, 0x14);
const TEXT_DEFAULT: Color32 = Color32::from_rgb(0xd4, 0xd5, 0xd8);
const TEXT_STRONG: Color32 = Color32::from_rgb(0xdc, 0xdc, 0xdf);
const TEXT_MUTED: Color32 = Color32::from_rgb(0x81, 0x82, 0x8a);
const BRAND: Color32 = Color32::from_rgb(0x58, 0x65, 0xf2);
const RED: Color32 = Color32::from_rgb(0xda, 0x37, 0x3c);
const DANGER_TEXT: Color32 = Color32::from_rgb(0xf2, 0x3f, 0x43);
/// Members without an avatar yet: a tile in a colour picked by their id.
const TILE_COLORS: [u32; 8] = [0x3d4f9f, 0x2e7470, 0x6d3f86, 0x8a5130, 0x2f6497, 0x5d6e2e, 0x96405f, 0x4b5470];
/// Segoe Fluent Icons' Refresh (Discord's RefreshIcon) and TouchPointer
/// (its "clickable in game" pointer).
const REFRESH: &str = "\u{E72C}";
const POINTER: &str = "\u{E7C9}";

const fn premul(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_premultiplied(times(r, a), times(g, a), times(b, a), a)
}

/// `c` × `a` / 255, rounded.
const fn times(c: u8, a: u8) -> u8 {
    ((c as u32 * a as u32 + 127) / 255) as u8
}

/// The overlay's own state between frames.
#[derive(Default)]
pub struct State {
    /// The widgets' places as the overlay has them (ahead of RustCord's
    /// copy while one is dragged), and the copy last heard from RustCord.
    layout: OverlayLayout,
    heard: Option<OverlayLayout>,
    /// The Widgets panel is open.
    pub(super) panel: bool,
    /// The widget being dragged, and where in it the pointer took it.
    drag: Option<(Kind, Vec2)>,
    /// Notifications closed here (until RustCord's list drops them).
    dismissed: Vec<u64>,
    /// The overlay chat's draft, and the channel it's for.
    pub(super) draft: String,
    pub(super) draft_channel: Option<u64>,
    /// The message the draft answers, and who wrote that.
    pub(super) answers: Option<(discord::Id, String)>,
    /// The message the pointer is on, and where its buttons are.
    pub(super) over: Option<(discord::Id, Rect)>,
    names: Names,
    /// The overlay lost the keyboard: the message box lets go of it.
    pub(super) release: bool,
}

/// The list of people for the "@name" being typed in the message box.
#[derive(Default)]
struct Names {
    /// The letters RustCord was last asked about.
    asked: Option<String>,
    /// The one picked in the list.
    at: usize,
    /// Esc closed the list of the "@" here (a character of the draft).
    shut: Option<usize>,
}

/// What a frame is drawn from.
pub struct Input<'a> {
    pub model: &'a Model,
    pub unlocked: bool,
    /// A picture's texture, once it has arrived.
    pub image: &'a dyn Fn(ImageKey) -> Option<TextureId>,
    pub now: Instant,
    /// Windows wouldn't give the overlay the keyboard: the chat is read-only.
    pub refused: bool,
    /// The game fills its screen (it may be in exclusive fullscreen).
    pub fullscreen: bool,
}

/// What a frame asks for.
#[derive(Default)]
pub struct Output {
    pub actions: Vec<Action>,
    /// Locked: the parts of the screen with something on them, and whether
    /// each takes clicks.
    pub islands: Vec<(Rect, bool)>,
    /// Lock the overlay (its close button, a click on the dimmed game).
    pub lock: bool,
    /// The message box is being typed in: the overlay needs the keyboard.
    pub typing: bool,
}

/// Runs one frame. egui may lay it out a second time (when the chat's height
/// changed, say), and only the first time has the clicks and keys: whatever
/// one of them asked for counts, and the last one says what is on screen.
pub fn run(ctx: &egui::Context, raw: egui::RawInput, state: &mut State, input: &Input) -> (egui::FullOutput, Output) {
    let mut out = Output::default();
    let full = ctx.run(raw, |ctx| {
        let pass = show(ctx, state, input);
        out.actions.extend(pass.actions);
        out.lock |= pass.lock;
        (out.islands, out.typing) = (pass.islands, pass.typing);
    });
    (full, out)
}

/// What [`run`] lays out.
fn show(ctx: &egui::Context, state: &mut State, input: &Input) -> Output {
    let mut out = Output::default();
    if std::mem::take(&mut state.release) {
        ctx.memory_mut(|m| m.stop_text_input());
    }
    if state.heard != Some(input.model.layout) {
        state.heard = Some(input.model.layout);
        if state.drag.is_none() {
            state.layout = input.model.layout;
        }
    }
    state.dismissed.retain(|id| input.model.notices.iter().any(|n| n.id == *id));
    if input.unlocked {
        shell(ctx, state, input, &mut out);
    } else {
        state.panel = false;
        state.drag = None;
    }
    for kind in Kind::ALL {
        if state.layout.get(kind).on {
            widget(ctx, state, input, kind, &mut out);
        }
    }
    out
}

/// Unlocked: the dimmed game, the buttons at the top right, the Widgets
/// panel, and Discord's empty state when no widget is on.
fn shell(ctx: &egui::Context, state: &mut State, input: &Input, out: &mut Output) {
    let screen = ctx.screen_rect();
    egui::Area::new(Id::new("overlay_scrim")).order(Order::Background).fixed_pos(screen.min).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(rect, 0.0, SCRIM);
        if resp.clicked() {
            out.lock = true;
        }
    });

    // Widgets, Hide All and Reset Default Layout, then the close button with
    // the lock shortcut under it. (Left to right: an area held by its right
    // edge takes its size from what's in it, and a right-to-left layout's
    // groups spread over all the width they're given.) The Widgets panel
    // opens under the three buttons, clear of the shortcut.
    let mut buttons = Rect::NOTHING;
    egui::Area::new(Id::new("overlay_bar")).order(Order::Foreground).pivot(Align2::RIGHT_TOP).fixed_pos(pos2(screen.right() - 24.0, screen.top() + 24.0)).show(ctx, |ui| {
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            let widgets = text_button(ui, icon::APPS, tr("Widgets"), state.panel);
            if widgets.clicked() {
                state.panel = !state.panel;
            }
            if text_button(ui, icon::EYE_SLASH, tr("Hide All"), false).clicked() {
                let mut layout = state.layout;
                for kind in Kind::ALL {
                    layout.get_mut(kind).on = false;
                }
                set_layout(state, out, layout);
            }
            let reset = text_button(ui, REFRESH, tr("Reset Default Layout"), false);
            if reset.clicked() {
                let mut layout = state.layout;
                layout.reset_places();
                set_layout(state, out, layout);
            }
            buttons = widgets.rect.union(reset.rect);
            ui.add_space(8.0);
            let column = keycaps_size(ui, &input.model.keybind).x.max(48.0);
            ui.allocate_ui_with_layout(vec2(column, 80.0), Layout::top_down(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                if round_button(ui, icon::CLOSE, tr("Close")).clicked() {
                    out.lock = true;
                }
                keycaps_pill(ui, &input.model.keybind);
            });
        });
    });

    if state.panel {
        widgets_panel(ctx, state, out, buttons.right_bottom() + vec2(0.0, 8.0));
    } else if Kind::ALL.iter().all(|k| !state.layout.get(*k).on) {
        egui::Area::new(Id::new("overlay_empty")).order(Order::Middle).pivot(Align2::CENTER_CENTER).fixed_pos(screen.center()).show(ctx, |ui| {
            ui.set_max_width(360.0);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(egui::RichText::new(icon::APPS).font(icon_font(32.0)).color(TEXT_STRONG));
                ui.add_space(12.0);
                ui.label(egui::RichText::new(tr("No widgets on screen")).font(bold_font(20.0)).color(TEXT_STRONG));
                ui.label(egui::RichText::new(tr("Open Widgets to choose what shows up.")).font(FontId::proportional(16.0)).color(TEXT_MUTED));
                ui.add_space(12.0);
                if text_button(ui, icon::APPS, tr("Widgets"), true).clicked() {
                    state.panel = true;
                }
            });
        });
    }
}

/// The Widgets panel, its top right corner at `corner`: each widget with a switch.
fn widgets_panel(ctx: &egui::Context, state: &mut State, out: &mut Output, corner: Pos2) {
    egui::Area::new(Id::new("overlay_widgets_panel")).order(Order::Foreground).pivot(Align2::RIGHT_TOP).fixed_pos(corner).constrain(true).show(ctx, |ui| {
        egui::Frame::none()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .rounding(16.0)
            .inner_margin(16.0)
            .shadow(egui::epaint::Shadow { offset: vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(61) })
            .show(ui, |ui| {
                ui.set_width(360.0 - 32.0);
                ui.spacing_mut().item_spacing.y = 16.0;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(egui::RichText::new(tr("Widgets")).font(bold_font(16.0)).color(TEXT_STRONG));
                    ui.label(egui::RichText::new(tr("Choose what shows up in your overlay.")).font(FontId::proportional(14.0)).color(TEXT_MUTED));
                });
                for kind in Kind::ALL {
                    let (glyph, name, about) = describe(kind);
                    let mut on = state.layout.get(kind).on;
                    let changed = ui
                        .horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let (tile, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                            ui.painter().rect_filled(tile, 8.0, WHITE_8);
                            ui.painter().text(tile.center(), Align2::CENTER_CENTER, glyph, icon_font(18.0), TEXT_STRONG);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let changed = switch(ui, &mut on).changed();
                                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(egui::Label::new(egui::RichText::new(name).font(medium(14.0)).color(TEXT_STRONG)).truncate());
                                    ui.add(egui::Label::new(egui::RichText::new(about).font(FontId::proportional(12.0)).color(TEXT_MUTED)).truncate());
                                });
                                changed
                            })
                            .inner
                        })
                        .inner;
                    if changed {
                        let mut layout = state.layout;
                        layout.get_mut(kind).on = on;
                        set_layout(state, out, layout);
                    }
                }
            });
    });
}

/// A widget's icon, name and what it shows (Discord's widget registry).
fn describe(kind: Kind) -> (&'static str, &'static str, &'static str) {
    match kind {
        Kind::Voice => (icon::VOICE, tr("Voice"), tr("Who's talking in your call")),
        Kind::QuickActions => (icon::BOLT, tr("Quick Actions"), tr("Mute, deafen and more")),
        Kind::Notifications => (icon::BELL, tr("Notifications"), tr("Messages, calls and invites")),
        Kind::Chat => (icon::CHAT, tr("Chat"), tr("Chat without leaving your game")),
    }
}

fn set_layout(state: &mut State, out: &mut Output, layout: OverlayLayout) {
    if layout != state.layout {
        state.layout = layout;
        out.actions.push(Action::Layout(layout));
    }
}

/// A widget where its layout puts it: draggable while unlocked (it sticks
/// to the screen's nearest edges), with its title and buttons beside it
/// while the pointer is on it.
fn widget(ctx: &egui::Context, state: &mut State, input: &Input, kind: Kind, out: &mut Output) {
    let area_id = Id::new(("overlay_widget", kind as u8));
    let before = ctx.memory(|m| m.area_rect(area_id));
    let screen = ctx.screen_rect();
    // Dragged: where the pointer has it now, before it's drawn.
    let dragging = state.drag.filter(|(k, _)| *k == kind).map(|(_, grab)| grab);
    if let (Some(grab), Some(before), Some(p)) = (dragging, before, ctx.input(|i| i.pointer.interact_pos())) {
        stick_to_edges(state.layout.get_mut(kind), Rect::from_min_size(p - grab, before.size()), screen);
    }
    let dragging = dragging.is_some();
    let place = *state.layout.get(kind);
    let unlocked = input.unlocked;
    if !unlocked && !place.pinned {
        return;
    }
    let has_content = match kind {
        Kind::Voice => voice_rows(input.model, unlocked).is_some_and(|(rows, extra)| !rows.is_empty() || extra > 0) || unlocked,
        Kind::QuickActions => true,
        Kind::Notifications => unlocked || !shown_notices(state, input).is_empty(),
        Kind::Chat => input.model.chat.is_some() || (unlocked && input.model.chat_wanted),
    };
    if !has_content {
        return;
    }
    let pivot = Align2([if place.right { Align::Max } else { Align::Min }, if place.bottom { Align::Max } else { Align::Min }]);
    let anchor = pos2(if place.right { screen.right() - place.x } else { screen.left() + place.x }, if place.bottom { screen.bottom() - place.y } else { screen.top() + place.y });
    let pointer = ctx.input(|i| i.pointer.hover_pos());
    let extras_id = Id::new(("overlay_extras", kind as u8));
    let near = |r: Option<Rect>| r.zip(pointer).is_some_and(|(r, p)| r.expand(4.0).contains(p));
    let hovered = unlocked && (dragging || near(before) || (near(ctx.memory(|m| m.area_rect(extras_id))) && before.is_some()));
    let clickable = !unlocked && input.model.clickable_regions && (place.clickable || kind == Kind::Notifications);

    let resp = egui::Area::new(area_id).order(Order::Middle).pivot(pivot).fixed_pos(anchor).constrain(true).show(ctx, |ui| {
        // Dragged from anywhere on it: under everything in it, so its buttons still click.
        let drag = before.filter(|_| unlocked).map(|r| ui.interact(r, Id::new(("overlay_drag", kind as u8)), Sense::drag()));
        let frame = egui::Frame::none().inner_margin(8.0).rounding(22.0);
        let frame = if hovered { frame.fill(Color32::from_black_alpha(41)) } else { frame };
        let inner = frame.show(ui, |ui| match kind {
            Kind::Voice => voice_widget(ui, input, place.right, out),
            Kind::QuickActions => quick_actions(ui, input, out),
            Kind::Notifications => notifications(ui, state, input, out),
            Kind::Chat if unlocked => chat(ui, state, input, out),
            Kind::Chat => chat_in_game(ui, input),
        });
        if hovered {
            dashed_outline(ui, inner.response.rect.shrink(1.0), 21.0, Stroke::new(2.0_f32, WHITE_16));
        }
        drag
    });
    let rect = resp.response.rect;
    if let Some(drag) = resp.inner {
        if drag.drag_started() {
            if let Some(p) = drag.interact_pointer_pos() {
                state.drag = Some((kind, p - rect.min));
            }
        }
        if dragging {
            if drag.drag_stopped() || !ctx.input(|i| i.pointer.primary_down()) {
                state.drag = None;
                out.actions.push(Action::Layout(state.layout));
            }
            ctx.set_cursor_icon(CursorIcon::Grabbing);
        } else if drag.hovered() {
            ctx.set_cursor_icon(CursorIcon::Grab);
        }
    }
    if hovered {
        extras(ctx, state, input, kind, rect, out);
    }
    if !unlocked {
        out.islands.push((rect, clickable));
    }
}

/// Where a dragged widget's corner goes: its distance from the screen's
/// nearest edges.
fn stick_to_edges(w: &mut OverlayWidget, rect: Rect, screen: Rect) {
    let max = (screen.size() - rect.size()).max(Vec2::ZERO);
    let rect = Rect::from_min_size(screen.min + (rect.min - screen.min).clamp(Vec2::ZERO, max), rect.size());
    w.right = rect.center().x > screen.center().x;
    w.bottom = rect.center().y > screen.center().y;
    w.x = if w.right { screen.right() - rect.right() } else { rect.left() - screen.left() };
    w.y = if w.bottom { screen.bottom() - rect.bottom() } else { rect.top() - screen.top() };
}

/// The bar beside a widget while the pointer is on it: its name, then
/// Settings, "Show window in game", "Make clickable in game" (Quick Actions)
/// and "Hide widget".
fn extras(ctx: &egui::Context, state: &mut State, input: &Input, kind: Kind, rect: Rect, out: &mut Output) {
    let place = *state.layout.get(kind);
    let (_, name, _) = describe(kind);
    // Below the widget (above it when it sits at the bottom), on its side.
    let (pivot, pos) = match (place.right, place.bottom) {
        (false, false) => (Align2::LEFT_TOP, pos2(rect.left(), rect.bottom() + 10.0)),
        (true, false) => (Align2::RIGHT_TOP, pos2(rect.right(), rect.bottom() + 10.0)),
        (false, true) => (Align2::LEFT_BOTTOM, pos2(rect.left(), rect.top() - 10.0)),
        (true, true) => (Align2::RIGHT_BOTTOM, pos2(rect.right(), rect.top() - 10.0)),
    };
    egui::Area::new(Id::new(("overlay_extras", kind as u8))).order(Order::Foreground).pivot(pivot).fixed_pos(pos).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            egui::Frame::none().fill(SHADE_STRONG).stroke(Stroke::new(1.0_f32, WHITE_8)).rounding(12.0).inner_margin(egui::Margin::symmetric(8.0, 2.0)).show(ui, |ui| {
                ui.label(egui::RichText::new(name).font(bold_font(12.0)).color(TEXT_STRONG));
            });
            if small_button(ui, icon::SETTINGS, tr("Settings"), false).clicked() {
                out.actions.push(Action::OpenSettings);
            }
            let pin_tip = if place.pinned { tr("Hide window in game") } else { tr("Show window in game") };
            if small_button(ui, icon::PIN, pin_tip, place.pinned).clicked() {
                let mut layout = state.layout;
                layout.get_mut(kind).pinned = !place.pinned;
                set_layout(state, out, layout);
            }
            if kind == Kind::QuickActions && input.model.clickable_regions {
                let tip = if place.clickable { tr("Make click-through in game") } else { tr("Make clickable in game") };
                if small_button(ui, POINTER, tip, place.clickable).clicked() {
                    let mut layout = state.layout;
                    layout.get_mut(kind).clickable = !place.clickable;
                    set_layout(state, out, layout);
                }
            }
            if small_button(ui, icon::EYE_SLASH, tr("Hide widget"), false).clicked() {
                let mut layout = state.layout;
                layout.get_mut(kind).on = false;
                set_layout(state, out, layout);
            }
        });
    });
}

/// The Voice widget's rows (Max Users Displayed, Display Users) and how
/// many more are in the call; `None` outside a call.
fn voice_rows(model: &Model, unlocked: bool) -> Option<(Vec<&Member>, usize)> {
    let voice = model.voice.as_ref()?;
    // "Display Users: Only While Speaking" applies in game.
    let shown: Vec<&Member> = voice.members.iter().filter(|m| unlocked || !model.only_speaking || m.speaking || m.streaming).collect();
    let max = model.max_users;
    if shown.len() <= max {
        return Some((shown, 0));
    }
    // Who's talking (and you) stay in view.
    let mut rows: Vec<&Member> = shown.iter().copied().filter(|m| m.me || m.speaking).take(max).collect();
    for m in &shown {
        if rows.len() >= max {
            break;
        }
        if !rows.iter().any(|r| r.id == m.id) {
            rows.push(m);
        }
    }
    rows.sort_by_key(|m| shown.iter().position(|s| s.id == m.id));
    let extra = shown.len() - rows.len();
    Some((rows, extra))
}

/// Discord's voice widget: an avatar per member, their name in a pill.
fn voice_widget(ui: &mut Ui, input: &Input, flipped: bool, out: &mut Output) {
    let model = input.model;
    let Some((rows, extra)) = voice_rows(model, input.unlocked) else {
        pill(ui, |ui| {
            ui.label(egui::RichText::new(tr("Connect to a voice channel to see a list of users here.")).font(medium(12.0)).color(TEXT_DEFAULT));
        });
        return;
    };
    let size = if model.large_avatars { 32.0 } else { 24.0 };
    // On the right, the rows line up on their right edge, in a column as
    // wide as the widest row was last frame: an area held by its right edge
    // takes its size from what's in it, and right-aligned rows would spread
    // it over all the width they're given.
    let column_id = ui.id().with("overlay_voice_column");
    let column = ui.data(|d| d.get_temp::<f32>(column_id)).unwrap_or(0.0);
    let mut widest = 0.0f32;
    let body = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        for m in rows {
            let opacity = if input.unlocked {
                1.0
            } else if m.speaking {
                0.9
            } else {
                0.4
            };
            let show_name = input.unlocked
                || match model.names {
                    OverlayNames::Always => true,
                    OverlayNames::Speaking => m.speaking,
                    OverlayNames::Never => false,
                };
            let row = |ui: &mut Ui| {
                ui.multiply_opacity(opacity);
                ui.spacing_mut().item_spacing.x = 4.0;
                avatar(ui, input, m.avatar, m.id.0, &m.name, size, m.speaking);
                let marks = m.muted || m.deafened || m.streaming;
                if show_name || marks {
                    pill(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if show_name {
                            ui.set_max_width(180.0);
                            ui.add(egui::Label::new(egui::RichText::new(&m.name).font(medium(12.0)).color(TEXT_DEFAULT)).truncate());
                        }
                        let faint = Color32::from_white_alpha(128);
                        if m.deafened {
                            ui.label(egui::RichText::new(icon::DEAFENED).font(icon_font(14.0)).color(faint));
                        } else if m.muted {
                            ui.label(egui::RichText::new(icon::MIC_OFF).font(icon_font(14.0)).color(faint));
                        }
                        if m.streaming && live_tag(ui, input.unlocked && !m.me).clicked() {
                            out.actions.push(Action::Watch(m.id));
                        }
                    });
                }
            };
            let r = if flipped { ui.with_layout(Layout::right_to_left(Align::Center), row).response } else { ui.horizontal(row).response };
            widest = widest.max(r.rect.width());
        }
        if extra > 0 {
            let row = |ui: &mut Ui| {
                ui.multiply_opacity(if input.unlocked { 1.0 } else { 0.4 });
                ui.spacing_mut().item_spacing.x = 4.0;
                let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                ui.painter().circle_filled(r.center(), size / 2.0, SHADE);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("+{extra}"), bold_font(if size > 24.0 { 12.0 } else { 10.0 }), TEXT_DEFAULT);
                pill(ui, |ui| {
                    ui.label(egui::RichText::new(trf("{count} others in voice", &[("count", &extra)])).font(medium(12.0)).color(TEXT_DEFAULT));
                });
            };
            let r = if flipped { ui.with_layout(Layout::right_to_left(Align::Center), row).response } else { ui.horizontal(row).response };
            widest = widest.max(r.rect.width());
        }
        // Stream viewers section: eye icon + viewer count header, followed by
        // an individual row for every viewer watching your stream (or the
        // stream you're watching).
        if model.show_stream_viewers {
            if let Some(voice) = &model.voice {
                if voice.live || voice.stream_watching {
                    let count = voice.stream_viewers.len();
                    let header = |ui: &mut Ui| {
                        ui.multiply_opacity(if input.unlocked { 1.0 } else { 0.85 });
                        ui.spacing_mut().item_spacing.x = 6.0;
                        pill(ui, |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let _ = live_tag(ui, false);
                            ui.label(egui::RichText::new(icon::EYE).font(icon_font(13.0)).color(TEXT_DEFAULT));
                            let label = if count == 0 {
                                tr("No viewers yet").to_string()
                            } else {
                                count.to_string()
                            };
                            ui.label(
                                egui::RichText::new(label)
                                    .font(medium(11.5))
                                    .color(if count == 0 { Color32::from_white_alpha(170) } else { TEXT_DEFAULT }),
                            );
                        });
                    };
                    let r = if flipped { ui.with_layout(Layout::right_to_left(Align::Center), header).response } else { ui.horizontal(header).response };
                    widest = widest.max(r.rect.width());

                    let v_size = (size * 0.75).max(20.0);
                    for viewer in &voice.stream_viewers {
                        let row = |ui: &mut Ui| {
                            ui.multiply_opacity(if input.unlocked { 1.0 } else { 0.85 });
                            ui.spacing_mut().item_spacing.x = 5.0;
                            avatar(ui, input, viewer.avatar, viewer.id.0, &viewer.name, v_size, false);
                            pill(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                ui.set_max_width(180.0);
                                ui.add(egui::Label::new(egui::RichText::new(&viewer.name).font(medium(12.0)).color(TEXT_DEFAULT)).truncate());
                                ui.label(egui::RichText::new(icon::EYE).font(icon_font(12.0)).color(Color32::from_white_alpha(150)));
                            });
                        };
                        let r = if flipped { ui.with_layout(Layout::right_to_left(Align::Center), row).response } else { ui.horizontal(row).response };
                        widest = widest.max(r.rect.width());
                    }
                }
            }
        }
    };
    if flipped {
        ui.allocate_ui_with_layout(vec2(column, 0.0), Layout::top_down(Align::Max), body);
        if (widest - column).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(column_id, widest));
            ui.ctx().request_discard("the voice list has another width");
        }
    } else {
        ui.with_layout(Layout::top_down(Align::Min), body);
    }
}

/// The Quick Actions widget: your call's status, then mute, deafen,
/// camera and Go Live, and disconnect.
fn quick_actions(ui: &mut Ui, input: &Input, out: &mut Output) {
    let voice = input.model.voice.as_ref();
    egui::Frame::none().fill(SHADE).stroke(Stroke::new(1.0_f32, BORDER)).rounding(16.0).inner_margin(8.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        if let Some(v) = voice {
            connection(ui, input, v);
        }
        // (All of one height, so by their tops: each one centred would sit lower than the last.)
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (muted, deafened) = voice.map_or((false, false), |v| (v.muted, v.deafened));
            group(ui, |ui| {
                let tip = tr(voice.map_or("Mute", |v| v.mic_tip));
                if tray_button(ui, if muted { icon::MIC_OFF } else { icon::MIC }, tip, muted).clicked() {
                    out.actions.push(Action::Mute);
                }
                let tip = if deafened { tr("Undeafen") } else { tr("Deafen") };
                if tray_button(ui, if deafened { icon::DEAFENED } else { icon::HEADPHONES }, tip, deafened).clicked() {
                    out.actions.push(Action::Deafen);
                }
                if let Some(v) = voice {
                    let tip = if v.camera { tr("Turn Off Camera") } else { tr("Turn On Camera") };
                    if tray_button(ui, crate::camera::CAMERA, tip, false).clicked() {
                        out.actions.push(Action::Camera);
                    }
                }
            });
            if let Some(v) = voice {
                group(ui, |ui| {
                    let tip = if v.live { tr("Stop Streaming") } else { tr("Share Your Screen") };
                    let resp = tray_button(ui, crate::golive::SCREEN, tip, false);
                    if resp.clicked() && (v.live || v.can_go_live) {
                        out.actions.push(Action::GoLive);
                    }
                });
                let (r, resp) = ui.allocate_exact_size(vec2(40.0, 32.0), Sense::click());
                let resp = resp.on_hover_text(tr("Disconnect")).on_hover_cursor(CursorIcon::PointingHand);
                ui.painter().rect_filled(r, 8.0, if resp.hovered() { Color32::from_rgb(0xa1, 0x28, 0x29) } else { RED });
                ui.painter().text(r.center(), Align2::CENTER_CENTER, HANG_UP, icon_font(18.0), Color32::WHITE);
                if resp.clicked() {
                    out.actions.push(Action::Disconnect);
                }
            }
        });
    });
}

/// "Voice Connected", the channel and its server.
fn connection(ui: &mut Ui, input: &Input, v: &Voice) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(t) = v.guild_icon.and_then(|k| (input.image)(k)) {
            ui.add(egui::Image::new((t, vec2(24.0, 24.0))).rounding(8.0));
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let color = if v.connected { VOICE_GREEN } else { Color32::from_rgb(0xf0, 0xb2, 0x32) };
            ui.label(egui::RichText::new(&v.status).font(bold_font(13.0)).color(color));
            let place = match &v.guild_name {
                Some(g) => format!("{} / {g}", v.channel_name),
                None => v.channel_name.clone(),
            };
            ui.set_max_width(220.0);
            ui.add(egui::Label::new(egui::RichText::new(place).font(FontId::proportional(12.0)).color(TEXT_MUTED)).truncate());
        });
    });
}

/// Buttons side by side on one background (Discord's tray groups).
fn group(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::none().fill(WHITE_8).rounding(8.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(add);
    });
}

fn tray_button(ui: &mut Ui, glyph: &str, tip: &str, alert: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(40.0, 32.0), Sense::click());
    let resp = resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(r, 8.0, WHITE_8);
    }
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(18.0), if alert { DANGER_TEXT } else { TEXT_STRONG });
    resp
}

/// Notifications that show right now: in game, the ones from the last few
/// seconds; unlocked, the recent ones.
fn shown_notices<'a>(state: &State, input: &Input<'a>) -> Vec<&'a Notice> {
    let fresh = |n: &&Notice| input.unlocked || input.now.saturating_duration_since(n.at) < NOTICE_TIME;
    input.model.notices.iter().rev().filter(|n| !state.dismissed.contains(&n.id)).filter(fresh).take(if input.unlocked { 8 } else { 3 }).collect()
}

/// The Notifications widget.
fn notifications(ui: &mut Ui, state: &mut State, input: &Input, out: &mut Output) {
    let notices = shown_notices(state, input);
    if !input.unlocked {
        // Gone when the newest has shown long enough.
        if let Some(left) = notices.iter().map(|n| NOTICE_TIME.saturating_sub(input.now.saturating_duration_since(n.at))).max() {
            ui.ctx().request_repaint_after(left + Duration::from_millis(20));
        }
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        if notices.is_empty() {
            card(ui, |ui| {
                ui.set_width(320.0 - 24.0);
                ui.label(egui::RichText::new(tr("Any notifications you receive while in game will go here.")).font(FontId::proportional(14.0)).color(TEXT_MUTED));
            });
        }
        for n in notices {
            let resp = card(ui, |ui| {
                ui.set_width(320.0 - 24.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    match n.kind {
                        NoticeKind::Welcome => {
                            let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                            ui.painter().rect_filled(r, 12.0, BRAND);
                            ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::GAME_CONTROLLER, icon_font(22.0), Color32::WHITE);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(egui::RichText::new(&n.title).font(bold_font(16.0)).color(TEXT_STRONG));
                                keybind_sentence(ui, tr("Press {keybind} to open Discord Overlay"), &input.model.keybind);
                            });
                        }
                        NoticeKind::Message { .. } | NoticeKind::StreamViewer => {
                            avatar(ui, input, n.avatar, n.id, &n.title, 40.0, false);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.add(egui::Label::new(egui::RichText::new(&n.title).font(bold_font(16.0)).color(TEXT_STRONG)).truncate());
                                ui.add(clamped(&n.body, 2, FontId::proportional(14.0), TEXT_DEFAULT, ui.available_width()));
                            });
                        }
                    }
                });
            });
            let takes_clicks = input.unlocked || input.model.clickable_regions;
            let click = ui.interact(resp.rect, Id::new(("overlay_notice", n.id)), if takes_clicks { Sense::click() } else { Sense::hover() });
            if click.hovered() && takes_clicks {
                // Close (and, for a message, open it in the overlay chat).
                let x = Rect::from_center_size(pos2(resp.rect.right() - 17.0, resp.rect.top() + 17.0), vec2(24.0, 24.0));
                ui.painter().circle_filled(x.center(), 12.0, SHADE_HOVER);
                ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::X_SMALL, icon_font(14.0), TEXT_STRONG);
                let on_x = ui.ctx().input(|i| i.pointer.hover_pos()).is_some_and(|p| x.contains(p));
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                if click.clicked() {
                    state.dismissed.push(n.id);
                    out.actions.push(Action::Dismiss(n.id));
                    if let (NoticeKind::Message { channel }, false) = (n.kind, on_x) {
                        out.actions.push(Action::OpenChat(channel));
                    }
                }
            }
        }
    });
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> egui::Response {
    egui::Frame::none().fill(SHADE_STRONG).stroke(Stroke::new(1.0_f32, WHITE_8)).rounding(12.0).inner_margin(12.0).show(ui, add).response
}

/// The chat in game, once it's told to stay there ("Show window in game"):
/// only its messages, as solid behind them as Settings say. Clicks go
/// through it to the game.
fn chat_in_game(ui: &mut Ui, input: &Input) {
    let Some(c) = &input.model.chat else { return };
    let solid = input.model.chat_solid;
    egui::Frame::none().fill(SURFACE_HIGHER.gamma_multiply(solid)).rounding(16.0).show(ui, |ui| {
        ui.set_width(400.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        egui::Frame::none().inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 10.0, bottom: 2.0 }).show(ui, |ui| {
            let title = match &c.subtitle {
                Some(s) => format!("{} · {s}", c.title),
                None => c.title.clone(),
            };
            shadowed(ui, egui::Label::new(egui::RichText::new(title).font(bold_font(13.0)).color(TEXT_STRONG)).truncate(), true);
        });
        let size = vec2(400.0, 260.0);
        crate::ui::scroll::vertical()
            .id_salt(("overlay_chat_game", c.channel.0))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .max_height(size.y)
            .min_scrolled_height(size.y)
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    for line in &c.messages {
                        message(ui, input, line, true);
                    }
                    ui.add_space(12.0);
                });
            });
        // (It finds its new end on the frame after a message came.)
        let last = c.messages.last().map(|m| m.id.0);
        let id = Id::new("overlay_chat_last");
        if ui.data(|d| d.get_temp::<Option<u64>>(id)) != Some(last) {
            ui.data_mut(|d| d.insert_temp(id, last));
            ui.ctx().request_repaint();
        }
    });
}

/// A label, with a dark shadow where it may stand on the game itself.
fn shadowed(ui: &mut Ui, label: egui::Label, shadow: bool) {
    if !shadow {
        ui.add(label);
        return;
    }
    let (at, galley, _) = label.layout_in_ui(ui);
    let p = ui.painter();
    for by in [vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(0.0, 2.0)] {
        p.galley_with_override_text_color(at + by, galley.clone(), Color32::from_black_alpha(110));
    }
    p.galley(at, galley, TEXT_DEFAULT);
}

/// Before a channel is picked for the chat.
fn chat_empty(ui: &mut Ui, input: &Input, out: &mut Output) {
    egui::Frame::none().inner_margin(12.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let picking = input.model.browse.is_some();
                if small_button(ui, icon::CLOSE, tr("Close overlay chat"), false).clicked() {
                    out.actions.push(Action::CloseChat);
                }
                if text_button(ui, icon::CHAT, tr("Choose a channel"), picking).clicked() {
                    out.actions.push(Action::Browse((!picking).then_some(None)));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(tr("Chat")).font(bold_font(16.0)).color(TEXT_STRONG)).truncate());
                });
            });
        });
    });
}

/// Picking the chat's channel: your messages and servers down the left, the
/// channels of the one picked beside them.
fn browser(ui: &mut Ui, input: &Input, b: &Browse, out: &mut Output) {
    const HEIGHT: f32 = 340.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.allocate_ui_with_layout(vec2(56.0, HEIGHT), Layout::top_down(Align::Center), |ui| {
            crate::ui::scroll::vertical().id_salt("overlay_browse_guilds").drag_to_scroll(false).auto_shrink([false, false]).max_height(HEIGHT).min_scrolled_height(HEIGHT).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
                ui.add_space(2.0);
                let mut place = |ui: &mut Ui, at: Option<discord::Id>, name: &str, icon: Option<TextureId>| {
                    let (r, resp) = ui.allocate_exact_size(vec2(56.0, 40.0), Sense::click());
                    let resp = resp.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand);
                    let tile = Rect::from_center_size(r.center(), vec2(36.0, 36.0));
                    let p = ui.painter();
                    if b.at == at {
                        p.rect_stroke(tile.expand(2.0), 12.0, Stroke::new(2.0_f32, TEXT_STRONG));
                    }
                    match icon {
                        Some(texture) => {
                            let mut picture = egui::epaint::RectShape::filled(tile, 10.0, Color32::WHITE);
                            picture.fill_texture_id = texture;
                            picture.uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                            p.add(picture);
                        }
                        None => {
                            p.rect_filled(tile, 10.0, if at.is_none() { BRAND } else { WHITE_8 });
                            let (text, font) = match at {
                                None => (icon::CHAT.to_string(), icon_font(18.0)),
                                Some(_) => (name.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect(), bold_font(14.0)),
                            };
                            p.text(tile.center(), Align2::CENTER_CENTER, text, font, TEXT_STRONG);
                        }
                    }
                    if resp.clicked() {
                        out.actions.push(Action::Browse(Some(at)));
                    }
                };
                place(ui, None, tr("Direct Messages"), None);
                for g in &b.guilds {
                    place(ui, Some(g.id), &g.name, g.icon.and_then(|k| (input.image)(k)));
                }
            });
        });
        ui.allocate_ui_with_layout(vec2(ui.available_width(), HEIGHT), Layout::top_down(Align::Min), |ui| {
            crate::ui::scroll::vertical().id_salt(("overlay_browse_channels", b.at.map(|g| g.0))).drag_to_scroll(false).auto_shrink([false, false]).max_height(HEIGHT).min_scrolled_height(HEIGHT).show_rows(ui, 30.0, b.channels.len(), |ui, rows| {
                for (id, name, unread) in &b.channels[rows] {
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    let here = input.model.chat.as_ref().is_some_and(|c| c.channel == *id);
                    if resp.hovered() || here {
                        ui.painter().rect_filled(r.shrink2(vec2(4.0, 1.0)), 6.0, WHITE_8);
                    }
                    let (font, color) = if *unread { (bold_font(14.0), TEXT_STRONG) } else { (medium(14.0), if here { TEXT_STRONG } else { TEXT_MUTED }) };
                    let name = crate::ui::elide_text_emoji(ui, name, &font, r.width() - 24.0);
                    ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, name, font, color);
                    if resp.clicked() {
                        out.actions.push(Action::OpenChat(*id));
                    }
                }
            });
        });
    });
}

/// The overlay chat: the channel's latest messages and a box to write in.
fn chat(ui: &mut Ui, state: &mut State, input: &Input, out: &mut Output) {
    let c = input.model.chat.as_ref();
    if let Some(c) = c.filter(|c| state.draft_channel != Some(c.channel.0)) {
        state.draft_channel = Some(c.channel.0);
        state.draft.clear();
        (state.answers, state.over) = (None, None);
        if std::mem::take(&mut state.names).asked.is_some() {
            out.actions.push(Action::Names(None));
        }
    }
    // (Discord drops a reply along with the message it was to.)
    if let (Some(c), Some((msg, _))) = (c, &state.answers) {
        if c.deleted(*msg) {
            state.answers = None;
        }
    }
    egui::Frame::none().fill(SURFACE_HIGHER.gamma_multiply(0.96)).stroke(Stroke::new(1.0_f32, BORDER)).rounding(16.0).show(ui, |ui| {
        ui.set_width(400.0);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        match c {
            Some(c) => chat_header(ui, c, input.model.browse.is_some(), out),
            None => chat_empty(ui, input, out),
        }
        if c.is_some() || input.model.browse.is_some() {
            ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0_f32, BORDER));
        }
        if let Some(b) = &input.model.browse {
            ui.add_space(8.0);
            browser(ui, input, b, out);
            ui.add_space(8.0);
            return;
        }
        let Some(c) = c else { return };
        if c.covered {
            return chat_hidden(ui, c, out);
        }
        crate::ui::scroll::vertical().id_salt(("overlay_chat", c.channel.0)).drag_to_scroll(false).stick_to_bottom(true).auto_shrink([false, false]).max_height(300.0).min_scrolled_height(300.0).show(
            ui,
            |ui| {
                ui.add_space(8.0);
                // (The pointer on the buttons stays with their message, though
                // they stand over the one above it, too.)
                let held = state.over.filter(|(_, bar)| ui.rect_contains_pointer(*bar)).map(|(id, _)| id);
                let mut over = None;
                for line in &c.messages {
                    let fill = ui.painter().add(egui::Shape::Noop);
                    let mut row = message(ui, input, line, false);
                    if !line.reactions.is_empty() {
                        row = row.union(reactions(ui, input, c, line, out));
                    }
                    let row = Rect::from_x_y_ranges(ui.max_rect().x_range(), row.y_range());
                    if held.map_or_else(|| ui.rect_contains_pointer(row), |id| id == line.id) {
                        ui.painter().set(fill, egui::Shape::rect_filled(row, 0.0, WHITE_4));
                        over = Some((line, row));
                    }
                }
                ui.add_space(8.0);
                let bar = over.and_then(|(line, row)| Some((line.id, message_buttons(ui, state, input, c, line, row, out)?)));
                state.over = bar;
            },
        );
        egui::Frame::none().inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 0.0, bottom: 12.0 }).show(ui, |ui| {
            if input.refused {
                // Windows wouldn't give the overlay the keyboard: Discord's
                // compatibility mode note, and a click opens the channel in RustCord.
                let text = tr("The overlay is running in compatibility mode for this game and cannot receive keyboard input. Switch to Discord outside of the game to send messages.");
                let note = note_box(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(text).font(FontId::proportional(13.0)).color(TEXT_MUTED)).wrap());
                });
                let open = ui.interact(note.rect, Id::new(("overlay_chat_reply", c.channel.0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                if open.clicked() {
                    out.actions.push(Action::Reply(c.channel));
                }
            } else if !c.can_send {
                note_box(ui, |ui| {
                    let text = tr("You do not have permission to send messages in this channel.");
                    ui.add(egui::Label::new(egui::RichText::new(text).font(FontId::proportional(13.0)).color(TEXT_MUTED)).wrap());
                });
            } else {
                message_box(ui, state, input, c, out);
            }
        });
    });
}

/// Instead of a chat that is hidden while you stream.
fn chat_hidden(ui: &mut Ui, c: &Chat, out: &mut Output) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(icon::EYE_SLASH).font(icon_font(32.0)).color(TEXT_MUTED));
        ui.add_space(8.0);
        ui.label(egui::RichText::new(tr("Hidden while you stream")).font(bold_font(16.0)).color(TEXT_STRONG));
        ui.add_space(16.0);
        if text_button(ui, icon::EYE, tr("Show"), false).clicked() {
            out.actions.push(Action::Uncover(c.channel));
        }
    });
    ui.add_space(24.0);
}

/// The buttons over the message the pointer is on: what you react with most,
/// and Reply. Where they are; `None` when there's nothing you may do.
fn message_buttons(ui: &mut Ui, state: &mut State, input: &Input, c: &Chat, line: &Line, row: Rect, out: &mut Output) -> Option<Rect> {
    // (Discord's message bar: 28 px buttons in 3 px, a 9 px gap with a line.)
    const CELL: f32 = 28.0;
    const GAP: f32 = 9.0;
    let reply = c.can_send && !input.refused;
    let gap = if reply && !c.quick.is_empty() { GAP } else { 0.0 };
    let wide = c.quick.len() as f32 * CELL + gap + if reply { CELL } else { 0.0 };
    if wide == 0.0 {
        return None;
    }
    let top = (row.top() - 20.0).max(ui.clip_rect().top() + 2.0);
    let bar = Rect::from_min_size(pos2(row.right() - 12.0 - wide - 6.0, top), vec2(wide + 6.0, CELL + 6.0));
    ui.painter().rect(bar, 8.0, SURFACE, Stroke::new(1.0_f32, WHITE_16));
    let mut x = bar.left() + 3.0;
    let mut cell = |ui: &Ui, key: usize, tip: &str| {
        let r = Rect::from_min_size(pos2(x, bar.top() + 3.0), vec2(CELL, CELL));
        x += CELL;
        let resp = ui.interact(r, Id::new(("overlay_message_button", line.id.0, key)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() {
            ui.painter().rect_filled(r, 6.0, WHITE_8);
        }
        if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
    };
    for (i, q) in c.quick.iter().enumerate() {
        let resp = cell(ui, i, "");
        emoji(ui, input, q, Rect::from_center_size(resp.rect.center(), vec2(20.0, 20.0)));
        if resp.clicked() {
            out.actions.push(Action::React { channel: c.channel, msg: line.id, emoji: q.emoji.clone() });
        }
    }
    if reply {
        if gap > 0.0 {
            let mid = bar.left() + 3.0 + c.quick.len() as f32 * CELL;
            ui.painter().vline(mid, bar.shrink(5.0).y_range(), Stroke::new(1.0_f32, WHITE_16));
        }
        let resp = cell(ui, usize::MAX, tr("Reply"));
        ui.painter().text(resp.rect.center(), Align2::CENTER_CENTER, icon::REPLY, icon_font(18.0), if resp.hovered() { TEXT_STRONG } else { TEXT_DEFAULT });
        if resp.clicked() {
            state.answers = Some((line.id, line.author.clone()));
            ui.memory_mut(|m| m.request_focus(chat_box(c.channel)));
        }
    }
    Some(bar)
}

/// The chat's message box.
pub(super) fn chat_box(channel: discord::Id) -> Id {
    Id::new(("overlay_chat_box", channel.0))
}

fn emoji(ui: &Ui, input: &Input, e: &Emoji, r: Rect) {
    if let Some(t) = (input.image)(e.picture) {
        ui.painter().image(t, r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    }
}

/// The reactions under a message; a click adds yours or takes it back.
fn reactions(ui: &mut Ui, input: &Input, c: &Chat, line: &Line, out: &mut Output) -> Rect {
    let margin = egui::Margin { left: 56.0, right: 12.0, top: 4.0, bottom: 2.0 };
    let shown = egui::Frame::none().inner_margin(margin).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (i, r) in line.reactions.iter().enumerate() {
                let count = ui.painter().layout_no_wrap(r.count.to_string(), bold_font(12.0), if r.mine { Color32::WHITE } else { TEXT_MUTED });
                let (at, resp) = ui.allocate_exact_size(vec2(6.0 + 16.0 + 5.0 + count.size().x + 7.0, 24.0), Sense::hover());
                // (Where you may not react, yours can still be taken back.)
                let resp = if r.mine || !c.quick.is_empty() {
                    ui.interact(at, Id::new(("overlay_reaction", line.id.0, i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand)
                } else {
                    resp
                };
                let (fill, edge) = match (r.mine, resp.hovered()) {
                    (true, _) => (BRAND.gamma_multiply(0.25), BRAND),
                    (false, true) => (WHITE_16, WHITE_16),
                    (false, false) => (WHITE_8, Color32::TRANSPARENT),
                };
                ui.painter().rect(at, 8.0, fill, Stroke::new(1.0_f32, edge));
                emoji(ui, input, &r.with, Rect::from_center_size(pos2(at.left() + 14.0, at.center().y), vec2(16.0, 16.0)));
                ui.painter().galley(pos2(at.left() + 27.0, at.center().y - count.size().y / 2.0), count, TEXT_MUTED);
                if resp.clicked() {
                    out.actions.push(Action::React { channel: c.channel, msg: line.id, emoji: r.with.emoji.clone() });
                }
            }
        });
    });
    shown.response.rect
}

fn note_box(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> egui::Response {
    egui::Frame::none()
        .fill(Color32::from_rgb(0x10, 0x10, 0x13))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .rounding(8.0)
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        })
        .response
}

/// The overlay chat's message box. A click in it takes the keyboard from
/// the game (the overlay's thread does that when `typing` is set); Enter
/// sends (Shift + Enter starts a new line), and sending, Esc or a click
/// elsewhere gives the keyboard back.
fn message_box(ui: &mut Ui, state: &mut State, input: &Input, c: &Chat, out: &mut Output) {
    let id = chat_box(c.channel);
    // The "@name" the caret is in, and who it could be.
    let caret = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()).map(|r| r.primary.index).filter(|_| ui.memory(|m| m.has_focus(id)));
    let typed = caret.and_then(|caret| crate::ui::query_at(&state.draft, caret)).filter(|(sigil, ..)| *sigil == '@').map(|(_, at, typed)| (at, typed));
    if state.names.shut.is_some() && state.names.shut != typed.as_ref().map(|(at, _)| *at) {
        state.names.shut = None;
    }
    let typed = typed.filter(|(at, _)| state.names.shut != Some(*at));
    let asked = typed.as_ref().map(|(_, typed)| typed.clone());
    if asked != state.names.asked {
        state.names.at = 0;
        state.names.asked.clone_from(&asked);
        out.actions.push(Action::Names(asked.clone()));
    }
    let people = asked.as_deref().map(|typed| people_called(c, typed)).unwrap_or_default();
    let mut taken = None;
    if !people.is_empty() {
        let (at, none) = (&mut state.names.at, egui::Modifiers::NONE);
        *at = (*at).min(people.len() - 1);
        ui.input_mut(|i| {
            if i.consume_key(none, egui::Key::ArrowDown) {
                *at = (*at + 1) % people.len();
            }
            if i.consume_key(none, egui::Key::ArrowUp) {
                *at = (*at + people.len() - 1) % people.len();
            }
            if i.consume_key(none, egui::Key::Enter) | i.consume_key(none, egui::Key::Tab) {
                taken = Some(*at);
            }
            if i.consume_key(none, egui::Key::Escape) {
                state.names.shut = typed.as_ref().map(|(at, _)| *at);
            }
        });
    }
    let shut = state.names.shut.is_some();
    let take = |ui: &Ui, draft: &mut String, person: &Person| {
        let (Some((at, _)), Some(caret)) = (&typed, caret) else { return };
        let end = put_name(draft, *at, caret, &person.tag);
        let mut edit = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        edit.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(egui::text::CCursor::new(end))));
        edit.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
        ui.ctx().request_repaint();
    };
    if let Some(person) = taken.and_then(|at| people.get(at)) {
        take(ui, &mut state.draft, person);
    } else if ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        let text = state.draft.trim();
        if !text.is_empty() {
            out.actions.push(Action::Send { channel: c.channel, text: text.to_string(), answers: state.answers.take().map(|(msg, _)| msg) });
        }
        state.draft.clear();
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    if let Some((_, name)) = &state.answers {
        let stop = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let stop = small_button(ui, icon::CLOSE, tr("Cancel"), false).clicked();
                    ui.add_space(8.0);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add_space(2.0);
                        ui.label(egui::RichText::new(tr("Replying to ")).font(FontId::proportional(13.0)).color(TEXT_MUTED));
                        ui.add(egui::Label::new(egui::RichText::new(name).font(medium(13.0)).color(TEXT_STRONG)).truncate());
                    });
                    stop
                })
                .inner
            })
            .inner;
        ui.add_space(6.0);
        if stop {
            state.answers = None;
        }
    }
    let frame = egui::Frame::none().fill(WHITE_8).stroke(Stroke::new(1.0_f32, BORDER)).rounding(8.0).inner_margin(egui::Margin::symmetric(12.0, 10.0)).show(ui, |ui| {
        crate::ui::scroll::vertical().id_salt(("overlay_chat_box_scroll", c.channel.0)).drag_to_scroll(false).max_height(120.0).stick_to_bottom(true).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut state.draft)
                    .id(id)
                    .frame(false)
                    .desired_rows(1)
                    .desired_width(f32::INFINITY)
                    .margin(Vec2::ZERO)
                    .font(FontId::proportional(14.0))
                    .text_color(TEXT_DEFAULT)
                    .hint_text(egui::RichText::new(&c.placeholder).font(FontId::proportional(14.0)).color(TEXT_MUTED))
                    .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter)),
            );
        });
    });
    if !people.is_empty() && taken.is_none() && !shut {
        // (The arrows, Tab and Esc are the list's, not egui's way to the next widget.)
        let keys = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, keys));
        if let Some(person) = names(ui, input, &people, &mut state.names.at, frame.response.rect) {
            take(ui, &mut state.draft, person);
        }
    }
    let typing = ui.memory(|m| m.has_focus(id));
    out.typing |= typing;
    if typing && input.fullscreen {
        ui.add_space(6.0);
        let text = tr("In exclusive fullscreen, the game may minimize while you type.");
        ui.add(egui::Label::new(egui::RichText::new(text).font(FontId::proportional(12.0)).color(TEXT_MUTED)).wrap());
    }
}

/// Who `typed` could be. Until RustCord has looked these letters up, those
/// it found for the ones before, as far as they still fit.
fn people_called<'a>(c: &'a Chat, typed: &str) -> Vec<&'a Person> {
    let (known, typed) = (c.people_for == typed, typed.to_lowercase());
    c.people.iter().filter(|p| known || [&p.name, &p.tag].iter().any(|n| n.to_lowercase().contains(&typed))).collect()
}

/// Puts "@name " where the "@" at `at` up to the caret was. Gives where the
/// caret goes, after it (all in characters).
fn put_name(draft: &mut String, at: usize, caret: usize, name: &str) -> usize {
    let after: String = draft.chars().skip(caret).collect();
    let mut text: String = draft.chars().take(at).collect();
    text.push('@');
    text.push_str(name);
    text.push(' ');
    let end = text.chars().count();
    text.push_str(after.strip_prefix(' ').unwrap_or(&after));
    *draft = text;
    end
}

/// Over the message box: who the "@name" being typed could be. The one clicked.
fn names<'a>(ui: &Ui, input: &Input, people: &[&'a Person], at: &mut usize, over: Rect) -> Option<&'a Person> {
    const ROW: f32 = 32.0;
    let mut taken = None;
    egui::Area::new(Id::new("overlay_chat_names")).order(Order::Foreground).pivot(Align2::LEFT_BOTTOM).fixed_pos(over.left_top() - vec2(0.0, 6.0)).show(ui.ctx(), |ui| {
        egui::Frame::none().fill(SURFACE).stroke(Stroke::new(1.0_f32, WHITE_16)).rounding(8.0).inner_margin(4.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for (i, p) in people.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(over.width() - 8.0, ROW), Sense::click());
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                    *at = i;
                }
                if i == *at {
                    ui.painter().rect_filled(r, 6.0, WHITE_8);
                }
                if let Some((id, picture)) = p.user {
                    let face = Rect::from_center_size(pos2(r.left() + 18.0, r.center().y), vec2(20.0, 20.0));
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(face), |ui| avatar(ui, input, Some(picture), id.0, &p.name, 20.0, false));
                }
                // (A role or "everyone" has no name besides.)
                let tag = ui.painter().layout_no_wrap(if p.user.is_some() { p.tag.clone() } else { String::new() }, FontId::proportional(12.0), TEXT_MUTED);
                let tag_wide = tag.size().x.min(r.width() * 0.4);
                let font = medium(14.0);
                let left = r.left() + if p.user.is_some() { 36.0 } else { 10.0 };
                let name = crate::ui::elide_text_emoji(ui, &p.name, &font, r.right() - 16.0 - tag_wide - left);
                ui.painter().text(pos2(left, r.center().y), Align2::LEFT_CENTER, name, font, if i == *at { TEXT_STRONG } else { TEXT_DEFAULT });
                let corner = pos2(r.right() - 8.0 - tag_wide, r.center().y - tag.size().y / 2.0);
                ui.painter().with_clip_rect(r).galley(corner, tag, TEXT_MUTED);
                if resp.clicked() {
                    taken = Some(*p);
                }
            }
        });
    });
    taken
}

fn chat_header(ui: &mut Ui, c: &Chat, browsing: bool, out: &mut Output) {
    egui::Frame::none().inner_margin(egui::Margin::symmetric(12.0, 10.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if small_button(ui, icon::CLOSE, tr("Close overlay chat"), false).clicked() {
                    out.actions.push(Action::CloseChat);
                }
                // Another channel or server, without leaving the game.
                if small_button(ui, icon::HASH, tr("Switch channel"), browsing).clicked() {
                    out.actions.push(Action::Browse((!browsing).then_some(c.guild)));
                }
                if c.recent.len() > 1 {
                    let resp = small_button(ui, icon::CHEVRON_DOWN, tr("Recent overlay chats"), false);
                    let popup = Id::new("overlay_recent_chats");
                    if resp.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(popup));
                    }
                    egui::popup::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                        ui.set_min_width(200.0);
                        ui.label(egui::RichText::new(tr("Recent overlay chats")).font(bold_font(12.0)).color(TEXT_MUTED));
                        for (id, name) in &c.recent {
                            if ui.add(egui::Button::new(egui::RichText::new(name).color(TEXT_DEFAULT)).frame(false)).clicked() {
                                out.actions.push(Action::OpenChat(*id));
                            }
                        }
                    });
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Label::new(egui::RichText::new(&c.title).font(bold_font(16.0)).color(TEXT_STRONG)).truncate());
                        if let Some(s) = &c.subtitle {
                            ui.add(egui::Label::new(egui::RichText::new(s).font(FontId::proportional(12.0)).color(TEXT_MUTED)).truncate());
                        }
                    });
                });
            });
        });
    });
}

/// `in_game`: over the game itself, with shadows under its text (and without
/// what it answers, its reactions and its buttons). Where it is.
fn message(ui: &mut Ui, input: &Input, line: &Line, in_game: bool) -> Rect {
    let margin = egui::Margin { left: 12.0, right: 12.0, top: if line.grouped { 2.0 } else { 10.0 }, bottom: 0.0 };
    let shown = egui::Frame::none().inner_margin(margin).show(ui, |ui| {
        if let Some((who, said)) = line.answers.as_ref().filter(|_| !in_game) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(28.0);
                ui.label(egui::RichText::new(icon::REPLY).font(icon_font(12.0)).color(TEXT_MUTED));
                ui.label(egui::RichText::new(who).font(medium(12.0)).color(TEXT_DEFAULT));
                ui.add(egui::Label::new(egui::RichText::new(said).font(FontId::proportional(12.0)).color(TEXT_MUTED)).truncate());
            });
            ui.add_space(2.0);
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if line.grouped {
                // (An avatar's width and the space after it.)
                ui.add_space(44.0);
            } else {
                avatar(ui, input, line.avatar, line.id.0, &line.author, 32.0, false);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if !line.grouped {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        shadowed(ui, egui::Label::new(egui::RichText::new(&line.author).font(medium(14.0)).color(TEXT_STRONG)), in_game);
                        shadowed(ui, egui::Label::new(egui::RichText::new(&line.time).font(FontId::proportional(11.0)).color(if in_game { TEXT_DEFAULT } else { TEXT_MUTED })), in_game);
                    });
                }
                shadowed(ui, egui::Label::new(egui::RichText::new(&line.text).font(FontId::proportional(14.0)).color(if in_game { TEXT_STRONG } else { TEXT_DEFAULT })).wrap(), in_game);
            });
        });
    });
    shown.response.rect
}

/// An avatar (or a tile with the name's first letter while it loads),
/// with the ring around it while they speak.
fn avatar(ui: &mut Ui, input: &Input, key: Option<ImageKey>, seed: u64, name: &str, size: f32, speaking: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let p = ui.painter();
    match key.and_then(|k| (input.image)(k)) {
        Some(t) => {
            p.image(t, r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        None => {
            let c = TILE_COLORS[(seed >> 22) as usize % TILE_COLORS.len()];
            p.circle_filled(r.center(), size / 2.0, Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
            let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            p.text(r.center(), Align2::CENTER_CENTER, initial, bold_font(size * 0.42), Color32::WHITE);
        }
    }
    if speaking {
        crate::ui::speaking_ring::circle(p, r.center(), size / 2.0 + 1.0, 2.0, 1.0);
    }
}

/// Discord's name pill: rgba(19, 19, 24, .8) with a subtle border.
fn pill(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::none().fill(SHADE).stroke(Stroke::new(1.0_f32, BORDER)).rounding(16.0).inner_margin(egui::Margin::symmetric(8.0, 4.0)).show(ui, |ui| {
        ui.set_min_height(14.0);
        ui.horizontal_centered(add);
    });
}

fn live_tag(ui: &mut Ui, clickable: bool) -> egui::Response {
    let text = tr("LIVE").to_uppercase();
    let galley = ui.painter().layout_no_wrap(text, bold_font(10.0), Color32::WHITE);
    let (r, resp) = ui.allocate_exact_size(galley.size() + vec2(8.0, 2.0), if clickable { Sense::click() } else { Sense::hover() });
    let hover = clickable && resp.hovered();
    ui.painter().rect_filled(r, 4.0, if hover { Color32::from_rgb(0xff, 0x5c, 0x5f) } else { Color32::from_rgb(0xed, 0x42, 0x45) });
    ui.painter().galley(r.min + vec2(4.0, 1.0), galley, Color32::WHITE);
    if clickable {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Discord's 48 px round overlay button.
fn round_button(ui: &mut Ui, glyph: &str, tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    let resp = resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().circle(r.center(), 24.0, if resp.hovered() { SHADE_HOVER } else { SHADE }, Stroke::new(1.0_f32, BORDER));
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(24.0), TEXT_STRONG);
    resp
}

/// Discord's small overlay buttons ("overlay-primary" while `on`, else "overlay-secondary").
fn text_button(ui: &mut Ui, glyph: &str, text: &str, on: bool) -> egui::Response {
    let fg = if on { Color32::BLACK } else { Color32::WHITE };
    let label = ui.painter().layout_no_wrap(text.to_string(), medium(14.0), fg);
    let size = vec2(12.0 + 16.0 + 6.0 + label.size().x + 12.0, 32.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let (fill, stroke) = match (on, resp.hovered()) {
        (true, false) => (crate::ui::button::OVERLAY_PRIMARY[0], BORDER),
        (true, true) => (crate::ui::button::OVERLAY_PRIMARY[1], BORDER),
        (false, false) => (SECONDARY, WHITE_16),
        (false, true) => (SECONDARY_HOVER, WHITE_16),
    };
    ui.painter().rect(r, 8.0, fill, Stroke::new(1.0_f32, stroke));
    ui.painter().text(pos2(r.left() + 12.0 + 8.0, r.center().y), Align2::CENTER_CENTER, glyph, icon_font(16.0), fg);
    ui.painter().galley(pos2(r.left() + 12.0 + 16.0 + 6.0, r.center().y - label.size().y / 2.0), label, fg);
    resp
}

/// The 24 px round buttons beside a widget (brand-coloured while `on`).
fn small_button(ui: &mut Ui, glyph: &str, tip: &str, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let resp = resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand);
    let border = if on { BRAND } else { WHITE_8 };
    ui.painter().circle(r.center(), 12.0, if resp.hovered() { SHADE_HOVER } else { SHADE_STRONG }, Stroke::new(1.0_f32, border));
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(12.0), if on { BRAND } else { TEXT_STRONG });
    resp
}

/// The lock shortcut under the close button.
fn keycaps_pill(ui: &mut Ui, keys: &[String]) {
    let galley = ui.painter().layout_no_wrap(keys.join(" + "), bold_font(12.0), TEXT_STRONG);
    let (r, _) = ui.allocate_exact_size(keycaps_size(ui, keys), Sense::hover());
    ui.painter().rect(r, 8.0, SHADE, Stroke::new(1.0_f32, BORDER));
    ui.painter().galley(r.center() - galley.size() / 2.0, galley, TEXT_STRONG);
}

fn keycaps_size(ui: &Ui, keys: &[String]) -> Vec2 {
    let size = ui.painter().layout_no_wrap(keys.join(" + "), bold_font(12.0), TEXT_STRONG).size();
    vec2(48.0f32.max(size.x + 8.0), size.y + 4.0)
}

/// A sentence with "{keybind}" in it, the keys drawn as keycaps.
fn keybind_sentence(ui: &mut Ui, sentence: &str, keys: &[String]) {
    let (before, after) = sentence.split_once("{keybind}").unwrap_or((sentence, ""));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let font = FontId::proportional(14.0);
        if !before.trim().is_empty() {
            ui.label(egui::RichText::new(before.trim()).font(font.clone()).color(TEXT_DEFAULT));
        }
        for k in keys {
            egui::Frame::none().fill(WHITE_8).stroke(Stroke::new(1.0_f32, WHITE_16)).rounding(4.0).inner_margin(egui::Margin::symmetric(4.0, 0.0)).show(ui, |ui| {
                ui.label(egui::RichText::new(k).font(bold_font(12.0)).color(TEXT_STRONG));
            });
        }
        if !after.trim().is_empty() {
            ui.label(egui::RichText::new(after.trim()).font(font).color(TEXT_DEFAULT));
        }
    });
}

/// Text cut off after `rows` lines with an ellipsis.
fn clamped(text: &str, rows: usize, font: FontId, color: Color32, width: f32) -> egui::Label {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    egui::Label::new(job)
}

/// An on/off switch like Discord's.
fn switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let bg = if *on { VOICE_GREEN } else { Color32::from_rgb(0x4e, 0x50, 0x58) };
    ui.painter().rect_filled(rect, 12.0, bg);
    let x = if *on { rect.right() - 12.0 } else { rect.left() + 12.0 };
    ui.painter().circle_filled(pos2(x, rect.center().y), 9.0, Color32::WHITE);
    crate::ui::switch_mark(ui, pos2(x, rect.center().y), *on, bg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Discord's dashed widget outline.
fn dashed_outline(ui: &Ui, rect: Rect, radius: f32, stroke: Stroke) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let mut points = Vec::with_capacity(4 * 9 + 1);
    let corners = [(rect.right_top() + vec2(-r, r), -90.0f32), (rect.right_bottom() + vec2(-r, -r), 0.0), (rect.left_bottom() + vec2(r, -r), 90.0), (rect.left_top() + vec2(r, r), 180.0)];
    for (c, start) in corners {
        for i in 0..=8 {
            let a = (start + i as f32 * 90.0 / 8.0).to_radians();
            points.push(c + vec2(a.cos(), a.sin()) * r);
        }
    }
    points.push(points[0]);
    ui.painter().extend(egui::Shape::dashed_line(&points, stroke, 6.0, 4.0));
}
