//! User Settings, laid out like Discord's own (2026) settings window: your
//! card and a search box at the top of the sidebar, then General, Billing,
//! Experience, Games & Apps and Other sections, RustCord's own pages
//! (Rencord, Themes, About) and Log Out.
//!
//! Settings that belong to your Discord account are read from and written to
//! `GET/PATCH /users/@me/settings` (so they match the official apps), or, for
//! the ones only Discord's newer store has, `settings-proto/1` (`set_proto`);
//! the per-device ones (zoom, notifications, sounds, Streamer Mode,
//! accessibility…) are saved locally in `prefs.json`.

use super::button::{Button, Size};
use super::plugin_search;
use super::{paint_avatar, toggle_switch};
use crate::app::{RustCord, SettingsTab};
use crate::dates::Clock;
use crate::hibernate::GameMode;
use crate::style::{bold_font, icon, icon_font, overlay, Theme};
use crate::voice_call::InputProfile;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, CollapsingHeader, Color32, FontId, Frame, Grid, Key, Layout, Margin, Order, Rect, RichText,
    Sense, Slider, Stroke, TextEdit, Ui,
};
use discord::model::Id;
use discord::settings_proto::Leaf;
use rencord::{SettingDef, SettingKind, SettingValue};
use serde_json::{json, Value};

/// Discord's interface languages: locale, flag (a pair of regional
/// indicators; Mexico's stands for Latin American Spanish) and name.
const LOCALES: &[(&str, &str, &str)] = &[
    ("id", "\u{1F1EE}\u{1F1E9}", "Bahasa Indonesia"),
    ("da", "\u{1F1E9}\u{1F1F0}", "Dansk"),
    ("de", "\u{1F1E9}\u{1F1EA}", "Deutsch"),
    ("en-GB", "\u{1F1EC}\u{1F1E7}", "English, UK"),
    ("en-US", "\u{1F1FA}\u{1F1F8}", "English, USA"),
    ("es-ES", "\u{1F1EA}\u{1F1F8}", "Español"),
    ("es-419", "\u{1F1F2}\u{1F1FD}", "Español, LATAM"),
    ("fr", "\u{1F1EB}\u{1F1F7}", "Français"),
    ("hr", "\u{1F1ED}\u{1F1F7}", "Hrvatski"),
    ("it", "\u{1F1EE}\u{1F1F9}", "Italiano"),
    ("lt", "\u{1F1F1}\u{1F1F9}", "Lietuviškai"),
    ("hu", "\u{1F1ED}\u{1F1FA}", "Magyar"),
    ("nl", "\u{1F1F3}\u{1F1F1}", "Nederlands"),
    ("no", "\u{1F1F3}\u{1F1F4}", "Norsk"),
    ("pl", "\u{1F1F5}\u{1F1F1}", "Polski"),
    ("pt-BR", "\u{1F1E7}\u{1F1F7}", "Português do Brasil"),
    ("ro", "\u{1F1F7}\u{1F1F4}", "Română"),
    ("fi", "\u{1F1EB}\u{1F1EE}", "Suomi"),
    ("sv-SE", "\u{1F1F8}\u{1F1EA}", "Svenska"),
    ("vi", "\u{1F1FB}\u{1F1F3}", "Tiếng Việt"),
    ("tr", "\u{1F1F9}\u{1F1F7}", "Türkçe"),
    ("cs", "\u{1F1E8}\u{1F1FF}", "Čeština"),
    ("el", "\u{1F1EC}\u{1F1F7}", "Ελληνικά"),
    ("bg", "\u{1F1E7}\u{1F1EC}", "български"),
    ("ru", "\u{1F1F7}\u{1F1FA}", "Русский"),
    ("uk", "\u{1F1FA}\u{1F1E6}", "Українська"),
    ("hi", "\u{1F1EE}\u{1F1F3}", "हिन्दी"),
    ("th", "\u{1F1F9}\u{1F1ED}", "ไทย"),
    ("zh-CN", "\u{1F1E8}\u{1F1F3}", "中文"),
    ("ja", "\u{1F1EF}\u{1F1F5}", "日本語"),
    ("zh-TW", "\u{1F1F9}\u{1F1FC}", "繁體中文"),
    ("ko", "\u{1F1F0}\u{1F1F7}", "한국어"),
];

fn value_text(v: &SettingValue) -> String {
    match v {
        SettingValue::Text(s) => s.clone(),
        SettingValue::Number(n) => n.to_string(),
        SettingValue::Bool(b) => b.to_string(),
    }
}

/// Generic widget for a declarative plugin setting. Returns the new value if changed.
/// `words`: the plugin search's, tinted in its label and description.
pub(super) fn setting_widget(ui: &mut Ui, t: &Theme, salt: usize, def: &SettingDef, current: SettingValue, words: &[String]) -> Option<SettingValue> {
    let mut out = None;
    let body = egui::TextStyle::Body.resolve(ui.style());
    let label = |color: Color32| plugin_search::marked(t, crate::i18n::tr(def.label), words, false, body.clone(), color, f32::INFINITY);
    match &def.kind {
        SettingKind::Bool { .. } => {
            let mut on = matches!(current, SettingValue::Bool(true));
            ui.horizontal(|ui| {
                if toggle_switch(ui, &mut on, t).changed() {
                    out = Some(SettingValue::Bool(on));
                }
                ui.add_space(6.0);
                ui.label(label(t.header_primary));
            });
        }
        SettingKind::Text { multiline, placeholder, .. } => {
            ui.label(label(t.header_primary));
            let mut s = value_text(&current);
            let r = if *multiline {
                ui.add(TextEdit::multiline(&mut s).hint_text(*placeholder).desired_rows(3).desired_width(f32::INFINITY).code_editor())
            } else {
                ui.add(TextEdit::singleline(&mut s).hint_text(*placeholder).desired_width(f32::INFINITY))
            };
            if r.changed() {
                out = Some(SettingValue::Text(s));
            }
        }
        SettingKind::Number { min, max, .. } => {
            let mut n = match current {
                SettingValue::Number(n) => n,
                _ => *min,
            };
            if ui.add(Slider::new(&mut n, *min..=*max).text(label(ui.visuals().text_color()))).changed() {
                out = Some(SettingValue::Number(n));
            }
        }
        SettingKind::Select { options, .. } => {
            let cur = value_text(&current);
            let cur_label = options.iter().find(|(v, _)| *v == cur).map(|(_, l)| *l).unwrap_or(cur.as_str());
            ui.horizontal(|ui| {
                ui.label(label(t.header_primary));
                crate::ui::select::Select::from_id_salt(("setting", salt, def.key)).width(220.0).selected_text(cur_label).show_ui(ui, |ui| {
                    for (value, label) in options.iter() {
                        if crate::ui::select::option(ui, cur == *value, *label).clicked() {
                            out = Some(SettingValue::Text(value.to_string()));
                        }
                    }
                });
            });
        }
        SettingKind::Button => {
            if Button::critical(def.label).size(Size::Sm).show(ui, t).clicked() {
                out = Some(SettingValue::Bool(true));
            }
        }
    }
    if !def.description.is_empty() {
        ui.label(plugin_search::marked(t, crate::i18n::tr(def.description), words, false, FontId::proportional(12.0), t.text_muted, f32::INFINITY));
    }
    ui.add_space(8.0);
    out
}

fn swatch(ui: &mut Ui, [r, g, b, a]: [u8; 4]) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, crate::style::rgba(r, g, b, a));
}

/// A 48 px colour-theme circle: the gradient (or `plain`), a blurple ring
/// when picked, the name as a tooltip.
/// The RGB colour choice's swatch: the hue wheel it goes round, as a disc.
fn rgb_swatch(ui: &mut Ui, t: &Theme, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let (c, r) = (rect.center(), 22.0);
    let mut mesh = egui::Mesh::default();
    let centre = Color32::from_gray(if t.light { 245 } else { 235 });
    mesh.colored_vertex(c, centre);
    let n = 72u32;
    for i in 0..n {
        let k = i as f32 / n as f32;
        let a = k * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * r, crate::rgb::accent(k));
    }
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    let ring = if selected { Stroke::new(2.5_f32, t.accent) } else if resp.hovered() { Stroke::new(1.5_f32, t.interactive_hover) } else { Stroke::new(1.0_f32, t.border_subtle) };
    ui.painter().circle_stroke(c, r + if selected { 2.5 } else { 0.5 }, ring);
    if selected {
        ui.painter().circle_filled(c, 10.0, Color32::from_black_alpha(90));
        ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, icon_font(16.0), Color32::WHITE);
    }
    // (A name, like the other colour themes' tooltips: "RGB" in every language.)
    resp.on_hover_text("RGB")
}

fn color_swatch(ui: &mut Ui, t: &Theme, g: Option<&crate::style::Gradient>, plain: Color32, selected: bool, name: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let c = rect.center();
    let r = 22.0;
    match g {
        Some(g) => {
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(c, g.color_at(c, rect));
            let n = 64u32;
            // Rings, so multi-stop gradients bend where they should.
            for ring in 1..=4 {
                let rr = r * ring as f32 / 4.0;
                for i in 0..n {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    let p = c + vec2(a.cos(), a.sin()) * rr;
                    mesh.colored_vertex(p, g.color_at(p, rect));
                }
            }
            for i in 0..n {
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
            }
            for ring in 0..3u32 {
                let (a0, b0) = (1 + ring * n, 1 + (ring + 1) * n);
                for i in 0..n {
                    let j = (i + 1) % n;
                    mesh.add_triangle(a0 + i, b0 + i, b0 + j);
                    mesh.add_triangle(a0 + i, b0 + j, a0 + j);
                }
            }
            ui.painter().add(egui::Shape::mesh(mesh));
        }
        None => {
            ui.painter().circle_filled(c, r, plain);
        }
    }
    let ring = if selected { Stroke::new(2.5_f32, t.accent) } else if resp.hovered() { Stroke::new(1.5_f32, t.interactive_hover) } else { Stroke::new(1.0_f32, t.border_subtle) };
    ui.painter().circle_stroke(c, r + if selected { 2.5 } else { 0.5 }, ring);
    if selected {
        ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, icon_font(16.0), Color32::WHITE);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr(name))
}

/// A page's big title on RustCord's own pages (Discord's section title style).
pub(super) fn heading(ui: &mut Ui, t: &Theme, text: &str) {
    let text = crate::i18n::tr(text);
    ui.label(RichText::new(text).font(crate::style::medium(24.0)).color(t.header_primary));
    ui.add_space(16.0);
}

/// The answer to a "verify it's you" step as Discord checks it. Authenticator
/// apps show codes in groups ("123 456") and backup codes are often copied with
/// a dash, so spaces and dashes are dropped from both; a password is sent as typed.
pub(crate) fn mfa_answer(kind: &str, typed: &str) -> String {
    match kind {
        "totp" | "backup" => typed.chars().filter(|c| !c.is_whitespace() && *c != '-').collect(),
        _ => typed.to_string(),
    }
}

#[test]
fn mfa_codes_drop_grouping_but_passwords_do_not() {
    assert_eq!(mfa_answer("totp", " 123 456 "), "123456");
    assert_eq!(mfa_answer("backup", "abcd-1234"), "abcd1234");
    assert_eq!(mfa_answer("password", " pass word "), " pass word ");
}

/// A group label inside a section (Discord: 16 px semibold, e.g. "Default Themes").
pub(super) fn subheading(ui: &mut Ui, t: &Theme, text: &str) {
    let text = crate::i18n::tr(text);
    ui.add_space(8.0);
    mark_sought(ui, t, text);
    ui.label(RichText::new(text).font(bold_font(16.0)).color(t.header_primary));
    ui.add_space(8.0);
}

/// The hairline between two sections.
fn divider(ui: &mut Ui, t: &Theme) {
    ui.add_space(32.0);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
    ui.add_space(32.0);
}

/// egui memory: the section of the open page the sidebar marks.
fn active_id() -> egui::Id {
    egui::Id::new("settings_section_active")
}

fn jump_id() -> egui::Id {
    egui::Id::new("settings_jump")
}

fn tops_id() -> egui::Id {
    egui::Id::new("settings_section_tops")
}

/// Scroll Settings → Appearance to its Streamer Mode section when it's next drawn.
pub(super) fn jump_to_streamer_mode(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(jump_id(), STREAMER_MODE_SECTION));
}

/// Streamer Mode's section on the Appearance page.
const STREAMER_MODE_SECTION: usize = 7;

/// One line of text from `left` (its middle at `y`), ending in "…" where it
/// would pass `max_w` (the sidebar's labels in a narrow window). Its width.
pub(super) fn text_line(ui: &Ui, left: f32, y: f32, text: &str, font: FontId, color: Color32, max_w: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let g = ui.painter().layout_job(job);
    let w = g.size().x;
    ui.painter().galley(pos2(left, y - g.size().y / 2.0), g, color);
    w
}

/// Start section `i` of the open page (the sidebar lists a page's sections
/// under it: clicking one scrolls here, and scrolling marks the one in view).
pub(super) fn section(ui: &mut Ui, t: &Theme, i: usize, title: &str) {
    let title = crate::i18n::tr(title);
    if i > 0 {
        divider(ui, t);
    }
    let top = ui.cursor().top();
    if ui.data(|d| d.get_temp::<usize>(jump_id())) == Some(i) {
        ui.scroll_to_rect(Rect::from_min_size(pos2(ui.cursor().left(), top - 24.0), vec2(1.0, 1.0)), Some(Align::TOP));
        ui.data_mut(|d| d.remove::<usize>(jump_id()));
    }
    ui.data_mut(|d| {
        let tops = d.get_temp_mut_or_default::<Vec<f32>>(tops_id());
        if tops.len() <= i {
            tops.resize(i + 1, f32::MAX);
        }
        tops[i] = top;
    });
    ui.label(RichText::new(title).font(crate::style::medium(24.0)).color(t.header_primary));
    ui.add_space(16.0);
}

/// Discord's switch: blurple when on.
pub(super) fn switch(ui: &mut Ui, t: &Theme, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let how = ui.ctx().animate_bool(resp.id, *on);
    let off = overlay(0.24);
    let bg = Color32::from_rgb(
        egui::lerp(off.r() as f32..=t.accent.r() as f32, how) as u8,
        egui::lerp(off.g() as f32..=t.accent.g() as f32, how) as u8,
        egui::lerp(off.b() as f32..=t.accent.b() as f32, how) as u8,
    );
    ui.painter().rect_filled(rect, 12.0, if how > 0.0 { bg } else { off });
    if !*on {
        ui.painter().rect_stroke(rect, 12.0, Stroke::new(1.0_f32, t.border_subtle));
    }
    let x = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), how);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, Color32::WHITE);
    super::switch_mark(ui, pos2(x, rect.center().y), *on, if *on { t.accent } else { Color32::from_gray(110) });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A row's left side: title (16 px medium) with the description under it.
fn row_text(ui: &mut Ui, t: &Theme, title: &str, desc: &str, width: f32, dim: bool) {
    let (title, desc) = (crate::i18n::tr(title), crate::i18n::tr(desc));
    mark_sought(ui, t, title);
    let fade = |c: Color32| if dim { c.gamma_multiply(0.5) } else { c };
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.add(egui::Label::new(RichText::new(title).font(crate::style::medium(16.0)).color(fade(t.header_primary))).wrap());
        if !desc.is_empty() {
            ui.add_space(2.0);
            ui.add(egui::Label::new(RichText::new(desc).size(14.0).color(fade(t.text_muted))).wrap());
        }
    });
}

/// The narrowest a row's text gets beside its control: on a narrower page
/// (a narrow window) the control goes under the text instead.
const MIN_ROW_TEXT: f32 = 220.0;

/// A row's text with `side` on its right (`side_w` wide, laid out right to
/// left), or under the text when the page hasn't room for both.
fn side_row<R>(ui: &mut Ui, t: &Theme, title: &str, desc: &str, dim: bool, side_w: f32, side: impl FnOnce(&mut Ui) -> R) {
    let w = ui.available_width() - side_w;
    if w >= MIN_ROW_TEXT {
        ui.horizontal_top(|ui| {
            row_text(ui, t, title, desc, w, dim);
            ui.with_layout(Layout::right_to_left(Align::Min), side);
        });
    } else {
        row_text(ui, t, title, desc, ui.available_width(), dim);
        ui.add_space(8.0);
        ui.horizontal(side);
    }
    ui.add_space(16.0);
}

/// Discord's settings row: title, description under it, switch on the right.
/// Returns the new value when flipped.
pub(super) fn toggle_row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, on: bool) -> Option<bool> {
    let title = crate::i18n::tr(title);
    let mut v = on;
    let mut changed = false;
    ui.horizontal_top(|ui| {
        let w = ui.available_width() - 56.0;
        row_text(ui, t, title, desc, w, false);
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            changed = switch(ui, t, &mut v).changed();
        });
    });
    ui.add_space(16.0);
    changed.then_some(v)
}

/// Why a row can't be changed here.
#[derive(Clone, Copy, PartialEq)]
enum Locked {
    /// An account setting RustCord can't write yet: the tag opens discord.com.
    Web,
    /// Something the app itself would have to do, which RustCord doesn't yet.
    Soon,
    /// Always on (Discord shows it greyed too).
    Always,
}

/// A row from Discord's settings that RustCord shows but can't change:
/// greyed like Discord's own disabled rows, with why on the right.
fn locked_row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, why: Locked) {
    let why_text = crate::i18n::tr(match why {
        Locked::Web => "Change on discord.com",
        Locked::Soon => "Not in RustCord yet",
        Locked::Always => "Always on",
    });
    let side_w = ui.painter().layout_no_wrap(why_text.to_string(), FontId::proportional(13.0), t.text_muted).size().x + 24.0;
    side_row(ui, t, title, desc, true, side_w, |ui| match why {
        Locked::Web => {
            let link = ui
                .add(egui::Label::new(RichText::new(why_text).size(13.0).color(t.text_link)).selectable(false).sense(Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(crate::i18n::tr("Opens Discord in your browser, where you can change this."));
            if link.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://discord.com/channels/@me"));
            }
        }
        Locked::Soon | Locked::Always => {
            ui.label(RichText::new(why_text).size(13.0).color(t.text_muted));
        }
    });
}

fn web(ui: &mut Ui, t: &Theme, title: &str, desc: &str) {
    locked_row(ui, t, title, desc, Locked::Web);
}

fn soon(ui: &mut Ui, t: &Theme, title: &str, desc: &str) {
    locked_row(ui, t, title, desc, Locked::Soon);
}

/// Title and description with a button on the right, centred on the text
/// beside it as Discord's are. True when clicked.
pub(super) fn button_row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, label: &str, kind: ButtonKind) -> bool {
    let title = crate::i18n::tr(title);
    let button = Button::new(kind, label);
    let size = vec2(button.measure(ui), Size::Md.height());
    let mut clicked = false;
    if ui.available_width() - size.x - 16.0 < MIN_ROW_TEXT {
        // No room beside the text: the button goes under it.
        row_text(ui, t, title, desc, ui.available_width(), false);
        ui.add_space(8.0);
        let clicked = button.show(ui, t).clicked();
        ui.add_space(16.0);
        return clicked;
    }
    ui.horizontal_top(|ui| {
        let right = ui.max_rect().right();
        // The text keeps clear of the button, with a 16 px gap.
        let w = ui.available_width() - size.x - 16.0;
        let text = ui.scope(|ui| row_text(ui, t, title, desc, w, false)).response.rect;
        let top = (text.center().y - size.y / 2.0).max(text.top());
        let rect = Rect::from_min_size(pos2(right - size.x, top).round(), size);
        clicked = button.put(ui, t, rect).clicked();
    });
    ui.add_space(16.0);
    clicked
}

/// A radio choice (Discord's: a ring, filled blurple when picked, the label
/// and an optional description). True when clicked.
fn radio_row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, selected: bool) -> bool {
    let (title, desc) = (crate::i18n::tr(title), crate::i18n::tr(desc));
    // (The description may wrap: the row is as tall as it needs.)
    let desc_galley = (!desc.is_empty()).then(|| ui.painter().layout(desc.to_string(), FontId::proportional(14.0), t.text_muted, ui.available_width() - 32.0));
    let h = desc_galley.as_ref().map_or(26.0, |g| 28.0 + g.size().y);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let c = pos2(rect.left() + 10.0, rect.top() + 13.0);
    if selected {
        ui.painter().circle_filled(c, 10.0, t.accent);
        ui.painter().circle_filled(c, 4.0, Color32::WHITE);
    } else {
        ui.painter().circle_stroke(c, 9.0, Stroke::new(1.5_f32, if resp.hovered() { t.header_primary } else { t.interactive_normal }));
    }
    let x = rect.left() + 32.0;
    ui.painter().text(pos2(x, rect.top() + 13.0), Align2::LEFT_CENTER, title, FontId::proportional(16.0), t.header_primary);
    if let Some(g) = desc_galley {
        ui.painter().galley(pos2(x, rect.top() + 26.0), g, t.text_muted);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Small grey text under a group.
pub(super) fn note(ui: &mut Ui, t: &Theme, text: &str) {
    let text = crate::i18n::tr(text);
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(t.text_muted)).wrap());
    ui.add_space(12.0);
}

/// Discord's "Related Settings" card: an icon, a title and what's there, a
/// chevron. True when clicked.
pub(super) fn related(ui: &mut Ui, t: &Theme, icon_name: &str, title: &str, desc: &str) -> bool {
    let (title, desc) = (crate::i18n::tr(title), crate::i18n::tr(desc));
    subheading(ui, t, "Related Settings");
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect.expand2(vec2(8.0, 0.0)), 8.0, overlay(0.06));
    }
    let badge = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(36.0, 36.0));
    ui.painter().circle_filled(badge.center(), 18.0, overlay(0.12));
    if let Some(src) = super::settings_icons::icon(icon_name, t.header_primary) {
        egui::Image::new(src).paint_at(ui, Rect::from_center_size(badge.center(), vec2(20.0, 20.0)));
    }
    ui.painter().text(pos2(rect.left() + 48.0, rect.center().y - 10.0), Align2::LEFT_CENTER, title, crate::style::medium(16.0), t.header_primary);
    text_line(ui, rect.left() + 48.0, rect.center().y + 11.0, desc, FontId::proportional(14.0), t.text_muted, rect.width() - 76.0);
    ui.painter().text(pos2(rect.right() - 10.0, rect.center().y), Align2::CENTER_CENTER, "›", FontId::proportional(22.0), t.interactive_normal);
    ui.add_space(8.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Discord's slider with marks. Returns the mark picked, when it changed.
fn marks_slider(ui: &mut Ui, t: &Theme, title: &str, desc: &str, marks: &[&str], at: usize) -> Option<usize> {
    let (title, desc) = (crate::i18n::tr(title), crate::i18n::tr(desc));
    mark_sought(ui, t, title);
    ui.label(RichText::new(title).font(crate::style::medium(16.0)).color(t.header_primary));
    if !desc.is_empty() {
        ui.add(egui::Label::new(RichText::new(desc).size(14.0).color(t.text_muted)).wrap());
    }
    ui.add_space(22.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
    let track = Rect::from_min_max(pos2(rect.left() + 8.0, rect.center().y - 4.0), pos2(rect.right() - 8.0, rect.center().y + 4.0));
    let n = marks.len().max(2) - 1;
    let mut picked = None;
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        let i = (((p.x - track.left()) / track.width()).clamp(0.0, 1.0) * n as f32).round() as usize;
        if i != at {
            picked = Some(i);
        }
    }
    let at = picked.unwrap_or(at);
    ui.painter().rect_filled(track, 4.0, overlay(0.24));
    for (i, m) in marks.iter().enumerate() {
        let x = track.left() + track.width() * i as f32 / n as f32;
        ui.painter().vline(x, (track.top() - 6.0)..=(track.top() - 2.0), Stroke::new(1.0_f32, overlay(0.4)));
        ui.painter().text(pos2(x, track.top() - 16.0), Align2::CENTER_CENTER, crate::i18n::tr(m), FontId::proportional(11.0), if i == at { t.header_primary } else { t.text_muted });
    }
    let x = track.left() + track.width() * at as f32 / n as f32;
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(x, track.bottom())), 4.0, t.accent);
    ui.painter().rect_filled(Rect::from_center_size(pos2(x, rect.center().y), vec2(10.0, 24.0)), 3.0, Color32::WHITE);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.add_space(20.0);
    picked
}

/// Game Overlay > Voice Widget > Max Users Displayed: Discord's slider from
/// Off to 25, marked every 5. Returns the number picked, when it changed.
fn users_slider(ui: &mut Ui, t: &Theme, at: u32) -> Option<u32> {
    const MAX: u32 = 25;
    ui.label(RichText::new(crate::i18n::tr("Max Users Displayed")).font(crate::style::medium(16.0)).color(t.header_primary));
    ui.add_space(22.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
    let track = Rect::from_min_max(pos2(rect.left() + 8.0, rect.center().y - 4.0), pos2(rect.right() - 8.0, rect.center().y + 4.0));
    let x_of = |n: u32| track.left() + track.width() * n as f32 / MAX as f32;
    let picked = resp
        .interact_pointer_pos()
        .filter(|_| resp.dragged() || resp.clicked())
        .map(|p| (((p.x - track.left()) / track.width()).clamp(0.0, 1.0) * MAX as f32).round() as u32)
        .filter(|n| *n != at);
    let at = picked.unwrap_or(at).min(MAX);
    ui.painter().rect_filled(track, 4.0, overlay(0.24));
    for n in (0..=MAX).step_by(5) {
        let label = if n == 0 { crate::i18n::tr("Off").to_string() } else { n.to_string() };
        ui.painter().vline(x_of(n), (track.top() - 6.0)..=(track.top() - 2.0), Stroke::new(1.0_f32, overlay(0.4)));
        ui.painter().text(pos2(x_of(n), track.top() - 16.0), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if n == at { t.header_primary } else { t.text_muted });
    }
    let x = x_of(at);
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(x, track.bottom())), 4.0, t.accent);
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(10.0, 24.0));
    ui.painter().rect_filled(knob, 3.0, Color32::WHITE);
    if at % 5 != 0 {
        ui.painter().text(pos2(x, rect.bottom() + 8.0), Align2::CENTER_CENTER, at.to_string(), FontId::proportional(11.0), t.header_primary);
    }
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.add_space(20.0);
    picked
}

/// Title and description with a dropdown on the right. Returns the option
/// picked, when it changed.
pub(super) fn choice_row(ui: &mut Ui, t: &Theme, id: &str, title: &str, desc: &str, options: &[&str], current: usize) -> Option<usize> {
    let mut pick = None;
    side_row(ui, t, title, desc, false, 236.0, |ui| {
        let w = ui.available_width().min(196.0);
        crate::ui::select::Select::from_id_salt(("settings_choice", id)).width(w).selected_text(crate::i18n::tr(options.get(current).copied().unwrap_or(""))).show_ui(ui, |ui| {
            for (i, o) in options.iter().enumerate() {
                if crate::ui::select::option(ui, i == current, crate::i18n::tr(o)).clicked() && i != current {
                    pick = Some(i);
                }
            }
        });
    });
    pick
}

/// A keyboard key, as Discord's shortcut list draws it.
fn keycap(ui: &mut Ui, t: &Theme, key: &str) {
    let g = ui.painter().layout_no_wrap(key.to_string(), bold_font(12.0), t.header_primary);
    let (rect, _) = ui.allocate_exact_size(vec2(g.size().x + 16.0, 26.0), Sense::hover());
    ui.painter().rect_filled(rect, 5.0, overlay(0.16));
    ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.max), egui::Rounding { nw: 0.0, ne: 0.0, sw: 5.0, se: 5.0 }, overlay(0.12));
    ui.painter().galley(rect.center() - g.size() / 2.0 - vec2(0.0, 1.0), g, t.header_primary);
}

/// A keyboard key that records a new keybind when clicked.
fn keycap_button(ui: &mut Ui, t: &Theme, key: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(key.to_string(), bold_font(12.0), t.header_primary);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 16.0, 26.0), Sense::click());
    let fill = if resp.hovered() { overlay(0.26) } else { overlay(0.16) };
    ui.painter().rect_filled(rect, 5.0, fill);
    ui.painter().rect_filled(Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.max), egui::Rounding { nw: 0.0, ne: 0.0, sw: 5.0, se: 5.0 }, overlay(0.12));
    ui.painter().galley(rect.center() - g.size() / 2.0 - vec2(0.0, 1.0), g, t.header_primary);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Discord's button looks: settings pages share [`super::button`]'s.
pub(super) use super::button::Look as ButtonKind;

/// A button as wide as its label, where the layout puts it: the medium one
/// Discord's settings rows and dialogs use (40 px, a 16 px label, at least
/// 100 px wide).
pub(super) fn action_button(ui: &mut Ui, t: &Theme, label: &str, kind: ButtonKind) -> egui::Response {
    Button::new(kind, label).show(ui, t)
}

pub(super) fn secondary_button(ui: &mut Ui, t: &Theme, label: &str) -> egui::Response {
    action_button(ui, t, label, ButtonKind::Secondary)
}

pub(super) fn primary_button(ui: &mut Ui, t: &Theme, label: &str) -> egui::Response {
    action_button(ui, t, label, ButtonKind::Primary)
}

/// One page of the sidebar: its sections are listed under it while it's open.
struct Page {
    tab: SettingsTab,
    label: &'static str,
    /// A name in `settings_icons`, or a glyph of the icon font.
    icon: &'static str,
    subs: &'static [&'static str],
}

const fn page(tab: SettingsTab, label: &'static str, icon: &'static str, subs: &'static [&'static str]) -> Page {
    Page { tab, label, icon, subs }
}

/// The sidebar, as Discord's (2026): group, pages, each page's sections.
/// System's sections. Discord's General (what the title bar's X does) is
/// left out on macOS, which has no tray icon (see `RustCord::tray_available`).
/// egui memory: the toggle keybind (`hotkey::Toggle`) being recorded.
const TOGGLE_RECORDING: &str = "settings_toggle_recording";

const SYSTEM_SECTIONS: &[&str] = &["General", "Window Layouts", "Backup", "Game Mode", "Custom Keybinds", "Default Keybinds"];

/// Voice & Video's sections.
const VOICE_SECTIONS: &[&str] = &["Voice", "Camera", "Streaming", "Streaming Devices", "Sounds", "Audio Mixer", "Soundboard", "Advanced"];

const NAV: &[(&str, &[Page])] = &[
    (
        "General",
        &[
            page(SettingsTab::Account, "Account", "account", &["Account Info", "Password & Security", "Account Status", "Family Centre"]),
            page(SettingsTab::DataPrivacy, "Data & Privacy", "privacy", &["How Discord Uses My Data", "Profile Privacy"]),
            page(SettingsTab::Messaging, "Messaging Permissions", "messaging", &["Content Filters", "Spam Filters", "Direct Messages", "Friend Requests", "Connected Games", "Ignore & Block"]),
            page(SettingsTab::Notifications, "Notifications", "notifications", &["Overview", "Sounds", "Quiet Mode", "Badges", "Email", "Advanced"]),
        ],
    ),
    (
        "Billing",
        &[
            page(SettingsTab::Nitro, "Nitro", "nitro", &[]),
            page(SettingsTab::ServerBoost, "Server Boost", "boost", &[]),
            page(SettingsTab::Subscriptions, "Subscriptions", "subscriptions", &[]),
            page(SettingsTab::GiftInventory, "Gift Inventory", "gift", &["Redeem Codes", "The Gifting Badge", "Gifts I Purchased"]),
            page(SettingsTab::Billing, "Billing", "billing", &["Payment Methods", "Transaction History"]),
        ],
    ),
    (
        "Experience",
        &[
            page(SettingsTab::VoiceVideo, "Voice & Video", "voice", VOICE_SECTIONS),
            page(SettingsTab::Appearance, "Appearance", "appearance", &["Theme", "UI Themes", "App Icon", "Messages", "Chat Box", "Typing Effects", "Search", "Streamer Mode", "Layout"]),
            page(SettingsTab::Accessibility, "Accessibility", "accessibility", &["Text Readability", "Visual Density", "Colour & Contrast", "Reduced Motion", "Audio & Screen Reader"]),
            page(SettingsTab::System, "System", "system", SYSTEM_SECTIONS),
            page(SettingsTab::Language, "Language & Time", "language", &[]),
        ],
    ),
    (
        "Games & Apps",
        &[
            page(SettingsTab::ActivityPrivacy, "Activity Privacy", "activity", &["What Activity I Share", "Where I Share Activity", "Activity Joining"]),
            page(SettingsTab::RegisteredGames, "Registered Games", icon::GAME_CONTROLLER, &[]),
            // (Windows only: where RustCord has an overlay.)
            page(SettingsTab::GameOverlay, "Game Overlay", icon::DESKTOP, &["Overview", "General", "Widgets", "Voice Widget", "Chat Widget", "Notifications", "Games"]),
            page(SettingsTab::Connections, "Connected Apps", "connections", &["Connections", "Authorised Apps"]),
        ],
    ),
    ("Other", &[page(SettingsTab::Developer, "Developer", "developer", &[])]),
    (
        "RustCord",
        &[
            page(SettingsTab::Plugins, "Rencord Plugins", icon::PLUGIN, &[]),
            page(SettingsTab::Themes, "Themes", "appearance", &[]),
            page(SettingsTab::ProcessViewer, "Process Viewer", "developer", &[]),
            page(SettingsTab::RamBoard, "RAM Leaderboard", "trophy", &[]),
            // (Listed only where they can be sent from.)
            page(SettingsTab::TeamMessages, "Team Messages", icon::ANNOUNCEMENT, &[]),
            page(SettingsTab::Experimental, "Experimental", "experimental", &[]),
            page(SettingsTab::About, "About", icon::HELP, &[]),
        ],
    ),
];

/// Settings worth finding by their own name: the page and section they're in.
/// The search box above the pages and the command palette look here too.
const SINGLE: &[(SettingsTab, usize, &[&str])] = &[
    (SettingsTab::Account, 1, &["Log out of all known devices"]),
    (SettingsTab::DataPrivacy, 0, &["Show that I use RustCord"]),
    (SettingsTab::DataPrivacy, 1, &["Share my full profile with"]),
    (SettingsTab::Messaging, 2, &["Direct Message (DM) Permissions"]),
    (SettingsTab::Messaging, 3, &["Friend Request Permissions"]),
    (SettingsTab::Messaging, 5, &["Blocked accounts", "Ignored accounts"]),
    (SettingsTab::Notifications, 0, &["Enable Desktop Notifications"]),
    (SettingsTab::Notifications, 1, &["Notification Volume", "Your Own Sounds"]),
    (SettingsTab::Notifications, 2, &["Let Calls Ring", "Quiet Hours"]),
    (SettingsTab::Notifications, 3, &["Enable Unread Message Badge"]),
    (SettingsTab::VoiceVideo, 0, &["Microphone Volume", "Speaker Volume", "Microphone Boost", "Input Sensitivity", "Input Profile"]),
    (SettingsTab::VoiceVideo, 0, &["Noise Suppression", "Echo Cancellation", "Automatic Gain Control", "Input Mode", "Speaking Ring"]),
    (SettingsTab::VoiceVideo, 1, &["Always preview video", "Mirror my own camera"]),
    (SettingsTab::VoiceVideo, 2, &["Show Stream Previews", "Stream Info Overlay"]),
    (SettingsTab::VoiceVideo, 3, &["Stream Output Device", "Stream Audio Input", "Streaming Devices"]),
    (SettingsTab::VoiceVideo, 4, &["Voice chimes"]),
    (SettingsTab::VoiceVideo, 6, &["Your Own Entrance Sound"]),
    (SettingsTab::VoiceVideo, 7, &["Leave calls when alone", "Debug logging"]),
    (SettingsTab::Appearance, 0, &["Same as Device Theme", "Default Themes", "Colour Themes", "Accent Colour", "Single Colours", "Font"]),
    (SettingsTab::Appearance, 0, &["Background Picture", "Share Your Look", "Zoom Level", "Emoji Style", "Window Transparency"]),
    (SettingsTab::Appearance, 3, &["Show spoiler content", "Show user avatars", "Show Favourites server"]),
    (SettingsTab::Appearance, 4, &["Spellcheck", "Show send message button"]),
    (SettingsTab::Accessibility, 0, &["Text size in chat", "Always underline links", "Display Name Styles"]),
    (SettingsTab::Accessibility, 1, &["Chat Message Display", "Space Between Message Groups", "Rounded Corners"]),
    (SettingsTab::Accessibility, 2, &["Saturation", "Enable High Contrast Mode", "Role Colours"]),
    (SettingsTab::Accessibility, 3, &["Open and close animations", "Play animated emojis", "Play sticker animations"]),
    (SettingsTab::Accessibility, 4, &["Text-to-speech rate", "Show image descriptions"]),
    (SettingsTab::System, 0, &["Automatically open RustCord when your computer starts up", "Safe Mode", "Open Discord Links in RustCord"]),
    (SettingsTab::System, 2, &["Back Up Settings", "Restore Settings"]),
    (SettingsTab::System, 3, &["Single games", "Save memory in the tray"]),
    (SettingsTab::System, 4, KEYBINDS),
    (SettingsTab::Language, 0, &["Time format"]),
    (SettingsTab::RegisteredGames, 0, &["Detect Running Games", "Add my games to Recent Activity"]),
    (SettingsTab::GameOverlay, 0, &["Enable Overlay", "Only show in games", "Overlay Position"]),
    (SettingsTab::GameOverlay, 4, &["Keep it on screen in game"]),
    (SettingsTab::Developer, 0, &["Developer Mode"]),
    (SettingsTab::Themes, 0, &["Load a Theme", "Local Themes", "QuickCSS"]),
    (SettingsTab::ProcessViewer, 0, &["High Performance Mode", "Battery Saver"]),
    (SettingsTab::Experimental, 0, &["Spam Warnings", "Request Log"]),
    (SettingsTab::About, 0, &["Update automatically", "Check for new versions", "Get beta updates"]),
];

/// System → Custom Keybinds (the shortcuts for any app are Windows only).
const KEYBINDS: &[&str] = if cfg!(windows) { &["Push to Talk", "Push to Mute", "Toggle Mute", "Toggle Deafen", "Toggle Screen Share", "Toggle Streamer Mode"] } else { &["Push to Talk"] };

/// Those of `tab`: the section and the name.
fn singles(tab: SettingsTab) -> impl Iterator<Item = (usize, &'static str)> {
    SINGLE.iter().filter(move |(t, ..)| *t == tab).flat_map(|(_, section, names)| names.iter().map(move |name| (*section, *name)))
}

/// Whether the sidebar has `tab` here: Team Messages only where they can be
/// sent from, the overlay only where RustCord has one.
fn listed(tab: SettingsTab) -> bool {
    (tab != SettingsTab::TeamMessages || crate::team_message::send::able()) && (tab != SettingsTab::GameOverlay || cfg!(any(windows, target_os = "linux", target_os = "macos")))
}

/// Every page of Settings (its name and icon), for the command palette.
pub(super) fn pages() -> impl Iterator<Item = (SettingsTab, &'static str, &'static str)> {
    std::iter::once((SettingsTab::Profiles, "Profiles", icon::PROFILE)).chain(NAV.iter().flat_map(|(_, pages)| pages.iter()).filter(|p| listed(p.tab)).map(|p| (p.tab, p.label, p.icon)))
}

/// Every section of them: its page (with name and icon), number and title.
pub(super) fn sections() -> impl Iterator<Item = (SettingsTab, &'static str, &'static str, usize, &'static str)> {
    NAV.iter().flat_map(|(_, pages)| pages.iter()).filter(|p| listed(p.tab)).flat_map(|p| p.subs.iter().enumerate().map(move |(i, s)| (p.tab, p.label, p.icon, i, *s)))
}

/// The single settings as well (`SINGLE`), as `sections` gives them.
pub(super) fn single_settings() -> impl Iterator<Item = (SettingsTab, &'static str, &'static str, usize, &'static str)> {
    NAV.iter().flat_map(|(_, pages)| pages.iter()).filter(|p| listed(p.tab)).flat_map(|p| singles(p.tab).map(move |(i, s)| (p.tab, p.label, p.icon, i, s)))
}

/// Has Settings open at section `i` of the page it's about to show.
pub(super) fn jump_to(ctx: &egui::Context, i: usize) {
    super::standing::close_page(ctx);
    ctx.data_mut(|d| {
        d.insert_temp(jump_id(), i);
        d.insert_temp(active_id(), i);
    });
}

/// A single setting (its English name) the open page brings into view: the
/// search and the command palette go to the setting, not only its section.
#[derive(Clone, Copy)]
struct Sought {
    name: &'static str,
    /// When it was asked for (egui's time).
    asked: f64,
    /// When the page drew it: a bar marks it for a moment.
    found: Option<f64>,
}

/// How long the bar stays, and how much of that it takes to fade (seconds).
const SOUGHT_BAR: (f64, f64) = (3.0, 0.4);

/// Settings that are only there while another one is a certain way: that one
/// is shown when they aren't.
const SOUGHT_ELSE: [(&str, &str); 3] =
    [("Noise Suppression", "Input Profile"), ("Echo Cancellation", "Input Profile"), ("Automatic Gain Control", "Input Profile")];

fn sought_id() -> egui::Id {
    egui::Id::new("settings_sought")
}

/// Has Settings open at the setting `name`, in section `i` of its page.
pub(super) fn jump_to_setting(ctx: &egui::Context, i: usize, name: &'static str) {
    jump_to(ctx, i);
    let asked = ctx.input(|i| i.time);
    ctx.data_mut(|d| d.insert_temp(sought_id(), Sought { name, asked, found: None }));
}

/// The name of a setting is about to be drawn here (`title`, translated).
pub(super) fn mark_sought(ui: &Ui, t: &Theme, title: &str) {
    let Some(sought) = ui.data(|d| d.get_temp::<Sought>(sought_id())).filter(|s| title == crate::i18n::tr(s.name)) else { return };
    let (now, at) = (ui.input(|i| i.time), ui.cursor().min);
    if sought.found.is_none() {
        // (With what's above it in view too: its section's title, mostly.)
        ui.scroll_to_rect(Rect::from_min_size(at - vec2(0.0, 120.0), vec2(1.0, 1.0)), Some(Align::TOP));
        ui.data_mut(|d| d.insert_temp(sought_id(), Sought { found: Some(now), ..sought }));
    }
    let left = sought.found.unwrap_or(now) + SOUGHT_BAR.0 - now;
    if left <= 0.0 {
        ui.data_mut(|d| d.remove::<Sought>(sought_id()));
        return;
    }
    let fade = (left / SOUGHT_BAR.1).min(1.0) as f32;
    ui.painter().rect_filled(Rect::from_min_size(at - vec2(14.0, 0.0), vec2(3.0, 20.0)), 1.5, t.accent.gamma_multiply(fade));
    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((left - SOUGHT_BAR.1).max(0.0)));
}

/// The open page was drawn: a setting it didn't have isn't looked for on
/// (it gets a moment, as the page may wait for your Discord settings).
fn forget_sought(ctx: &egui::Context) {
    let Some(sought) = ctx.data(|d| d.get_temp::<Sought>(sought_id())).filter(|s| s.found.is_none()) else { return };
    if let Some((_, name)) = SOUGHT_ELSE.iter().find(|(name, _)| *name == sought.name) {
        ctx.data_mut(|d| d.insert_temp(sought_id(), Sought { name, ..sought }));
        ctx.request_repaint();
    } else if ctx.input(|i| i.time) - sought.asked > 2.0 {
        ctx.data_mut(|d| d.remove::<Sought>(sought_id()));
    }
}

/// A sidebar icon in a 20 px box centred on `c`.
pub(super) fn nav_icon(ui: &Ui, name: &str, c: egui::Pos2, color: Color32) {
    match super::settings_icons::icon(name, color) {
        Some(src) => {
            egui::Image::new(src).paint_at(ui, Rect::from_center_size(c, vec2(20.0, 20.0)));
        }
        None => {
            ui.painter().text(c, Align2::CENTER_CENTER, name, icon_font(18.0), color);
        }
    }
}

/// What `key` of the older settings (`/users/@me/settings`) is in the newer
/// ones, which READY brings: Discord's website reads them there and never asks
/// for the older, so RustCord doesn't either until a page of Settings changes
/// one. `None`: they aren't here yet, or don't hold it.
fn newer_setting(settings: &discord::settings_proto::RawSettings, key: &str) -> Option<bool> {
    let path: &[u64] = match key {
        "gif_auto_play" => &[6, 11],
        "render_embeds" => &[6, 12],
        "render_reactions" => &[6, 13],
        "animate_emoji" => &[6, 14],
        "show_current_game" => &[11, 3],
        _ => return None,
    };
    // (One that was never changed isn't in them: all of these start as on.)
    (!settings.is_empty()).then(|| settings.bool(path).unwrap_or(true))
}

impl RustCord {
    /// A boolean from your Discord settings (`default` until they've loaded).
    pub fn discord_setting(&self, key: &str, default: bool) -> bool {
        match self.api_results.get("us:settings") {
            Some(Ok(v)) => v.get(key).and_then(Value::as_bool).unwrap_or(default),
            _ => newer_setting(&self.account_proto, key).unwrap_or(default),
        }
    }

    fn setting_value(&self, key: &str) -> Option<Value> {
        match self.api_results.get("us:settings") {
            Some(Ok(v)) => v.get(key).cloned(),
            _ => None,
        }
    }

    /// Change one of your Discord settings (shown at once, saved in the background).
    pub(crate) fn set_discord_setting(&mut self, key: &str, value: Value) {
        if let Some(l) = value.as_str().filter(|_| key == "locale") {
            discord::http::set_account_locale(l);
            crate::i18n::set_locale(l);
        }
        if let Some(Ok(v)) = self.api_results.get_mut("us:settings") {
            v[key] = value.clone();
        }
        self.apply_discord_settings();
        self.api("us:patch", reqwest::Method::PATCH, "/users/@me/settings", Some(json!({ key: value })));
    }

    /// Change one of your Discord settings that only exists in Discord's newer
    /// settings store (`path`: its field numbers; see `settings_proto`).
    pub(crate) fn set_proto(&mut self, path: &[u64], leaf: Leaf) {
        match self.account_proto.set(path, leaf) {
            Ok(patch) => {
                self.apply_proto_settings();
                self.api("us:proto", reqwest::Method::PATCH, "/users/@me/settings-proto/1", Some(json!({ "settings": patch })));
            }
            Err(e) => self.toast(crate::i18n::trf("Couldn't change that setting: {e}", &[("e", &e)]), true),
        }
    }

    /// Have your Discord settings arrived (so a switch shows the real value)?
    pub(crate) fn proto_ready(&self) -> bool {
        self.demo || !self.account_proto.is_empty()
    }

    /// A switch bound to one of those settings. `invert`: the switch shows the
    /// opposite of what's stored ("opted out"); `default`: the stored value
    /// while it has never been set; `wrapped`: whether the schema stores it as
    /// a BoolValue (most) or a plain bool.
    #[allow(clippy::too_many_arguments)]
    fn proto_toggle(&mut self, ui: &mut Ui, t: &Theme, path: &[u64], title: &str, desc: &str, invert: bool, default: bool, wrapped: bool) {
        if !self.proto_ready() {
            locked_row(ui, t, title, desc, Locked::Web);
            return;
        }
        let stored = self.account_proto.bool(path).unwrap_or(default);
        if let Some(v) = toggle_row(ui, t, title, desc, stored != invert) {
            let store = v != invert;
            self.set_proto(path, if wrapped { Leaf::BoolValue(store) } else { Leaf::Bool(store) });
        }
    }

    /// A dropdown bound to one of those settings: `options` are (stored
    /// value, label); `default` is the value shown while it was never set.
    fn proto_choice(&mut self, ui: &mut Ui, t: &Theme, path: &[u64], title: &str, desc: &str, options: &[(u64, &str)], default: u64) {
        if !self.proto_ready() {
            locked_row(ui, t, title, desc, Locked::Web);
            return;
        }
        let stored = self.account_proto.uint(path).unwrap_or(default);
        let current = options.iter().position(|(v, _)| *v == stored).unwrap_or(0);
        let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
        let id = path.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".");
        if let Some(i) = choice_row(ui, t, &id, title, desc, &labels, current) {
            self.set_proto(path, Leaf::Enum(options[i].0));
        }
    }

    /// Settings RustCord follows itself (animated emoji…).
    pub fn apply_discord_settings(&mut self) {
        // A partial settings response mustn't turn animations back on.
        let emoji = self.discord_setting("animate_emoji", self.prefs.animate_emoji);
        let gifs = self.discord_setting("gif_auto_play", self.prefs.gif_auto_play);
        let stickers = self.sticker_animation().map_or(self.prefs.animate_stickers, |n| n.min(2) as u8);
        if (emoji, gifs, stickers) != (self.prefs.animate_emoji, self.prefs.gif_auto_play, self.prefs.animate_stickers) {
            self.prefs.animate_emoji = emoji;
            self.prefs.gif_auto_play = gifs;
            self.prefs.animate_stickers = stickers;
            self.save_prefs();
        }
        // "Share my activity" may have changed (or just become known): games
        // and the detected one come or go with it (only sent when changed).
        self.sync_rpc_presence();
        self.custom_rpc_publish();
    }

    /// "Play sticker animations" (0 always, 1 on interaction, 2 never), as
    /// Discord keeps it: in your protobuf settings (`text_and_images`,
    /// field 15; unset means always), which Discord's apps read. The old
    /// JSON settings' copy can be out of date; it's only used until the
    /// protobuf ones have arrived.
    fn sticker_animation(&self) -> Option<u64> {
        if self.account_proto.is_empty() {
            self.setting_value("animate_stickers").and_then(|v| v.as_u64())
        } else {
            Some(self.account_proto.uint(&[6, 15]).unwrap_or(0))
        }
    }

    /// Save the RustCord-only preferences and apply them.
    pub(crate) fn save_prefs(&self) {
        crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        crate::features::apply_prefs(&self.prefs);
    }

    pub fn settings_window(&mut self, ctx: &egui::Context) {
        // Saved settings coming back from Discord.
        match self.api_take("us:patch") {
            Some(Ok(v)) if v.is_object() => {
                self.api_results.insert("us:settings".into(), Ok(v));
                self.apply_discord_settings();
            }
            Some(Err(e)) => {
                self.toast(crate::i18n::trf("Couldn't save that setting: {e}", &[("e", &e)]), true);
                self.api("us:settings", reqwest::Method::GET, "/users/@me/settings", None);
            }
            _ => {}
        }
        // A change to the newer settings store: what RustCord shows is already the
        // new value, so only a failure needs handling (ask for the real ones).
        if let Some(Err(e)) = self.api_take("us:proto") {
            self.toast(crate::i18n::trf("Couldn't save that setting: {e}", &[("e", &e)]), true);
            self.api("us:proto-get", reqwest::Method::GET, "/users/@me/settings-proto/1", None);
        }
        if let Some(Ok(v)) = self.api_take("us:proto-get") {
            if let Some(all) = v["settings"].as_str().and_then(|b| discord::settings_proto::decode(b).ok()) {
                self.apply_account_settings(all, false);
            }
        }
        // Opening Settings reads them afresh (another app may have changed them).
        let opened_id = egui::Id::new("settings_was_open");
        let was_open = ctx.data(|d| d.get_temp::<bool>(opened_id).unwrap_or(false));
        if was_open != self.settings_open {
            ctx.data_mut(|d| d.insert_temp(opened_id, self.settings_open));
            if self.settings_open {
                // Opened with the keyboard, the message box behind would keep
                // what's typed, and Enter would send it.
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
            }
            if self.settings_open && !self.demo {
                self.api("us:proto-get", reqwest::Method::GET, "/users/@me/settings-proto/1", None);
            }
        }
        self.better_sessions_view_tick(ctx);
        if !self.settings_open {
            self.asks_log_out = false;
            return;
        }
        if self.settings_tab != SettingsTab::System {
            crate::keybinds::stop_recording(ctx);
        }
        self.api_get_once("us:settings", "/users/@me/settings");
        self.api_get_once("us:me", "/users/@me");
        self.api_get_once("us:connections", "/users/@me/connections");
        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        // (A Connections or Keyboard Shortcuts dialog takes Escape and outside clicks itself.)
        // (So do the popups of Settings → Profiles, and the invite window.)
        let profile_popup = self.profile_editor.popup_open() || self.tag_picker.is_some() || self.emoji_picker.is_some() || self.custom_status_dialog.is_some() || self.badge_window.is_some() || self.whats_new;
        // (And the soundboard picker Entrance Sounds opens.)
        // (And a plugin's window on Rencord Plugins.)
        let plugins = self.settings_tab == SettingsTab::Plugins;
        let dialog = super::connections::dialog_open(ctx) || self.shortcuts_open || profile_popup || self.invites.window.is_some() || self.soundboard_open() || (plugins && self.plugin_search.window.is_some()) || self.team_desk.confirm || self.restoring.is_some() || self.asks_log_out || super::standing::window_open(ctx);
        let picker = self.soundboard_open();
        // An open drop-down or popover takes Escape first, as in Server Settings.
        let popup = ctx.memory(|m| m.any_popup_open());
        // (Escape on Rencord Plugins shuts the search's suggestions, clears it
        // or leaves a category first.)
        let mut close = !dialog && !popup && !(plugins && self.plugin_search.takes_escape(ctx)) && crate::keybinds::recording(ctx).is_none() && ctx.input(|i| i.key_pressed(Key::Escape));
        // Dimmed app behind.
        crate::style::backdrop(ctx, "settings_bg", Order::Foreground, 170);
        // Discord: the window sits 40 px inside the app's, 1220 px wide at most
        // (in a narrow app it takes all of it, as Discord's does).
        let inset = if screen.width() < 900.0 { 0.0 } else { 40.0 };
        let modal = screen.shrink2(vec2(((screen.width() - 1220.0) / 2.0).max(inset), inset));
        let search_id = egui::Id::new("settings_search");
        let active_id = active_id();
        // Clicking off the window (on the dimmed app) closes it.
        close |= !dialog && super::pressed_outside(ctx, modal);
        egui::Area::new(egui::Id::new("settings_window")).order(Order::Foreground).fixed_pos(modal.min).show(ctx, |ui| {
            // (Not while a popup is open: egui's colour pickers are layers of
            // their own, and raising the window every frame buried them.
            // RustCord's dropdowns keep themselves above the window.)
            let me = ui.layer_id();
            if !picker && !ui.ctx().memory(|m| m.any_popup_open()) {
                ui.ctx().move_to_top(me);
            } else {
                // egui puts a popup on top only the first time it's ever
                // shown: opened again, it comes back where it was left, under
                // this window. Lift whatever is showing below.
                let below: Vec<egui::LayerId> = ui.ctx().memory(|m| {
                    let areas = m.areas();
                    m.layer_ids().take_while(|l| *l != me).filter(|l| l.order == Order::Foreground && l.id != egui::Id::new("settings_bg") && areas.is_visible(l)).collect()
                });
                for layer in below {
                    ui.ctx().move_to_top(layer);
                }
            }
            // Cover the window so the wheel and hover reach this layer (the
            // columns are child UIs, which don't grow it).
            ui.expand_to_include_rect(modal);
            // Taking the whole of a narrow window, it has no corners or edge.
            let corner = if inset == 0.0 { 0.0 } else { 12.0 };
            ui.painter().rect_filled(modal, corner, t.bg_primary);
            // The sidebar gives up some width in a narrow window, so the page
            // keeps room for its text (its labels end in "…" instead).
            let side = Rect::from_min_size(modal.min, vec2((modal.width() * 0.3).clamp(200.0, 254.0).round(), modal.height()));
            let sw = side.width();
            ui.painter().rect_filled(side, egui::Rounding { nw: corner, sw: corner, ne: 0.0, se: 0.0 }, t.bg_secondary);
            if corner > 0.0 {
                ui.painter().rect_stroke(modal, corner, Stroke::new(1.0_f32, t.border_subtle));
            }

            // Your card: avatar, name, "Edit Profiles".
            let card = Rect::from_min_size(side.min + vec2(13.0, 12.0), vec2(sw - 26.0, 56.0));
            if let Some(me) = self.store.me.clone() {
                let resp = ui.interact(card, egui::Id::new("settings_card"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.hovered() || self.settings_tab == SettingsTab::Profiles {
                    ui.painter().rect_filled(card, 8.0, overlay(0.08));
                }
                let av = Rect::from_center_size(pos2(card.left() + 28.0, card.center().y), vec2(40.0, 40.0));
                paint_avatar(ui, av, Some(me.avatar_or_default(80)), me.display_name());
                let x = av.right() + 12.0;
                text_line(ui, x, card.center().y - 9.0, me.display_name(), bold_font(16.0), t.header_primary, card.right() - 8.0 - x);
                let w = text_line(ui, x, card.center().y + 11.0, crate::i18n::tr("Edit Profiles"), FontId::proportional(13.0), t.text_normal, card.right() - 24.0 - x);
                ui.painter().text(pos2(x + w + 5.0, card.center().y + 11.0), Align2::LEFT_CENTER, icon::EDIT, icon_font(11.0), t.text_normal);
                if resp.clicked() {
                    self.settings_tab = SettingsTab::Profiles;
                }
            }

            // Search: narrows the sidebar to the pages and sections that match.
            let search_rect = Rect::from_min_size(pos2(side.left() + 17.0, card.bottom() + 8.0), vec2(sw - 34.0, 40.0));
            ui.painter().rect_filled(search_rect, 8.0, Color32::from_black_alpha(31));
            ui.painter().rect_stroke(search_rect, 8.0, Stroke::new(1.0_f32, overlay(0.2)));
            ui.painter().text(pos2(search_rect.left() + 18.0, search_rect.center().y), Align2::CENTER_CENTER, icon::SEARCH, icon_font(15.0), t.interactive_normal);
            let mut query: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
            let mut qui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(search_rect.left() + 34.0, search_rect.top()), search_rect.max - vec2(8.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
            qui.add(
                TextEdit::singleline(&mut query)
                    .id(egui::Id::new("settings_search_edit"))
                    .frame(false)
                    .hint_text(RichText::new(crate::i18n::tr("Search")).color(t.text_muted))
                    .font(FontId::proportional(16.0))
                    .desired_width(f32::INFINITY),
            );
            ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
            let q = query.trim().to_lowercase();

            // Pages, grouped; the open page lists its sections.
            let active_sub = ui.data(|d| d.get_temp::<usize>(active_id)).unwrap_or(0);
            let nav = Rect::from_min_max(pos2(side.left() + 13.0, search_rect.bottom() + 4.0), pos2(side.right() - 4.0, side.bottom() - 1.0));
            let mut sui = ui.new_child(egui::UiBuilder::new().max_rect(nav).layout(Layout::top_down(Align::Min)));
            crate::ui::scroll::vertical().id_salt("settings_side").auto_shrink([false, false]).show(&mut sui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(8.0);
                let mut first = true;
                let named = |name: &str| crate::i18n::tr(name).to_lowercase().contains(&q);
                for (group, pages) in NAV {
                    let hit = |p: &Page| listed(p.tab) && (q.is_empty() || named(p.label) || p.subs.iter().any(|s| named(s)) || singles(p.tab).any(|(_, s)| named(s)));
                    if !pages.iter().any(hit) {
                        continue;
                    }
                    if !first {
                        ui.add_space(12.0);
                        let y = ui.cursor().top();
                        ui.painter().hline((ui.cursor().left() + 4.0)..=(ui.cursor().left() + sw - 30.0), y, Stroke::new(1.0_f32, t.border_subtle));
                        ui.add_space(12.0);
                    }
                    first = false;
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(group)).size(13.0).color(t.text_muted)).truncate());
                    });
                    ui.add_space(6.0);
                    for p in pages.iter().filter(|p| hit(p)) {
                        let selected = self.settings_tab == p.tab;
                        let (row, resp) = ui.allocate_exact_size(vec2(sw - 26.0, 36.0), Sense::click());
                        let row = Rect::from_min_size(row.min + vec2(4.0, 0.0), vec2(sw - 34.0, 36.0));
                        if selected || resp.hovered() {
                            ui.painter().rect_filled(row, 8.0, overlay(if selected { 0.16 } else { 0.08 }));
                        }
                        let fg = if selected || resp.hovered() { t.header_primary } else { t.interactive_normal };
                        nav_icon(ui, p.icon, pos2(row.left() + 18.0, row.center().y), fg);
                        text_line(ui, row.left() + 40.0, row.center().y, crate::i18n::tr(p.label), if selected { crate::style::medium(16.0) } else { FontId::proportional(16.0) }, fg, row.width() - 44.0);
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            self.settings_tab = p.tab;
                            super::standing::close_page(ui.ctx());
                            ui.data_mut(|d| d.insert_temp(active_id, 0usize));
                        }
                        // Its sections: all of them while the page is open,
                        // the matching ones while searching.
                        let searching = !q.is_empty() && !named(p.label);
                        if !(selected && q.is_empty()) && !searching && !(selected && !q.is_empty()) {
                            continue;
                        }
                        // (While searching, its single settings too.)
                        let mut subs: Vec<(usize, &'static str)> = p.subs.iter().copied().enumerate().filter(|(_, s)| !searching || named(s)).collect();
                        let sections = subs.len();
                        if searching {
                            subs.extend(singles(p.tab).filter(|(_, s)| named(s)));
                        }
                        if subs.is_empty() {
                            continue;
                        }
                        ui.add_space(4.0);
                        let top = ui.cursor().top();
                        for (at, (i, s)) in subs.iter().enumerate() {
                            let (row, resp) = ui.allocate_exact_size(vec2(sw - 26.0, 32.0), Sense::click());
                            let on = selected && *i == active_sub && at < sections;
                            let fg = if on || resp.hovered() { t.header_primary } else { t.interactive_normal };
                            text_line(ui, row.left() + 40.0, row.center().y, crate::i18n::tr(s), FontId::proportional(15.0), fg, row.width() - 44.0);
                            if on {
                                ui.painter().vline(row.left() + 21.5, (row.center().y - 10.0)..=(row.center().y + 10.0), Stroke::new(2.0_f32, t.header_primary));
                            }
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.settings_tab = p.tab;
                                if at < sections {
                                    jump_to(ui.ctx(), *i);
                                } else {
                                    jump_to_setting(ui.ctx(), *i, s);
                                }
                            }
                        }
                        ui.painter().vline(ui.cursor().left() + 21.5, (top + 2.0)..=(ui.cursor().top() - 2.0), Stroke::new(1.0_f32, t.border_subtle));
                        ui.add_space(4.0);
                    }
                }
                // (A search lists it only when it's what was searched for.)
                let can_leave = q.is_empty() || named("Log Out");
                if first && !can_leave {
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("No results found")).size(14.0).color(t.text_muted)).truncate());
                    });
                }
                if can_leave {
                    if !first {
                        ui.add_space(12.0);
                        let y = ui.cursor().top();
                        ui.painter().hline((ui.cursor().left() + 4.0)..=(ui.cursor().left() + sw - 30.0), y, Stroke::new(1.0_f32, t.border_subtle));
                        ui.add_space(12.0);
                    }
                    let (row, resp) = ui.allocate_exact_size(vec2(sw - 26.0, 36.0), Sense::click());
                    let row = Rect::from_min_size(row.min + vec2(4.0, 0.0), vec2(sw - 34.0, 36.0));
                    if resp.hovered() {
                        ui.painter().rect_filled(row, 8.0, t.danger.gamma_multiply(0.15));
                    }
                    nav_icon(ui, "logout", pos2(row.left() + 18.0, row.center().y), t.danger);
                    ui.painter().text(pos2(row.left() + 40.0, row.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Log Out"), FontId::proportional(16.0), t.danger);
                    self.asks_log_out |= resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(RichText::new(concat!("RustCord ", env!("CARGO_PKG_VERSION"))).size(12.0).color(t.text_muted));
                });
                ui.add_space(16.0);
            });

            // Header: where you are, and the close button.
            let title = NAV.iter().flat_map(|(_, pages)| pages.iter()).find(|p| p.tab == self.settings_tab).map_or("Profiles", |p| p.label);
            let title = crate::i18n::tr(title);
            let standing = self.settings_tab == SettingsTab::Account && super::standing::page_open(ui.ctx());
            if standing {
                self.standing_breadcrumb(ui, &t, pos2(side.right() + 16.0, modal.top() + 25.0));
            } else {
                ui.painter().text(pos2(side.right() + 16.0, modal.top() + 25.0), Align2::LEFT_CENTER, title, crate::style::medium(16.0), t.header_primary);
            }
            let x = Rect::from_center_size(pos2(modal.right() - 25.0, modal.top() + 25.0), vec2(32.0, 32.0));
            let xr = ui.interact(x, egui::Id::new("settings_close"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Close (Esc)"));
            if xr.hovered() {
                ui.painter().rect_filled(x, 8.0, overlay(0.08));
            }
            ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(14.0), if xr.hovered() { t.header_primary } else { t.interactive_normal });
            close |= xr.clicked();

            // The page: a 696 px column, centred, 64 px down.
            let content = Rect::from_min_max(pos2(side.right(), modal.top() + 50.0), pos2(modal.right() - 4.0, modal.bottom() - 1.0));
            ui.data_mut(|d| d.insert_temp(tops_id(), Vec::<f32>::new()));
            let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(content).layout(Layout::top_down(Align::Min)));
            // (Account Standing's page scrolls on its own, from the top.)
            crate::ui::scroll::vertical().id_salt(("settings_content", self.settings_tab as u8, standing)).auto_shrink([false, false]).show(&mut cui, |ui| {
                let col = 696.0_f32.min(content.width() - 56.0);
                let pad = ((content.width() - 12.0 - col) / 2.0).max(16.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.add_space(if content.height() < 520.0 { 24.0 } else { 64.0 });
                        match self.settings_tab {
                            tab if self.streamer_covers(tab) => self.streamer_page(ui, &t),
                            SettingsTab::Account if standing => self.standing_page(ui, &t),
                            SettingsTab::Account => self.account_tab(ui, &t),
                            SettingsTab::Profiles => self.profiles_tab(ui, &t),
                            SettingsTab::DataPrivacy => self.data_privacy_tab(ui, &t),
                            SettingsTab::Messaging => self.messaging_tab(ui, &t),
                            SettingsTab::Notifications => self.notifications_tab(ui, &t),
                            SettingsTab::Nitro => self.nitro_tab(ui, &t),
                            SettingsTab::ServerBoost => self.boost_tab(ui, &t),
                            SettingsTab::Subscriptions => self.subscriptions_tab(ui, &t),
                            SettingsTab::GiftInventory => self.gifts_tab(ui, &t),
                            SettingsTab::Billing => self.billing_tab(ui, &t),
                            SettingsTab::VoiceVideo => self.voice_tab(ui, &t),
                            SettingsTab::Appearance => self.appearance_tab(ui, &t),
                            SettingsTab::Accessibility => self.accessibility_tab(ui, &t),
                            SettingsTab::System => self.system_tab(ui, &t),
                            SettingsTab::Language => self.language_tab(ui, &t),
                            SettingsTab::ActivityPrivacy => self.activity_tab(ui, &t),
                            SettingsTab::RegisteredGames => self.registered_games_tab(ui, &t),
                            SettingsTab::GameOverlay => self.game_overlay_tab(ui, &t),
                            SettingsTab::Connections => self.connections_tab(ui, &t),
                            SettingsTab::Developer => self.developer_tab(ui, &t),
                            SettingsTab::ProcessViewer => self.process_viewer_tab(ui, &t),
                            SettingsTab::RamBoard => self.ram_board_tab(ui, &t),
                            SettingsTab::TeamMessages => self.team_messages_tab(ui, &t),
                            SettingsTab::Experimental => self.experimental_tab(ui, &t),
                            SettingsTab::Plugins => self.plugins_tab(ui, &t),
                            SettingsTab::Themes => self.themes_tab(ui, &t),
                            SettingsTab::About => self.about_tab(ui, &t),
                        }
                        ui.add_space(64.0);
                    });
                });
            });
            forget_sought(ui.ctx());
            // The section in view: the last one that starts above the upper
            // third (unless a click on one is still scrolling there).
            if ui.data(|d| d.get_temp::<usize>(jump_id())).is_none() {
                let tops: Vec<f32> = ui.data(|d| d.get_temp(tops_id())).unwrap_or_default();
                let line = content.top() + content.height() / 3.0;
                let now = tops.iter().rposition(|y| *y <= line).unwrap_or(0);
                ui.data_mut(|d| d.insert_temp(active_id, now));
            }
        });
        if self.settings_tab != SettingsTab::Nitro {
            self.let_go_of_nitro_pictures(ctx);
        }
        if self.asks_log_out {
            let answer = super::button::Alert::new("log_out", crate::i18n::tr("Log Out"), super::button::Button::critical("Log Out"))
                .subtitle(crate::i18n::tr("Are you sure you want to logout?"))
                .order(Order::Tooltip)
                .show(ctx, &t, |_| {});
            self.asks_log_out = !(answer.confirm || answer.cancel);
            if answer.confirm {
                close = true;
                self.logout();
            }
        }
        if close {
            self.close_settings(ctx);
        }
    }

    pub(crate) fn close_settings(&mut self, ctx: &egui::Context) {
        self.settings_open = false;
        crate::keybinds::stop_recording(ctx);
        super::standing::close_page(ctx);
        self.let_go_of_nitro_pictures(ctx);
        ctx.data_mut(|d| {
            d.remove::<String>(egui::Id::new("settings_search"));
            d.remove::<bool>(egui::Id::new("settings_ptt_recording"));
            d.remove::<Sought>(sought_id());
        });
        // (Anything typed for an account change is forgotten.)
        self.account_edit = Default::default();
        self.profile_editor.closed();
        self.tag_picker = None;
    }

    /// Open another page of settings (a "Related Settings" card).
    fn go_settings(&mut self, tab: SettingsTab) {
        self.settings_tab = tab;
    }

    /// A row that only opens the matching page on discord.com.
    pub(super) fn open_discord(&mut self, ui: &Ui, what: &str) {
        let what = crate::i18n::tr(what);
        ui.ctx().open_url(egui::OpenUrl::new_tab("https://discord.com/channels/@me"));
        self.toast(crate::i18n::trf("Opened discord.com: {what} there.", &[("what", &what)]), false);
    }

    /// "Loading…" / error line while your settings come in. True when ready.
    fn settings_ready(&mut self, ui: &mut Ui, t: &Theme) -> bool {
        match self.api_results.get("us:settings") {
            Some(Ok(_)) => true,
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't load your settings: {e}", &[("e", &e)])).color(t.danger));
                if secondary_button(ui, t, "Try again").clicked() {
                    self.api("us:settings", reqwest::Method::GET, "/users/@me/settings", None);
                }
                false
            }
            None => {
                super::chat_placeholder::text_rows(ui, 1, t.text_normal, 4);
                false
            }
        }
    }

    /// A toggle bound to one of your Discord settings (`invert`: the switch
    /// shows the opposite of the stored value).
    fn discord_toggle(&mut self, ui: &mut Ui, t: &Theme, key: &str, title: &str, desc: &str, invert: bool, default: bool) {
        let stored = self.discord_setting(key, default);
        if let Some(v) = toggle_row(ui, t, title, desc, stored != invert) {
            self.set_discord_setting(key, Value::Bool(v != invert));
        }
    }

    // ---- General --------------------------------------------------------------

    fn account_tab(&mut self, ui: &mut Ui, t: &Theme) {
        let me = match self.api_results.get("us:me") {
            Some(Ok(v)) => v.clone(),
            _ => self.store.me.as_ref().and_then(|u| serde_json::to_value(u).ok()).unwrap_or(Value::Null),
        };
        if !self.demo {
            self.api_get_once("us:sessions", "/auth/sessions");
        }
        let reveal_id = egui::Id::new("settings_reveal");
        // (While Streamer Mode hides personal information the whole page is
        // covered, as Discord's is: see `streamer_covers`.)
        let reveal = ui.data(|d| d.get_temp::<bool>(reveal_id).unwrap_or(false));
        section(ui, t, 0, "Account Info");
        // Discord's settings rows: the label on the left; on the right the
        // value (16 px medium, "Reveal" 4 px after it), then 16 px to a 40 px
        // button. 72 px from one row to the next, 56 for rows without a button.
        let row = |ui: &mut Ui, label: &str, value: String, reveal_toggle: bool, button: &str| -> bool {
            let mut clicked = false;
            // How wide the right side is, so the label wraps short of it (as
            // Discord's do), or sits above it when there's no room beside.
            let measure = |text: &str| ui.painter().layout_no_wrap(text.to_string(), crate::style::medium(16.0), t.text_normal).size().x;
            let mut right = measure(&value);
            if !button.is_empty() {
                right += Button::secondary(button).measure(ui) + 16.0;
            }
            if reveal_toggle {
                right += measure(crate::i18n::tr(if reveal { "Hide" } else { "Reveal" })) + 4.0;
            }
            let label_w = ui.available_width() - right - 16.0;
            let title = RichText::new(crate::i18n::tr(label)).font(crate::style::medium(16.0)).color(t.header_primary);
            if label_w < 120.0 {
                ui.add(egui::Label::new(title.clone()).wrap());
            }
            ui.horizontal(|ui| {
                ui.set_min_height(if button.is_empty() { 24.0 } else { 40.0 });
                if label_w >= 120.0 {
                    ui.scope(|ui| {
                        ui.set_max_width(label_w);
                        ui.add(egui::Label::new(title).wrap());
                    });
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if !button.is_empty() {
                        clicked = secondary_button(ui, t, button).clicked();
                        ui.add_space(12.0);
                    }
                    if reveal_toggle && ui.add(egui::Label::new(RichText::new(crate::i18n::tr(if reveal { "Hide" } else { "Reveal" })).font(crate::style::medium(16.0)).color(t.text_link)).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        ui.data_mut(|d| d.insert_temp(reveal_id, !reveal));
                    }
                    ui.label(RichText::new(value).font(crate::style::medium(16.0)).color(t.text_normal));
                });
            });
            // (With the page's 4 px item spacing.)
            ui.add_space(28.0);
            clicked
        };
        // A row that opens more (Discord's nested settings): the value and a
        // chevron 12 px after it on the right, the whole row clickable and lit
        // while hovered, 56 px to the next row.
        let nav_row = |ui: &mut Ui, label: &str, value: &str, open: bool| -> bool {
            let value_w = ui.painter().layout_no_wrap(value.to_string(), crate::style::medium(16.0), t.text_normal).size().x;
            let width = ui.available_width();
            let title = ui.painter().layout(crate::i18n::tr(label).to_string(), crate::style::medium(16.0), t.header_primary, (width - value_w - 52.0).max(80.0));
            let (r, resp) = ui.allocate_exact_size(vec2(width, title.size().y.max(24.0)), Sense::click());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            super::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr(label));
            let p = ui.painter();
            if resp.hovered() {
                p.rect_filled(r.expand(12.0), 16.0, t.bg_hover);
            }
            p.galley(pos2(r.left(), r.center().y - title.size().y / 2.0), title, t.header_primary);
            let chevron = pos2(r.right() - 12.0, r.center().y);
            p.text(chevron, Align2::CENTER_CENTER, if open { icon::CHEVRON_DOWN } else { icon::CHEVRON }, crate::style::icon_font(14.0), t.interactive_normal);
            p.text(pos2(chevron.x - 24.0, r.center().y), Align2::RIGHT_CENTER, value, crate::style::medium(16.0), t.text_normal);
            ui.add_space(28.0);
            resp.clicked()
        };
        let s = |k: &str| me.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let mask_email = |e: &str| match e.split_once('@') {
            Some((name, domain)) if !reveal => format!("{}@{domain}", "*".repeat(name.chars().count())),
            _ => e.to_string(),
        };
        let phone = s("phone");
        let mask_phone = |p: &str| if reveal || p.len() < 4 { p.to_string() } else { format!("{}{}", "*".repeat(p.len() - 4), &p[p.len() - 4..]) };
        self.account_answer();
        let mut open_web = false;
        let editing = self.account_edit.kind;
        let label = |kind: u8| if editing == kind { "Cancel" } else { "Edit" };
        let mut toggle: Option<u8> = None;
        if row(ui, "Username", s("username"), false, label(1)) {
            toggle = Some(1);
        }
        self.account_editor(ui, t, 1);
        let email = s("email");
        if row(ui, "Email", if email.is_empty() { crate::i18n::tr("None").into() } else { mask_email(&email) }, !email.is_empty(), label(2)) {
            toggle = Some(2);
        }
        self.account_editor(ui, t, 2);
        open_web |= row(ui, "Phone Number", if phone.is_empty() { crate::i18n::tr("None").into() } else { mask_phone(&phone) }, !phone.is_empty(), "Edit");

        section(ui, t, 1, "Password & Security");
        if row(ui, "Password", String::new(), false, label(3)) {
            toggle = Some(3);
        }
        self.account_editor(ui, t, 3);
        if let Some(kind) = toggle {
            self.account_edit = crate::features::AccountEdit { kind: if editing == kind { 0 } else { kind }, ..Default::default() };
        }
        let mfa = me.get("mfa_enabled").and_then(Value::as_bool).unwrap_or(false);
        // (Discord opens its MFA settings here; RustCord leaves them to discord.com.)
        let open_mfa = nav_row(ui, "Multi-Factor Authentication", crate::i18n::tr(if mfa { "Enabled" } else { "Set up" }), false);
        let sessions = match self.api_results.get("us:sessions") {
            Some(Ok(v)) => v["user_sessions"].as_array().cloned(),
            _ => None,
        };
        let count = match &sessions {
            Some(list) if list.len() == 1 => crate::i18n::trf("{n} device", &[("n", &1)]),
            Some(list) => crate::i18n::trf("{n} devices", &[("n", &list.len())]),
            None if self.demo => crate::i18n::trf("{n} device", &[("n", &1)]),
            None => "…".into(),
        };
        let shown_id = egui::Id::new("settings_devices_open");
        let shown = ui.data(|d| d.get_temp::<bool>(shown_id).unwrap_or(false));
        if nav_row(ui, "Logged-in Devices", &count, shown) {
            ui.data_mut(|d| d.insert_temp(shown_id, !shown));
        }
        if shown {
            // Discord web's layout: this login first, then the others with
            // a Log Out each, then one row that logs them all out.
            let current = self.auth_session.clone();
            let list: Vec<Value> = sessions.into_iter().flatten().collect();
            let (mine, others): (Vec<&Value>, Vec<&Value>) = list.iter().partition(|d| current.is_some() && d["id_hash"].as_str() == current.as_deref());
            if !mine.is_empty() {
                ui.label(RichText::new(crate::i18n::tr("Current Device")).font(crate::style::medium(12.0)).color(t.header_secondary));
                ui.add_space(6.0);
                for dev in mine {
                    self.device_card(ui, t, dev, false);
                }
                ui.add_space(8.0);
            }
            if !others.is_empty() {
                if current.is_some() {
                    ui.label(RichText::new(crate::i18n::tr("Other Devices")).font(crate::style::medium(12.0)).color(t.header_secondary));
                    ui.add_space(6.0);
                }
                for dev in &others {
                    self.device_card(ui, t, dev, true);
                }
            }
            if current.is_none() {
                note(ui, t, "One of these is this RustCord: logging it out signs you out here.");
            }
            // (Discord's "Some older devices may not be shown here" note.)
            note(ui, t, if mfa { "Some older devices may not be shown here." } else { "Some older devices may not be shown here. To log them out, please change your password." });
            // Only when RustCord knows which one is this login, so it never logs itself out.
            let hashes: Vec<&str> = others.iter().filter_map(|d| d["id_hash"].as_str()).filter(|h| !h.is_empty()).collect();
            if current.is_some() && !hashes.is_empty() {
                if button_row(ui, t, "Log out of all known devices", "You'll have to log back in on all logged out devices.", "Log Out All Known Devices", ButtonKind::Critical) {
                    self.account_edit = crate::features::AccountEdit { kind: 5, device: hashes.join(","), ..Default::default() };
                }
                self.account_editor(ui, t, 5);
            }
        }

        section(ui, t, 2, "Account Status");
        web(ui, t, "Age Group", "Some content and settings meant for adults are only available once Discord has confirmed that you're an adult.");
        self.standing_row(ui, t);

        section(ui, t, 3, "Family Centre");
        if button_row(ui, t, "Set up Family Centre", "Connect with a parent or guardian so they can stay in the loop. Your messages stay private and you'll always see exactly what they see.", "Open on discord.com", ButtonKind::Secondary) {
            self.open_discord(ui, "set up Family Centre");
        }
        ui.add_space(8.0);
        // Never done from here: both need your password on discord.com.
        if button_row(ui, t, "Disable your account", "Temporarily disable your account.", "Disable Account", ButtonKind::CriticalSecondary) {
            self.open_discord(ui, "disable your account");
        }
        if button_row(ui, t, "Close your account", "Permanently close your account.", "Delete Account", ButtonKind::Critical) {
            self.open_discord(ui, "delete your account");
        }
        if self.demo {
            note(ui, t, "You're in demo mode: nothing is sent to Discord.");
        }
        if open_web {
            self.open_discord(ui, "your phone number is changed");
        }
        if open_mfa {
            self.open_discord(ui, "manage multi-factor authentication");
        }
    }

    /// One logged-in device in Settings → Devices, with its Log Out.
    fn device_card(&mut self, ui: &mut Ui, t: &Theme, dev: &Value, can_log_out: bool) {
        let info = &dev["client_info"];
        let os = info["os"].as_str().unwrap_or(crate::i18n::tr("Unknown device")).to_string();
        let platform = info["platform"].as_str().unwrap_or("").to_string();
        let place = info["location"].as_str().unwrap_or("").to_string();
        let hash = dev["id_hash"].as_str().unwrap_or("").to_string();
        let better = self.rencord.enabled(rencord::plugins::better_sessions::ID).is_some();
        if better {
            self.better_sessions_ensure_loaded();
        }
        let session = rencord::plugins::better_sessions::Session {
            id_hash: hash.clone(),
            client_info: rencord::plugins::better_sessions::ClientInfo { os, platform, location: place.clone() },
        };
        let default_name = rencord::plugins::better_sessions::default_name(&session.client_info);
        let (display_name, is_new, saved_name, editing) = if better {
            let saved = self.better_sessions.saved();
            (saved.display_name(&session), saved.is_new(&hash), saved.get(&hash).map(|s| s.name.clone()), self.better_sessions.editing.as_deref() == Some(hash.as_str()))
        } else {
            (default_name.clone(), false, None, false)
        };
        let timestamp = crate::better_sessions::format_timestamp(dev);
        let mut log_out = false;
        let mut rename = false;
        let mut save_rename = false;
        let mut cancel_rename = false;
        let mut reset_name = false;
        let mut rename_value = self.better_sessions.rename.clone();
        Frame::none().fill(overlay(0.04)).rounding(8.0).inner_margin(Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(RichText::new(&display_name).font(crate::style::medium(15.0)).color(t.header_primary));
                        if is_new {
                            Frame::none().fill(t.danger).rounding(4.0).inner_margin(Margin::symmetric(5.0, 1.0)).show(ui, |ui| {
                                ui.label(RichText::new(crate::i18n::tr("NEW")).size(11.0).color(Color32::WHITE));
                            });
                        }
                    });
                    if !place.is_empty() {
                        ui.label(RichText::new(&place).size(13.0).color(t.text_muted));
                    }
                    if better {
                        if let Some(time) = &timestamp {
                            ui.label(RichText::new(crate::i18n::trf("Last used: {time}", &[("time", time)])).size(13.0).color(t.text_muted));
                        }
                    }
                });
                if (can_log_out && !hash.is_empty()) || (better && !hash.is_empty()) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if can_log_out && !hash.is_empty() {
                            log_out = secondary_button(ui, t, "Log Out").clicked();
                        }
                        if better && !hash.is_empty() {
                            rename = Button::secondary("Rename").size(Size::Sm).show(ui, t).clicked();
                        }
                    });
                }
            });
            if editing {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let field = ui.add(TextEdit::singleline(&mut rename_value).hint_text(&default_name).desired_width(220.0));
                    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        save_rename = true;
                    }
                    if Button::primary("Save").size(Size::Sm).show(ui, t).clicked() {
                        save_rename = true;
                    }
                    if Button::secondary("Cancel").size(Size::Sm).show(ui, t).clicked() {
                        cancel_rename = true;
                    }
                    if super::button::text_button(ui, "Reset Name", 12.0, t.text_link).clicked() {
                        reset_name = true;
                    }
                });
            }
        });
        if editing {
            if reset_name {
                rename_value.clear();
            }
            self.better_sessions.rename = rename_value;
        }
        if cancel_rename {
            self.better_sessions.editing = None;
            self.better_sessions.rename.clear();
        } else if save_rename {
            let name = self.better_sessions.rename.clone();
            self.better_sessions_rename(&hash, &name);
        }
        if rename {
            self.better_sessions.rename = saved_name.clone().unwrap_or_default();
            self.better_sessions.editing = Some(hash.clone());
        }
        ui.add_space(6.0);
        if log_out {
            self.account_edit = crate::features::AccountEdit { kind: 4, device: hash.clone(), device_name: display_name, ..Default::default() };
        }
        if self.account_edit.kind == 4 && self.account_edit.device == hash {
            self.account_editor(ui, t, 4);
        }
    }

    /// The answer to an account change (see `account_editor`).
    fn account_answer(&mut self) {
        let Some(result) = self.api_take("us:acct") else { return };
        let v = match result {
            Err(e) => {
                self.account_edit.error = Some(e);
                // A refused verification needs a fresh one.
                self.account_edit.mfa_data.clear();
                return;
            }
            Ok(v) => v,
        };
        if let Some(mfa) = v.get("__mfa") {
            // The ways RustCord can answer (a security key or a texted code needs discord.com).
            let methods: Vec<String> = mfa["methods"].as_array().into_iter().flatten().filter_map(|m| m["type"].as_str()).filter(|k| matches!(*k, "totp" | "password" | "backup")).map(String::from).collect();
            if methods.is_empty() {
                self.account_edit.error = Some(crate::i18n::tr("Discord wants a security key or a texted code for this, which RustCord can't do: make this change on discord.com.").into());
                return;
            }
            self.account_edit.mfa_kind = methods[0].clone();
            self.account_edit.mfa_data.clear();
            self.account_edit.mfa = Some((mfa["ticket"].as_str().unwrap_or("").to_string(), methods));
            self.account_edit.error = None;
            return;
        }
        self.account_edit.mfa = None;
        self.account_edit.error = None;
        let keep_me = |app: &mut Self, v: &Value| {
            if let Ok(u) = serde_json::from_value::<discord::model::User>(v.clone()) {
                if !u.username.is_empty() {
                    app.store.me = Some(u);
                    app.api_results.insert("us:me".into(), Ok(v.clone()));
                }
            }
        };
        match self.account_edit.step {
            1 => {
                // (The dialog closing on the new name says it, as on Discord.)
                keep_me(self, &v);
                self.account_edit = Default::default();
            }
            10 => self.account_edit.email_sent = true,
            11 => match v["token"].as_str() {
                Some(token) => self.account_edit.email_token = Some(token.to_string()),
                None => self.account_edit.error = Some(crate::i18n::tr("That code wasn't accepted.").into()),
            },
            12 => {
                keep_me(self, &v);
                self.toast(crate::i18n::tr("Almost done: confirm the change from the email Discord sent to your new address."), false);
                self.account_edit = Default::default();
            }
            3 => {
                self.account_edit = Default::default();
                // A new password means a new session key: keep it, reconnect with it.
                if let Some(token) = v["token"].as_str().filter(|t| !t.is_empty()) {
                    self.login_with_token(token.to_string());
                }
            }
            4 => {
                let gone = std::mem::take(&mut self.account_edit).device;
                if let Some(Ok(s)) = self.api_results.get_mut("us:sessions") {
                    if let Some(list) = s["user_sessions"].as_array_mut() {
                        list.retain(|d| d["id_hash"].as_str() != Some(gone.as_str()));
                    }
                }
                // (It leaves the list, as on Discord; the same below.)
            }
            5 => {
                let gone = std::mem::take(&mut self.account_edit).device;
                let gone: std::collections::HashSet<&str> = gone.split(',').collect();
                if let Some(Ok(s)) = self.api_results.get_mut("us:sessions") {
                    if let Some(list) = s["user_sessions"].as_array_mut() {
                        list.retain(|d| !d["id_hash"].as_str().is_some_and(|h| gone.contains(h)));
                    }
                }
            }
            _ => {}
        }
    }

    /// Remember and send one step of an account change.
    fn account_send(&mut self, step: u8, method: reqwest::Method, path: &str, body: Option<Value>) {
        self.account_edit.step = step;
        self.account_edit.error = None;
        self.account_edit.mfa = None;
        self.account_edit.pending = Some((method, path.to_string(), body));
        self.account_request(None);
    }

    /// The card under an Account row while you change it: what to type, the
    /// "verify it's you" step when Discord asks for one, errors, and Done.
    fn account_editor(&mut self, ui: &mut Ui, t: &Theme, kind: u8) {
        if self.account_edit.kind != kind {
            return;
        }
        let busy = self.api_busy("us:acct");
        let mut send: Option<(u8, reqwest::Method, &str, Option<Value>)> = None;
        let mut verify = false;
        let mut cancel = false;
        let e = &mut self.account_edit;
        Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let field = |ui: &mut Ui, label: &str, text: &mut String, secret: bool| {
                ui.label(RichText::new(crate::i18n::tr(label)).size(12.0).color(t.header_secondary));
                ui.add_space(4.0);
                Frame::none().fill(Color32::from_black_alpha(31)).stroke(Stroke::new(1.0_f32, overlay(0.2))).rounding(8.0).inner_margin(Margin::symmetric(10.0, 8.0)).show(ui, |ui| {
                    ui.add(TextEdit::singleline(text).password(secret).frame(false).desired_width(ui.available_width()));
                });
                ui.add_space(12.0);
            };
            if let Some((_, methods)) = e.mfa.clone() {
                // Discord's "verify it's you" before the change goes through.
                ui.label(RichText::new(crate::i18n::tr("Verify it's you")).font(crate::style::medium(16.0)).color(t.header_primary));
                ui.add_space(6.0);
                if methods.len() > 1 {
                    for m in &methods {
                        let title = match m.as_str() {
                            "totp" => "Authenticator app code",
                            "backup" => "Backup code",
                            _ => "Password",
                        };
                        if radio_row(ui, t, title, "", e.mfa_kind == *m) && e.mfa_kind != *m {
                            e.mfa_kind = m.clone();
                            e.mfa_data.clear();
                        }
                    }
                    ui.add_space(6.0);
                }
                let (label, secret) = match e.mfa_kind.as_str() {
                    "totp" => ("6-DIGIT CODE FROM YOUR AUTHENTICATOR APP", false),
                    "backup" => ("8-DIGIT BACKUP CODE", false),
                    _ => ("PASSWORD", true),
                };
                field(ui, label, &mut e.mfa_data, secret);
                ui.add_enabled_ui(!busy && !e.mfa_data.trim().is_empty(), |ui| {
                    verify = primary_button(ui, t, "Confirm").clicked();
                });
            } else {
                match kind {
                    1 => {
                        field(ui, "NEW USERNAME", &mut e.value, false);
                        field(ui, "CURRENT PASSWORD", &mut e.password, true);
                        ui.add_enabled_ui(!busy && !e.value.trim().is_empty() && !e.password.is_empty(), |ui| {
                            if primary_button(ui, t, "Done").clicked() {
                                send = Some((1, reqwest::Method::PATCH, "/users/@me", Some(json!({ "username": e.value.trim().to_lowercase(), "password": e.password }))));
                            }
                        });
                    }
                    2 if !e.email_sent => {
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("To change your email, Discord first sends a verification code to your current address.")).size(14.0).color(t.text_normal)).wrap());
                        ui.add_space(10.0);
                        ui.add_enabled_ui(!busy, |ui| {
                            if primary_button(ui, t, "Send Verification Code").clicked() {
                                send = Some((10, reqwest::Method::PUT, "/users/@me/email", None));
                            }
                        });
                    }
                    2 if e.email_token.is_none() => {
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("Check your current email's inbox and enter the code Discord sent.")).size(14.0).color(t.text_normal)).wrap());
                        ui.add_space(10.0);
                        field(ui, "VERIFICATION CODE", &mut e.code, false);
                        ui.add_enabled_ui(!busy && !e.code.trim().is_empty(), |ui| {
                            if primary_button(ui, t, "Next").clicked() {
                                send = Some((11, reqwest::Method::POST, "/users/@me/email/verify-code", Some(json!({ "code": e.code.trim() }))));
                            }
                        });
                    }
                    2 => {
                        field(ui, "NEW EMAIL", &mut e.value, false);
                        field(ui, "CURRENT PASSWORD", &mut e.password, true);
                        ui.add_enabled_ui(!busy && e.value.contains('@') && !e.password.is_empty(), |ui| {
                            if primary_button(ui, t, "Done").clicked() {
                                send = Some((12, reqwest::Method::PATCH, "/users/@me", Some(json!({ "email": e.value.trim(), "email_token": e.email_token, "password": e.password }))));
                            }
                        });
                    }
                    3 => {
                        field(ui, "CURRENT PASSWORD", &mut e.password, true);
                        field(ui, "NEW PASSWORD", &mut e.value, true);
                        field(ui, "CONFIRM NEW PASSWORD", &mut e.confirm, true);
                        let matches = e.value == e.confirm;
                        if !e.confirm.is_empty() && !matches {
                            ui.label(RichText::new(crate::i18n::tr("The new passwords don't match.")).size(13.0).color(t.danger));
                            ui.add_space(6.0);
                        }
                        ui.add_enabled_ui(!busy && matches && e.value.len() >= 8 && !e.password.is_empty(), |ui| {
                            if primary_button(ui, t, "Done").clicked() {
                                send = Some((3, reqwest::Method::PATCH, "/users/@me", Some(json!({ "password": e.password, "new_password": e.value }))));
                            }
                        });
                        ui.add_space(6.0);
                        ui.label(RichText::new(crate::i18n::tr("Changing your password logs your other devices out. RustCord stays signed in.")).size(13.0).color(t.text_muted));
                    }
                    5 => {
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("Log out every other device? Discord will ask you to verify it's you.")).size(14.0).color(t.text_normal)).wrap());
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!busy, |ui| {
                                if action_button(ui, t, "Log Out All Known Devices", ButtonKind::Critical).clicked() {
                                    let hashes: Vec<&str> = e.device.split(',').collect();
                                    send = Some((5, reqwest::Method::POST, "/auth/sessions/logout", Some(json!({ "session_id_hashes": hashes }))));
                                }
                            });
                            cancel = secondary_button(ui, t, "Cancel").clicked();
                        });
                    }
                    _ => {
                        ui.add(egui::Label::new(RichText::new(crate::i18n::trf("Log out {name}? Discord will ask you to verify it's you.", &[("name", &e.device_name)])).size(14.0).color(t.text_normal)).wrap());
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!busy, |ui| {
                                if action_button(ui, t, "Log Out", ButtonKind::Critical).clicked() {
                                    send = Some((4, reqwest::Method::POST, "/auth/sessions/logout", Some(json!({ "session_id_hashes": [e.device] }))));
                                }
                            });
                            cancel = secondary_button(ui, t, "Cancel").clicked();
                        });
                    }
                }
            }
            if busy {
                ui.add_space(6.0);
                ui.spinner();
            }
            if let Some(err) = &e.error {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(err).size(14.0).color(t.danger)).wrap());
            }
        });
        ui.add_space(12.0);
        if cancel {
            self.account_edit = Default::default();
        }
        if let Some((step, method, path, body)) = send {
            self.account_send(step, method, path, body);
        }
        if verify {
            if let Some((ticket, _)) = self.account_edit.mfa.clone() {
                let kind = self.account_edit.mfa_kind.clone();
                let data = mfa_answer(&kind, &self.account_edit.mfa_data);
                self.account_edit.error = None;
                self.account_request(Some((ticket, kind, data)));
            }
        }
    }

    /// One of the two data consents (`usage_statistics`, `personalization`).
    fn consent_toggle(&mut self, ui: &mut Ui, t: &Theme, key: &str, title: &str, desc: &str) {
        let on = match self.api_results.get("us:consent") {
            Some(Ok(v)) => v[key]["consented"].as_bool(),
            _ => None,
        };
        let Some(on) = on else {
            locked_row(ui, t, title, desc, Locked::Web);
            return;
        };
        if let Some(v) = toggle_row(ui, t, title, desc, on) {
            if let Some(Ok(c)) = self.api_results.get_mut("us:consent") {
                c[key]["consented"] = Value::Bool(v);
            }
            let (grant, revoke) = if v { (vec![key], vec![]) } else { (vec![], vec![key]) };
            self.api("us:consent-post", reqwest::Method::POST, "/users/@me/consent", Some(json!({ "grant": grant, "revoke": revoke })));
        }
    }

    fn data_privacy_tab(&mut self, ui: &mut Ui, t: &Theme) {
        if !self.demo {
            self.api_get_once("us:consent", "/users/@me/consent");
        }
        match self.api_take("us:consent-post") {
            Some(Ok(v)) if v.is_object() => {
                self.api_results.insert("us:consent".into(), Ok(v));
            }
            Some(Err(e)) => {
                self.toast(crate::i18n::trf("Couldn't save that setting: {e}", &[("e", &e)]), true);
                self.api("us:consent", reqwest::Method::GET, "/users/@me/consent", None);
            }
            _ => {}
        }
        section(ui, t, 0, "How Discord Uses My Data");
        locked_row(
            ui,
            t,
            "Use data to make Discord work",
            "In order to provide you with the basic Discord service, Discord needs to store and process some data, such as your messages, what servers you're in and your Direct Messages. By using Discord, you allow Discord to provide this basic service. You can stop this by Disabling or Deleting your account.",
            Locked::Always,
        );
        self.consent_toggle(ui, t, "usage_statistics", "Use data to improve Discord", "Allow Discord to use and process my information to understand and improve Discord's services.");
        self.consent_toggle(ui, t, "personalization", "Use data to personalise my Discord experience", "Allows Discord to use information, such as who you talk to and what games you play, to personalise Discord for you.");
        self.proto_toggle(ui, t, &[8, 18], "Use my Discord activity to personalise Sponsored Content", "Allows Discord to personalise Sponsored Content, like Quests, using your Discord activity, such as the games you play. If you opt out you may still see Quests, but they won't be personalised.", true, false, true);
        self.proto_toggle(ui, t, &[8, 30], "Use third-party data to personalise Sponsored Content", "Allows Discord to personalise Sponsored Content, like Quests, using data Discord receives from advertisers and third-party data providers. If you opt out, you may still see Quests, but they won't be personalised using data from third parties.", true, false, true);
        self.proto_toggle(ui, t, &[8, 35], "Show my message content from Discoverable channels on web pages", "Allow message content that you send in Discoverable channels to appear on web pages. Admins of Discoverable servers control which channels are Discoverable. These messages will appear as you wrote them, but won't show your username.", true, true, true);
        self.proto_toggle(ui, t, &[19, 1], "Allow my voice to be recorded in Clips", "Allows your voice to be included when someone in the same voice channel uses Clips.", false, true, true);
        self.data_request(ui, t);
        // RustCord's own: the registry behind the RustCord badge.
        subheading(ui, t, "RustCord");
        let desc = if crate::registry::url().is_some() {
            "Shows other RustCord users a RustCord badge on your profile, with how long you've used RustCord and whether you're on it now (not while you're Invisible), and shows you theirs. While on, RustCord tells RustCord's registry server every few minutes that you're using it, and asks it about the profiles you open; the server sees your IP address and a hash of your user ID, which anyone who knows your ID can work out. While off, RustCord doesn't contact it at all."
        } else {
            "Shows other RustCord users a RustCord badge on your profile, with how long you've used RustCord and whether you're on it now. Badges are off in this build."
        };
        if let Some(v) = toggle_row(ui, t, "Show that I use RustCord", desc, self.prefs.share_rustcord) {
            self.prefs.share_rustcord = v;
            self.save_prefs();
            self.start_registry(true);
        }

        section(ui, t, 1, "Profile Privacy");
        note(ui, t, "Control who can see your profile info – like your bio and connected accounts.");
        if self.settings_ready(ui, t) {
            subheading(ui, t, "Share my full profile with");
            let vis = self.setting_value("profile_visibility").and_then(|v| v.as_u64()).unwrap_or(3);
            for (n, title, desc) in [
                (3u64, "Friends & All Servers", "Your full profile is visible to friends and any server you join."),
                (2, "Friends & Small Servers Only", "Your full profile is visible to friends and any server you join with 200 or fewer members. Everyone else sees a limited version."),
                (1, "Friends Only", "Your full profile is visible to friends. Everyone else sees a limited version."),
            ] {
                if radio_row(ui, t, title, desc, vis == n) && vis != n {
                    self.set_discord_setting("profile_visibility", json!(n));
                }
            }
            ui.add_space(12.0);
        }
        self.proto_toggle(ui, t, &[7, 24], "Share when I update my profile", "Allow friends to receive a push notification when you update your profile.", false, true, true);
        if related(ui, t, "activity", "Activity Privacy", "Control how your game and app activity is shared – what's visible and who sees it.") {
            self.go_settings(SettingsTab::ActivityPrivacy);
        }
    }

    fn messaging_tab(&mut self, ui: &mut Ui, t: &Theme) {
        let ready = self.settings_ready(ui, t);
        section(ui, t, 0, "Content Filters");
        self.content_filters_ui(ui, t);
        if ready {
            self.discord_toggle(ui, t, "view_nsfw_commands", "Allow access to age-restricted commands from apps in DMs", "Allows people 18+ to access commands marked as age-restricted in DMs. Applies to all apps.", false, false);
            self.discord_toggle(ui, t, "view_nsfw_guilds", "Allow access to age-restricted servers on iOS", "Access age-restricted servers (18+) on iOS devices, after joining them on desktop.", false, false);
        }
        if related(ui, t, "appearance", "Appearance", "Show/hide media in chat, spoiler content") {
            self.go_settings(SettingsTab::Appearance);
        }

        section(ui, t, 1, "Spam Filters");
        self.proto_choice(
            ui,
            t,
            &[6, 27],
            "Automatically filter suspected spam messages",
            "Discord can filter out some messages that contain spam. These messages go to your Spam inbox.",
            &[(3, "Filter all"), (2, "Filter from non-friends"), (1, "Do not filter")],
            2,
        );

        section(ui, t, 2, "Direct Messages");
        subheading(ui, t, "Direct Message (DM) Permissions");
        if ready {
            self.discord_toggle(ui, t, "default_guilds_restricted", "Allow DMs from other server members", "Applies to servers you join from now on. Each server's own setting is under its Privacy Settings.", true, false);
        }
        self.proto_toggle(ui, t, &[8, 17], "Message requests", "Filter messages from server members you may not know.", false, true, true);

        section(ui, t, 3, "Friend Requests");
        subheading(ui, t, "Friend Request Permissions");
        note(ui, t, "Control who can send you friend requests and how they appear.");
        if ready {
            let flags = self.setting_value("friend_source_flags").filter(|v| v.is_object());
            let get = |k: &str| flags.as_ref().and_then(|f| f.get(k)).and_then(Value::as_bool);
            let all = get("all").unwrap_or(flags.is_none());
            let (mut ff, mut sm) = (get("mutual_friends").unwrap_or(all), get("mutual_guilds").unwrap_or(all));
            let mut every = all;
            let mut changed = false;
            if let Some(v) = toggle_row(ui, t, "Everyone", "", every) {
                every = v;
                if v {
                    ff = true;
                    sm = true;
                }
                changed = true;
            }
            if let Some(v) = toggle_row(ui, t, "Friend of friends", "", ff) {
                ff = v;
                every = false;
                changed = true;
            }
            if let Some(v) = toggle_row(ui, t, "Server members", "Server members can only send you friend requests from servers where you also allow Direct Messages.", sm) {
                sm = v;
                every = false;
                changed = true;
            }
            if changed {
                let flags = if every { json!({ "all": true }) } else { json!({ "mutual_friends": ff, "mutual_guilds": sm }) };
                self.set_discord_setting("friend_source_flags", flags);
            }
        }
        self.proto_toggle(ui, t, &[8, 33], "Show personalised messages", "Show personalised messages on incoming friend requests. If you accept, the message will still appear in your DMs.", true, false, true);

        section(ui, t, 4, "Connected Games");
        note(ui, t, "These are settings for games that use Discord to power their social experiences. Games you've connected are managed under Connected Apps → Authorised Apps.");
        if related(ui, t, "connections", "Authorised Apps", "Manage your games in Authorised Apps") {
            self.go_settings(SettingsTab::Connections);
            ui.data_mut(|d| d.insert_temp(jump_id(), 1usize));
        }

        section(ui, t, 5, "Ignore & Block");
        let mut blocked: Vec<(discord::model::Id, String, String, Option<String>)> = self
            .store
            .relationships
            .values()
            .filter(|r| r.kind == 2)
            .map(|r| match &r.user {
                Some(u) => (r.id, crate::streamer::name(u).into_owned(), crate::streamer::username(u).into_owned(), Some(u.avatar_or_default(64))),
                None => (r.id, r.id.to_string(), String::new(), None),
            })
            .collect();
        blocked.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        subheading(ui, t, "Blocked accounts");
        note(ui, t, &crate::i18n::trf(if blocked.len() == 1 { "{n} account" } else { "{n} accounts" }, &[("n", &blocked.len())]));
        let mut unblock = None;
        for (id, name, username, avatar) in &blocked {
            ui.horizontal(|ui| {
                ui.set_height(48.0);
                let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                paint_avatar(ui, r, avatar.clone(), name);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new(name).font(crate::style::medium(16.0)).color(t.header_primary));
                    ui.label(RichText::new(username).size(13.0).color(t.text_muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if secondary_button(ui, t, "Unblock").clicked() {
                        unblock = Some(*id);
                    }
                });
            });
        }
        if let Some(id) = unblock {
            self.relationship(id, false, "Friends");
        }
        ui.add_space(8.0);
        let mut ignored: Vec<(String, String, Option<String>)> = self
            .store
            .relationships
            .values()
            .filter(|r| r.user_ignored && r.kind != 2)
            .map(|r| match &r.user {
                Some(u) => (crate::streamer::name(u).into_owned(), crate::streamer::username(u).into_owned(), Some(u.avatar_or_default(64))),
                None => (r.id.to_string(), String::new(), None),
            })
            .collect();
        ignored.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        subheading(ui, t, "Ignored accounts");
        note(ui, t, &crate::i18n::trf(if ignored.len() == 1 { "{n} account" } else { "{n} accounts" }, &[("n", &ignored.len())]));
        for (name, username, avatar) in &ignored {
            ui.horizontal(|ui| {
                ui.set_height(48.0);
                let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                paint_avatar(ui, r, avatar.clone(), name);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.label(RichText::new(name).font(crate::style::medium(16.0)).color(t.header_primary));
                    ui.label(RichText::new(username).size(13.0).color(t.text_muted));
                });
            });
        }
        if !ignored.is_empty() {
            note(ui, t, "To stop ignoring someone, open their profile.");
        }
    }

    fn notifications_tab(&mut self, ui: &mut Ui, t: &Theme) {
        let ready = self.settings_ready(ui, t);
        section(ui, t, 0, "Overview");
        if let Some(v) = toggle_row(ui, t, "Enable Desktop Notifications", "A desktop notification for direct messages and mentions while you're not looking at them. If you're looking for per-channel or per-server notifications, right-click the desired server icon and select Notification Settings.", self.prefs.desktop_notifications) {
            self.prefs.desktop_notifications = v;
            self.save_prefs();
            if v {
                crate::tray::notify(crate::tray::Notification { title: "RustCord".into(), text: crate::i18n::tr("Notifications are on.").into(), ..Default::default() });
            }
        }
        // (Discord's desktop app offers it on Windows only.)
        if cfg!(windows) {
            if let Some(v) = toggle_row(ui, t, "Enable Taskbar Flashing", "Flashes the app in your taskbar when you have new notifications.", self.prefs.taskbar_flashing) {
                self.prefs.taskbar_flashing = v;
                self.save_prefs();
            }
        }
        subheading(ui, t, "Notify me when...");
        if ready {
            self.discord_toggle(ui, t, "stream_notifications_enabled", "People I know start streaming in small servers", "", false, true);
        }
        self.proto_toggle(ui, t, &[7, 14], "A friend and I reach a friendship anniversary", "", false, true, true);
        self.proto_toggle(ui, t, &[7, 12], "Friends come online", "", false, false, true);
        self.proto_toggle(ui, t, &[7, 22], "A server has an upcoming event", "", false, true, true);
        self.proto_toggle(ui, t, &[7, 16], "Friends update their profile", "", false, false, true);
        self.proto_choice(ui, t, &[7, 7], "Someone reacts to my messages", "", &[(0, "All Messages"), (1, "Only Direct Messages"), (2, "Never")], 0);
        note(ui, t, "These five are for Discord's notifications on your phone and in Discord's official apps.");

        section(ui, t, 1, "Sounds");
        field_label(ui, t, "Notification Volume");
        let w = ui.available_width().min(420.0);
        let r = volume_slider(ui, t, &mut self.prefs.notification_volume, 100.0, w);
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            self.save_prefs();
            if self.prefs.sounds_allowed() {
                self.audio.cue(crate::audio::Cue::Message, self.cue_volume(crate::audio::Cue::Message));
            }
        }
        note(ui, t, "How loud message sounds, incoming rings and call sounds are. Voices in calls keep their own volume.");
        let mut changed = false;
        let p = &mut self.prefs;
        for (title, desc, value) in [
            ("New Message", "A chime for a new direct message or mention.", &mut p.sound_message),
            ("New Message in the channel I'm currently reading", "", &mut p.sound_current_channel),
            ("Incoming Ring", "", &mut p.sound_ring),
            ("Disable All Notification Sounds", "Disables all notification sounds, including voice and video sound effects.", &mut p.sounds_off),
        ] {
            if let Some(v) = toggle_row(ui, t, title, desc, *value) {
                *value = v;
                changed = true;
            }
        }
        if changed {
            self.save_prefs();
            if self.prefs.sound_message && self.prefs.sounds_allowed() {
                self.audio.cue(crate::audio::Cue::Message, self.cue_volume(crate::audio::Cue::Message));
            }
        }
        self.message_sounds_ui(ui, t);
        if related(ui, t, "voice", "Voice & Video", "Enable/disable sounds that play when you're in a call, like Mute, Unmute, Deafen and more.") {
            self.go_settings(SettingsTab::VoiceVideo);
            ui.data_mut(|d| d.insert_temp(jump_id(), 3usize));
        }

        self.quiet_ui(ui, t, 2);

        section(ui, t, 3, "Badges");
        if let Some(v) = toggle_row(ui, t, "Enable Unread Message Badge", "Shows a red badge on the app icon when you have unread messages: the number of mentions and direct messages, or a dot for other unread messages.", self.prefs.unread_badge) {
            self.prefs.unread_badge = v;
            self.save_prefs();
        }

        section(ui, t, 4, "Email");
        if !self.demo {
            self.api_get_once("us:email", "/users/@me/email-settings");
        }
        match self.api_take("us:email-patch") {
            Some(Ok(v)) if v["categories"].is_object() => {
                self.api_results.insert("us:email".into(), Ok(v));
            }
            Some(Err(e)) => {
                self.toast(crate::i18n::trf("Couldn't save that setting: {e}", &[("e", &e)]), true);
                self.api("us:email", reqwest::Method::GET, "/users/@me/email-settings", None);
            }
            _ => {}
        }
        let emails: [(&str, &str, &str); 5] = [
            ("communication", "Communication Emails", "Receive emails for missed calls, messages and message digests."),
            ("social", "Social Emails", "Receive emails for friend requests, new friend suggestions and events in your server."),
            ("updates_and_announcements", "Announcements and Update Emails", "Receive emails about product updates, our newest features, improvements and bug fixes."),
            ("tips", "Tip Emails", "Receive emails with helpful advice on how to use Discord and information on lesser-known features."),
            ("recommendations_and_events", "Recommendation Emails", "Receive emails with recommended servers and suggested events."),
        ];
        let marketing = ["updates_and_announcements", "tips", "recommendations_and_events"];
        let mut email_patch: Option<Value> = None;
        for (key, title, desc) in emails {
            let on = match self.api_results.get("us:email") {
                Some(Ok(v)) => v["categories"][key].as_bool(),
                _ => None,
            };
            match on {
                Some(on) => {
                    if let Some(v) = toggle_row(ui, t, title, desc, on) {
                        email_patch = Some(json!({ key: v }));
                    }
                }
                None => web(ui, t, title, desc),
            }
        }
        let any_marketing = match self.api_results.get("us:email") {
            Some(Ok(v)) => Some(marketing.iter().any(|k| v["categories"][*k].as_bool() == Some(true))),
            _ => None,
        };
        match any_marketing {
            Some(any) => {
                if button_row(ui, t, "Unsubscribe from all marketing emails", if any { "Turns off announcement, tip and recommendation emails." } else { "You get no marketing emails." }, "Unsubscribe", ButtonKind::Secondary) && any {
                    email_patch = Some(json!({ "updates_and_announcements": false, "tips": false, "recommendations_and_events": false }));
                }
            }
            None => web(ui, t, "Unsubscribe from all marketing emails", ""),
        }
        if let Some(categories) = email_patch {
            if let Some(Ok(v)) = self.api_results.get_mut("us:email") {
                for (k, on) in categories.as_object().into_iter().flatten() {
                    v["categories"][k.as_str()] = on.clone();
                }
            }
            self.api("us:email-patch", reqwest::Method::PATCH, "/users/@me/email-settings", Some(json!({ "settings": { "categories": categories } })));
        }

        section(ui, t, 5, "Advanced");
        if ready {
            self.proto_toggle(ui, t, &[6, 16], "Allow playback and usage of /tts command", "", false, true, true);
        }
        {
            // Discord's order: all channels, the selected one, never.
            let labels = ["For all channels", "Only for currently selected channel", "Never"];
            let current = 2 - self.prefs.tts_notifications.min(2) as usize;
            if let Some(i) = choice_row(ui, t, "tts_notifications", "Speak all messages out loud", "Speaks messages out loud, even if they weren't using the /tts command.", &labels, current) {
                self.prefs.tts_notifications = 2 - i as u8;
                self.save_prefs();
            }
        }
        if ready {
            let secs = self.setting_value("afk_timeout").and_then(|v| v.as_u64()).unwrap_or(600);
            let steps: [(u64, &str); 6] = [(60, "1 minute"), (120, "2 minutes"), (180, "3 minutes"), (240, "4 minutes"), (300, "5 minutes"), (600, "10 minutes")];
            let current = steps.iter().position(|(s, _)| *s >= secs).unwrap_or(steps.len() - 1);
            let labels: Vec<&str> = steps.iter().map(|(_, l)| *l).collect();
            if let Some(i) = choice_row(ui, t, "afk_timeout", "Push notification inactive timeout", "How long you have to be away from your computer before your phone gets the notifications instead.", &labels, current) {
                self.set_discord_setting("afk_timeout", json!(steps[i].0));
            }
        }
    }

    // ---- Billing --------------------------------------------------------------

    /// Billing pages show what you have (Boosts, subscriptions, gifts, past
    /// payments) and redeem codes. Paying, cancelling and your cards stay on
    /// discord.com: a button to the real page.
    fn billing_stub(&mut self, ui: &mut Ui, t: &Theme, text: &str, button: &str, what: &str) {
        if !text.is_empty() {
            note(ui, t, text);
        }
        if secondary_button(ui, t, button).clicked() {
            self.open_discord(ui, what);
        }
        ui.add_space(8.0);
    }

    /// A list a billing page shows: `None` while it loads (a spinner or the
    /// error is drawn), the rows once it's there. Demo mode has none.
    fn billing_list(&mut self, ui: &mut Ui, t: &Theme, tag: &str, path: &str) -> Option<Vec<Value>> {
        if self.demo {
            return Some(Vec::new());
        }
        self.api_get_once(tag, path);
        match self.api_results.get(tag) {
            Some(Ok(Value::Array(a))) => Some(a.clone()),
            Some(Ok(_)) => Some(Vec::new()),
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't load this: {e}", &[("e", &e)])).color(t.danger));
                if secondary_button(ui, t, "Try again").clicked() {
                    self.api(tag, reqwest::Method::GET, path.to_string(), None);
                }
                None
            }
            None => {
                super::chat_placeholder::text_rows(ui, 3, t.text_normal, 4);
                None
            }
        }
    }

    fn boost_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Server Boosts");
        note(ui, t, "Boosting a server unlocks perks for everyone in that server.");
        if let Some(slots) = self.billing_list(ui, t, "us:boost-slots", "/users/@me/guilds/premium/subscription-slots") {
            subheading(ui, t, &crate::i18n::trf("Your Boosts — {n}", &[("n", &slots.len())]));
            if slots.is_empty() {
                note(ui, t, "You have no Boosts.");
            }
            for slot in &slots {
                let guild = Id::from_value(&slot["premium_guild_subscription"]["guild_id"]);
                let name = match guild {
                    Some(g) => self.store.guilds.get(&g).map_or_else(|| crate::i18n::tr("A server you're no longer in").to_string(), |gs| gs.guild.name.clone()),
                    None => crate::i18n::tr("Unused Boost").to_string(),
                };
                let cooldown = slot["cooldown_ends_at"].as_str().and_then(|c| chrono::DateTime::parse_from_rfc3339(c).ok()).filter(|c| *c > chrono::Utc::now());
                let mut status = match (guild.is_some(), cooldown) {
                    (_, Some(c)) => crate::i18n::trf("On cooldown until {date}", &[("date", &long_date(&c.to_rfc3339()))]),
                    (true, None) => crate::i18n::tr("Can be moved to another server").to_string(),
                    (false, None) => crate::i18n::tr("Ready to use").to_string(),
                };
                if slot["canceled"].as_bool() == Some(true) {
                    status.push_str(&format!(" · {}", crate::i18n::tr("Cancelled")));
                }
                Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(name).font(crate::style::medium(16.0)).color(t.header_primary));
                    ui.label(RichText::new(status).size(13.0).color(t.text_muted));
                });
                ui.add_space(8.0);
            }
        }
        self.billing_stub(ui, t, "Buying, moving and cancelling Boosts happens on Discord (mind the 7-day cooldown).", "Manage Boosts on discord.com", "manage your Boosts");
        subheading(ui, t, "Perks");
        /// A cell of Discord's perk table: a value, a tick or a cross.
        enum Perk {
            V(&'static str),
            Yes,
            No,
        }
        use Perk::{No, Yes, V};
        let perks: &[(&str, [Perk; 3])] = &[
            ("Emoji Slots", [V("100"), V("150"), V("250")]),
            ("Sticker Slots", [V("15"), V("30"), V("60")]),
            ("Soundboard Slots", [V("24"), V("36"), V("48")]),
            ("Stream Quality", [V("720p & 60fps"), V("1440p & 60fps"), V("1440p & 60fps")]),
            ("Audio Quality", [V("128kbps"), V("256kbps"), V("384kbps")]),
            ("Upload Size Limit", [V("10MB"), V("50MB"), V("100MB")]),
            ("Video Stage Seats", [V("50"), V("150"), V("300")]),
            ("Animated Server Icon", [Yes, Yes, Yes]),
            ("Server Invite Background", [Yes, Yes, Yes]),
            ("Server Banner", [No, V("Static"), V("Animated")]),
            ("Custom Role Icons", [No, Yes, Yes]),
            ("Custom Invite Link", [No, No, Yes]),
        ];
        Grid::new("boost_perks").num_columns(4).spacing(vec2(28.0, 12.0)).show(ui, |ui| {
            ui.label("");
            for (level, boosts) in [("Level 1", "2 Boosts"), ("Level 2", "7 Boosts"), ("Level 3", "14 Boosts")] {
                ui.vertical(|ui| {
                    ui.label(RichText::new(crate::i18n::tr(level)).font(crate::style::medium(15.0)).color(t.header_primary));
                    ui.label(RichText::new(crate::i18n::tr(boosts)).size(12.0).color(t.text_muted));
                });
            }
            ui.end_row();
            for (name, levels) in perks {
                ui.label(RichText::new(crate::i18n::tr(name)).size(15.0).color(t.header_primary));
                for cell in levels {
                    let (name, color) = match cell {
                        V(v) => {
                            ui.label(RichText::new(crate::i18n::tr(v)).size(15.0).color(t.text_normal));
                            continue;
                        }
                        Yes => ("check", t.header_primary),
                        No => ("cross", t.interactive_muted),
                    };
                    let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    if let Some(src) = super::settings_icons::icon(name, color) {
                        egui::Image::new(src).paint_at(ui, rect);
                    }
                }
                ui.end_row();
            }
        });
    }

    fn subscriptions_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Subscriptions");
        self.want_subscriptions();
        if let Some(subs) = self.billing_list(ui, t, super::nitro::SUBSCRIPTIONS, super::nitro::SUBSCRIPTIONS_AGAIN) {
            if subs.is_empty() {
                note(ui, t, "You have no subscriptions.");
            }
            for sub in &subs {
                let plans: Vec<String> = sub["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| {
                        let name = crate::i18n::tr(plan_name(item["plan_id"].as_str().unwrap_or("")));
                        match item["quantity"].as_u64().unwrap_or(1) {
                            0 | 1 => name.to_string(),
                            n => crate::i18n::trf("{n} × {name}", &[("n", &n), ("name", &name)]),
                        }
                    })
                    .collect();
                let title = if plans.is_empty() { crate::i18n::tr("Subscription").to_string() } else { plans.join(" + ") };
                let end = sub["current_period_end"].as_str().map(long_date).unwrap_or_default();
                let (state, color) = match sub["status"].as_u64().unwrap_or(1) {
                    1 => ("Active", Color32::from_rgb(0x23, 0xa5, 0x5a)),
                    2 => ("Payment overdue", t.danger),
                    3 => ("Cancelled", Color32::from_rgb(0xf0, 0xb2, 0x32)),
                    4 => ("Ended", t.text_muted),
                    6 => ("On hold", Color32::from_rgb(0xf0, 0xb2, 0x32)),
                    _ => ("Inactive", t.text_muted),
                };
                let when = match sub["status"].as_u64().unwrap_or(1) {
                    1 if !end.is_empty() => crate::i18n::trf("Renews on {end}", &[("end", &end)]),
                    3 if !end.is_empty() => crate::i18n::trf("Ends on {end}", &[("end", &end)]),
                    _ => String::new(),
                };
                let since = sub["created_at"].as_str().map(long_date).unwrap_or_default();
                Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&title).font(crate::style::medium(16.0)).color(t.header_primary));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(crate::i18n::tr(state)).font(crate::style::medium(14.0)).color(color));
                        });
                    });
                    if !when.is_empty() {
                        ui.label(RichText::new(when).size(14.0).color(t.text_normal));
                    }
                    if !since.is_empty() {
                        ui.label(RichText::new(crate::i18n::trf("Subscribed since {since}", &[("since", &since)])).size(13.0).color(t.text_muted));
                    }
                });
                ui.add_space(8.0);
            }
        }
        self.billing_stub(ui, t, "Changing or cancelling a plan happens on Discord.", "Manage Subscriptions on discord.com", "manage your subscriptions");
    }

    fn gifts_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Redeem Codes");
        note(ui, t, "Received a code for Nitro or a game? That's exciting! Enter it below.");
        let code_id = egui::Id::new("settings_gift_code");
        let mut text: String = ui.data(|d| d.get_temp(code_id)).unwrap_or_default();
        // A pasted gift link works too: the code is its last part.
        let code: String = text.trim().trim_end_matches('/').rsplit('/').next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let mut look_up = false;
        ui.horizontal(|ui| {
            Frame::none().fill(Color32::from_black_alpha(31)).stroke(Stroke::new(1.0_f32, overlay(0.2))).rounding(8.0).inner_margin(Margin::symmetric(10.0, 8.0)).show(ui, |ui| {
                let r = ui.add(TextEdit::singleline(&mut text).frame(false).hint_text("WUMP-USWU-MPUS-WUMP").desired_width(ui.available_width() - 130.0));
                look_up |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
            look_up |= primary_button(ui, t, "Check Code").clicked();
        });
        ui.data_mut(|d| d.insert_temp(code_id, text));
        if look_up && !code.is_empty() && !self.demo {
            self.api_results.remove("us:gift-redeem");
            self.api("us:gift-code", reqwest::Method::GET, format!("/entitlements/gift-codes/{code}?with_application=false&with_subscription_plan=true"), None);
        }
        ui.add_space(8.0);
        if self.api_busy("us:gift-code") || self.api_busy("us:gift-redeem") {
            ui.spinner();
        }
        match self.api_results.get("us:gift-redeem") {
            Some(Ok(_)) => {
                ui.label(RichText::new(crate::i18n::tr("Redeemed! It's on your account now.")).font(crate::style::medium(15.0)).color(Color32::from_rgb(0x23, 0xa5, 0x5a)));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't redeem that code: {e}", &[("e", &e)])).color(t.danger));
            }
            None => {}
        }
        let found = match self.api_results.get("us:gift-code") {
            Some(Ok(v)) => Some(Ok(v.clone())),
            Some(Err(e)) => Some(Err(e.clone())),
            None => None,
        };
        match found {
            Some(Ok(gift)) if !matches!(self.api_results.get("us:gift-redeem"), Some(Ok(_))) => {
                let what = gift["subscription_plan"]["name"].as_str().or(gift["store_listing"]["sku"]["name"].as_str()).unwrap_or(crate::i18n::tr("A gift")).to_string();
                let used = gift["redeemed"].as_bool() == Some(true) || (gift["max_uses"].as_u64().is_some_and(|m| m > 0 && gift["uses"].as_u64().unwrap_or(0) >= m));
                let expired = gift["expires_at"].as_str().and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok()).is_some_and(|e| e < chrono::Utc::now());
                let from = gift["user"]["global_name"].as_str().or(gift["user"]["username"].as_str()).map(|u| crate::i18n::trf("From {u}", &[("u", &u)])).unwrap_or_default();
                let gift_code = gift["code"].as_str().unwrap_or("").to_string();
                let mut redeem = false;
                Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&what).font(crate::style::medium(16.0)).color(t.header_primary));
                            if !from.is_empty() {
                                ui.label(RichText::new(&from).size(13.0).color(t.text_muted));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if used {
                                ui.label(RichText::new(crate::i18n::tr("Already redeemed")).size(14.0).color(t.text_muted));
                            } else if expired {
                                ui.label(RichText::new(crate::i18n::tr("Expired")).size(14.0).color(t.text_muted));
                            } else {
                                redeem = primary_button(ui, t, "Redeem").clicked();
                            }
                        });
                    });
                });
                if redeem && !gift_code.is_empty() {
                    self.api("us:gift-redeem", reqwest::Method::POST, format!("/entitlements/gift-codes/{gift_code}/redeem"), Some(json!({ "channel_id": null, "gateway_checkout_context": null })));
                }
            }
            Some(Err(e)) => {
                let text = if e.contains("404") || e.contains("10038") { crate::i18n::tr("That code isn't valid. Check it and try again.").to_string() } else { crate::i18n::trf("Couldn't check that code: {e}", &[("e", &e)]) };
                ui.label(RichText::new(text).color(t.danger));
            }
            _ => {}
        }
        if self.demo {
            note(ui, t, "You're in demo mode: codes aren't checked.");
        }

        section(ui, t, 1, "The Gifting Badge");
        Grid::new("gifting_badge").num_columns(2).spacing(vec2(28.0, 8.0)).show(ui, |ui| {
            for (name, n) in [("Patron", "Gifted 1x"), ("Champion", "Gifted 2x"), ("Luminary", "Gifted 3x"), ("Icon", "Gifted 6x"), ("Hero", "Gifted 10x"), ("Legend", "Gifted 20x")] {
                ui.label(RichText::new(crate::i18n::tr(name)).font(crate::style::medium(15.0)).color(t.header_primary));
                ui.label(RichText::new(crate::i18n::tr(n)).size(14.0).color(t.text_muted));
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        note(ui, t, "Your badge progresses as you gift. Exceptions include when a gift is refunded or when fraud is detected.");

        section(ui, t, 2, "Gifts I Purchased");
        if let Some(gifts) = self.billing_list(ui, t, "us:gifts", "/users/@me/entitlements/gifts") {
            if gifts.is_empty() {
                note(ui, t, "You have no gifts waiting to be given.");
            }
            for gift in &gifts {
                let name = gift["sku"]["name"].as_str().or(gift["subscription_plan"]["name"].as_str()).unwrap_or(crate::i18n::tr("A gift"));
                Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(name).font(crate::style::medium(16.0)).color(t.header_primary));
                    ui.label(RichText::new(crate::i18n::tr("Not given yet. Create its gift link on discord.com.")).size(13.0).color(t.text_muted));
                });
                ui.add_space(8.0);
            }
        }
    }

    fn billing_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Payment Methods");
        self.billing_stub(ui, t, "Your cards and other payment methods, your gift card balance and where to add a new one.", "Manage Payment Methods on discord.com", "manage your payment methods");
        section(ui, t, 1, "Transaction History");
        if let Some(payments) = self.billing_list(ui, t, "us:payments", "/users/@me/billing/payments?limit=30") {
            if payments.is_empty() {
                note(ui, t, "You have no past payments.");
            }
            for pay in &payments {
                let what = pay["description"].as_str().filter(|d| !d.is_empty()).or(pay["sku"]["name"].as_str()).unwrap_or(crate::i18n::tr("Payment"));
                let date = pay["created_at"].as_str().map(long_date).unwrap_or_default();
                let amount = money(pay["amount"].as_i64().unwrap_or(0), pay["currency"].as_str().unwrap_or(""));
                let refunded = pay["amount_refunded"].as_i64().unwrap_or(0) > 0;
                let (state, color) = match pay["status"].as_u64().unwrap_or(1) {
                    0 => ("Pending", t.text_muted),
                    1 if refunded => ("Refunded", Color32::from_rgb(0xf0, 0xb2, 0x32)),
                    1 => ("", t.text_muted),
                    2 => ("Failed", t.danger),
                    3 => ("Reversed", Color32::from_rgb(0xf0, 0xb2, 0x32)),
                    4 => ("Refunded", Color32::from_rgb(0xf0, 0xb2, 0x32)),
                    _ => ("Cancelled", t.text_muted),
                };
                ui.horizontal(|ui| {
                    ui.set_height(44.0);
                    ui.vertical(|ui| {
                        ui.add_space(4.0);
                        ui.label(RichText::new(what).size(15.0).color(t.header_primary));
                        ui.label(RichText::new(&date).size(13.0).color(t.text_muted));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(&amount).font(crate::style::medium(15.0)).color(t.header_primary));
                        if !state.is_empty() {
                            ui.add_space(8.0);
                            ui.label(RichText::new(crate::i18n::tr(state)).size(13.0).color(color));
                        }
                    });
                });
                let y = ui.cursor().top();
                ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
            }
        }
    }

    /// Data & Privacy → "Request my data": pick what goes in the package,
    /// then ask Discord for it (it emails you a link; one request per 30 days).
    fn data_request(&mut self, ui: &mut Ui, t: &Theme) {
        if !self.demo {
            self.api_get_once("us:harvest", "/users/@me/harvest");
        }
        // Discord's answer comes in a dialog with one "Okay".
        let answer_id = egui::Id::new("settings_harvest_answer");
        match self.api_take("us:harvest-post") {
            Some(Ok(v)) => {
                self.api_results.insert("us:harvest".into(), Ok(v));
                ui.data_mut(|d| d.insert_temp::<Result<(), String>>(answer_id, Ok(())));
            }
            Some(Err(e)) => {
                log::warn!("settings: data request refused: {e}");
                ui.data_mut(|d| d.insert_temp::<Result<(), String>>(answer_id, Err(e)));
            }
            None => {}
        }
        if let Some(answer) = ui.data(|d| d.get_temp::<Result<(), String>>(answer_id)) {
            let (title, body) = match &answer {
                Ok(()) => ("Request received", crate::i18n::tr("Data requested. Discord will email you when it's ready.")),
                Err(e) => ("Oops, something went wrong...", e.as_str()),
            };
            let shown = super::button::Alert::new("settings_harvest_answer", crate::i18n::tr(title), super::button::Button::primary("Okay")).subtitle(body).alone().enter_confirms().order(egui::Order::Tooltip).show(ui.ctx(), t, |_| {});
            if shown.confirm || shown.cancel {
                ui.data_mut(|d| d.remove::<Result<(), String>>(answer_id));
            }
        }
        let asked = match self.api_results.get("us:harvest") {
            Some(Ok(v)) => v["created_at"].as_str().map(long_date),
            _ => None,
        };
        let open_id = egui::Id::new("settings_harvest_open");
        let open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
        let about = "If you need a copy of your personal data from your account's entire history, you can get it here.";
        if let Some(date) = asked {
            side_row(ui, t, "Request my data", about, false, 220.0, |ui| {
                ui.label(RichText::new(crate::i18n::trf("Requested on {date}", &[("date", &date)])).size(13.0).color(t.text_muted));
            });
            return;
        }
        if button_row(ui, t, "Request my data", about, if open { "Never mind" } else { "Request Data" }, ButtonKind::Secondary) {
            ui.data_mut(|d| d.insert_temp(open_id, !open));
        }
        if !open {
            return;
        }
        // (What Discord calls each part of the package, and what it sends.)
        const PARTS: [(&str, &str); 7] = [("Account", "Account"), ("Your Activity", "Analytics"), ("Activities", "Activities"), ("Ads", "Ads"), ("Messages", "Messages"), ("Servers", "Servers"), ("Support Tickets", "Zendesk")];
        let picks_id = egui::Id::new("settings_harvest_parts");
        let mut picks: [bool; 7] = ui.data(|d| d.get_temp(picks_id)).unwrap_or([true; 7]);
        let mut send = false;
        Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(crate::i18n::tr("Submit Data Request")).font(crate::style::medium(16.0)).color(t.header_primary));
            ui.add(egui::Label::new(RichText::new(crate::i18n::tr("Select the data that you'd like to be included in your data package. Some selections, like Messages, may delay the delivery of your package and it may take up to 30 days to collect your data. Discord emails you at your account's address when the package is ready.")).size(14.0).color(t.text_muted)).wrap());
            ui.add_space(8.0);
            for (i, (label, _)) in PARTS.iter().enumerate() {
                ui.checkbox(&mut picks[i], RichText::new(crate::i18n::tr(label)).size(15.0).color(t.text_normal));
            }
            ui.add_space(10.0);
            ui.add_enabled_ui(picks.iter().any(|p| *p) && !self.demo, |ui| {
                send = primary_button(ui, t, "Request My Data").clicked();
            });
        });
        ui.add_space(16.0);
        ui.data_mut(|d| d.insert_temp(picks_id, picks));
        if send {
            let backends: Vec<&str> = PARTS.iter().zip(picks).filter(|(_, on)| *on).map(|((_, key), _)| *key).collect();
            self.api("us:harvest-post", reqwest::Method::POST, "/users/@me/harvest", Some(json!({ "backends": backends })));
            ui.data_mut(|d| d.insert_temp(open_id, false));
        }
    }

    // ---- Experience -----------------------------------------------------------

    fn appearance_tab(&mut self, ui: &mut Ui, t: &Theme) {
        let ready = matches!(self.api_results.get("us:settings"), Some(Ok(_)));
        section(ui, t, 0, "Theme");
        let current = if self.rencord.theme.base.is_empty() { "dark".to_string() } else { self.rencord.theme.base.clone() };
        if let Some(v) = toggle_row(ui, t, "Same as Device Theme", if cfg!(target_os = "linux") { "Use desktop settings." } else { "Match Windows' light or dark mode: the Light theme in light mode, your dark theme otherwise." }, self.prefs.theme_follow_device) {
            self.prefs.theme_follow_device = v;
            if v && current != "light" {
                self.prefs.theme_dark = current.clone();
            }
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        }
        subheading(ui, t, "Default Themes");
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // Discord's order: Light, Ash, Dark, Onyx.
            for key in ["light", "ash", "dark", "onyx"] {
                let label = &crate::style::PRESETS.iter().find(|(k, _)| *k == key).map_or("Light", |(_, l)| *l);
                let preview = crate::style::Theme::preset(key);
                let (rect, resp) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
                let sel = current == key;
                ui.painter().rect_filled(rect, 8.0, preview.bg_primary);
                ui.painter().rect_stroke(rect, 8.0, Stroke::new(if sel { 2.0_f32 } else { 1.0_f32 }, if sel { t.accent } else if resp.hovered() { t.interactive_hover } else { overlay(0.24) }));
                if sel {
                    ui.painter().circle_filled(rect.right_top() + vec2(-2.0, 2.0), 9.0, t.accent);
                    ui.painter().text(rect.right_top() + vec2(-2.0, 2.0), Align2::CENTER_CENTER, icon::CHECK, icon_font(10.0), Color32::WHITE);
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr(label)).clicked() {
                    pick = Some(key.to_string());
                }
            }
        });
        ui.add_space(16.0);
        if let Some(k) = pick {
            // Like Discord: a plain theme drops the Nitro colour theme.
            self.prefs.theme_color = Some("none".into());
            // Picking one yourself stops following Windows.
            self.prefs.theme_follow_device = false;
            if k != "light" {
                self.prefs.theme_dark = k.clone();
            }
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
            self.set_base_theme(&k);
            // Discord's names for the same themes.
            let discord = match k.as_str() {
                "light" => "light",
                "ash" => "dark",
                "onyx" => "midnight",
                _ => "darker",
            };
            if ready && self.prefs.sync_theme {
                self.set_discord_setting("theme", json!(discord));
            }
        }
        // Discord's Nitro colour themes.
        subheading(ui, t, "Colour Themes");
        note(ui, t, "Tints all of RustCord with one of Discord's gradients. The first one follows the theme you picked in Discord.");
        let choice = self.prefs.theme_color.clone();
        let account: Option<crate::style::Gradient> = match self.client_theme.preset.and_then(crate::style::gradient_preset) {
            Some(p) => Some(p.gradient()),
            None => {
                let colors: Vec<Color32> = self.client_theme.colors.iter().filter_map(|c| crate::style::parse_hex(c)).collect();
                (!colors.is_empty()).then(|| crate::style::Gradient::even(&colors, self.client_theme.angle))
            }
        };
        let plain = crate::style::Theme::preset(&current).bg_primary;
        let mut new_choice: Option<Option<String>> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            if color_swatch(ui, t, account.as_ref(), plain, choice.is_none(), "Your Discord theme").clicked() {
                new_choice = Some(None);
            }
            if color_swatch(ui, t, None, plain, choice.as_deref() == Some("none"), "Default colours (no gradient)").clicked() {
                new_choice = Some(Some("none".into()));
            }
            for p in crate::style::GRADIENT_PRESETS {
                let key = format!("preset:{}", p.id);
                if color_swatch(ui, t, Some(&p.gradient()), plain, choice.as_deref() == Some(key.as_str()), p.name).clicked() {
                    new_choice = Some(Some(key));
                }
            }
            // RustCord's own: the plain colours with an accent that goes
            // round the hue wheel (only while RustCord is in front).
            if rgb_swatch(ui, t, choice.as_deref() == Some(crate::rgb::CHOICE)).clicked() {
                new_choice = Some(Some(crate::rgb::CHOICE.into()));
            }
            // And your own colours, set below once they're picked.
            let own = &self.prefs.own_colors;
            let colors = crate::style::Gradient::even(&own.at(0.0), own.angle);
            if color_swatch(ui, t, Some(&colors), plain, choice.as_deref() == Some(super::own_look::CHOICE), "Your Own Colours").clicked() {
                new_choice = Some(Some(super::own_look::CHOICE.into()));
            }
        });
        if let Some(c) = new_choice {
            self.prefs.theme_color = c;
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
            self.apply_theme();
        }
        self.own_colors_ui(ui, t);
        self.own_accent_ui(ui, t);
        self.own_parts_ui(ui, t);
        self.own_font_ui(ui, t);
        self.background_ui(ui, t);
        self.share_look_ui(ui, t);
        ui.add_space(16.0);
        if let Some(v) = toggle_row(ui, t, "Sync theme across my devices", "A theme you pick here is saved to your Discord account, so your other Discord apps switch too.", self.prefs.sync_theme) {
            self.prefs.sync_theme = v;
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        }
        if let Some(v) = toggle_row(ui, t, "Apply theme to other users' profiles", "", self.prefs.profile_theme_sync) {
            self.prefs.profile_theme_sync = v;
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Show other users' profile themes", "Off: everyone's profile is drawn in your theme's colours instead of their own.", self.prefs.profile_themes) {
            self.prefs.profile_themes = v;
            self.save_prefs();
        }
        subheading(ui, t, "Zoom Level");
        note(ui, t, "Make everything in RustCord bigger or smaller.");
        let mut zoom = ui.ctx().zoom_factor() * 100.0;
        let r = ui.add(Slider::new(&mut zoom, 50.0..=200.0).clamping(egui::SliderClamping::Edits).step_by(10.0).suffix("%"));
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            self.prefs.zoom = (zoom / 100.0).clamp(0.5, 2.0);
            crate::features::apply_zoom(ui.ctx(), self.prefs.zoom);
            self.save_prefs();
        }
        if cfg!(target_os = "linux") {
            ui.add_space(12.0);
            if let Some(v) = toggle_row(ui, t, "Use System Font", "Show text in the font picked in your desktop's settings instead of Discord's. A theme that names a font keeps its own.", self.prefs.desktop_font) {
                self.prefs.desktop_font = v;
                self.save_prefs();
                self.apply_theme();
            }
        }
        ui.add_space(20.0);
        let styles = crate::emoji::Style::ALL;
        let current = styles.iter().position(|(s, _)| *s == self.prefs.emoji_style).unwrap_or(0);
        let desc = "Whose pictures emoji are drawn with, for you alone: everyone else sees their own. Windows uses Microsoft's, Macs and iPhones Apple's, and Android and most Linux desktops Google's.";
        if let Some(i) = choice_row(ui, t, "emoji_style", "Emoji Style", desc, &styles.map(|(_, name)| name), current) {
            self.prefs.emoji_style = styles[i].0;
            self.save_prefs();
            crate::emoji::set_style(self.prefs.emoji_style);
            ui.ctx().request_repaint();
        }
        ui.label(RichText::new("😀 😂 🥰 😎 😭 👍 ❤️ 🔥 🎉 🦀").size(24.0));
        self.window_transparency_settings(ui, t);
        ui.add_space(12.0);
        note(ui, t, "Custom themes and QuickCSS are under RustCord → Themes.");
        if related(ui, t, "accessibility", "Accessibility", "Change saturation of colours, enable high-contrast mode and more") {
            self.go_settings(SettingsTab::Accessibility);
        }

        section(ui, t, 1, "UI Themes");
        note(ui, t, "Changes the look and feel of all of RustCord. Your colour theme stays as it is.");
        let no_glass = self.see_through_unavailable();
        let glass = super::ui_theme::GlassSettings { transparency: &mut self.prefs.glass_transparency, unfocused: &mut self.prefs.glass_unfocused, unavailable: no_glass };
        let picked = super::ui_theme::picker(ui, t, self.prefs.ui_theme, glass);
        if let Some(theme) = picked.theme {
            self.prefs.ui_theme = theme;
            self.save_prefs();
            self.apply_theme();
        }
        if picked.transparency_moved {
            self.sync_glass();
        }
        // (The window follows on the next frame, see `sync_backdrop`.)
        if picked.transparency_done || picked.unfocused_changed {
            self.save_prefs();
        }
        if no_glass {
            ui.add_space(8.0);
            note(ui, t, "The see-through window needs Windows 11 22H2 or later, so here the panels stay opaque.");
        }

        section(ui, t, 2, "App Icon");
        note(ui, t, "Choose which icon RustCord uses.");
        match super::app_icon::picker(ui, t, &self.prefs.app_icon) {
            Some(Ok(icon)) => {
                self.prefs.app_icon = icon;
                self.save_prefs();
                self.apply_app_icon();
            }
            Some(Err(e)) => self.toast(crate::i18n::trf("Couldn't use this picture: {error}", &[("error", &e)]), true),
            None => {}
        }
        ui.add_space(12.0);
        if let Some(v) = toggle_row(ui, t, "Show it on the Home button", "The button at the top of the server list, which opens your messages, shows the same icon.", self.prefs.home_shows_icon) {
            self.prefs.home_shows_icon = v;
            self.save_prefs();
            super::home_button::show_icon(ui.ctx(), v.then(|| self.prefs.app_icon.spec()));
        }

        section(ui, t, 3, "Messages");
        subheading(ui, t, "Show images, videos and lolcats...");
        if ready {
            self.discord_toggle(ui, t, "inline_embed_media", "When posted as links to chat", "", false, true);
            self.discord_toggle(ui, t, "inline_attachment_media", "When uploaded directly to Discord", "", false, true);
            self.discord_toggle(ui, t, "render_embeds", "Show embeds and link previews", "", false, true);
            self.discord_toggle(ui, t, "render_reactions", "Show emoji reactions", "", false, true);
        } else {
            super::chat_placeholder::text_rows(ui, 4, t.text_normal, 3);
        }
        if self.proto_ready() {
            subheading(ui, t, "Show spoiler content");
            let mode = self.account_proto.string(&[6, 4]).unwrap_or_default();
            let mode = if mode.is_empty() { "ON_CLICK".to_string() } else { mode };
            for (key, title) in [("ON_CLICK", "On click"), ("IF_MODERATOR", "On servers I moderate"), ("ALWAYS", "Always")] {
                if radio_row(ui, t, title, "", mode == key) && mode != key {
                    self.set_proto(&[6, 4], Leaf::StringValue(key.into()));
                }
            }
            ui.add_space(12.0);
        } else {
            web(ui, t, "Show spoiler content", "On click, on servers I moderate, or always.");
        }
        // Discord's TextAndImagesSettings.use_thread_sidebar (on unless set).
        self.proto_toggle(ui, t, &[6, 3], "Open threads in split view", "", false, true, true);
        if let Some(v) = toggle_row(ui, t, "Show user avatars", "Show a small avatar beside each name in the Compact chat display (Accessibility → Chat Message Display).", self.prefs.compact_avatars) {
            self.prefs.compact_avatars = v;
            self.save_prefs();
        }
        if self.proto_ready() {
            let shown = self.store.favorites.guild_visible != Some(false);
            if let Some(v) = toggle_row(ui, t, "Show Favourites server", "Your Favourites stay saved, even if you toggle this off.", shown) {
                self.store.favorites.guild_visible = Some(v);
                self.set_proto(&[15, 3], Leaf::BoolValue(v));
            }
        } else {
            web(ui, t, "Show Favourites server", "Your Favourites stay saved, even if you toggle this off.");
        }
        if related(ui, t, "accessibility", "Accessibility", "Adjust the visual density of chat messages and UI") {
            self.go_settings(SettingsTab::Accessibility);
            ui.data_mut(|d| d.insert_temp(jump_id(), 1usize));
        }

        section(ui, t, 4, "Chat Box");
        locked_row(ui, t, "Preview emojis, mentions and markdown syntax as you type", "", Locked::Always);
        if ready {
            self.discord_toggle(ui, t, "convert_emoticons", "Automatically convert emoticons in your messages to emojis", "For example, when you type :) Discord will convert it to 🙂", false, true);
        }
        let spell_note = if cfg!(target_os = "linux") {
            "Underline misspelled words as you type; right-click one for corrections. Uses your system's Hunspell dictionaries."
        } else if cfg!(target_os = "macos") {
            "Underline misspelled words as you type; right-click one for corrections. Uses your Mac's dictionaries."
        } else {
            "Underline misspelled words as you type; right-click one for corrections. Uses your Windows dictionaries."
        };
        if let Some(v) = toggle_row(ui, t, "Spellcheck", spell_note, self.prefs.spellcheck) {
            self.prefs.spellcheck = v;
            self.save_prefs();
        }
        // (Stickers after the emoji in the ":" list; off unless turned on, as on Discord.)
        self.proto_toggle(ui, t, &[6, 28], "Show stickers in autocomplete results", "Allows stickers to appear in your autocomplete results.", false, false, true);
        // ("@game" in the message box's "@" list.)
        self.proto_toggle(ui, t, &[6, 39], "Show games in autocomplete results", "", false, true, true);
        if let Some(v) = toggle_row(ui, t, "Show send message button", "", self.prefs.send_button) {
            self.prefs.send_button = v;
            self.save_prefs();
        }
        let mut buttons = self.prefs.box_buttons;
        for (label, shown) in [
            ("Show gift button", &mut buttons.gift),
            ("Show GIF button", &mut buttons.gif),
            ("Show sticker button", &mut buttons.sticker),
            ("Show emoji button", &mut buttons.emoji),
            ("Show Apps button", &mut buttons.apps),
        ] {
            if let Some(v) = toggle_row(ui, t, label, "", *shown) {
                *shown = v;
            }
        }
        if buttons != self.prefs.box_buttons {
            self.prefs.box_buttons = buttons;
            self.save_prefs();
        }
        let ctrl_title = if cfg!(target_os = "macos") { "Send with Cmd + Enter" } else { "Send with Ctrl + Enter" };
        let ctrl_note = if cfg!(target_os = "macos") { "Cmd + Enter sends and Enter starts a new line, so the Enter that confirms an IME candidate never sends." } else { "Ctrl + Enter sends and Enter starts a new line, so the Enter that confirms an IME candidate never sends." };
        if let Some(v) = toggle_row(ui, t, ctrl_title, ctrl_note, self.prefs.ctrl_enter_send) {
            self.prefs.ctrl_enter_send = v;
            self.save_prefs();
        }

        section(ui, t, 5, "Typing Effects");
        self.typing_effects(ui, t);

        section(ui, t, 6, "Search");
        // Discord's choice of where a search from a DM looks.
        if self.proto_ready() {
            subheading(ui, t, "By default, searching in DMs...");
            let all = self.account_proto.bool(&[6, 36]).unwrap_or(false);
            for (title, on) in [("Searches only in the selected DM", false), ("Searches across all my DMs", true)] {
                if radio_row(ui, t, title, "", all == on) && all != on {
                    self.set_proto(&[6, 36], Leaf::BoolValue(on));
                }
                ui.add_space(8.0);
            }
        } else {
            locked_row(ui, t, "By default, searching in DMs...", "", Locked::Web);
        }

        section(ui, t, STREAMER_MODE_SECTION, "Streamer Mode");
        let mut changed = false;
        if let Some(v) = toggle_row(ui, t, "Enable Streamer Mode", "Streamer Mode hides your personal info so others watching your stream can't see it.", self.prefs.streaming()) {
            self.set_streamer_mode(v);
        }
        // (Only while Detect Running Games is on: that is when RustCord
        // looks at the programs running.)
        if self.prefs.experiments.game_detection {
            if let Some(v) = toggle_row(ui, t, "Automatically enable Streamer Mode if OBS or XSplit are running", "", self.prefs.streamer_auto) {
                self.prefs.streamer_auto = v;
                changed = true;
            }
        }
        subheading(ui, t, "If Streamer Mode is enabled...");
        let p = &mut self.prefs;
        for (title, desc, value) in [
            ("Hide my personal information, such as email, connected accounts and notes", "Usernames are cut to their first letter, bios, notes and connected accounts are hidden, and Settings covers the pages with your account details.", &mut p.streamer_hide_personal),
            ("Disable all sound effects", "", &mut p.streamer_no_sounds),
            ("Disable notifications", "", &mut p.streamer_no_notifications),
        ] {
            if let Some(v) = toggle_row(ui, t, title, desc, *value) {
                *value = v;
                changed = true;
            }
        }
        if changed {
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Hide invite links to Discord servers", "While Streamer Mode is on, the code of every invite link in chat is shown as dots.", self.prefs.streamer_hide_invites) {
            self.prefs.streamer_hide_invites = v;
            self.save_prefs();
        }

        section(ui, t, 8, "Layout");
        note(ui, t, "The grip at the top of the member list drags it to the other side, too.");
        let now = self.prefs.member_list_side;
        for (side, title) in [(super::layout::Side::Right, "Member list on the right"), (super::layout::Side::Left, "Member list on the left")] {
            if radio_row(ui, t, title, "", now == side) && now != side {
                self.prefs.member_list_side = side;
                self.save_prefs();
            }
            ui.add_space(8.0);
        }
    }

    /// Appearance → Typing Effects: how the message box's letters move as you
    /// type and what colour they are, with a box that types a sentence to show it.
    fn typing_effects(&mut self, ui: &mut Ui, t: &Theme) {
        use super::typing_fx::{self, Fx, Style};
        note(ui, t, "Animate and colour the text in the message box while you type.");
        let style = Style::from_prefs(&self.prefs);

        // The preview: the message box, typing a sentence over and over.
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
        ui.painter().rect(rect, 8.0, t.input_bg, Stroke::new(1.0_f32, t.border_subtle));
        if ui.is_rect_visible(rect) {
            const SAMPLE: &str = "Typing in RustCord can look like this!";
            let sample = crate::i18n::tr(SAMPLE);
            let now = ui.input(|i| i.time);
            let motion = super::animating();
            let total = sample.chars().count();
            // A letter every 85 ms, then the sentence rests for two seconds.
            let cycle = total as f64 * 0.085 + 2.0;
            let shown = if style.anim == 0 || !motion { total } else { (((now % cycle) / 0.085) as usize + 1).min(total) };
            let text: String = sample.chars().take(shown).collect();
            let state = typing_fx::state(ui.ctx(), egui::Id::new("settings_typing_preview"));
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            if shown == 1 {
                state.clear();
            }
            state.update(&text, now);
            let fx = Fx { style, state: &state, now, motion };
            let galley = ui.painter().layout_no_wrap(text, FontId::proportional(16.0), t.text_normal);
            let pos = pos2(rect.left() + 16.0, rect.center().y - galley.size().y / 2.0);
            fx.paint(&ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())), &galley, pos, &[], t.text_normal);
            if motion && (style.anim != 0 || fx.cycling()) {
                ui.ctx().request_repaint();
            }
        }
        ui.add_space(20.0);

        let mut changed = false;
        if let Some(i) = choice_row(ui, t, "typing_animation", "Typing animation", "Bounce and Wave move the whole line while you type, Ripple spreads out from the caret, Shake rattles every letter, Pop and Drop bring each new letter in. The text rests when you stop.", &typing_fx::ANIMATIONS, style.anim as usize) {
            self.prefs.typing_animation = i as u8;
            changed = true;
        }
        if let Some(i) = choice_row(ui, t, "typing_color", "Text colour", "The colour of what you type: the theme's, one colour, a gradient of two, or colours that move.", &typing_fx::COLOR_MODES, style.color as usize) {
            self.prefs.typing_color_mode = i as u8;
            changed = true;
        }
        if style.color == 3 {
            if let Some(i) = choice_row(ui, t, "typing_color_anim", "Colour animation", "Rainbow runs through every hue; Flowing gradient and Pulse use your two colours.", &typing_fx::COLOR_ANIMS, style.color_anim as usize) {
                self.prefs.typing_color_anim = i as u8;
                changed = true;
            }
        }
        // How many colours the choice uses.
        let colors = match (style.color, style.color_anim) {
            (1, _) => 1,
            (2, _) | (3, 1 | 2) => 2,
            _ => 0,
        };
        if colors > 0 {
            ui.horizontal(|ui| {
                ui.set_height(36.0);
                ui.label(RichText::new(crate::i18n::tr(if colors == 1 { "Colour" } else { "Colours" })).font(crate::style::medium(16.0)).color(t.header_primary));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().interact_size = vec2(56.0, 32.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if colors == 2 {
                        changed |= egui::color_picker::color_edit_button_srgb(ui, &mut self.prefs.typing_color_b).changed();
                    }
                    changed |= egui::color_picker::color_edit_button_srgb(ui, &mut self.prefs.typing_color_a).changed();
                });
            });
            ui.add_space(16.0);
        }
        if changed {
            self.save_prefs();
        }
        if crate::ui::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed) && (style.anim != 0 || style.color == 3) {
            note(ui, t, "Reduced Motion is on (Accessibility), so the text stays still and animated colours don't move.");
        }
    }

    fn accessibility_tab(&mut self, ui: &mut Ui, t: &Theme) {
        let ready = matches!(self.api_results.get("us:settings"), Some(Ok(_)));
        section(ui, t, 0, "Text Readability");
        let sizes = [12.0_f32, 14.0, 15.0, 16.0, 18.0, 20.0, 24.0];
        let at = sizes.iter().position(|s| (*s - self.prefs.chat_font_size).abs() < 0.5).unwrap_or(3);
        if let Some(i) = marks_slider(ui, t, "Text size in chat", "Adjust the size of the chat font.", &["12px", "14px", "15px", "16px", "18px", "20px", "24px"], at) {
            self.prefs.chat_font_size = sizes[i];
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Always underline links", "Make links stand out more.", self.prefs.underline_links) {
            self.prefs.underline_links = v;
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Display Name Styles", "Enable display name styles – including font, effect and colour – across Discord.", self.prefs.name_styles) {
            self.prefs.name_styles = v;
            self.save_prefs();
        }

        section(ui, t, 1, "Visual Density");
        if let Some(i) = choice_row(ui, t, "ui_density", "UI Density", "Adjust the height of rows in the channel, DM and member lists.", &["Compact", "Default", "Spacious"], self.prefs.ui_density.min(2) as usize) {
            self.prefs.ui_density = i as u8;
            self.save_prefs();
        }
        subheading(ui, t, "Chat Message Display");
        for (on, title, desc) in [(false, "Default", "Avatars, with the name above the message."), (true, "Compact", "The time, the name and the message on one line: more messages on screen.")] {
            if radio_row(ui, t, title, desc, self.prefs.compact_chat == on) && self.prefs.compact_chat != on {
                self.prefs.compact_chat = on;
                self.save_prefs();
            }
        }
        ui.add_space(12.0);
        let gaps = [0.0_f32, 4.0, 8.0, 16.0, 24.0];
        let at = gaps.iter().position(|s| (*s - self.prefs.group_spacing).abs() < 0.5).unwrap_or(3);
        if let Some(i) = marks_slider(ui, t, "Space Between Message Groups", "Adjust the spacing between message groups.", &["0px", "4px", "8px", "16px", "24px"], at) {
            self.prefs.group_spacing = gaps[i];
            self.save_prefs();
        }
        let at = usize::from(self.prefs.corners.min(200) + 25) / 50;
        if let Some(i) = marks_slider(ui, t, "Rounded Corners", "How round the corners of boxes, buttons and pictures are: 0% makes them square. Profile pictures stay round.", &["0%", "50%", "100%", "150%", "200%"], at) {
            self.prefs.corners = i as u8 * 50;
            self.save_prefs();
        }

        section(ui, t, 2, "Colour & Contrast");
        let at = (self.prefs.saturation.clamp(0.0, 1.0) * 10.0).round() as usize;
        if let Some(i) = marks_slider(ui, t, "Saturation", "Reduce the saturation of colours within the app, for those with colour sensitivities. This does not affect the saturation of images, videos, role colours or other user content.", &["0%", "10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%"], at) {
            self.prefs.saturation = i as f32 / 10.0;
            // (Through apply_prefs too, so role colours follow at once.)
            self.save_prefs();
            self.apply_theme();
        }
        if let Some(v) = toggle_row(ui, t, "Apply saturation setting to custom colours", "Apply the above setting to custom colour choices, like role colours.", self.prefs.saturation_custom) {
            self.prefs.saturation_custom = v;
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Enable High Contrast Mode", "Enhance visibility with bold colours and sharp contrast: text and icons at full strength, clearer borders.", self.prefs.high_contrast) {
            self.prefs.high_contrast = v;
            self.save_prefs();
            self.apply_theme();
        }
        if let Some(v) = toggle_row(ui, t, "Sync contrast settings", if cfg!(target_os = "linux") { "Use desktop settings." } else { "Follow Windows' contrast themes (Settings → Accessibility → Contrast themes)." }, self.prefs.contrast_sync) {
            self.prefs.contrast_sync = v;
            self.save_prefs();
            self.apply_theme();
        }
        subheading(ui, t, "Role Colours");
        note(ui, t, "Choose how you would like role colours to be displayed.");
        for (n, title) in [(0u8, "Show role colours in names"), (1, "Show role colours next to names"), (2, "Don't show role colours")] {
            if radio_row(ui, t, title, "", self.prefs.role_colors == n) && self.prefs.role_colors != n {
                self.prefs.role_colors = n;
                self.save_prefs();
            }
        }
        ui.add_space(12.0);
        soon(ui, t, "Official Messages", "Choose how official developer messages look on verified servers that support it.");
        if let Some(v) = toggle_row(ui, t, "Show on/off indicators", "On forms, menus and settings, on/off toggles will have icons.", self.prefs.switch_icons) {
            self.prefs.switch_icons = v;
            self.save_prefs();
        }
        if related(ui, t, "appearance", "Appearance", "Change your app theme") {
            self.go_settings(SettingsTab::Appearance);
        }

        section(ui, t, 3, "Reduced Motion");
        self.animations_off_notice(ui, t);
        let about = "Reduce the amount and intensity of animations, hover effects and other moving effects. Stops GIFs, animated emoji, avatars and other animations.";
        if self.prefs.reduced_motion_sync {
            // Windows decides: shown, not changeable.
            let on = !crate::tray::system_animations();
            side_row(ui, t, "Enable Reduced Motion", about, true, 170.0, |ui| {
                ui.label(RichText::new(crate::i18n::tr(if on { "On (from Windows)" } else { "Off (from Windows)" })).size(13.0).color(t.text_muted));
            });
        } else if let Some(v) = toggle_row(ui, t, "Enable Reduced Motion", about, self.prefs.reduced_motion) {
            self.prefs.reduced_motion = v;
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Sync with computer setting", if cfg!(target_os = "linux") { "Use desktop settings." } else { "Follow Windows' \"Animation effects\" switch (Settings → Accessibility → Visual effects)." }, self.prefs.reduced_motion_sync) {
            self.prefs.reduced_motion_sync = v;
            self.save_prefs();
        }
        // RustCord's own: how popouts, menus and dialogs arrive and leave.
        let reduced = crate::ui::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed);
        let about = if reduced {
            "Popouts, menus and dialogs slide and fade as they open and close. Off while Reduced Motion is on."
        } else {
            "Popouts, menus and dialogs slide and fade as they open and close, like windows do in Windows."
        };
        if let Some(v) = toggle_row(ui, t, "Open and close animations", about, self.prefs.open_animations) {
            self.prefs.open_animations = v;
            self.save_prefs();
        }
        // Discord's: a mark for every second from 3 to 20, labelled at 3, 5,
        // 10, 15 and 20.
        use crate::ui::toast::{MAX_SECONDS, MIN_SECONDS};
        const MARKS: [&str; (MAX_SECONDS - MIN_SECONDS + 1) as usize] = ["3s", "", "5s", "", "", "", "", "10s", "", "", "", "", "15s", "", "", "", "", "20s"];
        let at = (self.prefs.toast_seconds.clamp(MIN_SECONDS, MAX_SECONDS) - MIN_SECONDS) as usize;
        if let Some(i) = marks_slider(ui, t, "Minimum notification duration", "Keep pop-up notifications on screen for at least this long. Notifications that already stay longer are unaffected.", &MARKS, at) {
            self.prefs.toast_seconds = MIN_SECONDS + i as u32;
            self.save_prefs();
        }
        if ready {
            self.discord_toggle(ui, t, "gif_auto_play", "Play GIFs when RustCord is focused", "When off, GIFs play only on hover.", false, self.prefs.gif_auto_play);
            self.discord_toggle(ui, t, "animate_emoji", "Play animated emojis", "Applies to messages, reactions and the emoji picker.", false, self.prefs.animate_emoji);
            subheading(ui, t, "Play sticker animations");
            let st = u64::from(self.prefs.animate_stickers);
            for (n, title, desc) in [
                (0u64, "Always animate", ""),
                (1, "Animate on interaction", "On the desktop client, stickers will animate on hover or focus. On mobile clients, stickers will animate on long-press."),
                (2, "Never animate", ""),
            ] {
                if radio_row(ui, t, title, desc, st == n) && st != n {
                    if self.account_proto.is_empty() {
                        self.set_discord_setting("animate_stickers", json!(n));
                    } else {
                        self.set_proto(&[6, 15], Leaf::UInt32Value(n as u32));
                        self.apply_discord_settings();
                    }
                }
            }
        } else {
            super::chat_placeholder::text_rows(ui, 5, t.text_normal, 4);
        }

        section(ui, t, 4, "Audio & Screen Reader");
        let rates = [-6, -3, 0, 3, 6];
        let at = rates.iter().position(|r| *r == self.prefs.tts_rate).unwrap_or(2);
        if let Some(i) = marks_slider(ui, t, "Text-to-speech rate", "Control the speed at which text is read aloud when using Speak Message (right-click a message).", &["Slowest", "Slow", "Normal", "Fast", "Fastest"], at) {
            self.prefs.tts_rate = rates[i];
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Show image descriptions", "Pictures that were given a description get an ALT tag: hover it to read the description.", self.prefs.image_descriptions) {
            self.prefs.image_descriptions = v;
            self.save_prefs();
        }
        if let Some(v) = toggle_row(ui, t, "Use the legacy chat input", "A plain message box: emoji stay as text while you type and typing effects are off.", self.prefs.legacy_chat_input) {
            self.prefs.legacy_chat_input = v;
            self.save_prefs();
        }
    }

    /// Discord's startup switches (Windows and Linux), for an installed
    /// RustCord only: a copy run from anywhere else never puts itself among
    /// what starts at sign-in (see autostart.rs). The sign-in entry is
    /// written only when a switch is flipped.
    #[cfg(any(windows, target_os = "linux"))]
    fn startup_rows(&mut self, ui: &mut Ui, t: &Theme) {
        let Some(exe) = crate::updater::installed_exe() else { return };
        let opens = crate::autostart::opens_at_login(exe);
        if let Some(v) = toggle_row(ui, t, "Automatically open RustCord when your computer starts up", "", opens) {
            crate::autostart::set(exe, v, self.prefs.start_minimized);
        }
        // As in Discord: only with the switch above on, and off while it's off.
        let minimized = opens && self.prefs.start_minimized;
        let picked = ui.add_enabled_ui(opens, |ui| toggle_row(ui, t, "Start RustCord minimized", "Start RustCord in the background, out of your way.", minimized)).inner;
        if let Some(v) = picked {
            // (Kept only once the entry says so too: else the switch would
            // show one thing and the next start do another.)
            if crate::autostart::set(exe, true, v) {
                self.prefs.start_minimized = v;
                self.save_prefs();
            }
        }
    }

    fn system_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "General");
        // Discord's: what the title bar's X does (not on macOS).
        if cfg!(any(windows, target_os = "linux")) {
            #[cfg(any(windows, target_os = "linux"))]
            self.startup_rows(ui, t);
            if self.tray_available() {
                if let Some(v) = toggle_row(ui, t, "Minimize RustCord to System Tray", "Clicking X minimizes RustCord instead of closing it completely.", self.prefs.minimize_to_tray) {
                    self.prefs.minimize_to_tray = v;
                    self.save_prefs();
                }
            } else {
                note(ui, t, "Clicking X closes RustCord: this desktop doesn't show notification-area icons.");
            }
            if cfg!(target_os = "linux") {
                let shown = crate::window_buttons::shown(self.prefs.window_buttons);
                if let Some(v) = toggle_row(ui, t, "Show Window Buttons", "Minimize, Maximize and Close in RustCord's title bar. Tiling window managers (i3, sway, Hyprland and the like) arrange windows themselves, so there RustCord leaves them out unless this is on.", shown) {
                    self.prefs.window_buttons = Some(v);
                    self.save_prefs();
                }
            }
            if cfg!(windows) {
                if let Some(v) = toggle_row(ui, t, "Use Windows' Title Bar", "Show Windows' own title bar and window frame instead of RustCord's. Some older graphics drivers draw RustCord's out of place (a black bar at the top, clicks landing below the pointer); RustCord switches by itself when it sees that.", self.native_frame) {
                    self.set_windows_title_bar(ui.ctx(), v);
                }
            }
        }
        let desc = if cfg!(target_os = "linux") {
            "Start once without your plugins, themes, QuickCSS and see-through window, when something isn't working. Everything stays saved. Starting RustCord with --safe-mode does the same."
        } else {
            "Start once without your plugins, themes, QuickCSS and see-through window, when something isn't working. Everything stays saved. Holding Shift while RustCord starts does the same."
        };
        if !crate::safe_mode::on() && button_row(ui, t, "Safe Mode", desc, "Restart in Safe Mode", ButtonKind::Secondary) {
            self.restart_with(ui.ctx(), &[crate::safe_mode::FLAG]);
        }
        if crate::deep_links::available() {
            if let Some(v) = toggle_row(ui, t, "Open Discord Links in RustCord", "Invites and other discord:// links open here when your browser offers to open the app. Turn it off and they open as they did before.", self.prefs.discord_links) {
                self.set_discord_links(v);
            }
        }
        section(ui, t, 1, "Window Layouts");
        self.window_layouts_ui(ui, t);
        section(ui, t, 2, "Backup");
        self.backup_ui(ui, t);
        section(ui, t, 3, "Game Mode");
        const MODES: [GameMode; 3] = [GameMode::Off, GameMode::Blank, GameMode::Text];
        let current = MODES.iter().position(|m| *m == self.prefs.game_mode).unwrap_or(0);
        let desc = "What RustCord shows while a game is open, so that it leaves more of your PC to the game. Blank is an empty window until you click it. One chat shows names and messages only, without pictures or effects; pick the chat at its top. Calls, sounds and notifications keep working.";
        if let Some(i) = choice_row(ui, t, "game_mode", "While a game is open", desc, &["Change nothing", "Blank window", "One chat, text only"], current) {
            self.prefs.game_mode = MODES[i];
            self.save_prefs();
        }
        self.game_modes_ui(ui, t);
        if let Some(v) = toggle_row(ui, t, "Save memory in the tray", "15 seconds after RustCord is minimized or hidden in the tray, let go of the pictures and videos it holds. They load again when you open it.", self.prefs.tray_saves_memory) {
            self.prefs.tray_saves_memory = v;
            self.save_prefs();
        }

        section(ui, t, 4, "Custom Keybinds");
        note(ui, t, "Keybinds are custom keyboard shortcuts that let you perform specific actions without needing to click through menus. The Push to Talk shortcut works in any app.");
        if let Some(v) = toggle_row(ui, t, "Push to Talk", "Send your microphone only while the shortcut is held (Voice & Video → Input Mode).", self.voice_ui.prefs.push_to_talk) {
            self.voice_ui.prefs.push_to_talk = v;
            self.voice_ui.changed();
        }
        self.ptt_shortcut_row(ui, t);
        #[cfg(windows)]
        {
            for which in crate::hotkey::Toggle::ALL {
                self.toggle_keybind_row(ui, t, which);
            }
            note(ui, t, "These shortcuts work in any app.");
        }

        section(ui, t, 5, "Default Keybinds");
        use super::shortcuts::{group_note, groups, hint, key_text, shortcut_combos, COMBOS_TOGGLE, MAC};
        note(ui, t, &crate::i18n::trf("RustCord's built-in keyboard shortcuts. {keys} shows them anywhere.", &[("keys", &hint(COMBOS_TOGGLE, MAC))]));
        note(ui, t, "Click a shortcut's keys to change them, or × to remove them; Reset puts the built-in ones back.");
        for (name, list) in groups(MAC) {
            subheading(ui, t, name);
            if let Some(n) = group_note(name) {
                note(ui, t, crate::i18n::tr(n));
            }
            for s in list {
                if !s.binds.is_empty() {
                    self.keybind_row(ui, t, s);
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.set_height(36.0);
                    ui.label(RichText::new(crate::i18n::tr(s.label)).size(16.0).color(t.text_normal));
                    let combos = shortcut_combos(s, MAC, &self.prefs.keybinds);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (i, combo) in combos.iter().rev().enumerate() {
                            if i > 0 {
                                ui.add_space(8.0);
                            }
                            for &k in combo.iter().rev() {
                                keycap(ui, t, key_text(k, MAC));
                            }
                        }
                    });
                });
            }
        }
        self.capture_keybind(ui);
    }

    /// One of Default Keybinds' editable shortcuts: each combination is a
    /// clickable keycap that records a new one for that shortcut.
    fn keybind_row(&mut self, ui: &mut Ui, t: &Theme, s: &super::shortcuts::Shortcut) {
        let recording = crate::keybinds::recording(ui.ctx());
        let overridden = s.binds.iter().any(|id| self.prefs.keybinds.contains_key(*id));
        let mut start: Option<&'static str> = None;
        let mut set: Option<(&'static str, Option<crate::keybinds::Binding>)> = None;
        let mut reset = false;
        // (The keys first, then the label in what they leave: the longest one
        // is cut short instead of running under them.)
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let mut keys = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)));
        {
            let ui = &mut keys;
            ui.spacing_mut().item_spacing.x = 4.0;
            if overridden {
                let link = RichText::new(crate::i18n::tr("Reset")).size(14.0).color(t.text_link);
                if ui.add(egui::Label::new(link).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    reset = true;
                }
                ui.add_space(8.0);
            }
            // (Right to left: the shortcuts go on from right to left.)
            for (n, &id) in s.binds.iter().rev().enumerate() {
                let combos = super::shortcuts::current_bindings(id, super::shortcuts::MAC, &self.prefs.keybinds);
                if n > 0 {
                    ui.add_space(8.0);
                }
                if recording.as_deref() == Some(id) {
                    if primary_button(ui, t, "Press a key…").clicked() {
                        crate::keybinds::stop_recording(ui.ctx());
                    }
                    continue;
                }
                if combos.is_empty() {
                    if secondary_button(ui, t, "Record Keybind").clicked() {
                        start = Some(id);
                    }
                    continue;
                }
                let mut clicked = false;
                let mut area = Rect::NOTHING;
                for (i, binding) in combos.iter().rev().enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    for k in super::shortcuts::binding_tokens(binding).into_iter().rev() {
                        let r = keycap_button(ui, t, super::shortcuts::key_text(k, super::shortcuts::MAC)).on_hover_text(crate::i18n::tr("Click to change this keybind"));
                        area = area.union(r.rect);
                        clicked |= r.clicked();
                    }
                }
                // Under the pointer, a × on the last key's corner takes
                // the shortcut away.
                let at = Rect::from_center_size(area.right_top(), egui::Vec2::splat(16.0));
                if eframe::pointer_over(ui, area.union(at)) {
                    let r = ui.interact(at, ui.id().with(("keybind_remove", id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Remove Keybind"));
                    ui.painter().circle_filled(at.center(), 8.0, if r.hovered() { t.danger } else { t.interactive_normal });
                    let c = if r.hovered() { Color32::WHITE } else { t.bg_primary };
                    for d in [vec2(3.0, 3.0), vec2(3.0, -3.0)] {
                        ui.painter().line_segment([at.center() - d, at.center() + d], egui::Stroke::new(1.5_f32, c));
                    }
                    if r.clicked() {
                        set = Some((id, None));
                        clicked = false;
                    }
                }
                if clicked {
                    start = Some(id);
                }
            }
        }
        let label_w = keys.min_rect().left() - row.left() - 12.0;
        let font = egui::FontId::proportional(16.0);
        let label = super::elide_text_emoji(ui, crate::i18n::tr(s.label), &font, label_w);
        ui.painter().text(row.left_center(), egui::Align2::LEFT_CENTER, label, font.clone(), t.text_normal);
        if s.binds.iter().any(|id| recording.as_deref() == Some(*id)) {
            note(ui, t, "Press a key combination (Ctrl or Alt with a key, or an F key), or Esc to cancel. Combinations already in use are ignored.");
        }
        if reset {
            super::shortcuts::reset(&mut self.prefs.keybinds, super::shortcuts::MAC, s.binds);
            self.save_prefs();
        }
        if let Some(id) = start {
            crate::keybinds::start_recording(ui.ctx(), id);
        }
        if let Some((id, binding)) = set {
            self.prefs.keybinds.insert(id.to_string(), binding);
            self.save_prefs();
        }
    }

    /// Takes the combination pressed while Settings records a shortcut:
    /// Esc cancels, a combination another shortcut already uses is ignored.
    fn capture_keybind(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(id) = crate::keybinds::recording(&ctx) else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
        let captured = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                let egui::Event::Key { key, pressed: true, modifiers, .. } = e else { return None };
                if *key == Key::Escape && modifiers.is_none() {
                    return Some(Err(()));
                }
                crate::keybinds::Binding::from_key(*key, *modifiers).map(Ok)
            })
        });
        match captured {
            Some(Err(())) => crate::keybinds::stop_recording(&ctx),
            Some(Ok(binding)) => {
                if super::shortcuts::conflicts(&self.prefs.keybinds, super::shortcuts::MAC, &id, &binding) {
                    return;
                }
                self.prefs.keybinds.insert(id, Some(binding));
                crate::keybinds::stop_recording(&ctx);
                self.save_prefs();
            }
            None => {}
        }
    }

    fn language_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Select a Language");
        note(ui, t, "Choose the language Discord uses for your account, in its official apps and emails. RustCord's own menus and settings follow it too.");
        if self.settings_ready(ui, t) {
            let current = self.setting_value("locale").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "en-US".into());
            let (flag, label) = LOCALES.iter().find(|(k, ..)| *k == current).map_or(("", current.as_str()), |(_, f, l)| (*f, *l));
            let (flag, label) = (flag.to_string(), label.to_string());
            let mut pick = None;
            ui.scope(|ui| {
                ui.spacing_mut().button_padding = vec2(12.0, 10.0);
                let mut select = crate::ui::select::Select::from_id_salt("settings_locale")
                    .width(ui.available_width())
                    // Taller than other selects: 32 languages.
                    .height(8.5 * 40.0)
                    .selected_text(RichText::new(label).size(16.0));
                if !flag.is_empty() {
                    select = select.selected_emoji(&flag);
                }
                select.show_ui(ui, |ui| {
                    for (k, f, l) in LOCALES {
                        if crate::ui::select::option_emoji(ui, *k == current, f, *l).clicked() {
                            pick = Some(k.to_string());
                        }
                    }
                });
            });
            if let Some(k) = pick.filter(|k| *k != current) {
                self.set_discord_setting("locale", json!(k));
            }
        }
        ui.add_space(24.0);
        subheading(ui, t, "Time format");
        let current = self.prefs.clock();
        for (clock, title) in [(Clock::Auto, "Auto"), (Clock::H12, "12-hour"), (Clock::H23, "24-hour")] {
            if radio_row(ui, t, title, "", current == clock) && current != clock {
                self.prefs.time_format = Some(clock.as_u8());
                self.save_prefs();
            }
        }
    }

    // ---- Games & Apps ---------------------------------------------------------

    fn activity_tab(&mut self, ui: &mut Ui, t: &Theme) {
        let ready = self.settings_ready(ui, t);
        section(ui, t, 0, "What Activity I Share");
        if ready {
            self.discord_toggle(ui, t, "show_current_game", "Share my activity", "Share activity information from games and connected apps I use, including when and how I engage.", false, true);
        }
        if self.do_not_track() {
            // (As on Registered Games: whoever wonders why nothing is shown looks here too, #671.)
            note(ui, t, "The Rencord plugin DoNotTrack is on, so RustCord doesn't look for games.");
        }
        if !self.rpc_activities.is_empty() {
            let names: Vec<String> = self.rpc_activities.values().map(|(id, a)| a["details"].as_str().or(a["state"].as_str()).map_or_else(|| crate::i18n::trf("application {id}", &[("id", &id)]), String::from)).collect();
            note(ui, t, &crate::i18n::trf("Rich Presence now: {names}", &[("names", &names.join(", "))]));
        }
        self.sync_rpc_presence();
        // (RustCord's own: the system tells which song a browser plays.)
        if let Some(on) = toggle_row(ui, t, "Share what I play on SoundCloud", "Shows the song you play on SoundCloud in your browser as \"Listening to SoundCloud\", like Spotify's. To find its cover and page, RustCord asks SoundCloud about the track (its title and artist).", self.prefs.soundcloud_status) {
            self.prefs.soundcloud_status = on;
            self.save_prefs();
        }
        self.proto_toggle(ui, t, &[7, 25], "Share when I come online", "Allow friends to receive a push notification when you come online.", false, true, true);
        self.proto_toggle(ui, t, &[7, 26], "Share when I start streaming", "Allow members that you interact with the most to get a notification when you start streaming in small servers.", false, true, true);

        section(ui, t, 1, "Where I Share Activity");
        if self.proto_ready() {
            subheading(ui, t, "Automatically share my activity when joining a server");
            note(ui, t, "Your activity is always shared with your friends.");
            // The newer field (1 share, 2 small servers only, 3 none), else the older one (0, 1, 2).
            let mode = self.account_proto.uint(&[8, 29]).filter(|v| *v != 0).or_else(|| self.account_proto.uint(&[8, 14]).map(|v| v + 1)).unwrap_or(2);
            for (n, title) in [(1u64, "All servers"), (2, "Only servers with 200 or fewer members"), (3, "No servers")] {
                if radio_row(ui, t, title, "", mode == n) && mode != n {
                    self.set_proto(&[8, 29], Leaf::Enum(n));
                }
            }
            ui.add_space(12.0);
        } else {
            web(ui, t, "Automatically share my activity when joining a server", "Your activity is always shared with your friends. Share in all servers, in servers with 200 or fewer members, or in none.");
        }
        note(ui, t, "Looking for per-server controls? Open the server's menu and choose Privacy Settings.");
        if related(ui, t, "privacy", "Data & Privacy", "Control who can see your profile info – like your bio and connected accounts.") {
            self.go_settings(SettingsTab::DataPrivacy);
            ui.data_mut(|d| d.insert_temp(jump_id(), 1usize));
        }

        section(ui, t, 2, "Activity Joining");
        note(ui, t, "Some games allow users to join the game you're playing when viewing your activity.");
        if ready {
            self.discord_toggle(ui, t, "allow_activity_party_privacy_friends", "Allow friends to join my game", "Allows friends to join without sending a request.", false, true);
            self.discord_toggle(ui, t, "allow_activity_party_privacy_voice_channel", "Allow voice channel participants to join my game", "Allow anyone in a shared voice channel to join my game without sending a request. This feature only works in non-Community-enabled servers.", false, true);
        }
    }

    fn connections_tab(&mut self, ui: &mut Ui, t: &Theme) {
        // Discord's Connections page: the add grid and your accounts (ui/connections.rs).
        self.connections_section(ui, t);
        if matches!(self.api_results.get("us:settings"), Some(Ok(_))) {
            ui.add_space(8.0);
            self.discord_toggle(ui, t, "detect_platform_accounts", "Automatically detect accounts from other platforms on this computer", "", false, true);
        }

        section(ui, t, 1, "Authorised Apps");
        note(ui, t, "These include third-party services you've given permission to access your Discord account. You can review what each app can do and revoke access anytime.");
        if !self.demo {
            self.api_get_once("us:tokens", "/oauth2/tokens");
        }
        if let Some(Err(e)) = self.api_take("us:token-delete") {
            self.toast(crate::i18n::trf("Couldn't deauthorise that app: {e}", &[("e", &e)]), true);
            self.api("us:tokens", reqwest::Method::GET, "/oauth2/tokens", None);
        }
        let apps = match self.api_results.get("us:tokens") {
            Some(Ok(Value::Array(a))) => a.clone(),
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't load your authorised apps: {e}", &[("e", &e)])).color(t.danger));
                Vec::new()
            }
            _ if self.demo => Vec::new(),
            _ => {
                super::chat_placeholder::text_rows(ui, 6, t.text_normal, 3);
                Vec::new()
            }
        };
        let confirm_id = egui::Id::new("settings_deauth_confirm");
        let confirming: Option<String> = ui.data(|d| d.get_temp(confirm_id));
        let mut remove: Option<String> = None;
        for app in &apps {
            let id = app["id"].as_str().unwrap_or("").to_string();
            let name = app["application"]["name"].as_str().unwrap_or(crate::i18n::tr("Unknown app"));
            let about = app["application"]["description"].as_str().unwrap_or("");
            let scopes: Vec<&str> = app["scopes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).font(crate::style::medium(16.0)).color(t.header_primary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let sure = confirming.as_deref() == Some(id.as_str());
                        let b = Button::critical(if sure { "Click again to confirm" } else { "Deauthorise" }).size(Size::Sm).show(ui, t);
                        if b.clicked() {
                            if sure {
                                remove = Some(id.clone());
                            } else {
                                ui.data_mut(|d| d.insert_temp(confirm_id, id.clone()));
                            }
                        }
                    });
                });
                if !about.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(about).size(14.0).color(t.text_normal)).wrap());
                }
                if !scopes.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(crate::i18n::trf(if scopes.len() == 1 { "{n} Permission enabled" } else { "{n} Permissions enabled" }, &[("n", &scopes.len())])).size(12.0).color(t.text_muted));
                    for s in &scopes {
                        ui.label(RichText::new(format!("•  {}", scope_text(s))).size(14.0).color(t.text_normal));
                    }
                }
            });
            ui.add_space(8.0);
        }
        if let Some(id) = remove {
            if let Some(Ok(Value::Array(a))) = self.api_results.get_mut("us:tokens") {
                a.retain(|x| x["id"].as_str() != Some(id.as_str()));
            }
            ui.data_mut(|d| d.remove::<String>(confirm_id));
            self.api("us:token-delete", reqwest::Method::DELETE, format!("/oauth2/tokens/{id}"), None);
        }
        if apps.is_empty() && matches!(self.api_results.get("us:tokens"), Some(Ok(_))) {
            note(ui, t, "No apps are authorised.");
        }
    }

    fn developer_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Developer");
        // Saved where Discord web keeps it, and where every menu reads it.
        self.proto_toggle(ui, t, super::favorites::DEVELOPER_MODE, "Developer Mode", "Developer Mode exposes context menu items helpful for people writing apps using the Discord API.", false, false, false);
        soon(ui, t, "Application Test Mode", "Enter your Discord application ID to enable test mode for that application.");
    }

    // ---- RustCord ---------------------------------------------------------------

    fn themes_tab(&mut self, ui: &mut Ui, t: &Theme) {
        heading(ui, t, "Themes");
        ui.label(
            RichText::new(crate::i18n::tr(
                "RustCord uses a Vencord or BetterDiscord theme's colours (--background-primary, --text-normal, --brand-experiment, …), \
                 the font it names if it's installed on this PC, and its wallpaper. A theme's layout can't be copied: RustCord draws its own.",
            ))
            .color(t.text_muted),
        );
        self.paused_theme_ui(ui, t);
        self.local_themes(ui, t);

        divider(ui, t);
        subheading(ui, t, "Load a Theme");
        note(ui, t, "Paste a link to a theme's .css file (GitHub links work), or the full path of a file on this PC.");
        let (mut load, mut reset) = (false, false);
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 140.0).max(120.0);
            let r = ui.add(TextEdit::singleline(&mut self.theme_input).hint_text("https://…/theme.css   or   C:\\path\\to\\theme.css").desired_width(w));
            load |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            load |= Button::primary("Load").size(Size::Sm).show(ui, t).clicked();
            reset = Button::secondary("Reset").size(Size::Sm).show(ui, t).clicked();
        });
        if load {
            let src = self.theme_input.clone();
            self.load_theme_source(src);
        }
        if reset {
            self.clear_theme();
        }
        if !self.theme_status.is_empty() {
            ui.label(RichText::new(&self.theme_status).size(12.0).color(t.text_muted));
        }

        if let Some(report) = &self.theme_report {
            ui.add_space(10.0);
            ui.label(
                RichText::new(crate::i18n::trf(
                    "Translated {mapped} of {total} color slots ({found} CSS variables found).",
                    &[("mapped", &report.mapped.len()), ("total", &rencord::theme::SLOTS.len()), ("found", &report.variables_found)],
                ))
                .color(t.header_secondary),
            );
            Grid::new("theme_mapping").striped(true).spacing(vec2(12.0, 4.0)).show(ui, |ui| {
                for m in &report.mapped {
                    swatch(ui, m.color);
                    ui.label(m.label);
                    ui.label(RichText::new(&m.variable).monospace().color(t.text_muted));
                    ui.end_row();
                }
            });
            // The font it names, once looked up (#45).
            if let Some(status) = crate::style::theme_font_status() {
                ui.label(RichText::new(status).size(12.0).color(t.text_muted));
            }
            if !report.warnings.is_empty() {
                CollapsingHeader::new(crate::i18n::trf("{n} variables couldn't be translated", &[("n", &report.warnings.len())])).id_salt("theme_warnings").show(ui, |ui| {
                    for w in &report.warnings {
                        ui.label(RichText::new(w).size(12.0).color(t.text_muted));
                    }
                });
            }
        }
        self.theme_wallpaper_settings(ui, t);
        self.theme_window_settings(ui, t);

        divider(ui, t);
        subheading(ui, t, "QuickCSS");
        ui.label(
            RichText::new(crate::i18n::tr("Your own CSS, over the theme: variables, fonts and @import lines, e.g.  :root { --brand-experiment: #e8590c; --font-primary: Arial; }"))
                .color(t.text_muted),
        );
        ui.add(TextEdit::multiline(&mut self.quick_css_input).code_editor().desired_rows(8).desired_width(f32::INFINITY));
        if primary_button(ui, t, "Apply QuickCSS").clicked() {
            self.save_quick_css();
        }
        theme_drop_target(ui, t);
    }

    /// Safe Mode: the theme and QuickCSS it keeps off, to take them away.
    fn paused_theme_ui(&mut self, ui: &mut Ui, t: &Theme) {
        let Some(off) = self.rencord.paused_theme() else { return };
        ui.add_space(12.0);
        note(ui, t, "Safe Mode is on: your theme, QuickCSS, own colours and background are off until RustCord restarts.");
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if off.source.is_some() && Button::secondary("Remove My Theme").size(Size::Sm).show(ui, t).clicked() {
                off.source = None;
                changed = true;
            }
            if !off.quick_css.is_empty() && Button::secondary("Remove My QuickCSS").size(Size::Sm).show(ui, t).clicked() {
                off.quick_css.clear();
                changed = true;
            }
        });
        if changed {
            self.rencord.save();
        }
    }

    /// The themes folder: its files as cards, each with a switch (one theme
    /// is on at a time), and the buttons to open it or add a file to it.
    fn local_themes(&mut self, ui: &mut Ui, t: &Theme) {
        // Read again when the page opens, and when RustCord comes back into
        // focus (a file was just put in the folder).
        let (pass, focused) = (ui.ctx().cumulative_pass_nr(), ui.input(|i| i.focused));
        let extra = &mut self.theme_extra;
        if extra.drawn + 1 < pass || (focused && !extra.focused) {
            extra.local = None;
        }
        (extra.drawn, extra.focused) = (pass, focused);
        let themes = extra.local.take().unwrap_or_else(crate::theme_files::list);

        subheading(ui, t, "Local Themes");
        note(ui, t, "Put theme files (.css) in RustCord's themes folder, or drop them onto this page.");
        let mut added = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            if secondary_button(ui, t, "Open Themes Folder").clicked() {
                match crate::theme_files::ensure_dir() {
                    Ok(dir) => open_folder(&dir),
                    Err(e) => self.theme_status = crate::i18n::trf("Couldn't open the themes folder: {e}", &[("e", &e)]),
                }
            }
            if secondary_button(ui, t, "Add a Theme File…").clicked() {
                added = crate::file_dialog::new().set_title(crate::i18n::tr("Add a Theme File")).add_filter(crate::i18n::tr("Themes"), &["css"]).pick_file();
            }
            if secondary_button(ui, t, "Find Themes").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://betterdiscord.app/themes"));
            }
        });
        ui.add_space(12.0);

        if themes.is_empty() {
            ui.label(RichText::new(crate::i18n::tr("No themes in the folder yet.")).size(14.0).color(t.text_muted));
        }
        let mut switch: Option<Option<String>> = None;
        for theme in &themes {
            let path = theme.path.to_string_lossy();
            let on = self.rencord.theme.source.as_deref() == Some(path.as_ref());
            Frame::none().fill(t.bg_secondary).rounding(8.0).inner_margin(14.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(theme.name()).font(bold_font(16.0)).color(t.header_primary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut want = on;
                        if toggle_switch(ui, &mut want, t).changed() {
                            switch = Some(want.then(|| path.to_string()));
                        }
                    });
                });
                if let Some(d) = &theme.meta.description {
                    ui.add(egui::Label::new(RichText::new(d).color(t.text_normal)).wrap());
                }
                let mut by: Vec<String> = Vec::with_capacity(3);
                if let Some(a) = &theme.meta.author {
                    by.push(crate::i18n::trf("by {authors}", &[("authors", a)]));
                }
                if let Some(v) = &theme.meta.version {
                    by.push(format!("v{v}"));
                }
                by.push(theme.file.clone());
                ui.label(RichText::new(by.join(" · ")).size(11.5).color(t.text_muted));
            });
            ui.add_space(8.0);
        }
        self.theme_extra.local = Some(themes);
        match switch {
            Some(Some(path)) => self.load_theme_source(path),
            Some(None) => self.clear_theme(),
            None => {}
        }
        // (It's copied in, switched on, and the folder read again next frame.)
        if let Some(path) = added {
            self.add_theme_file(&path);
        }
    }

    /// Under a theme with a wallpaper: whether it loaded, and how much of it
    /// shows through the panels (the see-through window's setting).
    fn theme_wallpaper_settings(&mut self, ui: &mut Ui, t: &Theme) {
        if self.theme_extra.wallpaper.is_none() {
            return;
        }
        ui.add_space(16.0);
        subheading(ui, t, "Wallpaper");
        let status = match (&self.theme_extra.wallpaper_texture, &self.theme_extra.wallpaper_error) {
            (Some(_), _) => crate::i18n::tr("The theme's wallpaper is shown behind RustCord.").to_string(),
            (None, Some(e)) => crate::i18n::trf("Couldn't load the theme's wallpaper: {e}", &[("e", e)]),
            (None, None) => crate::i18n::tr("Loading the theme's wallpaper…").to_string(),
        };
        note(ui, t, &status);
        if self.theme_extra.wallpaper_texture.is_some() {
            self.glass_transparency_slider(ui, t, "theme_wallpaper_clear");
            note(ui, t, "How much of the wallpaper shows through RustCord's panels.");
        }
    }

    /// Under a theme made for a see-through window (Discord Mica): whether
    /// this system makes one, what shows through it (Windows' materials, as
    /// Vesktop offers them) and how much shows through its panels.
    fn theme_window_settings(&mut self, ui: &mut Ui, t: &Theme) {
        use crate::backdrop::Material;
        if !self.theme_report.as_ref().is_some_and(|r| r.clear_window) {
            return;
        }
        ui.add_space(16.0);
        subheading(ui, t, "See-through window");
        if !self.window_see_through() {
            note(ui, t, "The see-through window needs Windows 11 22H2 or later, so here the panels stay opaque.");
            return;
        }
        note(ui, t, "The theme is made for a see-through window, so what is behind RustCord shows through its panels.");
        // (The macOS UI theme's window is always Acrylic.)
        if !self.prefs.ui_theme.see_through() {
            let current = Material::CHOICES.iter().position(|m| *m == self.prefs.see_through_material).unwrap_or(0);
            let desc = match Material::CHOICES[current] {
                Material::Mica => "Your desktop wallpaper, blurred and tinted: the windows behind RustCord don't show. Windows turns it plain while another window is in use.",
                Material::MicaAlt => "Mica with more of your wallpaper's colour, as Windows' tabbed windows have it. Windows turns it plain while another window is in use.",
                // (The last three are the window transparency slider's, never picked here.)
                Material::Acrylic | Material::Blurred | Material::Soft | Material::Clear => "What is behind RustCord, other windows included, blurred.",
            };
            let names = Material::CHOICES.map(Material::name);
            // (The window follows on the next frame, see `sync_backdrop`.)
            if let Some(i) = choice_row(ui, t, "see_through_material", "Window material", desc, &names, current) {
                self.prefs.see_through_material = Material::CHOICES[i];
                self.save_prefs();
            }
            if matches!(self.prefs.see_through_material, Material::Mica | Material::MicaAlt) {
                note(ui, t, "Mica shows the wallpaper set in Windows Settings, not a live one from an app such as Wallpaper Engine. Acrylic shows that too.");
            }
            if self.prefs.see_through_material == Material::Acrylic {
                let desc = "When off, RustCord turns solid while you use another window, like Windows' own see-through windows.";
                if let Some(on) = toggle_row(ui, t, "Stay see-through when unfocused", desc, self.prefs.glass_unfocused) {
                    self.prefs.glass_unfocused = on;
                    self.save_prefs();
                }
            }
        }
        self.glass_transparency_slider(ui, t, "theme_window_clear");
        note(ui, t, "How much of what is behind RustCord shows through its window.");
    }

    /// The see-through panels' Transparency (the macOS UI theme's setting too).
    fn glass_transparency_slider(&mut self, ui: &mut Ui, t: &Theme, id: &str) {
        let (moved, done) = super::voice_menu::slider_row(ui, t, egui::Id::new(id), "Transparency", &mut self.prefs.glass_transparency, 100.0);
        if moved {
            self.sync_glass();
        }
        if done {
            self.save_prefs();
        }
    }

    /// Appearance → Window Transparency, for every colour theme.
    fn window_transparency_settings(&mut self, ui: &mut Ui, t: &Theme) {
        ui.add_space(16.0);
        subheading(ui, t, "Window Transparency");
        note(ui, t, "Let what is behind RustCord, such as your wallpaper, show through your colour theme. 0% turns it off.");
        if self.theme_brings_transparency() {
            note(ui, t, "Your theme decides this itself.");
            return;
        }
        let (moved, done) = super::voice_menu::slider_row(ui, t, egui::Id::new("window_transparency"), "Transparency", &mut self.prefs.window_transparency, 100.0);
        if moved {
            self.prefs.window_transparency = self.prefs.window_transparency.round();
            self.sync_glass();
        }
        if done {
            self.save_prefs();
            // (The text's colours go with it.)
            self.apply_theme();
        }
        if self.prefs.window_transparency <= 0.0 {
            return;
        }
        if cfg!(windows) {
            let now = if !self.prefs.window_blur { 0 } else if self.prefs.window_blur_soft { 1 } else { 2 };
            if let Some(i) = choice_row(ui, t, "window_blur", "Blur what is behind", "Text is easier to read over a blurred background. Windows has these two strengths.", &["Off", "Light", "Strong"], now) {
                (self.prefs.window_blur, self.prefs.window_blur_soft) = (i > 0, i == 1);
                self.save_prefs();
            }
        } else if !self.window_see_through() {
            note(ui, t, "Restart RustCord to see it.");
        }
    }
}

/// While files are dragged over the window: the Themes page says it takes
/// them (see `handle_dropped_files`).
fn theme_drop_target(ui: &Ui, t: &Theme) {
    if !ui.input(|i| !i.raw.hovered_files.is_empty()) {
        return;
    }
    let area = ui.clip_rect().shrink(8.0);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(Order::Foreground, egui::Id::new("theme_drop"))).with_clip_rect(area.expand(2.0));
    painter.rect_filled(area, 8.0, t.bg_floating.gamma_multiply(0.92));
    painter.rect_stroke(area, 8.0, Stroke::new(2.0_f32, t.accent));
    painter.text(area.center(), Align2::CENTER_CENTER, crate::i18n::tr("Drop to add the theme"), bold_font(20.0), t.header_primary);
}

/// Open a folder in the system's file manager.
pub(super) fn open_folder(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(target_os = "linux")]
    crate::linux::open_folder(dir);
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
}

impl RustCord {
    /// Voice & Video → Camera: which camera, a test picture, and whether to
    /// preview before turning it on.
    fn camera_settings(&mut self, ui: &mut Ui, t: &Theme) {
        let ctx = ui.ctx().clone();
        let devices = self.camera_devices(&ctx);
        let listing = self.camera_listing();
        let chosen = self.voice_ui.prefs.camera_device.clone();
        let current = chosen.as_ref().and_then(|id| devices.iter().position(|d| &d.id == id)).unwrap_or(0);
        let mut names: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
        if names.is_empty() {
            names.push(if listing { crate::i18n::tr("Looking for cameras…").to_string() } else { crate::i18n::tr("No camera found").to_string() });
        }
        if cfg!(target_os = "macos") && !self.prefs.experiments.macos_cameras {
            note(ui, t, "Cameras on macOS are experimental. Turn them on in Settings → Experimental → Cameras on macOS.");
        }
        let options: Vec<&str> = names.iter().map(String::as_str).collect();
        if let Some(i) = choice_row(ui, t, "camera_device", "Camera", "The camera RustCord turns on in a call (the camera button in the call's controls).", &options, current) {
            if let Some(d) = devices.get(i) {
                self.voice_ui.prefs.camera_device = Some(d.id.clone());
                self.voice_ui.prefs.camera_device_name = Some(d.name.clone());
                self.voice_ui.changed();
                // The test follows the choice.
                if self.camera.testing() {
                    self.stop_camera_test();
                    self.start_camera_test();
                }
            }
        }

        // The test picture (your camera in the call, while that is on).
        let w = ui.available_width().min(480.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0), Sense::hover());
        ui.painter().rect_filled(rect, 8.0, Color32::BLACK);
        let in_call = self.camera.on.is_some();
        let picture = if in_call { self.camera_texture(&ctx) } else { self.camera_test_texture(&ctx) };
        match picture {
            Some(tex) => {
                let size = tex.size_vec2();
                let fit = (rect.width() / size.x).min(rect.height() / size.y);
                egui::Image::new((tex.id(), size * fit)).rounding(8.0).paint_at(ui, Rect::from_center_size(rect.center(), size * fit));
            }
            None => {
                let text = match &self.camera.test_error {
                    Some(e) => e.clone(),
                    None if self.camera.testing() => crate::i18n::tr("Starting your camera…").to_string(),
                    None => crate::i18n::tr("Test your camera to see how you look.").to_string(),
                };
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), t.text_muted);
                if self.camera.testing() {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if in_call {
                ui.label(RichText::new(crate::i18n::tr("Your camera is on in the call.")).size(14.0).color(t.text_muted));
            } else if self.camera.testing() {
                if secondary_button(ui, t, "Stop Testing").clicked() {
                    self.stop_camera_test();
                }
            } else if primary_button(ui, t, "Test Video").clicked() {
                self.start_camera_test();
            }
            ui.add_space(8.0);
            if secondary_button(ui, t, "Refresh Cameras").clicked() {
                self.refresh_camera_devices(&ctx);
            }
        });
        ui.add_space(20.0);
        if let Some(v) = toggle_row(ui, t, "Always preview video", "Pops up a preview of your camera every time you turn on video, before anyone else sees it.", self.voice_ui.prefs.always_preview_video) {
            self.voice_ui.prefs.always_preview_video = v;
            self.voice_ui.changed();
        }
        if let Some(v) = toggle_row(ui, t, "Mirror my own camera", "Flips your camera on your own screen, as in a mirror. Others see it the right way round.", self.voice_ui.prefs.mirror_camera) {
            self.voice_ui.prefs.mirror_camera = v;
            self.voice_ui.changed();
        }
        note(ui, t, "Your camera is sent end-to-end encrypted, like your voice.");
        note(ui, t, crate::voice_call::STAGE_NOT_ENCRYPTED);
    }

    /// The Push-to-Talk shortcut: its key, and a button that records the
    /// next key (or extra mouse button) you press, wherever the pointer is.
    fn ptt_shortcut_row(&mut self, ui: &mut Ui, t: &Theme) {
        let rec_id = egui::Id::new("settings_ptt_recording");
        let recording = ui.data(|d| d.get_temp::<bool>(rec_id).unwrap_or(false));
        let key = self.voice_ui.prefs.ptt_key;
        ui.horizontal(|ui| {
            ui.set_height(40.0);
            ui.label(RichText::new(crate::i18n::tr("Shortcut")).font(crate::style::medium(16.0)).color(t.header_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = if recording { primary_button(ui, t, "Press a key…") } else { secondary_button(ui, t, if key == 0 { "Record Keybind" } else { "Edit Keybind" }) };
                if b.clicked() {
                    ui.data_mut(|d| {
                        d.insert_temp(rec_id, !recording);
                        d.remove::<crate::hotkey::Before>(rec_id);
                    });
                }
                ui.add_space(8.0);
                if key != 0 {
                    keycap(ui, t, &crate::hotkey::name(key).to_uppercase());
                } else {
                    ui.label(RichText::new(crate::i18n::tr("No keybind set")).size(14.0).color(t.text_muted));
                }
            });
        });
        if recording {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
            let mut before = ui.data(|d| d.get_temp::<crate::hotkey::Before>(rec_id)).unwrap_or_default();
            let pressed = crate::hotkey::any_pressed(&mut before).filter(|vk| *vk != 0x1b);
            ui.data_mut(|d| d.insert_temp(rec_id, before));
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                ui.data_mut(|d| d.insert_temp(rec_id, false));
            } else if let Some(vk) = pressed {
                self.voice_ui.prefs.ptt_key = vk;
                self.voice_ui.changed();
                ui.data_mut(|d| d.insert_temp(rec_id, false));
            }
        }
        if self.voice_ui.prefs.push_to_talk && self.voice_ui.prefs.ptt_key == 0 {
            note(ui, t, "Until a shortcut is set, RustCord keeps sending while you speak.");
        }
        ui.add_space(8.0);
    }

    /// A toggle keybind is being recorded in Settings: its shortcut, pressed
    /// now, must not toggle.
    pub(crate) fn recording_toggle_key(&self) -> bool {
        self.settings_open && self.ctx.data(|d| d.get_temp::<crate::hotkey::Toggle>(egui::Id::new(TOGGLE_RECORDING)).is_some())
    }

    /// One of Custom Keybinds' shortcuts (Windows): a key with or without Shift,
    /// Ctrl and Alt, or mouse buttons, watched while it is set (`hotkey.rs`).
    #[cfg(windows)]
    fn toggle_keybind_row(&mut self, ui: &mut Ui, t: &Theme, which: crate::hotkey::Toggle) {
        use crate::hotkey::Toggle;
        let rec_id = egui::Id::new(TOGGLE_RECORDING);
        let recording = ui.data(|d| d.get_temp::<Toggle>(rec_id)) == Some(which);
        let combo = self.voice_ui.prefs.toggle_key(which);
        let titled = |of: Toggle| match of {
            Toggle::PushToMute => "Push to Mute",
            Toggle::Mute => "Toggle Mute",
            Toggle::Deafen => "Toggle Deafen",
            Toggle::ScreenShare => "Toggle Screen Share",
            Toggle::StreamerMode => "Toggle Streamer Mode",
        };
        let title = titled(which);
        // The shortcut in the way of the keys just pressed.
        let taken_id = rec_id.with("taken");
        let mut set: Option<Option<(u32, u32)>> = None;
        mark_sought(ui, t, crate::i18n::tr(title));
        ui.horizontal(|ui| {
            ui.set_height(40.0);
            ui.label(RichText::new(crate::i18n::tr(title)).font(crate::style::medium(16.0)).color(t.header_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = if recording { primary_button(ui, t, "Press a key…") } else { secondary_button(ui, t, if combo.is_none() { "Record Keybind" } else { "Edit Keybind" }) };
                if b.clicked() {
                    ui.data_mut(|d| {
                        d.remove::<(u32, u32)>(rec_id.with("buttons"));
                        d.remove::<u32>(rec_id.with("alone"));
                        d.remove::<Toggle>(taken_id);
                        d.remove::<crate::hotkey::Before>(rec_id);
                        if recording {
                            d.remove::<Toggle>(rec_id);
                        } else {
                            d.insert_temp(rec_id, which);
                        }
                    });
                }
                if combo.is_some() && !recording {
                    ui.add_space(8.0);
                    if secondary_button(ui, t, "Remove Keybind").clicked() {
                        set = Some(None);
                    }
                }
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                match combo {
                    Some((key, mods)) => {
                        for k in crate::overlay::shortcut_keys(key, mods).iter().rev() {
                            keycap(ui, t, k);
                        }
                    }
                    None => {
                        ui.label(RichText::new(crate::i18n::tr("No keybind set")).size(14.0).color(t.text_muted));
                    }
                }
            });
        });
        // Discord's descriptions, under the ones that need one.
        match which {
            Toggle::PushToMute => note(ui, t, "Hold to temporarily disable your microphone while in voice activity mode."),
            Toggle::ScreenShare => note(ui, t, "Toggle to start/stop streaming in your current voice channel. Streams can only be started with this keybind if RustCord recognizes the game you are currently playing (Settings → Registered Games → Detect Running Games)."),
            Toggle::StreamerMode => note(ui, t, "Toggle to enable/disable Streamer Mode."),
            Toggle::Mute | Toggle::Deafen => {}
        }
        if recording {
            note(ui, t, "Press a key, with or without Shift, Ctrl or Alt, or a side mouse button.");
            let taken = ui.data(|d| d.get_temp::<Toggle>(taken_id));
            if let Some((of, (key, mods))) = taken.and_then(|of| Some((of, self.voice_ui.prefs.toggle_key(of)?))) {
                let keys = crate::overlay::shortcut_keys(key, mods).join(" + ");
                ui.label(RichText::new(format!("{}: {keys}", crate::i18n::tr(titled(of)))).size(14.0).color(t.danger));
                ui.add_space(12.0);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
            // Mouse buttons are kept until all are let go: a second can join the first.
            let buttons_id = rec_id.with("buttons");
            let mut buttons = ui.data(|d| d.get_temp::<(u32, u32)>(buttons_id));
            let mut before = ui.data(|d| d.get_temp::<crate::hotkey::Before>(rec_id)).unwrap_or_default();
            let now = crate::hotkey::toggle_combo_pressed(&mut before).filter(|(key, _)| *key != 0x1b);
            ui.data_mut(|d| d.insert_temp(rec_id, before));
            let done = crate::hotkey::record_step(&mut buttons, now);
            ui.data_mut(|d| match buttons {
                Some(b) => d.insert_temp(buttons_id, b),
                None => d.remove::<(u32, u32)>(buttons_id),
            });
            // Shift, Ctrl or Alt on its own: the one held so far (0 once two
            // were), recorded when it's let go with no key pressed with it.
            let alone_id = rec_id.with("alone");
            let alone = ui.data(|d| d.get_temp::<u32>(alone_id));
            let pressed = if ui.input(|i| i.key_pressed(Key::Escape)) {
                ui.data_mut(|d| {
                    d.remove::<Toggle>(rec_id);
                    d.remove::<u32>(alone_id);
                    d.remove::<(u32, u32)>(buttons_id);
                });
                None
            } else if now.is_some() || done.is_some() {
                ui.data_mut(|d| d.remove::<u32>(alone_id));
                done
            } else {
                match (crate::hotkey::modifier_key_down(&before), alone) {
                    (Some(vk), None) => ui.data_mut(|d| d.insert_temp(alone_id, vk)),
                    (Some(vk), Some(held)) if vk != held => ui.data_mut(|d| d.insert_temp(alone_id, 0u32)),
                    (None, Some(_)) => ui.data_mut(|d| d.remove::<u32>(alone_id)),
                    _ => {}
                }
                alone.filter(|vk| *vk != 0 && crate::hotkey::modifier_key_down(&before).is_none()).map(|vk| (vk, 0))
            };
            if let Some(c) = pressed {
                // (Another one's shortcut can't be this one's too, nor one
                // that a press of it would also set off.)
                let in_the_way = |of: &Toggle| *of != which && self.voice_ui.prefs.toggle_key(*of).is_some_and(|other| crate::hotkey::combos_overlap((*of, other), (which, c)));
                match Toggle::ALL.into_iter().find(in_the_way) {
                    Some(of) => ui.data_mut(|d| d.insert_temp(taken_id, of)),
                    None => {
                        set = Some(Some(c));
                        ui.data_mut(|d| d.remove::<Toggle>(rec_id));
                    }
                }
            }
        } else if combo.is_some() && self.voice_ui.prefs.toggle_is_push_to_talk(which) {
            note(ui, t, "Push to Talk uses this key, so this shortcut is off.");
        } else if combo.is_some_and(|(key, mods)| mods == 0 && crate::hotkey::types_text(key)) {
            note(ui, t, "This key types too: the shortcut also answers while you write.");
        }
        if let Some(c) = set {
            self.voice_ui.prefs.set_toggle_key(which, c);
            self.voice_ui.changed();
        }
    }

    /// User Settings > Game Overlay: Discord's overlay settings, for
    /// RustCord's overlay (see `overlay/`).
    fn game_overlay_tab(&mut self, ui: &mut Ui, t: &Theme) {
        use crate::voice_call::{OverlayNames, OverlayWidgetKind};
        section(ui, t, 0, "Overview");
        let about = if cfg!(target_os = "linux") {
            "Shows the overlay over games under X11 or XWayland, while a compositor runs. RustCord draws it in see-through windows of its own: nothing is added to the game. New on Linux."
        } else if cfg!(target_os = "macos") {
            "Shows the overlay over games, fullscreen ones too. RustCord draws it in see-through windows of its own: nothing is added to the game. New on macOS."
        } else {
            "Shows the overlay over games in windowed or borderless mode. RustCord draws it in see-through windows of its own: nothing is added to the game."
        };
        if let Some(v) = toggle_row(ui, t, "Enable Overlay", about, self.voice_ui.prefs.game_overlay) {
            self.voice_ui.prefs.game_overlay = v;
            self.voice_ui.changed();
        }
        if !self.voice_ui.prefs.game_overlay {
            return;
        }
        if let Some(v) = toggle_row(ui, t, "Only show in games", "Hides the overlay while your desktop or another app is in front.", self.voice_ui.prefs.overlay_only_in_games) {
            self.voice_ui.prefs.overlay_only_in_games = v;
            self.voice_ui.changed();
        }
        ui.add_space(8.0);
        let label = if self.overlay.unlocked { "Lock Overlay" } else { "Unlock Overlay" };
        if button_row(ui, t, "Overlay Position", "Unlock the overlay to drag it or use its buttons, then lock it again.", label, ButtonKind::Secondary) {
            self.overlay.set_unlocked(!self.overlay.unlocked);
        }

        section(ui, t, 1, "General");
        self.overlay_shortcut_row(ui, t);
        ui.add_space(8.0);
        if let Some(v) = toggle_row(ui, t, "Enable overlay clickable regions", "Allows areas of the overlay (ie notifications) to be clickable while the overlay is locked.", self.voice_ui.prefs.overlay_clickable) {
            self.voice_ui.prefs.overlay_clickable = v;
            self.voice_ui.changed();
        }

        section(ui, t, 2, "Widgets");
        for kind in OverlayWidgetKind::ALL {
            let (title, desc) = match kind {
                OverlayWidgetKind::Voice => ("Voice", "Who's talking in your call"),
                OverlayWidgetKind::QuickActions => ("Quick Actions", "Mute, deafen and more"),
                OverlayWidgetKind::Notifications => ("Notifications", "Messages, calls and invites"),
                OverlayWidgetKind::Chat => ("Chat", "Chat without leaving your game"),
            };
            if let Some(v) = toggle_row(ui, t, title, desc, self.voice_ui.prefs.overlay_widgets.get(kind).on) {
                self.voice_ui.prefs.overlay_widgets.get_mut(kind).on = v;
                self.voice_ui.changed();
            }
        }
        if button_row(ui, t, "Reset Default Layout", "", "Reset", ButtonKind::Secondary) {
            self.voice_ui.prefs.overlay_widgets.reset_places();
            self.voice_ui.changed();
        }

        section(ui, t, 3, "Voice Widget");
        let prefs = &mut self.voice_ui.prefs;
        let mut changed = false;
        subheading(ui, t, "Avatar Size");
        for (large, title) in [(true, "Large Avatars"), (false, "Small Avatars")] {
            if radio_row(ui, t, title, "", prefs.overlay_large_avatars == large) && prefs.overlay_large_avatars != large {
                prefs.overlay_large_avatars = large;
                changed = true;
            }
        }
        subheading(ui, t, "Display Names");
        for (names, title) in [(OverlayNames::Always, "Always"), (OverlayNames::Speaking, "Only while speaking"), (OverlayNames::Never, "Never")] {
            if radio_row(ui, t, title, "", prefs.overlay_names == names) && prefs.overlay_names != names {
                prefs.overlay_names = names;
                changed = true;
            }
        }
        subheading(ui, t, "Display Users");
        for (only_speaking, title) in [(false, "Always"), (true, "Only while speaking")] {
            if radio_row(ui, t, title, "", prefs.overlay_only_speaking == only_speaking) && prefs.overlay_only_speaking != only_speaking {
                prefs.overlay_only_speaking = only_speaking;
                changed = true;
            }
        }
        ui.add_space(16.0);
        if let Some(n) = users_slider(ui, t, prefs.overlay_max_users) {
            prefs.overlay_max_users = n;
            changed = true;
        }

        section(ui, t, 4, "Chat Widget");
        if let Some(v) = toggle_row(ui, t, "Keep it on screen in game", "The chat stays there while you play, with new messages as they come, and clicks go through it. Unlock the overlay to write in it or switch channels.", prefs.overlay_widgets.chat.pinned) {
            prefs.overlay_widgets.chat.pinned = v;
            prefs.overlay_widgets.chat.on |= v;
            changed = true;
        }
        if prefs.overlay_widgets.chat.pinned {
            field_label(ui, t, "Background");
            let width = ui.available_width().min(400.0);
            let r = volume_slider(ui, t, &mut prefs.overlay_chat_solid, 100.0, width);
            changed |= r.drag_stopped() || (r.changed() && !r.dragged());
            note(ui, t, "How solid the chat is behind its messages: at 0% only the text is over your game.");
            ui.add_space(16.0);
        }

        section(ui, t, 5, "Notifications");
        if let Some(v) = toggle_row(ui, t, "Messages", "For each text message notification, shows a notice that you can reply to.", prefs.overlay_notify_messages) {
            prefs.overlay_notify_messages = v;
            changed = true;
        }
        if let Some(v) = toggle_row(ui, t, "Welcome", "Shows a notice every time the overlay opens to let you know that the overlay is now active.", prefs.overlay_notify_welcome) {
            prefs.overlay_notify_welcome = v;
            changed = true;
        }
        if let Some(v) = toggle_row(ui, t, "Show Stream Viewers", "Shows who is watching your stream inside the in-game overlay voice widget.", prefs.overlay_show_stream_viewers) {
            prefs.overlay_show_stream_viewers = v;
            changed = true;
        }
        if changed {
            self.voice_ui.changed();
        }

        // Discord turns the overlay off for a game in Registered Games, which
        // RustCord lists only with game detection on; here it works without.
        section(ui, t, 6, "Games");
        note(ui, t, "The overlay shows over the games it recognizes. Each game it has been over is listed here, and its button turns the overlay off for that game.");
        let (seen, off) = (&self.overlay.seen, &self.voice_ui.prefs.overlay_off_games);
        let mut toggled: Option<(String, String)> = None;
        for g in seen.iter().chain(off.iter().filter(|g| !seen.iter().any(|s| s.exe == g.exe))) {
            let on = self.voice_ui.prefs.overlay_on_for(&g.exe);
            Frame::none().fill(overlay(0.04)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(14.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let text_w = (ui.available_width() - 48.0).max(80.0);
                    ui.vertical(|ui| {
                        ui.set_width(text_w);
                        ui.add(egui::Label::new(RichText::new(&g.name).font(crate::style::medium(16.0)).color(t.header_primary)).truncate());
                        ui.add(egui::Label::new(RichText::new(&g.exe).size(13.0).color(t.text_muted)).truncate());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if super::registered_games::overlay_button(ui, t, on).clicked() {
                            toggled = Some((g.exe.clone(), g.name.clone()));
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
        if let Some((exe, name)) = toggled {
            self.voice_ui.prefs.toggle_overlay_for(&exe, &name);
            self.voice_ui.changed();
        }
    }

    /// The overlay's "Toggle overlay lock" shortcut, recorded like Push to
    /// Talk's but as a combination (see `overlay::combo_pressed`).
    fn overlay_shortcut_row(&mut self, ui: &mut Ui, t: &Theme) {
        let rec_id = egui::Id::new("settings_overlay_lock_recording");
        let recording = ui.data(|d| d.get_temp::<bool>(rec_id).unwrap_or(false));
        let keys = crate::overlay::shortcut_keys(self.voice_ui.prefs.overlay_lock_key, self.voice_ui.prefs.overlay_lock_mods);
        ui.horizontal(|ui| {
            ui.set_height(40.0);
            ui.label(RichText::new(crate::i18n::tr("Toggle Overlay Lock")).font(crate::style::medium(16.0)).color(t.header_primary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = if recording { primary_button(ui, t, "Press a key…") } else { secondary_button(ui, t, "Edit Keybind") };
                if b.clicked() {
                    ui.data_mut(|d| d.insert_temp(rec_id, !recording));
                }
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                for k in keys.iter().rev() {
                    keycap(ui, t, k);
                }
            });
        });
        if recording {
            note(ui, t, "Hold Shift, Ctrl or Alt and press a key, or press an F key.");
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                ui.data_mut(|d| d.insert_temp(rec_id, false));
            } else if let Some((key, mods)) = crate::overlay::combo_pressed().or_else(|| ui.input(crate::overlay::combo_typed)).filter(|(key, _)| *key != 0x1b) {
                self.voice_ui.prefs.overlay_lock_key = key;
                self.voice_ui.prefs.overlay_lock_mods = mods;
                self.voice_ui.changed();
                ui.data_mut(|d| d.insert_temp(rec_id, false));
            }
        } else {
            note(ui, t, "Toggle overlay interactivity lock.");
        }
    }

    fn audio_mixer(&mut self, ui: &mut Ui, t: &Theme) {
        let w = ui.available_width().min(420.0);
        let prefs = &mut self.voice_ui.prefs;
        let mut apply = false;
        let mut save = false;
        for (title, value) in [
            ("Voices in calls", &mut prefs.voices_volume),
            ("Streams you watch", &mut prefs.streams_volume),
            ("Soundboard Volume", &mut prefs.soundboard_volume),
        ] {
            field_label(ui, t, title);
            let r = volume_slider(ui, t, value, 100.0, w);
            apply |= r.changed();
            save |= r.drag_stopped() || (r.changed() && !r.dragged());
            ui.add_space(12.0);
        }
        if save {
            self.voice_ui.changed();
        } else if apply {
            self.voice_ui.apply();
        }
        field_label(ui, t, "Notification Volume");
        let r = volume_slider(ui, t, &mut self.prefs.notification_volume, 100.0, w);
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            self.save_prefs();
        }
        ui.add_space(12.0);
        field_label(ui, t, "Videos, music and voice messages");
        let mut media = if self.prefs.media_muted { 0.0 } else { self.prefs.media_volume * 100.0 };
        let r = volume_slider(ui, t, &mut media, 100.0, w);
        if r.changed() || r.drag_stopped() {
            self.audio.mix_media(media / 100.0);
            if let Some(video) = &mut self.video_player {
                video.set_volume(media / 100.0);
            }
            self.remember_media_volume(!r.dragged());
        }
    }

    /// Voice & Video → Streaming Devices: separate output device for watched
    /// streams, manual audio input override for capture/camera devices, and a
    /// live routing summary.
    fn streaming_devices_settings(&mut self, ui: &mut Ui, t: &Theme) {
        self.voice_ui.want_devices(ui.ctx());
        self.voice_ui.want_share_devices(ui.ctx(), false);
        let gap = 24.0;
        let two = (ui.available_width() - gap) / 2.0 >= 180.0;
        let col = if two { (ui.available_width() - gap) / 2.0 } else { ui.available_width() };
        let mut picked: Option<(bool, Option<String>, Option<String>)> = None;

        let mut draw_picker = |ui: &mut Ui, input: bool| {
            ui.vertical(|ui| {
                ui.set_width(col);
                field_label(ui, t, if input { "Stream Audio Input" } else { "Stream Output Device" });
                let label = self.voice_ui.stream_device_label(input);
                let choices = self.voice_ui.stream_device_choices(input);
                crate::ui::select::Select::from_id_salt(("stream_audio_device", input))
                    .width(col)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for c in choices {
                            if crate::ui::select::option(ui, c.selected, c.label).clicked() && !c.selected {
                                picked = Some((input, c.id, c.name));
                            }
                        }
                        if self.voice_ui.devices.is_none() {
                            crate::ui::select::note(ui, "Looking for devices…");
                        }
                    });
                ui.add_space(6.0);
                note(
                    ui,
                    t,
                    if input {
                        "Audio input used when sharing a capture card or camera from Go Live → Devices. Leave on Automatic to match the device."
                    } else {
                        "Speakers or virtual output that receives watched Go Live streams separately from call voices."
                    },
                );
            });
        };

        if two {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                draw_picker(ui, false);
                draw_picker(ui, true);
            });
        } else {
            draw_picker(ui, false);
            ui.add_space(16.0);
            draw_picker(ui, true);
        }

        if let Some((input, id, name)) = picked {
            self.voice_ui.choose_stream_device(input, id, name);
        }

        // Capture cards and cameras offered by Go Live -> Devices. Listing
        // happens off the UI thread; nothing is opened so camera lights stay off.
        ui.add_space(18.0);
        let mut refresh_devices = false;
        ui.horizontal(|ui| {
            field_label(ui, t, "Capture Cards & Cameras");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, t, "Refresh").clicked() {
                    refresh_devices = true;
                }
            });
        });
        if refresh_devices {
            self.voice_ui.want_share_devices(ui.ctx(), true);
        }
        let devices = self.voice_ui.share_devices.clone();
        Frame::none()
            .fill(t.bg_secondary)
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &devices {
                    None => {
                        ui.label(RichText::new(crate::i18n::tr("Looking for capture cards and cameras…")).size(13.0).color(t.text_muted));
                    }
                    Some(list) if list.is_empty() => {
                        ui.label(RichText::new(crate::i18n::tr("No capture cards or cameras found.")).size(13.0).color(t.text_muted));
                    }
                    Some(list) => {
                        for device in list {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(RichText::new(icon::TV).font(icon_font(16.0)).color(t.interactive_normal));
                                ui.label(RichText::new(&device.name).size(13.5).color(t.header_primary));
                                ui.label(
                                    RichText::new(crate::i18n::tr("Capture device / camera"))
                                        .size(12.0)
                                        .color(t.text_muted),
                                );
                            });
                        }
                    }
                }
            });
        note(
            ui,
            t,
            "Share these from Go Live -> Devices. Their sound follows Stream Audio Input (Automatic matches the device's own sound input).",
        );

        ui.add_space(12.0);
        // Active routing summary card so users can confirm where each signal goes.
        Frame::none()
            .fill(t.bg_secondary)
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(crate::i18n::tr("Active Stream Audio Routing")).font(crate::style::medium(13.0)).color(t.header_primary));
                ui.add_space(6.0);
                for (k, v) in [
                    ("Voice Call Output", self.voice_ui.device_label(false)),
                    ("Watched Streams Output", self.voice_ui.stream_device_label(false)),
                    ("Device Share Audio Input", self.voice_ui.stream_device_label(true)),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}:", crate::i18n::tr(k))).size(13.0).color(t.text_muted));
                        ui.label(RichText::new(v).size(13.0).color(t.text_normal));
                    });
                }
                ui.add_space(8.0);
                if secondary_button(ui, t, "Test Stream Output").clicked() {
                    if !voice::test_stream_output() {
                        self.voice_cue(crate::audio::Cue::Join);
                    }
                }
                note(ui, t, "Plays a short test tone on the Watched Streams Output, or the call output when sharing it.");
            });
    }

    /// Voice & Video, like Discord's but only what matters: microphone and
    /// speaker (System Default follows Windows), their volumes, a mic test and
    /// the input profile. Everything applies to a call in progress at once.
    fn voice_tab(&mut self, ui: &mut Ui, t: &Theme) {
        section(ui, t, 0, "Voice");
        self.voice_ui.want_devices(ui.ctx());
        let gap = 24.0;
        // Microphone and speaker side by side, or one above the other when
        // the page is too narrow for two columns.
        let two = (ui.available_width() - gap) / 2.0 >= 180.0;
        let col = if two { (ui.available_width() - gap) / 2.0 } else { ui.available_width() };
        let mut picked: Option<(bool, Option<String>, Option<String>)> = None;
        let mut save = false;
        let columns = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for input in [true, false] {
                if !two && !input {
                    ui.add_space(18.0);
                }
                ui.vertical(|ui| {
                    ui.set_width(col);
                    field_label(ui, t, if input { "Microphone" } else { "Speaker" });
                    let label = self.voice_ui.device_label(input);
                    let choices = self.voice_ui.device_choices(input);
                    crate::ui::select::Select::from_id_salt(("voice_device", input)).width(col).selected_text(label).show_ui(ui, |ui| {
                        for c in choices {
                            if crate::ui::select::option(ui, c.selected, c.label).clicked() && !c.selected {
                                picked = Some((input, c.id, c.name));
                            }
                        }
                        if self.voice_ui.devices.is_none() {
                            crate::ui::select::note(ui, "Looking for devices…");
                        }
                    });
                    ui.add_space(18.0);
                    field_label(ui, t, if input { "Microphone Volume" } else { "Speaker Volume" });
                    let prefs = &mut self.voice_ui.prefs;
                    let (value, max) = if input { (&mut prefs.input_volume, 100.0) } else { (&mut prefs.output_volume, 200.0) };
                    let r = volume_slider(ui, t, value, max, col);
                    if r.changed() {
                        self.voice_ui.apply();
                    }
                    save |= r.drag_stopped() || (r.changed() && !r.dragged());
                    if input {
                        ui.add_space(12.0);
                        field_label(ui, t, "Microphone Boost");
                        let r = level_slider(ui, t, &mut self.voice_ui.prefs.microphone_boost, 24.0, col, |db| {
                            crate::i18n::trf("+{db} dB", &[("db", &db.round())])
                        });
                        if r.changed() {
                            self.voice_ui.apply();
                        }
                        save |= r.drag_stopped() || (r.changed() && !r.dragged());
                    }
                });
            }
        };
        if two {
            ui.horizontal_top(columns);
        } else {
            ui.vertical(columns);
        }
        if let Some((input, id, name)) = picked {
            self.voice_ui.choose_device(input, id, name);
        }
        if save {
            self.voice_ui.changed();
        }
        ui.add_space(18.0);
        field_label(ui, t, "Default User Volume");
        let w = ui.available_width().min(420.0);
        let r = volume_slider(ui, t, &mut self.voice_ui.prefs.default_user_volume, 200.0, w);
        if r.changed() {
            self.send_default_volume();
        }
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            self.voice_ui.changed();
        }
        note(ui, t, "How loud people in calls are until you change their own User Volume.");

        // Mic test: your voice as others get it (processing and send gate
        // applied), played back on the speaker above.
        ui.add_space(22.0);
        let testing = self.voice_ui.mic_testing();
        let auto = self.voice_ui.prefs.auto_sensitivity_on();
        // The microphone's level right now: the mic test's, or the call's.
        let mut live = if self.voice.as_ref().is_some_and(|v| v.connected) && !self.self_mute && !self.self_deaf { voice::call_input_level_db() } else { -100.0 };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let b = primary_button(ui, t, if testing { "Stop Testing" } else { "Mic Test" });
            if b.clicked() {
                self.voice_ui.toggle_mic_test();
            }
            let meter = self.voice_ui.test_meter(ui.input(|i| i.stable_dt));
            mic_meter(ui, if testing { meter } else { -100.0 }, self.voice_ui.prefs.meter_mark(), ui.available_width());
            if testing {
                live = meter;
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            }
        });
        ui.add_space(6.0);
        match self.voice_ui.mic_test.as_ref().and_then(|m| m.problem()) {
            Some(problem) => ui.label(RichText::new(super::mic_notice::test_text(problem)).size(13.0).color(t.danger)),
            // (With automatic sensitivity, speech decides what is sent, not the level.)
            None if auto => ui.label(RichText::new(crate::i18n::tr("Say something: RustCord plays your voice back the way others hear it.")).size(13.0).color(t.text_muted)),
            None => ui.label(RichText::new(crate::i18n::tr("Say something: RustCord plays your voice back the way others hear it. The bright part of the meter is what gets sent.")).size(13.0).color(t.text_muted)),
        };

        // (Studio, and Custom's Always Open, are an open microphone: no sensitivity to set.)
        let open_mic = self.voice_ui.prefs.open_mic();
        if !open_mic {
            ui.add_space(18.0);
            field_label(ui, t, "Input Sensitivity");
        }
        // Discord's switch. It uses noise suppression's speech detection, so it is
        // offered while noise suppression is on (and costs nothing extra).
        if self.voice_ui.prefs.voice_isolation {
            if let Some(v) = toggle_row(ui, t, "Automatically determine input sensitivity", "", self.voice_ui.prefs.auto_sensitivity()) {
                self.voice_ui.prefs.automatic_sensitivity = Some(v);
                self.voice_ui.changed();
            }
        }
        // The slider is for setting it yourself, as in Discord.
        if self.voice_ui.prefs.manual_sensitivity() {
            // The level in numbers sits beside it, while there is one.
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width().min(490.0), 24.0), Sense::hover());
            let track = row.with_max_x(row.right() - 70.0);
            let mut db = self.voice_ui.prefs.input_sensitivity;
            let (changed, done) = super::voice_menu::paint_sensitivity(ui, egui::Id::new("settings_in_sens"), track, &mut db, live);
            if live > super::voice_menu::QUIETEST_DB {
                ui.painter().text(row.right_center(), Align2::RIGHT_CENTER, format!("{live:.0} dB"), egui::FontId::proportional(14.0), t.text_normal);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            }
            if changed || done {
                self.voice_ui.prefs.set_input_sensitivity(db);
                if done {
                    self.voice_ui.changed();
                } else {
                    self.voice_ui.apply();
                }
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(crate::i18n::trf(
                    "Sound quieter than {db} dB is not sent and doesn't show you as speaking. Raise it if your microphone picks up your headphones or room noise.",
                    &[("db", &format!("{:.0}", self.voice_ui.prefs.input_sensitivity))],
                ))
                .size(13.0)
                .color(t.text_muted),
            );
        }

        ui.add_space(16.0);
        subheading(ui, t, "Input Profile");
        let iso = self.voice_ui.prefs.voice_isolation;
        let profile = self.voice_ui.prefs.input_profile();
        if profile.is_none() {
            note(ui, t, "Noise Suppression was turned off, so no profile is chosen. Your microphone is still sent only above the Input Sensitivity level.");
        }
        for (pick, title, desc) in [
            (InputProfile::VoiceIsolation, "Voice Isolation", "Just your voice: background noise like fans, keys and traffic is cut out"),
            (InputProfile::Studio, "Studio", "Pure audio: open mic with no processing"),
            (InputProfile::Custom, "Custom", "Advanced mode: set the processing switches below yourself."),
        ] {
            if radio_row(ui, t, title, desc, profile == Some(pick)) && profile != Some(pick) {
                self.voice_ui.prefs.set_input_profile(pick);
                self.voice_ui.changed();
            }
        }
        if profile == Some(InputProfile::Custom) {
        if let Some(v) = toggle_row(ui, t, "Always Open", "Sends everything your microphone picks up, whatever the Input Sensitivity.", self.voice_ui.prefs.always_open) {
            self.voice_ui.prefs.always_open = v;
            self.voice_ui.changed();
        }
        if let Some(v) = toggle_row(ui, t, "Noise Suppression", "Reduces background noise from your microphone.", iso) {
            self.voice_ui.set_voice_isolation(v);
        }
        if let Some(v) = toggle_row(ui, t, "Echo Cancellation", "", self.voice_ui.prefs.echo_cancellation) {
            self.voice_ui.prefs.echo_cancellation = v;
            self.voice_ui.changed();
        }
        if let Some(v) = toggle_row(ui, t, "Automatic Gain Control", "Raises a quiet microphone to a steady speaking level.", self.voice_ui.prefs.automatic_gain_control) {
            self.voice_ui.prefs.automatic_gain_control = v;
            self.voice_ui.changed();
        }
        }
        subheading(ui, t, "Input Mode");
        let ptt = self.voice_ui.prefs.push_to_talk;
        let activity = if open_mic { "Your microphone stays open: everything it picks up is sent." } else if auto { "RustCord sends while it hears you speak." } else { "RustCord sends while you speak, above the Input Sensitivity level." };
        for (on, title, desc) in [
            (false, "Voice Activity", activity),
            (true, "Push to Talk", "Your microphone is sent only while you hold the shortcut, in any app."),
        ] {
            if radio_row(ui, t, title, desc, ptt == on) && ptt != on {
                self.voice_ui.prefs.push_to_talk = on;
                self.voice_ui.changed();
            }
        }
        if ptt {
            ui.add_space(8.0);
            self.ptt_shortcut_row(ui, t);
        }
        ui.add_space(12.0);
        self.speaking_ring_ui(ui, t);
        if let Some(v) = toggle_row(ui, t, "Silent Calls by Default", "Start DM and group calls without ringing others. Hold Shift while clicking Call to ring.", self.voice_ui.prefs.silent_calls_default) {
            self.voice_ui.prefs.silent_calls_default = v;
            self.voice_ui.changed();
        }

        section(ui, t, 1, "Camera");
        self.camera_settings(ui, t);

        section(ui, t, 2, "Streaming");
        self.proto_toggle(ui, t, &[5, 10], "Show Stream Previews", "Allows others to see a preview of your stream before they join.", true, false, true);
        if let Some(on) = toggle_row(ui, t, "Stream Info Overlay", "Display stream information on video tiles on mouseover", !self.voice_ui.prefs.hide_stream_info) {
            self.voice_ui.prefs.hide_stream_info = !on;
            self.voice_ui.changed();
        }
        #[cfg(windows)]
        if let Some(on) = toggle_row(
            ui,
            t,
            "Fix Frozen Fullscreen Games",
            "On some PCs, Windows can't capture a game in exclusive fullscreen, and your stream freezes. RustCord then makes the game's window one pixel taller while you stream it, so Windows can capture it. This can cost the game a little performance.",
            self.voice_ui.prefs.fullscreen_fix,
        ) {
            self.voice_ui.prefs.fullscreen_fix = on;
            self.voice_ui.changed();
        }

        section(ui, t, 3, "Streaming Devices");
        self.streaming_devices_settings(ui, t);

        section(ui, t, 4, "Sounds");
        if let Some(on) = toggle_row(ui, t, "Voice chimes", "A short chime when you mute, unmute, deafen, undeafen, join or leave a call, and when someone joins or leaves yours", self.voice_ui.prefs.sounds) {
            self.voice_ui.set_sounds(on);
            if on {
                self.voice_cue(crate::audio::Cue::Join);
            }
        }
        if self.voice_ui.prefs.sounds {
            use crate::audio::Cue;
            let w = ui.available_width().min(420.0);
            for (label, cue) in [("Join and Leave Volume", Cue::UserJoin), ("Mute and Deafen Volume", Cue::Mute), ("Ring Volume", Cue::Ringing)] {
                field_label(ui, t, label);
                let prefs = &mut self.voice_ui.prefs;
                let value = match cue {
                    Cue::Mute => &mut prefs.mute_sounds_volume,
                    Cue::Ringing => &mut prefs.ring_sounds_volume,
                    _ => &mut prefs.join_sounds_volume,
                };
                let r = volume_slider(ui, t, value, 100.0, w);
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    self.voice_ui.changed();
                    // (A ring loops until it's answered: no preview.)
                    if cue != Cue::Ringing {
                        self.voice_cue(cue);
                    }
                }
                ui.add_space(8.0);
            }
            note(ui, t, "On top of Notification Volume. Streams starting and stopping count as Join and Leave, Push to Talk as Mute and Deafen.");
            let mut seen: Vec<&str> = Vec::new();
            let mut flip: Option<(&'static str, bool)> = None;
            for cue in crate::audio::Cue::ALL {
                if seen.contains(&cue.name()) {
                    continue;
                }
                seen.push(cue.name());
                let on = !self.prefs.muted_cues.iter().any(|c| c == cue.name());
                ui.horizontal(|ui| {
                    ui.set_height(36.0);
                    ui.label(RichText::new(crate::i18n::tr(cue.label())).size(16.0).color(t.text_normal));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut v = on;
                        if switch(ui, t, &mut v).changed() {
                            flip = Some((cue.name(), v));
                        }
                        let play = ui.add(egui::Label::new(RichText::new(crate::i18n::tr("Preview")).size(13.0).color(t.text_link)).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if play.clicked() && self.prefs.sounds_allowed() && !matches!(cue, crate::audio::Cue::Calling | crate::audio::Cue::Ringing) {
                            self.audio.cue(cue, self.cue_volume(cue));
                        }
                    });
                });
            }
            if let Some((name, on)) = flip {
                self.prefs.muted_cues.retain(|c| c != name);
                if !on {
                    self.prefs.muted_cues.push(name.to_string());
                }
                self.save_prefs();
            }
            ui.add_space(8.0);
        }
        if related(ui, t, "notifications", "Notifications", "Enable/disable sounds for new messages and incoming calls.") {
            self.go_settings(SettingsTab::Notifications);
            ui.data_mut(|d| d.insert_temp(jump_id(), 1usize));
        }

        section(ui, t, 5, "Audio Mixer");
        self.audio_mixer(ui, t);

        section(ui, t, 6, "Soundboard");
        self.entrance_sounds_setting(ui, t);
        self.join_sound_ui(ui, t);

        section(ui, t, 7, "Advanced");
        if let Some(on) = toggle_row(ui, t, "Leave calls when alone", "Disconnect after 5 minutes alone in a one-to-one DM call.", self.voice_ui.prefs.leave_when_alone) {
            self.voice_ui.prefs.leave_when_alone = on;
            self.voice_ui.changed();
        }
        note(ui, t, "Voice and video calls are end-to-end encrypted (DAVE).");
        note(ui, t, crate::voice_call::STAGE_NOT_ENCRYPTED);
        if let Some(v) = toggle_row(
            ui,
            t,
            "Video Hardware Acceleration",
            "Uses your GPU to encode and decode video. Turning it off saves about 80 MB of memory while you watch a stream, but uses more CPU. Applies to the next stream or camera.",
            self.voice_ui.prefs.video_hardware_acceleration,
        ) {
            self.voice_ui.prefs.video_hardware_acceleration = v;
            self.voice_ui.changed();
        }
        if let Some(v) = toggle_row(ui, t, "Debug logging", "Write more detail to RustCord's log file, for tracking down a problem.", self.prefs.debug_logging) {
            self.prefs.debug_logging = v;
            self.save_prefs();
        }
        if button_row(ui, t, "Log files", "This run's log, and the one before it.", "Open Folder", ButtonKind::Secondary) {
            if let Some(dir) = crate::diagnostics::log_path().and_then(|p| p.parent()) {
                open_folder(dir);
            }
        }
        let confirm_id = egui::Id::new("settings_voice_reset");
        let sure = ui.data(|d| d.get_temp::<bool>(confirm_id).unwrap_or(false));
        if button_row(ui, t, "Reset all Voice & Video settings", "Return to the default set of Voice & Video settings: devices, volumes, input sensitivity, input profile, input mode and sounds.", if sure { "Click again to confirm" } else { "Reset Voice Settings" }, ButtonKind::Critical) {
            if sure {
                self.voice_ui.prefs.reset();
                self.send_default_volume();
                self.voice_ui.changed();
                self.prefs.muted_cues.clear();
                self.save_prefs();
            }
            ui.data_mut(|d| d.insert_temp(confirm_id, !sure));
        }
    }
}

/// Small bold caption over a field (Discord: "Microphone", "Speaker Volume").
pub(super) fn field_label(ui: &mut Ui, t: &Theme, text: &str) {
    let text = crate::i18n::tr(text);
    mark_sought(ui, t, text);
    ui.label(RichText::new(text).font(bold_font(14.0)).color(t.header_primary));
    ui.add_space(6.0);
}

/// Discord's volume slider: a thin track filled in blurple up to a white
/// knob, the percentage above the knob while you drag. Snaps to 100%.
pub(super) fn volume_slider(ui: &mut Ui, t: &Theme, value: &mut f32, max: f32, width: f32) -> egui::Response {
    level_slider(ui, t, value, max, width, |v| format!("{v:.0}%"))
}

pub(super) fn level_slider(ui: &mut Ui, t: &Theme, value: &mut f32, max: f32, width: f32, label: impl Fn(f32) -> String) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click_and_drag());
    let track = Rect::from_min_max(pos2(rect.left() + 5.0, rect.center().y - 4.0), pos2(rect.right() - 5.0, rect.center().y + 4.0));
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        let mut v = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0) * max;
        if (v - 100.0).abs() < max * 0.025 {
            v = 100.0;
        }
        let v = v.round();
        if (v - *value).abs() >= 0.5 {
            *value = v;
            resp.mark_changed();
        }
    }
    let frac = (*value / max).clamp(0.0, 1.0);
    let x = track.left() + frac * track.width();
    let p = ui.painter();
    p.rect_filled(track, 4.0, overlay(0.24));
    p.rect_filled(Rect::from_min_max(track.min, pos2(x, track.bottom())), 4.0, t.accent);
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(10.0, 24.0));
    p.rect_filled(knob.translate(vec2(0.0, 1.0)), 3.0, Color32::from_black_alpha(60));
    p.rect_filled(knob, 3.0, Color32::WHITE);
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.dragged() {
        let text = label(*value);
        let g = p.layout_no_wrap(text, FontId::proportional(12.0), Color32::WHITE);
        let bubble = Rect::from_center_size(pos2(x, rect.top() - 14.0), g.size() + vec2(12.0, 6.0));
        let layer = ui.ctx().layer_painter(egui::LayerId::new(Order::Tooltip, egui::Id::new("voice_volume_bubble")));
        layer.rect_filled(bubble, 4.0, Color32::from_rgb(0x11, 0x12, 0x14));
        layer.galley(bubble.center() - g.size() / 2.0, g, Color32::WHITE);
    }
    if resp.dragged() {
        resp
    } else {
        resp.on_hover_text(label(*value))
    }
}

/// The mic test meter: thin ticks lit up to the level, dim below the level
/// at which RustCord starts sending, bright above it.
pub fn mic_meter(ui: &mut Ui, level_db: f32, threshold_db: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(60.0), 32.0), Sense::hover());
    let norm = |db: f32| ((db + 70.0) / 60.0).clamp(0.0, 1.0);
    let (level, gate) = (norm(level_db), norm(threshold_db));
    let n = ((rect.width() + 3.0) / 6.0).floor().max(1.0) as usize;
    let green = crate::voice_call::VOICE_GREEN;
    for i in 0..n {
        let f = (i as f32 + 0.5) / n as f32;
        let color = if f > level {
            overlay(0.2)
        } else if f < gate {
            green.gamma_multiply(0.45)
        } else {
            green
        };
        let tick = Rect::from_min_size(pos2(rect.left() + i as f32 * 6.0, rect.top() + 4.0), vec2(3.0, 24.0));
        ui.painter().rect_filled(tick, 1.5, color);
    }
}

/// The invite code of RustCord's community server (About's "Join the
/// RustCord community"; the button is hidden while this is empty).
const COMMUNITY_INVITE: &str = "TgKP2PYwc8";

impl RustCord {
    fn about_tab(&mut self, ui: &mut Ui, t: &Theme) {
        ui.horizontal(|ui| {
            let logo = ui.add(egui::Image::new(super::badges::rustcord_icon()).fit_to_exact_size(vec2(64.0, 64.0)).sense(egui::Sense::click()));
            if logo.clicked() {
                self.eggs.logo_clicked(ui.input(|i| i.time));
            }
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(10.0);
                ui.label(RichText::new("RustCord").font(bold_font(24.0)).color(t.header_primary));
                ui.label(RichText::new(crate::i18n::trf("Version {version}", &[("version", &env!("CARGO_PKG_VERSION"))])).size(14.0).color(t.text_muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // (Starring happens on GitHub: this opens RustCord's page there,
                // with its Star button. It was the "GitHub" button.)
                let star = secondary_button(ui, t, "Star on GitHub").on_hover_text(crate::i18n::tr("Opens RustCord's GitHub page, where you can star it."));
                if star.clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(crate::updater::REPO_PAGE));
                }
                if !COMMUNITY_INVITE.is_empty() && primary_button(ui, t, "Join the RustCord community").clicked() {
                    self.follow_invite(COMMUNITY_INVITE.to_string(), None);
                }
            });
        });
        ui.add_space(16.0);
        ui.label(crate::i18n::tr("A native Discord client written in Rust with egui. No Electron, no web runtime."));
        ui.add_space(8.0);
        ui.label(crate::i18n::tr("Rencord is RustCord's mod system, inspired by Vencord. Turn its plugins on and off under Rencord Plugins."));
        ui.add_space(12.0);
        ui.label(
            RichText::new(crate::i18n::tr("Unofficial and not endorsed by Discord. Third-party clients are against Discord's Terms of Service; use at your own risk.")).color(t.text_muted),
        );
        divider(ui, t);
        subheading(ui, t, "Updates");
        let title = crate::i18n::trf("What's new in RustCord {version}", &[("version", &super::whats_new::VERSION)]);
        self.whats_new |= button_row(ui, t, &title, "", "View", ButtonKind::Secondary);
        let desc = "A short list of the most important changes, once, the first time a new version starts.";
        if let Some(on) = toggle_row(ui, t, "Show what's new after an update", desc, self.prefs.show_whats_new) {
            self.prefs.show_whats_new = on;
            self.save_prefs();
        }
        let installed = self.updater.as_ref().is_some_and(|u| u.installs());
        if !installed {
            let why = if cfg!(windows) {
                "This copy of RustCord wasn't installed with RustCordSetup, so it doesn't update itself. New versions are on GitHub."
            } else if cfg!(target_os = "macos") {
                "This copy of RustCord doesn't update itself: it runs from the disk image, or from a folder it can't write to. Drag it into Applications to get updates. New versions are on GitHub."
            } else {
                "This copy of RustCord wasn't installed with install.sh from a release download, so it doesn't update itself. A package manager (the AUR, for one) updates the copies it installed. New versions are on GitHub."
            };
            note(ui, t, why);
        }
        let Some(updater) = &mut self.updater else {
            if secondary_button(ui, t, "Open Releases").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(crate::updater::RELEASES_PAGE));
            }
            return;
        };
        if installed {
            let desc = "New versions are downloaded in the background and installed for the next time RustCord starts. RustCord looks for them every 5 minutes.";
            if let Some(on) = toggle_row(ui, t, "Update automatically", desc, updater.enabled()) {
                updater.set_enabled(on);
            }
        } else {
            // Off unless switched on: until then this copy never looks.
            let desc = "RustCord looks for new versions every 5 minutes, and shows the green button at the top when one is out. Nothing is downloaded.";
            if let Some(on) = toggle_row(ui, t, "Check for new versions", desc, updater.enabled()) {
                updater.set_enabled(on);
            }
            if !updater.enabled() {
                if secondary_button(ui, t, "Open Releases").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(crate::updater::RELEASES_PAGE));
                }
                return;
            }
        }
        let desc = "Betas are early builds of the next version and can have bugs. Off, only full releases come; either way the next full release replaces a beta.";
        if let Some(on) = toggle_row(ui, t, "Get beta updates", desc, updater.beta()) {
            updater.set_beta(on);
        }
        let desc = "When a new version is out, a blue bar at the top offers to update right away. RustCord looks for new versions every 5 minutes, even with automatic updates off.";
        if let Some(on) = toggle_row(ui, t, "Announce new versions", desc, self.prefs.announce_updates) {
            self.prefs.announce_updates = on;
            updater.set_announce(on);
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        }
        // (They come with the look for new versions.)
        let looks = updater.enabled() || self.prefs.announce_updates;
        let desc = "Now and then the RustCord team may post a short note in an orange bar at the top, such as news of an outage. Plain text, never a link, and RustCord shows only what the team signed.";
        if let Some(on) = looks.then(|| toggle_row(ui, t, "Show RustCord team messages", desc, self.prefs.team_messages)).flatten() {
            self.prefs.team_messages = on;
            self.team_messages.set_wanted(on);
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        }
        let status = updater.status();
        let ready = matches!(status, crate::updater::Status::Ready(_));
        let found = matches!(status, crate::updater::Status::Found { .. });
        let out = if let crate::updater::Status::Available(v) = &status { Some(v.clone()) } else { None };
        let (title, desc) = update_status(&status, updater.enabled());
        if button_row(ui, t, &title, &desc, if ready { "Restart" } else if found { "Update" } else if out.is_some() { "Open Releases" } else { "Check for Updates" }, ButtonKind::Secondary) && !status.busy() {
            if let Some(version) = out {
                ui.ctx().open_url(egui::OpenUrl::new_tab(crate::updater::release_page(&version)));
            } else if ready {
                self.install_update(ui.ctx());
            } else if found {
                updater.install_found();
            } else {
                self.update_declined = None;
                updater.check_now();
            }
        }
        // (With an update waiting for its restart, going back would only undo that.)
        if installed && !ready && !status.busy() {
            let desc = "If something stopped working in this version, RustCord can put the release before it back.";
            self.update_back |= button_row(ui, t, "Previous version", desc, "Go Back\u{2026}", ButtonKind::Secondary);
        }
    }
}

/// Settings → About's line about updates: (title, description).
fn update_status(status: &crate::updater::Status, automatic: bool) -> (String, String) {
    use crate::updater::Status;
    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    match status {
        Status::Idle if automatic => (concat!("RustCord ", env!("CARGO_PKG_VERSION")).into(), "Not checked for a newer version yet.".into()),
        Status::Idle => (concat!("RustCord ", env!("CARGO_PKG_VERSION")).into(), "Automatic updates are off.".into()),
        Status::Checking => ("Checking for updates\u{2026}".into(), String::new()),
        Status::UpToDate(at) => {
            let clock = crate::dates::format(at, crate::dates::Format::Time);
            ("RustCord is up to date".into(), crate::i18n::trf("Checked at {clock}.", &[("clock", &clock)]))
        }
        Status::Downloading { version, done, total } => (crate::i18n::trf("Downloading RustCord {version}\u{2026}", &[("version", version)]), crate::i18n::trf("{done} of {total} MB", &[("done", &format!("{:.1}", mb(*done))), ("total", &format!("{:.1}", mb(*total)))])),
        Status::Installing(version) => (crate::i18n::trf("Installing RustCord {version}\u{2026}", &[("version", version)]), String::new()),
        Status::Ready(version) => (crate::i18n::trf("RustCord {version} is ready", &[("version", version)]), "It's installed and starts the next time RustCord does. Restart to use it now.".into()),
        Status::Found { version, .. } => (crate::i18n::trf("RustCord {version} is out", &[("version", version)]), super::updates::FOUND_BODY.into()),
        Status::Available(version) => (crate::i18n::trf("RustCord {version} is out", &[("version", version)]), "Get it from the releases page.".into()),
        Status::Failed(e) => ("Couldn't update".into(), format!("{e}.")),
    }
}


/// What an OAuth2 scope lets an app do, in Discord's words.
fn scope_text(scope: &str) -> String {
    crate::i18n::tr(match scope {
        "identify" => "Access your username, avatar and banner",
        "email" => "Access your email address",
        "guilds" => "Know what servers you're in",
        "guilds.join" => "Join servers for you",
        "guilds.members.read" => "Read your member info (nickname, avatar, roles etc.) for servers you belong to",
        "connections" => "Access your third-party connections",
        "applications.commands" => "Create commands",
        "applications.commands.permissions.update" => "Manage access to its commands in a server",
        "bot" => "Add a bot to a server",
        "rpc" => "Interface with your Discord client",
        "messages.read" => "Read all messages",
        "gdm.join" => "Join group DMs for you",
        "role_connections.write" => "Update your connection and metadata for the app",
        "voice" => "Connect to voice for you",
        "activities.read" => "See your activity",
        "activities.write" => "Update your current activity",
        "relationships.read" => "Access your friends list",
        "dm_channels.read" => "See information about your DMs and group DMs",
        other => return crate::i18n::trf("Scope: {other}", &[("other", &other)]),
    })
    .to_string()
}

/// "December 19, 2026" (Discord's "LL", in RustCord's language) from an
/// ISO-8601 time; empty if it isn't one.
fn long_date(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|d| crate::dates::format(&d.with_timezone(&chrono::Local), crate::dates::Format::LongDate)).unwrap_or_default()
}

/// An amount in a currency's smallest unit, as Discord's receipts show it.
pub(super) fn money(minor: i64, currency: &str) -> String {
    let code = currency.to_ascii_uppercase();
    // (Discord's own currency: whole Orbs.)
    if code == "DISCORD_ORB" {
        return format!("{minor} Orbs");
    }
    // (Currencies without cents.)
    if matches!(code.as_str(), "JPY" | "KRW" | "VND" | "CLP" | "HUF") {
        return format!("{minor} {code}");
    }
    let value = format!("{}.{:02}", minor / 100, (minor % 100).abs());
    match code.as_str() {
        "USD" => format!("${value}"),
        "EUR" => format!("€{value}"),
        "GBP" => format!("£{value}"),
        _ => format!("{value} {code}"),
    }
}

/// Discord's subscription plans by id (its own, long-lived ids).
fn plan_name(plan: &str) -> &'static str {
    match plan {
        "511651880837840896" => "Nitro Monthly",
        "511651885459963904" => "Nitro Yearly",
        "511651871736201216" => "Nitro Classic Monthly",
        "511651876987469824" => "Nitro Classic Yearly",
        "978380692553465866" => "Nitro Basic Monthly",
        "1024422698568122368" => "Nitro Basic Yearly",
        "590665532894740483" => "Server Boost Monthly",
        "590665538238152709" => "Server Boost Yearly",
        _ => "Subscription",
    }
}

#[cfg(test)]
mod tests {
    use super::newer_setting;
    use discord::settings_proto::{Leaf, RawSettings};

    /// The older settings' switches, read from the newer ones as Discord's
    /// website does: on until changed, unknown until they have arrived.
    #[test]
    fn switches_are_read_from_the_newer_settings() {
        let mut settings = RawSettings::default();
        assert_eq!(newer_setting(&settings, "render_embeds"), None);
        settings.set(&[6, 12], Leaf::BoolValue(false)).unwrap();
        settings.set(&[11, 3], Leaf::BoolValue(false)).unwrap();
        assert_eq!(newer_setting(&settings, "render_embeds"), Some(false));
        assert_eq!(newer_setting(&settings, "show_current_game"), Some(false));
        for key in ["render_reactions", "gif_auto_play", "animate_emoji"] {
            assert_eq!(newer_setting(&settings, key), Some(true), "{key}");
        }
        assert_eq!(newer_setting(&settings, "locale"), None);
    }
}
