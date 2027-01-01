//! Native palette (defaults match Discord's dark theme) and font setup.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Rounding, Stroke, Visuals};
use rencord::theme::Palette;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Debug)]
pub struct Theme {
    pub bg_primary: Color32,
    pub bg_secondary: Color32,
    pub bg_secondary_alt: Color32,
    pub bg_tertiary: Color32,
    pub bg_floating: Color32,
    pub bg_hover: Color32,
    pub bg_selected: Color32,
    pub bg_message_hover: Color32,
    pub bg_mentioned: Color32,
    pub input_bg: Color32,
    pub text_normal: Color32,
    pub text_muted: Color32,
    pub header_primary: Color32,
    pub header_secondary: Color32,
    pub interactive_normal: Color32,
    pub interactive_hover: Color32,
    pub interactive_active: Color32,
    pub interactive_muted: Color32,
    pub text_link: Color32,
    pub accent: Color32,
    pub danger: Color32,
    /// Channel names (Discord's --channels-default).
    pub channel_default: Color32,
    /// Hairline borders (--border-subtle).
    pub border_subtle: Color32,
    /// Popouts / floating user panel (--background-surface-high).
    pub surface_high: Color32,
    /// Discord's positive notice bar: background and text
    /// (--notice-background-positive / --notice-text-positive).
    pub notice_positive: (Color32, Color32),
    /// What a call lies on: black, as in Discord.
    pub call_bg: Color32,
    /// Nitro client theme gradient (None: plain theme).
    pub gradient: Option<Gradient>,
    /// A client theme's text tint: the colour and how far text is mixed
    /// toward it (None: plain theme).
    pub text_mix: Option<(Color32, f32)>,
    /// What Discord lays over the gradient for each surface.
    pub overlays: Overlays,
    /// Discord's light theme (light Nitro presets).
    pub light: bool,
    /// The macOS UI theme's see-through window is on: surfaces are
    /// translucent over the system's backdrop (see `backdrop.rs`).
    pub glass: bool,
    /// How see-through the glass is, 0 (solid) to 1.
    pub glass_clear: f32,
    /// A CSS theme's own surfaces over its wallpaper (None: the glass is
    /// the theme's colours at RustCord's shades).
    pub theme_glass: Option<ThemeGlass>,
    /// What a CSS theme lays behind each message (Discord: nothing).
    pub bg_message: Color32,
    /// A CSS theme's embed cards (None: Discord's).
    pub card: Option<Color32>,
    /// Code-block highlighting colours (Discord's --text-code-*).
    pub syntax: Syntax,
    /// Button colours that differ by theme (Discord's --control-*).
    pub controls: Controls,
    /// Toast colours (Discord's design system toast).
    pub toast: ToastColors,
}

/// What a toast is painted with ([`crate::ui::toast`]): Discord's
/// --background-surface-highest, --border-normal, --icon-feedback-*,
/// --toast-*-background / --toast-*-border and --shadow-high. A success or
/// failure toast lays its tint over --background-base-low (`bg_secondary_alt`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToastColors {
    /// A plain toast's background and edge.
    pub surface: Color32,
    pub border: Color32,
    /// The success check and the failure mark.
    pub positive: Color32,
    pub critical: Color32,
    /// The tints laid over a success / failure toast, `tint_alpha` strong.
    pub positive_tint: Color32,
    pub critical_tint: Color32,
    pub tint_alpha: f32,
    /// A success / failure toast's edge.
    pub positive_border: Color32,
    pub critical_border: Color32,
    /// --status-positive: the green clock or bookmark of an Inbox notice.
    pub status_positive: Color32,
    pub shadow: egui::epaint::Shadow,
}

/// `c` (straight alpha, as CSS writes it) laid over the solid `below`.
fn laid_over(below: Color32, c: [u8; 4]) -> Color32 {
    let a = c[3] as f32 / 255.0;
    let mix = |b: u8, v: u8| (b as f32 * (1.0 - a) + v as f32 * a).round() as u8;
    Color32::from_rgb(mix(below.r(), c[0]), mix(below.g(), c[1]), mix(below.b(), c[2]))
}

/// A CSS theme's colour for cards (profiles, invites, embeds): its own for
/// them, or its menus'.
fn card_surface(p: &Palette) -> Option<[u8; 4]> {
    p.get("surface_high").or_else(|| p.get("bg_floating"))
}

/// A see-through CSS theme's surfaces (straight alpha), as its rules paint
/// them over its wallpaper (`rencord::theme::Translation::see_through`) or
/// over the see-through window (`clear_window`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeGlass {
    /// The server list and the title bar.
    pub frame: [u8; 4],
    /// The channel list.
    pub sidebar: [u8; 4],
    pub chat: [u8; 4],
    /// The floating user panel.
    pub panel: [u8; 4],
    /// The message box.
    pub input: [u8; 4],
}

impl ThemeGlass {
    /// `c` at the Transparency setting `clear`: the theme's own alpha at
    /// the default (50 %), solid at 0 and gone at 100.
    pub fn at(c: [u8; 4], clear: f32) -> Color32 {
        let a = c[3] as f32 / 255.0;
        let k = if clear <= 0.5 { a + (1.0 - a) * (1.0 - clear * 2.0) } else { a * (2.0 - clear * 2.0) };
        rgba(c[0], c[1], c[2], (k.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

/// The theme's share of Discord's button tokens (--control-secondary-* and
/// --control-critical-secondary-*); the solid brand and red buttons are the
/// same in every theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    /// The grey fill while hovered and while pressed (it's `overlay(0.12)` at rest).
    pub hover: Color32,
    pub active: Color32,
    /// The grey buttons' hairline edge.
    pub border: Color32,
    /// The red label of a grey "critical" button (Disable Account).
    pub critical_text: Color32,
    /// --text-brand, for Discord's own brand colour (see `brand_shade`).
    pub brand_text: Color32,
}

/// Discord's code-block colours (its highlight.js theme, --text-code-*).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Syntax {
    pub code: Color32,
    pub keyword: Color32,
    pub r#type: Color32,
    pub title: Color32,
    pub attribute: Color32,
    pub decorator: Color32,
    pub number: Color32,
    pub string: Color32,
    pub builtin: Color32,
    pub comment: Color32,
    pub addition: Color32,
    pub deletion: Color32,
}

impl Syntax {
    /// Discord's values for each base theme ("dark" = Discord's Darker,
    /// "ash" = Dark, "onyx" = Midnight).
    fn for_theme(name: &str) -> Self {
        let s = |v: [u32; 12]| Syntax {
            code: rgb(v[0]),
            keyword: rgb(v[1]),
            r#type: rgb(v[2]),
            title: rgb(v[3]),
            attribute: rgb(v[4]),
            decorator: rgb(v[5]),
            number: rgb(v[6]),
            string: rgb(v[7]),
            builtin: rgb(v[8]),
            comment: rgb(v[9]),
            addition: rgb(v[10]),
            deletion: rgb(v[11]),
        };
        match name {
            "ash" => s([0xfdfdff, 0xfecac9, 0xfec5f1, 0xc9d4ff, 0xbcd8ff, 0xfecf83, 0xfbcdb7, 0xade3bd, 0xfecf83, 0xc2c2c9, 0xb0e5c0, 0xfecac9]),
            "onyx" => s([0xd3d4d9, 0xfa9694, 0xff84df, 0x9aacfe, 0x82b4f6, 0xe4a65d, 0xe8a17c, 0x7fc094, 0xe4a65d, 0xa0a1a9, 0x82c296, 0xfa9694]),
            "light" => s([0x282630, 0x7b1926, 0x711a5e, 0x303783, 0x0d3e7f, 0x63330f, 0x6d2a10, 0x0b4a2a, 0x63330f, 0x4d4c57, 0x0a4427, 0x731623]),
            _ => s([0xe8e8ec, 0xffadaa, 0xffa5e9, 0xb1c0ff, 0x9dc6fa, 0xf6b463, 0xf2b696, 0x93d0a6, 0xf6b463, 0xaeaeb6, 0x98d4aa, 0xffadaa]),
        }
    }
}

/// A CSS `linear-gradient(angle, color stop, …)` over the whole window, the
/// way Discord paints a Nitro client theme (`fixed 0 0 / cover`).
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// (colour, position 0–1), in order.
    pub stops: Vec<(Color32, f32)>,
    /// CSS degrees: 0 = towards the top, 90 = towards the right.
    pub angle: f32,
}

impl Gradient {
    /// Colours spread evenly (a custom theme's colour list).
    pub fn even(colors: &[Color32], angle: f32) -> Self {
        let n = colors.len().max(2) - 1;
        let mut stops: Vec<(Color32, f32)> = colors.iter().enumerate().map(|(i, c)| (*c, i as f32 / n as f32)).collect();
        if stops.len() == 1 {
            stops.push((stops[0].0, 1.0));
        }
        Self { stops, angle }
    }

    /// The colour at `p` with the gradient laid over `area` (CSS maths:
    /// the gradient line runs through the centre, long enough that the
    /// corners get the end colours; colours mix in sRGB).
    pub fn color_at(&self, p: egui::Pos2, area: egui::Rect) -> Color32 {
        let (dir, len) = self.axis(area);
        self.color_along(0.5 + (p - area.center()).dot(dir) / len)
    }

    /// The gradient line's direction in `area`, and its length (CSS's: the
    /// far corners land on its ends). Worked out once for many points.
    pub fn axis(&self, area: egui::Rect) -> (egui::Vec2, f32) {
        let a = self.angle.to_radians();
        let len = (area.width() * a.sin()).abs() + (area.height() * a.cos()).abs();
        (egui::vec2(a.sin(), -a.cos()), len.max(1.0))
    }

    /// The colour `t` of the way along the gradient line (0–1).
    pub fn color_along(&self, t: f32) -> Color32 {
        let Some(first) = self.stops.first() else { return Color32::BLACK };
        if t <= first.1 {
            return first.0;
        }
        for w in self.stops.windows(2) {
            let ((c0, p0), (c1, p1)) = (w[0], w[1]);
            if t <= p1 {
                let f = if p1 > p0 { (t - p0) / (p1 - p0) } else { 1.0 };
                return c0.lerp_to_gamma(c1, f.clamp(0.0, 1.0));
            }
        }
        self.stops.last().map_or(first.0, |s| s.0)
    }
}

/// Discord's overlays on a gradient theme: a colour (black in dark themes,
/// white in light ones) at a strength per surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlays {
    pub color: Color32,
    /// App frame: server list, channel list, title bar.
    pub frame: f32,
    /// Chat and member list.
    pub chat: f32,
    /// Floating user panel, composer (--background-gradient-highest).
    pub panel: f32,
}

impl Overlays {
    /// A custom client theme (Discord's `.custom-client-theme` maths, with
    /// m = (30 + 0.7 × (100 − base mix)) / 100).
    fn custom(base_mix: f32, light: bool) -> Self {
        let m = (30.0 + 0.7 * (100.0 - base_mix)) / 100.0;
        if light {
            Self { color: Color32::WHITE, frame: 0.325 + m * 0.5 * 0.65, chat: 0.85 * (0.6 + m * 0.4), panel: 0.95 * (0.8 + m * 0.2) }
        } else {
            Self { color: Color32::BLACK, frame: 0.42 + m * 0.4 * 0.7, chat: 0.48 + m * 0.4 * 0.8, panel: 0.39 + m * 0.4 * 0.65 }
        }
    }

    /// A Nitro preset (Discord's plain `.custom-theme-background` values).
    fn preset(light: bool) -> Self {
        if light {
            Self { color: Color32::WHITE, frame: 0.65, chat: 0.85, panel: 0.95 }
        } else {
            Self { color: Color32::BLACK, frame: 0.7, chat: 0.8, panel: 0.65 }
        }
    }
}

impl Default for Overlays {
    fn default() -> Self {
        Self::preset(false)
    }
}

/// One of Discord's Nitro "Color" themes (Settings → Appearance).
pub struct GradientPreset {
    /// Discord's preset id (what the account's settings store).
    pub id: u32,
    pub name: &'static str,
    pub light: bool,
    pub angle: f32,
    /// (0xRRGGBB, stop %).
    pub stops: &'static [(u32, f32)],
}

impl GradientPreset {
    pub fn gradient(&self) -> Gradient {
        Gradient { stops: self.stops.iter().map(|&(c, p)| (rgb(c), p / 100.0)).collect(), angle: self.angle }
    }
}

/// Discord's gradient presets, in the order its picker shows them (colours,
/// stops and angles from Discord's own table).
pub const GRADIENT_PRESETS: &[GradientPreset] = &[
    GradientPreset { id: 0, name: "Mint Apple", light: true, angle: 180.0, stops: &[(0x56b69f, 6.15), (0x63bc61, 48.7), (0x9eca67, 93.07)] },
    GradientPreset { id: 1, name: "Citrus Sherbert", light: true, angle: 180.0, stops: &[(0xf3b336, 31.1), (0xee8558, 67.09)] },
    GradientPreset { id: 2, name: "Retro Raincloud", light: true, angle: 148.0, stops: &[(0x3a7ca1, 5.64), (0x7f7eb9, 26.38), (0x7f7eb9, 49.92), (0x3a7ca1, 73.12)] },
    GradientPreset { id: 3, name: "Hanami", light: true, angle: 38.0, stops: &[(0xefaab3, 3.56), (0xefd696, 35.49), (0xa6daa2, 68.78)] },
    GradientPreset { id: 4, name: "Sunrise", light: true, angle: 154.0, stops: &[(0x9f4175, 8.62), (0xc49064, 48.07), (0xa6953d, 76.04)] },
    GradientPreset { id: 5, name: "Cotton Candy", light: true, angle: 180.0, stops: &[(0xf4abb8, 8.5), (0xb1c2fc, 94.28)] },
    GradientPreset { id: 6, name: "LoFi Vibes", light: true, angle: 179.0, stops: &[(0xa4c0f7, 7.08), (0xa9e4e8, 34.94), (0xb0e2b8, 65.12), (0xcfdfa2, 96.23)] },
    GradientPreset { id: 7, name: "Desert Khaki", light: true, angle: 38.0, stops: &[(0xe7dbd0, 12.92), (0xdfd0b2, 32.92), (0xe0d6a3, 52.11)] },
    GradientPreset { id: 8, name: "Sunset", light: false, angle: 141.0, stops: &[(0x48288c, 27.57), (0xdb7f4b, 71.25)] },
    GradientPreset { id: 9, name: "Chroma Glow", light: false, angle: 128.0, stops: &[(0x0eb5bf, 3.94), (0x4c0ce0, 26.1), (0xa308a7, 39.82), (0x9a53ff, 56.89), (0x218be0, 76.45)] },
    GradientPreset { id: 10, name: "Forest", light: false, angle: 162.0, stops: &[(0x142215, 11.2), (0x2d4d39, 29.93), (0x454c32, 48.64), (0x5a7c58, 67.85), (0xa98e4b, 83.54)] },
    GradientPreset { id: 11, name: "Crimson Moon", light: false, angle: 64.0, stops: &[(0x950909, 16.17), (0x000000, 72.0)] },
    GradientPreset { id: 12, name: "Midnight Blurple", light: false, angle: 48.0, stops: &[(0x5348ca, 11.21), (0x140730, 61.92)] },
    GradientPreset { id: 13, name: "Mars", light: false, angle: 170.0, stops: &[(0x895240, 14.61), (0x8f4343, 74.62)] },
    GradientPreset { id: 14, name: "Dusk", light: false, angle: 180.0, stops: &[(0x665069, 12.84), (0x91a3d1, 85.99)] },
    GradientPreset { id: 15, name: "Under the Sea", light: false, angle: 179.0, stops: &[(0x647962, 1.91), (0x588575, 48.99), (0x6a8482, 96.35)] },
    GradientPreset { id: 17, name: "Retro Storm", light: false, angle: 148.0, stops: &[(0x3a7ca1, 5.64), (0x58579a, 26.38), (0x58579a, 49.92), (0x3a7ca1, 73.12)] },
    GradientPreset { id: 18, name: "Neon Nights", light: false, angle: 180.0, stops: &[(0x01a89e, 0.0), (0x7d60ba, 50.0), (0xb43898, 100.0)] },
    GradientPreset { id: 20, name: "Strawberry Lemonade", light: false, angle: 161.0, stops: &[(0xaf1a6c, 18.79), (0xc26b20, 49.76), (0xe7a525, 80.72)] },
    GradientPreset { id: 21, name: "Aurora", light: false, angle: 239.0, stops: &[(0x062053, 10.39), (0x191fbb, 26.87), (0x13929a, 48.31), (0x218573, 64.98), (0x051a81, 92.5)] },
    GradientPreset { id: 19, name: "Sepia", light: false, angle: 69.0, stops: &[(0x857664, 14.14), (0x5b4421, 60.35)] },
    GradientPreset { id: 22, name: "Blurple Twilight", light: false, angle: 47.0, stops: &[(0x2c3fe7, 11.18), (0x261d83, 64.54)] },
    GradientPreset { id: 16, name: "Memory Lane", light: true, angle: 180.0, stops: &[(0x7289da, 4.0), (0x4e5d94, 96.0)] },
    GradientPreset { id: 23, name: "Hexagon", light: false, angle: 135.0, stops: &[(0x4645ff, 0.0), (0xaf01f3, 33.33), (0xff6698, 66.67), (0xf89a03, 100.0)] },
];

pub fn gradient_preset(id: u32) -> Option<&'static GradientPreset> {
    GRADIENT_PRESETS.iter().find(|p| p.id == id)
}

/// Hue (degrees), saturation and lightness of a colour (0–1).
pub(crate) fn hsl_of(c: Color32) -> (f32, f32, f32) {
    let (r, g, b) = (c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    (hue_of(c), s, l)
}

/// Relative luminance (chroma.js `luminance()`).
pub fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Hue (degrees) of a colour.
fn hue_of(c: Color32) -> f32 {
    let (r, g, b) = (c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d <= f32::EPSILON {
        return 0.0;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h * 60.0
}

/// The colour of a hue (degrees), saturation and lightness (0–1).
pub(crate) fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let a = s * l.min(1.0 - l);
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Color32::from_rgb(f(0.0), f(8.0), f(4.0))
}

/// "#0016ff" → colour.
pub fn parse_hex(s: &str) -> Option<Color32> {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).ok()?;
    Some(rgb(v))
}

/// A colour written as 0xRRGGBB.
pub const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The shadow under popouts, menus and dialogs: 8 px down, 24 px blur, 55 %
/// black.
pub const POPOUT_SHADOW: egui::epaint::Shadow = egui::epaint::Shadow { offset: egui::vec2(0.0, 8.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(140) };

/// Discord's brand colour (--brand-500): the accent of the built-in themes,
/// and the colour Discord's other brand shades were made for.
const BRAND: Color32 = rgb(0x5865f2);

/// A colour's straight channels (the inverse of [`rgba`]).
fn unmultiplied(c: Color32) -> [u8; 4] {
    let a = c.a();
    if a == 0 || a == 255 {
        return c.to_array();
    }
    let un = |v: u8| ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
    [un(c.r()), un(c.g()), un(c.b()), a]
}

/// `shade`, one of Discord's shades of [`BRAND`], carried over to `accent`:
/// each channel moves toward black (or white) by the share its counterpart
/// in [`BRAND`] moves to become `shade`. Counterparts are matched by
/// brightness, so a red accent gets a darker or lighter red rather than a
/// purple. [`BRAND`] itself gets `shade` back exactly.
fn brand_shade(accent: Color32, shade: Color32) -> Color32 {
    let [r, g, b, a] = unmultiplied(accent);
    let mine = [r, g, b];
    let (brand, shade) = (BRAND.to_array(), shade.to_array());
    let by_brightness = |c: [u8; 3]| {
        let mut i = [0, 1, 2];
        i.sort_by_key(|&k| c[k]);
        i
    };
    let mut out = [0u8; 3];
    for (i, j) in by_brightness(mine).into_iter().zip(by_brightness([brand[0], brand[1], brand[2]])) {
        let (c, from, to) = (mine[i] as u32, brand[j] as u32, shade[j] as u32);
        let v = if to <= from { (c * to + from / 2) / from } else { c + ((255 - c) * (to - from) + (255 - from) / 2) / (255 - from) };
        out[i] = v as u8;
    }
    rgba(out[0], out[1], out[2], a)
}

/// CSS `rgba()` blended the way a browser does it: premultiplied in sRGB
/// (gamma) space. egui's `from_rgba_unmultiplied` premultiplies in linear
/// space, which makes Discord's translucent overlays come out far too bright;
/// so does `Color32::from_white_alpha` (a button's 8 % white edge turned into
/// a white outline). Use this for every translucent colour.
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    let m = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(m(r), m(g), m(b), a)
}

/// Discord's translucent "mod" overlay: hsl(240 4% 60.784%) at `a`.
fn modc(a: f32) -> Color32 {
    rgba(151, 151, 159, (a * 255.0).round() as u8)
}

/// Discord's dark themes. Values are Discord's own design tokens (taken from
/// its web client CSS): "ash" = .theme-dark, "dark" = .theme-darker,
/// "onyx" = .theme-midnight.
pub const PRESETS: &[(&str, &str)] = &[("dark", "Dark"), ("ash", "Ash"), ("onyx", "Onyx")];

struct Tokens {
    lowest: u32,
    lower: u32,
    low: u32,
    surface_high: u32,
    surface_higher: u32,
    chat_input: u32,
    text_default: u32,
    text_muted: u32,
    text_strong: u32,
    channels: u32,
    interactive: u32,
    link: u32,
    mod_normal: f32,
    mod_strong: f32,
    notice_bg: u32,
    notice_text: u32,
    control_border: f32,
    critical_text: u32,
    brand_text: u32,
    /// --background-surface-highest, --border-normal's opacity,
    /// --icon-feedback-positive and the toasts' tint opacity.
    surface_highest: u32,
    border_normal: f32,
    positive_icon: u32,
    toast_tint: f32,
}

fn tokens(name: &str) -> Tokens {
    match name {
        // Discord's .theme-light (used by the light Nitro presets).
        "light" => Tokens {
            lowest: 0xf3f3f4, lower: 0xfbfbfb, low: 0xfbfbfb, surface_high: 0xffffff, surface_higher: 0xffffff,
            chat_input: 0xf7f7f8, text_default: 0x2e2e34, text_muted: 0x6d6f78, text_strong: 0x28282d,
            channels: 0x666872, interactive: 0x595a63, link: 0x006dd4, mod_normal: 0.16, mod_strong: 0.24, notice_bg: 0xc8ffd8, notice_text: 0x00461f,
            control_border: 0.2, critical_text: 0xb92733, brand_text: 0x525fe0,
            surface_highest: 0xffffff, border_normal: 0.4, positive_icon: 0x01713a, toast_tint: 0.12,
        },
        "ash" => Tokens {
            lowest: 0x2c2d32, lower: 0x323339, low: 0x36373e, surface_high: 0x393a41, surface_higher: 0x3c3d45,
            chat_input: 0x393a41, text_default: 0xf3f3f4, text_muted: 0xabacb2, text_strong: 0xffffff,
            channels: 0x999aa1, interactive: 0xc5c6ca, link: 0x76aff6, mod_normal: 0.16, mod_strong: 0.2, notice_bg: 0x00431e, notice_text: 0xc1fcd1,
            control_border: 0.04, critical_text: 0xffa09b, brand_text: 0x94a8ff,
            surface_highest: 0x3f4048, border_normal: 0.2, positive_icon: 0x7ecb94, toast_tint: 0.2,
        },
        "onyx" => Tokens {
            lowest: 0x000000, lower: 0x000000, low: 0x000000, surface_high: 0x0a0a0c, surface_higher: 0x121214,
            chat_input: 0x101013, text_default: 0xd4d5d8, text_muted: 0x81828a, text_strong: 0xdcdcdf,
            channels: 0x7a7b83, interactive: 0x96979e, link: 0x2781e7, mod_normal: 0.2, mod_strong: 0.24, notice_bg: 0x001002, notice_text: 0x7ecb94,
            control_border: 0.16, critical_text: 0xeb5f5e, brand_text: 0x6374f4,
            surface_highest: 0x17181b, border_normal: 0.24, positive_icon: 0x41a063, toast_tint: 0.12,
        },
        _ => Tokens {
            lowest: 0x121214, lower: 0x1a1a1e, low: 0x202024, surface_high: 0x242429, surface_higher: 0x28282d,
            chat_input: 0x222327, text_default: 0xefeff1, text_muted: 0x96979e, text_strong: 0xfbfbfb,
            channels: 0x81828a, interactive: 0xabacb2, link: 0x4d96ee, mod_normal: 0.16, mod_strong: 0.2, notice_bg: 0x002b0e, notice_text: 0x99e0ad,
            control_border: 0.04, critical_text: 0xf87e7a, brand_text: 0x798df9,
            surface_highest: 0x2c2d32, border_normal: 0.2, positive_icon: 0x5eb479, toast_tint: 0.12,
        },
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::preset("dark")
    }
}

impl Theme {
    pub fn preset(name: &str) -> Self {
        let k = tokens(name);
        Self {
            bg_primary: rgb(k.lower),
            bg_secondary: rgb(k.lowest),
            bg_secondary_alt: rgb(k.low),
            bg_tertiary: rgb(k.lowest),
            bg_floating: rgb(k.surface_higher),
            bg_hover: modc(0.12),
            bg_selected: modc(k.mod_normal),
            bg_message_hover: modc(0.06),
            bg_mentioned: rgba(240, 177, 50, 26),
            input_bg: rgb(k.chat_input),
            text_normal: rgb(k.text_default),
            text_muted: rgb(k.text_muted),
            header_primary: rgb(k.text_strong),
            header_secondary: rgb(k.interactive),
            interactive_normal: rgb(k.interactive),
            interactive_hover: rgb(k.text_strong),
            interactive_active: rgb(k.text_strong),
            interactive_muted: modc(k.mod_strong + 0.15),
            text_link: rgb(k.link),
            accent: BRAND,
            danger: rgb(0xf23f43),
            channel_default: rgb(k.channels),
            border_subtle: modc(0.12),
            surface_high: rgb(k.surface_high),
            notice_positive: (rgb(k.notice_bg), rgb(k.notice_text)),
            call_bg: Color32::BLACK,
            gradient: None,
            text_mix: None,
            overlays: Overlays::default(),
            light: name == "light",
            glass: false,
            glass_clear: crate::ui::ui_theme::TRANSPARENCY / 100.0,
            theme_glass: None,
            bg_message: Color32::TRANSPARENT,
            card: None,
            syntax: Syntax::for_theme(name),
            controls: Controls { hover: modc(k.mod_normal), active: modc(k.mod_strong), border: modc(k.control_border), critical_text: rgb(k.critical_text), brand_text: rgb(k.brand_text) },
            toast: ToastColors {
                surface: rgb(k.surface_highest),
                border: modc(k.border_normal),
                positive: rgb(k.positive_icon),
                critical: rgb(k.critical_text),
                // (--opacity-green-* / --opacity-red-*, --green-new-42 / --red-new-42.)
                positive_tint: rgb(0x008545),
                critical_tint: rgb(0xd22d39),
                tint_alpha: k.toast_tint,
                positive_border: rgb(0x34995b),
                critical_border: rgb(0xe24d50),
                // (--green-360, --green-400 in Light.)
                status_positive: rgb(if name == "light" { 0x24934e } else { 0x23a55a }),
                shadow: if name == "light" {
                    egui::epaint::Shadow { offset: egui::vec2(0.0, 12.0), blur: 36.0, spread: 0.0, color: Color32::from_black_alpha(31) }
                } else {
                    egui::epaint::Shadow { offset: egui::vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(61) }
                },
            },
        }
    }

    /// The banner of a server with neither a colour nor an icon
    /// (--guild-profile-banner-background-default).
    pub fn server_banner(&self) -> Color32 {
        if self.light { rgb(0x70717a) } else { self.bg_tertiary.to_opaque() }
    }

    /// Discord's scrollbar thumb (--scrollbar-auto-thumb: hsl(234 4.7% 42%),
    /// mixed toward a client theme's base like the surfaces are).
    pub fn scrollbar_thumb(&self) -> Color32 {
        let thumb = rgb(0x66676f);
        match self.gradient {
            Some(_) => thumb.lerp_to_gamma(self.bg_tertiary, 0.4),
            None => thumb,
        }
    }

    /// Whether surfaces are laid over something drawn behind them: a client
    /// theme's gradient, or the see-through window.
    pub fn layered(&self) -> bool {
        self.gradient.is_some() || self.glass
    }

    /// One of Discord's shades of its brand colour (`discord`: the value
    /// Discord uses with #5865F2) in this theme's accent. The default accent
    /// gets `discord` back exactly.
    pub fn brand_shade(&self, discord: Color32) -> Color32 {
        brand_shade(self.accent, discord)
    }

    /// A brand button while hovered (Discord's --brand-560).
    pub fn accent_hover(&self) -> Color32 {
        self.brand_shade(rgb(0x4752c4))
    }

    /// Discord's solid brand buttons in its newer screens (--control-brand-*):
    /// at rest, hovered and pressed.
    pub fn accent_fills(&self) -> [Color32; 3] {
        [self.accent, self.brand_shade(rgb(0x4452bb)), self.brand_shade(rgb(0x3a48a3))]
    }

    /// The lighter brand of selection and focus edges (--brand-400).
    pub fn accent_light(&self) -> Color32 {
        self.brand_shade(rgb(0x7487f8))
    }

    /// Brand-coloured text (--brand-360).
    pub fn accent_text(&self) -> Color32 {
        self.brand_shade(rgb(0x949cf7))
    }

    /// The accent at alpha `a`, blended like CSS `rgba()` (Discord's tinted
    /// brand fills).
    pub fn accent_alpha(&self, a: u8) -> Color32 {
        let [r, g, b, own] = unmultiplied(self.accent);
        rgba(r, g, b, ((a as u16 * own as u16 + 127) / 255) as u8)
    }

    /// A whole page's / panel's background: the colour, or nothing under a
    /// client theme (the gradient behind shows through, as in Discord) or
    /// the see-through window.
    pub fn page(&self, c: Color32) -> Color32 {
        if self.layered() {
            Color32::TRANSPARENT
        } else {
            c
        }
    }

    /// Every surface mixed toward `base` and text toward `text`, like
    /// Discord's `color-mix(in oklab, token 100%, base N%)` (normalised N/(100+N)).
    fn mixed(mut self, base: Color32, text: Color32, base_mix: f32, text_mix: f32) -> Self {
        let surf = |c: Color32| c.lerp_to_gamma(base, base_mix / (100.0 + base_mix));
        let txt = |c: Color32| c.lerp_to_gamma(text, text_mix / (100.0 + text_mix));
        self.bg_primary = surf(self.bg_primary);
        self.bg_secondary = surf(self.bg_secondary);
        self.bg_secondary_alt = surf(self.bg_secondary_alt);
        self.bg_tertiary = surf(self.bg_tertiary);
        self.bg_floating = surf(self.bg_floating);
        self.input_bg = surf(self.input_bg);
        self.surface_high = surf(self.surface_high);
        self.toast.surface = surf(self.toast.surface);
        self.toast.positive = txt(self.toast.positive);
        self.toast.critical = txt(self.toast.critical);
        self.text_normal = txt(self.text_normal);
        self.text_muted = txt(self.text_muted);
        self.header_primary = txt(self.header_primary);
        self.header_secondary = txt(self.header_secondary);
        self.interactive_normal = txt(self.interactive_normal);
        self.channel_default = txt(self.channel_default);
        self.text_mix = Some((text, text_mix / (100.0 + text_mix)));
        self
    }

    /// A text or icon colour of Discord's (a status green, a warning yellow)
    /// tinted the way a client theme tints its text.
    pub fn tint_text(&self, c: Color32) -> Color32 {
        match self.text_mix {
            Some((to, k)) => c.lerp_to_gamma(to, k),
            None => c,
        }
    }

    /// Accessibility → Saturation: the interface's colours pulled toward
    /// grey (`amount` 1 = as they are, 0 = no colour). Pictures, role colours
    /// and other people's content are left alone, as in Discord.
    pub fn saturated(mut self, amount: f32) -> Self {
        let f = |c: &mut Color32| *c = desaturate(*c, amount);
        for c in [
            &mut self.bg_primary,
            &mut self.bg_secondary,
            &mut self.bg_secondary_alt,
            &mut self.bg_tertiary,
            &mut self.bg_floating,
            &mut self.bg_hover,
            &mut self.bg_selected,
            &mut self.bg_message_hover,
            &mut self.bg_mentioned,
            &mut self.input_bg,
            &mut self.text_normal,
            &mut self.text_muted,
            &mut self.header_primary,
            &mut self.header_secondary,
            &mut self.interactive_normal,
            &mut self.interactive_hover,
            &mut self.interactive_active,
            &mut self.interactive_muted,
            &mut self.text_link,
            &mut self.accent,
            &mut self.danger,
            &mut self.channel_default,
            &mut self.border_subtle,
            &mut self.surface_high,
            &mut self.bg_message,
            &mut self.toast.surface,
            &mut self.toast.positive,
            &mut self.toast.critical,
            &mut self.toast.positive_tint,
            &mut self.toast.critical_tint,
            &mut self.toast.positive_border,
            &mut self.toast.critical_border,
            &mut self.toast.status_positive,
        ] {
            f(c);
        }
        if let Some(c) = &mut self.card {
            f(c);
        }
        if let Some(g) = &mut self.theme_glass {
            for c in [&mut g.frame, &mut g.sidebar, &mut g.chat, &mut g.panel, &mut g.input] {
                let [r, gr, b, a] = *c;
                *c = desaturate(Color32::from_rgba_unmultiplied(r, gr, b, a), amount).to_srgba_unmultiplied();
            }
        }
        self
    }

    /// Accessibility → High Contrast: text and icons at full strength, and
    /// borders you can see.
    pub fn high_contrast(mut self) -> Self {
        let (strong, soft, border) = if self.light {
            (Color32::BLACK, Color32::from_rgb(38, 40, 46), rgba(0, 0, 0, 120))
        } else {
            (Color32::WHITE, Color32::from_rgb(226, 228, 232), rgba(255, 255, 255, 110))
        };
        self.text_normal = strong;
        self.header_primary = strong;
        self.interactive_hover = strong;
        self.interactive_active = strong;
        self.text_muted = soft;
        self.header_secondary = soft;
        self.interactive_normal = soft;
        self.channel_default = soft;
        self.border_subtle = border;
        self
    }

    /// For a window with anything behind it (Appearance → Window
    /// Transparency): the dimmer text moves toward the brightest, the more
    /// the more see-through the panels are.
    pub fn over_anything(mut self) -> Self {
        let (strong, k) = (self.header_primary, 0.25 + self.glass_clear * 0.5);
        for c in [&mut self.text_muted, &mut self.header_secondary, &mut self.interactive_normal, &mut self.interactive_muted, &mut self.channel_default] {
            *c = c.lerp_to_gamma(strong, k);
        }
        self
    }

    /// Your own Nitro client theme (Discord's custom gradient): its colours
    /// spread evenly at `angle`, surfaces mixed toward its darkest colour at
    /// 5 % lightness (60 + 0.4 × (100 − base mix) %), text 30 % toward it
    /// nearly white. Discord's `custom-client-theme` maths.
    pub fn with_client_theme(self, colors: &[Color32], angle: f32, base_mix: f32) -> Self {
        if colors.is_empty() {
            return self;
        }
        let darkest = *colors.iter().min_by(|a, b| luminance(**a).total_cmp(&luminance(**b))).unwrap_or(&colors[0]);
        let lightest = *colors.iter().max_by(|a, b| luminance(**a).total_cmp(&luminance(**b))).unwrap_or(&colors[0]);
        self.client_theme_toward(colors, darkest, lightest, angle, base_mix)
    }

    /// The RGB colour choice (`rgb.rs`): a client theme whose colours go
    /// round the wheel, its surfaces and text tinted by `lead` (the accent
    /// of the moment). The darkest of turning colours would hand the tint
    /// from one hue to another in a jump.
    pub fn with_turning_theme(self, colors: &[Color32], lead: Color32, angle: f32, base_mix: f32) -> Self {
        if colors.is_empty() {
            return self;
        }
        self.client_theme_toward(colors, lead, lead, angle, base_mix)
    }

    fn client_theme_toward(self, colors: &[Color32], darkest: Color32, lightest: Color32, angle: f32, base_mix: f32) -> Self {
        let h = 100.0 - base_mix;
        let light = self.light;
        let mut t = if light {
            let (lh, _, _) = hsl_of(lightest);
            let (_, ls, _) = hsl_of(lightest);
            self.mixed(hsl(lh, 1.0, 0.9), hsl(lh, ls, 0.05 * h / 100.0), 30.0 - 0.2 * base_mix, 40.0)
        } else {
            let (dh, ds, _) = hsl_of(darkest);
            self.mixed(hsl(dh, 1.0, 0.05), hsl(dh, ds, (100.0 - 0.1 * h) / 100.0), 60.0 + 0.4 * h, 30.0)
        };
        t.gradient = Some(Gradient::even(colors, angle));
        t.overlays = Overlays::custom(base_mix, light);
        t
    }

    /// One of Discord's Nitro presets: its gradient, surfaces 50 % toward the
    /// darker end colour (5 % lightness; the lighter one at 90 % in a light
    /// preset), text 38 % toward the other end, very light (dark) and a
    /// little softer for blues. Discord's preset maths.
    pub fn with_preset(self, p: &GradientPreset) -> Self {
        let first = rgb(p.stops.first().map_or(0, |s| s.0));
        let last = rgb(p.stops.last().map_or(0, |s| s.0));
        let (lighter, mut darker) = if luminance(first) > luminance(last) { (first, last) } else { (last, first) };
        // (Discord: a darker end with hue 0 — grey, black or pure red — gives
        // way to the lighter one.)
        if hue_of(darker) == 0.0 {
            darker = lighter;
        }
        let light = self.light;
        let text_src = if light { darker } else { lighter };
        let th = hue_of(text_src);
        let blue = (200.0..=300.0).contains(&th);
        let text = hsl(th, 1.0, if light { if blue { 0.25 } else { 0.15 } } else if blue { 0.8 } else { 0.95 });
        let base = if light { hsl(hue_of(lighter), 1.0, 0.9) } else { hsl(hue_of(darker), 1.0, 0.05) };
        let mut t = self.mixed(base, text, 50.0, 38.0);
        t.gradient = Some(p.gradient());
        t.overlays = Overlays::preset(light);
        t
    }

    /// `base` preset with every slot the translated palette provides replaced.
    pub fn from_palette(base: &str, p: &Palette) -> Self {
        let mut t = Self::preset(base);
        let get = |slot: &str| p.get(slot).map(|[r, g, b, a]| rgba(r, g, b, a));
        // Surfaces are solid: with nothing see-through behind the window (see
        // `with_theme_glass`), a see-through one shows the base's own colour
        // under it, as Discord shows its own under a theme that clears it.
        macro_rules! set {
            (solid: $($f:ident),*) => { $( if let Some(c) = p.get(stringify!($f)) { t.$f = laid_over(t.$f, c); } )* };
            ($($f:ident),*) => { $( if let Some(c) = get(stringify!($f)) { t.$f = c; } )* };
        }
        set!(solid: bg_primary, bg_secondary, bg_secondary_alt, bg_tertiary, bg_floating, input_bg);
        set!(
            bg_hover, bg_selected, bg_message_hover, bg_mentioned, text_normal, text_muted,
            header_primary, header_secondary, interactive_normal, interactive_hover,
            interactive_active, interactive_muted, text_link, accent, danger, bg_message,
            channel_default, border_subtle
        );
        if let Some(c) = card_surface(p) {
            t.surface_high = laid_over(t.surface_high, c);
        }
        t.card = get("bg_card");
        t
    }

    /// A see-through CSS theme over its wallpaper, whose average colour is
    /// `under` (or over the see-through window, `under` the backdrop's plain
    /// colour): the panels keep the theme's alpha (see [`ThemeGlass`]), and
    /// the solid colours (menus, popouts, settings) become what each surface
    /// looks like over that average.
    pub fn with_theme_glass(mut self, p: &Palette, under: [u8; 3]) -> Self {
        // (A surface the theme leaves alone keeps the base's solid colour.)
        let slot = |s: &str, own: Color32| p.get(s).unwrap_or(own.to_array());
        let panel = slot("bg_secondary_alt", self.bg_secondary_alt);
        let g = ThemeGlass {
            frame: slot("bg_tertiary", self.bg_tertiary),
            sidebar: slot("bg_secondary", self.bg_secondary),
            chat: slot("bg_primary", self.bg_primary),
            panel,
            input: p.get("input_bg").unwrap_or(panel),
        };
        let picture = Color32::from_rgb(under[0], under[1], under[2]);
        self.bg_tertiary = laid_over(picture, g.frame);
        self.bg_secondary = laid_over(picture, g.sidebar);
        self.bg_primary = laid_over(picture, g.chat);
        // (The user panel lies on the channel list, the message box on the chat.)
        self.bg_secondary_alt = laid_over(self.bg_secondary, g.panel);
        self.input_bg = laid_over(self.bg_primary, g.input);
        if let Some(c) = p.get("bg_floating") {
            self.bg_floating = laid_over(self.bg_primary, c);
        }
        if let Some(c) = card_surface(p) {
            self.surface_high = laid_over(self.bg_primary, c);
        }
        self.theme_glass = Some(g);
        self
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = if self.light { Visuals::light() } else { Visuals::dark() };
        v.override_text_color = Some(self.text_normal);
        v.panel_fill = self.bg_primary;
        // Popups (tooltips, drop-downs) as Discord draws its tooltips (read
        // 2026-11-22): surface-high, a 1 px border-subtle, 8 px corners,
        // 8 x 12 px padding and a 0 12 24 rgba(0,0,0,.24) shadow.
        v.window_fill = self.surface_high;
        v.window_stroke = Stroke::new(1.0_f32, self.border_subtle);
        // (Softer under a pill UI theme, like the rest of its shapes.)
        let corner = if crate::ui::ui_theme::current().pills() { 12.0 } else { 8.0 };
        v.window_rounding = Rounding::same(corner);
        v.menu_rounding = Rounding::same(corner);
        v.popup_shadow = egui::epaint::Shadow { offset: egui::vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(61) };
        v.extreme_bg_color = self.bg_tertiary;
        v.faint_bg_color = self.bg_secondary_alt;
        v.code_bg_color = self.bg_secondary_alt;
        v.hyperlink_color = self.text_link;
        accent_visuals(&mut v, self.accent);
        v.selection.stroke = Stroke::new(1.0_f32,self.header_primary);

        v.widgets.noninteractive.bg_fill = self.bg_secondary;
        v.widgets.noninteractive.weak_bg_fill = self.bg_secondary;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32,self.text_normal);

        v.widgets.inactive.bg_fill = self.input_bg;
        v.widgets.inactive.weak_bg_fill = self.input_bg;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32,self.interactive_normal);

        v.widgets.hovered.bg_fill = self.bg_selected;
        v.widgets.hovered.weak_bg_fill = self.bg_selected;
        v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32,self.interactive_hover);
        v.widgets.hovered.bg_stroke = Stroke::NONE;

        v.widgets.active.fg_stroke = Stroke::new(1.5_f32,self.header_primary);

        v.widgets.open.weak_bg_fill = self.bg_secondary_alt;
        // No spinner over pictures while they load (avatars, emoji, attachments): Discord
        // shows a blurred preview or nothing, never a circle.
        v.image_loading_spinners = false;
        ctx.set_visuals(v);
        ctx.style_mut(|s| {
            s.spacing.menu_margin = egui::Margin::symmetric(12.0, 8.0);
            s.spacing.scroll = crate::ui::scroll::thin_bar();
        });
        // For widgets drawn without a theme at hand (the dropdowns' rows).
        ctx.data_mut(|d| d.insert_temp(crate::ui::select::theme_id(), self.clone()));
    }

    /// Only the accent's share of [`Theme::apply`], for an accent that
    /// changes by itself (the RGB colour choice): the rest stays as it is.
    pub fn apply_accent(&self, ctx: &egui::Context) {
        ctx.style_mut(|s| accent_visuals(&mut s.visuals, self.accent));
        ctx.data_mut(|d| d.get_temp_mut_or_insert_with(crate::ui::select::theme_id(), || self.clone()).accent = self.accent);
    }
}

/// `c` pulled toward grey for Accessibility → Saturation (`amount` 1 = as it
/// is, 0 = grey).
pub fn desaturate(c: Color32, amount: f32) -> Color32 {
    let k = amount.clamp(0.0, 1.0);
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let grey = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
    let mix = |v: u8| (grey + (v as f32 - grey) * k).round() as u8;
    Color32::from_rgba_unmultiplied(mix(r), mix(g), mix(b), a)
}

/// The accent's share of egui's visuals (selected text, pressed widgets).
fn accent_visuals(v: &mut Visuals, accent: Color32) {
    v.selection.bg_fill = accent.gamma_multiply(0.7);
    v.widgets.active.bg_fill = accent;
    v.widgets.active.weak_bg_fill = accent;
}

/// Which face of a font file: a collection (.ttc) holds several.
#[derive(Clone, Copy)]
enum Pick<'a> {
    At(u32),
    /// The one of this family, or the first.
    Named(&'a str),
    /// The regular, upright one, wherever it stands, or the first.
    Regular,
}

/// A font file on this computer, if egui can draw it (see [`drawable`]).
fn font_file(path: impl AsRef<std::path::Path>, pick: Pick) -> Option<FontData> {
    let bytes = map_font(path.as_ref())?;
    let index = match pick {
        Pick::At(index) => index,
        Pick::Named(family) => face_named(bytes, family).unwrap_or(0),
        Pick::Regular => regular_face(bytes).unwrap_or(0),
    };
    drawable(bytes, index).then(|| FontData { index, ..FontData::from_static(bytes) })
}

/// A font file's bytes, memory-mapped: the ~20 MB of fonts (Yu Gothic alone
/// is 11 MB) then live in file-backed pages that are only read in when a
/// glyph needs them, instead of being copied into the heap. Each file is
/// mapped once per run and kept (egui holds the bytes while it uses them;
/// fonts are installed again when a theme's font changes).
fn map_font(path: &std::path::Path) -> Option<&'static [u8]> {
    static MAPPED: std::sync::Mutex<Vec<(std::path::PathBuf, &'static [u8])>> = std::sync::Mutex::new(Vec::new());
    let mut mapped = MAPPED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, bytes)) = mapped.iter().find(|(p, _)| p == path) {
        return Some(bytes);
    }
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: Windows' own font files aren't modified while they're in use;
    // the mapping is never unmapped (egui keeps the bytes for the whole run).
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let bytes: &'static [u8] = Box::leak(Box::new(map));
    mapped.push((path.to_path_buf(), bytes));
    Some(bytes)
}

/// Whether egui can draw a face of a font file: it panics on one it can't
/// read or without a height, and one with colour pictures alone (Noto Color
/// Emoji) has no outlines, so nothing would be drawn where a box at least
/// shows something is there.
fn drawable(data: &[u8], index: u32) -> bool {
    crate::system_fonts::face_count(data) > 0 && ttf_parser::Face::parse(data, index).is_ok_and(|face| {
        let outlines = [b"glyf", b"CFF ", b"CFF2"].iter().any(|tag| face.raw_face().table(ttf_parser::Tag::from_bytes(tag)).is_some());
        outlines && face.ascender() > face.descender()
    })
}

/// The faces in a font file.
fn faces_in(data: &[u8]) -> impl Iterator<Item = (u32, ttf_parser::Face<'_>)> {
    (0..crate::system_fonts::face_count(data)).filter_map(|index| Some((index, ttf_parser::Face::parse(data, index).ok()?)))
}

/// The face of a font collection whose family (name ID 1 or 16) is `family`.
fn face_named(data: &[u8], family: &str) -> Option<u32> {
    let is_it = |face: &ttf_parser::Face| {
        face.names().into_iter().any(|name| {
            matches!(name.name_id, ttf_parser::name_id::FAMILY | ttf_parser::name_id::TYPOGRAPHIC_FAMILY) && name.to_string().is_some_and(|n| n == family)
        })
    };
    faces_in(data).find(|(_, face)| is_it(face)).map(|(index, _)| index)
}

/// The regular, upright face of a font collection (`None`: none calls itself that).
fn regular_face(data: &[u8]) -> Option<u32> {
    faces_in(data).find(|(_, face)| face.weight() == ttf_parser::Weight::Normal && !face.is_italic()).map(|(index, _)| index)
}

/// The font a theme or QuickCSS names (`font-family`, `--font-primary`,
/// `--font-code`, #45), found among the PC's fonts off the UI thread.
#[derive(Default)]
struct ThemeFont {
    /// What the theme asks for.
    asked: rencord::theme::Fonts,
    /// Bumped with each new request; an older lookup's answer is dropped.
    generation: u64,
    text: Option<crate::system_fonts::Family>,
    code: Option<crate::system_fonts::Family>,
    /// For the theme settings.
    status: Option<String>,
}

static THEME_FONT: std::sync::Mutex<Option<ThemeFont>> = std::sync::Mutex::new(None);

fn theme_font() -> std::sync::MutexGuard<'static, Option<ThemeFont>> {
    THEME_FONT.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Use the fonts the current theme names, or RustCord's own when it names
/// none. Looking them up reads the PC's font files, so it runs on its own
/// thread; RustCord's fonts are installed again once they're found.
pub fn use_theme_fonts(ctx: &egui::Context, asked: &rencord::theme::Fonts) {
    let mut guard = theme_font();
    let state = guard.get_or_insert_with(ThemeFont::default);
    if state.asked == *asked {
        return;
    }
    state.asked = asked.clone();
    state.generation += 1;
    let had_font = state.text.is_some() || state.code.is_some();
    (state.text, state.code) = (None, None);
    if asked.text.is_empty() && asked.code.is_empty() {
        state.status = None;
        if had_font {
            install_font_definitions(ctx, state);
        }
        return;
    }
    state.status = Some(format!("Looking for {}…", asked.text.first().or(asked.code.first()).map_or("", String::as_str)));
    let (generation, asked, ctx) = (state.generation, asked.clone(), ctx.clone());
    drop(guard);
    let spawned = std::thread::Builder::new().name("theme-font".into()).spawn(move || {
        use crate::system_fonts::{Found, Lookup, Use};
        let started = std::time::Instant::now();
        let mut fonts = Lookup::new();
        let (text, code) = (fonts.find(&asked.text, Use::Text), fonts.find(&asked.code, Use::Code));
        let mut guard = theme_font();
        let Some(state) = guard.as_mut().filter(|s| s.generation == generation) else { return };
        let mut notes = Vec::new();
        for (found, asked, role) in [(&text, &asked.text, "Font"), (&code, &asked.code, "Code font")] {
            match found {
                Found::Family(f) => notes.push(format!("{role}: {}", f.name)),
                Found::Missing if asked.len() == 1 => notes.push(format!("{role}: {} isn't installed on this PC, so RustCord's is used", asked[0])),
                Found::Missing => notes.push(format!("{role}: none of {} is installed on this PC, so RustCord's is used", asked.join(", "))),
                Found::Default if asked.is_empty() => {}
                Found::Default => notes.push(format!("{role}: RustCord's")),
            }
        }
        log::info!("theme: {} ({} ms)", notes.join("; "), started.elapsed().as_millis());
        state.status = Some(notes.join("\n"));
        let family = |f: Found| if let Found::Family(f) = f { Some(f) } else { None };
        (state.text, state.code) = (family(text), family(code));
        if state.text.is_some() || state.code.is_some() || had_font {
            install_font_definitions(&ctx, state);
        }
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        log::warn!("theme: couldn't look for the theme's font: {e}");
    }
}

/// What the theme's font lookup found, for the theme settings.
pub fn theme_font_status() -> Option<String> {
    theme_font().as_ref().and_then(|s| s.status.clone())
}

/// Windows' font folder, `%SystemRoot%\Fonts` (Windows needn't be on C:).
fn windows_fonts() -> std::path::PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| "C:\\Windows".into(), std::path::PathBuf::from).join("Fonts")
}

/// RustCord's built-in font, Hanken Grotesk (OFL, sized to take gg sans'
/// room: fonts/hanken-grotesk/build.py): regular, medium, semibold, bold,
/// italic and bold italic, in the order of `discord_fonts::GG_SANS`.
pub static HANKEN_GROTESK: [&[u8]; 6] = [
    include_bytes!("../fonts/hanken-grotesk/HankenGrotesk-Regular.ttf"),
    include_bytes!("../fonts/hanken-grotesk/HankenGrotesk-Medium.ttf"),
    include_bytes!("../fonts/hanken-grotesk/HankenGrotesk-SemiBold.ttf"),
    include_bytes!("../fonts/hanken-grotesk/HankenGrotesk-Bold.ttf"),
    include_bytes!("../fonts/hanken-grotesk/HankenGrotesk-Italic.ttf"),
    include_bytes!("../fonts/hanken-grotesk/HankenGrotesk-BoldItalic.ttf"),
];

/// A font of Discord's that was downloaded before (see `discord_fonts`).
fn discord_font(font: &crate::discord_fonts::DiscordFont) -> Option<FontData> {
    font_file(font.path()?, Pick::At(0))
}

/// The interface font's six faces, in the order of `HANKEN_GROTESK`: gg sans
/// once all of it is here, never a mix of the two.
fn interface_faces() -> [FontData; 6] {
    let gg_sans: Option<Vec<FontData>> = crate::discord_fonts::GG_SANS.iter().map(discord_font).collect();
    match gg_sans.and_then(|faces| faces.try_into().ok()) {
        Some(faces) => {
            log::info!("fonts: using gg sans");
            faces
        }
        None => {
            log::info!("fonts: using the built-in Hanken Grotesk");
            HANKEN_GROTESK.map(FontData::from_static)
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/dns_fonts.rs"));

/// Pricedown's font id: Discord's own file, so not among `DNS_FONTS`.
const PRICEDOWN_ID: u32 = 17;

/// The egui family for a Discord display-name font id, if RustCord has it.
pub fn dns_family(font_id: u32) -> Option<FontFamily> {
    let known = font_id == PRICEDOWN_ID || DNS_FONTS.iter().any(|(id, _)| *id == font_id);
    known.then(|| FontFamily::Name(format!("dns-{font_id}").into()))
}

/// Discord's letter spacing for each display-name font, in em.
pub fn dns_letter_spacing(font_id: u32) -> f32 {
    match font_id {
        3 => 0.04,
        6 | 10 => 0.01,
        7 | 8 => 0.02,
        12 | 14 => 0.03,
        _ => 0.0,
    }
}

/// Antialias text the way Windows is set to, as Discord's own app (Chromium)
/// does: with ClearType on, glyphs are drawn per LCD subpixel in the screen's
/// colour order, which makes them crisper than grayscale antialiasing.
/// `RUSTCORD_TEXT_AA=gray|rgb|bgr` overrides the setting.
fn use_system_text_antialiasing() {
    let from_env = match std::env::var("RUSTCORD_TEXT_AA").ok().as_deref() {
        Some("gray") => Some(0),
        Some("rgb") => Some(1),
        Some("bgr") => Some(2),
        _ => None,
    };
    let mode = from_env.unwrap_or_else(system_text_antialiasing);
    log::info!("fonts: {} antialiasing", ["grayscale", "LCD (RGB)", "LCD (BGR)"][mode as usize]);
    SYSTEM_TEXT_LCD.store(mode, Ordering::Relaxed);
    eframe::egui_glow::painter::TEXT_LCD.store(mode, Ordering::Relaxed);
}

/// The antialiasing Windows asks for (see `use_system_text_antialiasing`).
static SYSTEM_TEXT_LCD: AtomicU8 = AtomicU8::new(0);

/// Over the see-through window text is antialiased in grayscale: ClearType
/// blends each subpixel with the colour already under it, which there is
/// only part of what ends up on screen.
pub fn set_see_through_text(on: bool) {
    let mode = if on { 0 } else { SYSTEM_TEXT_LCD.load(Ordering::Relaxed) };
    eframe::egui_glow::painter::TEXT_LCD.store(mode, Ordering::Relaxed);
}

/// A soft outline round text, dark round light text and light round dark
/// text, so it reads over whatever shows through the window. `clear`: how
/// see-through the panels are (0: no outline). Coloured text (names, links)
/// is outlined as the theme's other text is.
pub fn outline_text(clear: f32, light_theme: bool) {
    use eframe::egui::epaint::tessellator::{TEXT_OUTLINE, TEXT_OUTLINE_LIGHT_FROM};
    TEXT_OUTLINE.store((clear.clamp(0.0, 1.0) * 90.0).round() as u8, Ordering::Relaxed);
    TEXT_OUTLINE_LIGHT_FROM.store(if light_theme { 85 } else { 15 }, Ordering::Relaxed);
}

/// 0: grayscale, 1: ClearType on an RGB screen, 2: on a BGR screen.
#[cfg(windows)]
fn system_text_antialiasing() -> u8 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, FE_FONTSMOOTHINGCLEARTYPE, FE_FONTSMOOTHINGORIENTATIONBGR, SPI_GETFONTSMOOTHING,
        SPI_GETFONTSMOOTHINGORIENTATION, SPI_GETFONTSMOOTHINGTYPE,
    };
    let get = |what| {
        let mut value: u32 = 0;
        // SAFETY: each of these settings writes one 32-bit value to the pointer.
        let ok = unsafe { SystemParametersInfoW(what, 0, (&mut value as *mut u32).cast(), 0) };
        (ok != 0).then_some(value)
    };
    if get(SPI_GETFONTSMOOTHING) == Some(0) || get(SPI_GETFONTSMOOTHINGTYPE) != Some(FE_FONTSMOOTHINGCLEARTYPE) {
        return 0;
    }
    if get(SPI_GETFONTSMOOTHINGORIENTATION) == Some(FE_FONTSMOOTHINGORIENTATIONBGR) {
        2
    } else {
        1
    }
}

#[cfg(not(windows))]
fn system_text_antialiasing() -> u8 {
    0
}

/// Scroll as far per mouse-wheel notch as Chromium, and so Discord, does.
/// egui's own 40 points felt stiff next to it (#51).
pub fn use_system_scroll_speed(ctx: &egui::Context) {
    let per_notch = wheel_points_per_notch();
    log::info!("scrolling: {per_notch:.0} px per wheel notch");
    ctx.options_mut(|o| o.line_scroll_speed = per_notch);
}

/// Windows: the "lines to scroll" mouse setting × 100/3 px (100 px with the
/// default 3 lines), as Chromium's wheel events count it.
#[cfg(windows)]
fn wheel_points_per_notch() -> f32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWHEELSCROLLLINES};
    // "One screen at a time" (WHEEL_PAGESCROLL, UINT_MAX): the default is used then.
    const WHEEL_PAGESCROLL: u32 = u32::MAX;
    let mut lines: u32 = 0;
    // SAFETY: SPI_GETWHEELSCROLLLINES writes one 32-bit value to the pointer.
    let ok = unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&mut lines as *mut u32).cast(), 0) };
    if ok == 0 || lines == 0 || lines == WHEEL_PAGESCROLL {
        lines = 3;
    }
    lines.min(100) as f32 * 100.0 / 3.0
}

/// Linux: Chromium's fixed 53 px per notch (touchpads send exact distances).
#[cfg(all(unix, not(target_os = "macos")))]
fn wheel_points_per_notch() -> f32 {
    53.0
}

/// macOS: Chromium's 40 px per notch of a mouse without precise scrolling.
#[cfg(target_os = "macos")]
fn wheel_points_per_notch() -> f32 {
    40.0
}

/// Prefer the system UI font where available, and add symbol/emoji
/// fallbacks so more of Discord's text renders.
pub fn install_fonts(ctx: &egui::Context) {
    use_system_text_antialiasing();
    let mut guard = theme_font();
    install_font_definitions(ctx, guard.get_or_insert_with(ThemeFont::default));
}

/// Installs RustCord's fonts again, for the ones of Discord's that just arrived.
pub fn reinstall_fonts(ctx: &egui::Context) {
    let mut guard = theme_font();
    install_font_definitions(ctx, guard.get_or_insert_with(ThemeFont::default));
    ctx.request_repaint();
}

/// Installs RustCord's fonts again when the interface language wants other
/// CJK fonts (see [`Cjk`]) than the installed ones were made for: Discord's
/// locale arrives with READY, after the first frame, or changes in Settings.
/// Called every frame; until the language changes, that is an atomic load.
pub fn fonts_follow_language(ctx: &egui::Context) {
    follow_language(ctx, interface_cjk());
}

fn follow_language(ctx: &egui::Context, language: Option<Cjk>) {
    let made_for = FONTS_MADE_FOR.load(Ordering::Relaxed);
    if made_for == cjk_byte(language) || made_for == NO_FONTS_YET {
        return;
    }
    let mut guard = theme_font();
    // (Read again under the lock: the theme's font may have just been installed.)
    let made_for = cjk_from_byte(FONTS_MADE_FOR.load(Ordering::Relaxed));
    if fallback_fonts(made_for) == fallback_fonts(language) {
        // The same fonts in the same order (English to French, or on Windows to Japanese).
        FONTS_MADE_FOR.store(cjk_byte(language), Ordering::Relaxed);
        return;
    }
    log::info!("fonts: CJK characters in {} forms", language.map_or("the default", Cjk::name));
    install_fonts_for(ctx, guard.get_or_insert_with(ThemeFont::default), language);
    ctx.request_repaint();
}

/// Builds RustCord's fonts, with the theme's in front, and hands them to egui.
/// (Called with the theme font's lock held, so two installs can't cross.)
fn install_font_definitions(ctx: &egui::Context, theme: &ThemeFont) {
    install_fonts_for(ctx, theme, interface_cjk());
}

fn install_fonts_for(ctx: &egui::Context, theme: &ThemeFont, language: Option<Cjk>) {
    ctx.set_fonts(font_definitions(theme, language));
    FONTS_MADE_FOR.store(cjk_byte(language), Ordering::Relaxed);
}

/// Chinese, Japanese and Korean share most of their characters (Han
/// characters, their punctuation) but each draws them its own way, and each
/// has its own font for them. Chrome takes them from the font of the page's
/// language, which Discord sets to your locale; RustCord takes them from its
/// interface language's. Drawn from one font, a word's characters are all the
/// same height; mixed (a Chinese character Yu Gothic lacks, from JhengHei),
/// they aren't.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum Cjk {
    Japanese = 1,
    Korean,
    TraditionalChinese,
    SimplifiedChinese,
}

impl Cjk {
    const ALL: [Cjk; 4] = [Cjk::Japanese, Cjk::Korean, Cjk::TraditionalChinese, Cjk::SimplifiedChinese];

    /// The CJK language of a Discord locale, if it is one.
    fn of_locale(locale: &str) -> Option<Cjk> {
        match locale {
            "ja" => Some(Cjk::Japanese),
            "ko" => Some(Cjk::Korean),
            "zh-TW" => Some(Cjk::TraditionalChinese),
            "zh-CN" => Some(Cjk::SimplifiedChinese),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Cjk::Japanese => "Japanese",
            Cjk::Korean => "Korean",
            Cjk::TraditionalChinese => "Traditional Chinese",
            Cjk::SimplifiedChinese => "Simplified Chinese",
        }
    }

    fn is_chinese(self) -> bool {
        matches!(self, Cjk::TraditionalChinese | Cjk::SimplifiedChinese)
    }

    /// How soon a font with `font`'s forms is asked for a character in this
    /// language: its own first, then (in Chinese) the other Chinese, then the
    /// rest in their usual order.
    fn rank(self, font: Option<Cjk>) -> u8 {
        match font {
            Some(f) if f == self => 0,
            Some(f) if f.is_chinese() && self.is_chinese() => 1,
            _ => 2,
        }
    }

    /// The forms a CJK fallback font (by its key) draws.
    fn of_font(key: &str) -> Option<Cjk> {
        match key {
            "yu-gothic" | "meiryo" => Some(Cjk::Japanese),
            "malgun" | "apple-sd-gothic-neo" => Some(Cjk::Korean),
            "microsoft-jhenghei" => Some(Cjk::TraditionalChinese),
            "microsoft-yahei" | "hiragino-sans-gb" => Some(Cjk::SimplifiedChinese),
            _ => None,
        }
    }

    /// The face of Noto Sans CJK (Linux) with this language's forms: its
    /// collection holds one per language. Japanese for the other languages,
    /// as before (the collection's first face).
    fn noto_face(language: Option<Cjk>) -> &'static str {
        match language {
            Some(Cjk::Korean) => "Noto Sans CJK KR",
            Some(Cjk::TraditionalChinese) => "Noto Sans CJK TC",
            Some(Cjk::SimplifiedChinese) => "Noto Sans CJK SC",
            Some(Cjk::Japanese) | None => "Noto Sans CJK JP",
        }
    }
}

/// RustCord's interface language, as far as CJK fonts go.
fn interface_cjk() -> Option<Cjk> {
    Cjk::of_locale(crate::i18n::locale())
}

/// The interface language the installed fonts were made for (see `cjk_byte`).
static FONTS_MADE_FOR: AtomicU8 = AtomicU8::new(NO_FONTS_YET);
const NO_FONTS_YET: u8 = u8::MAX;

/// A CJK language as one byte; 0 for the other languages.
fn cjk_byte(language: Option<Cjk>) -> u8 {
    language.map_or(0, |l| l as u8)
}

fn cjk_from_byte(byte: u8) -> Option<Cjk> {
    Cjk::ALL.into_iter().find(|l| *l as u8 == byte)
}

/// A system font that fills in what gg sans lacks.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Fallback {
    key: &'static str,
    /// The file (on Windows, in its font folder).
    path: &'static str,
    /// Asked before the other fallbacks (Segoe UI).
    primary: bool,
    /// The face to use from a collection, by family name (else its first).
    face: Option<&'static str>,
}

/// The system fallback fonts for an interface language: the CJK ones (which
/// stand together) in its order (see [`Cjk::rank`]), Noto Sans CJK's face
/// with its forms; the rest as listed.
fn fallback_fonts(language: Option<Cjk>) -> Vec<Fallback> {
    let mut fonts: Vec<Fallback> = SYSTEM_FALLBACKS
        .iter()
        .map(|&(key, path, primary)| {
            let face = if key == "meiryo" { Some("Meiryo") } else { key.starts_with("noto-cjk").then(|| Cjk::noto_face(language)) };
            Fallback { key, path, primary, face }
        })
        .collect();
    if let Some(language) = language {
        let is_cjk = |f: &Fallback| Cjk::of_font(f.key).is_some();
        if let Some(start) = fonts.iter().position(is_cjk) {
            let end = start + fonts[start..].iter().take_while(|f| is_cjk(f)).count();
            // (A stable sort: fonts of the same rank keep their order.)
            // Discord's Japanese stack asks Meiryo before Yu Gothic (#268).
            let not_meiryo_in_japanese = |f: &Fallback| !(language == Cjk::Japanese && f.key == "meiryo");
            fonts[start..end].sort_by_key(|f| (language.rank(Cjk::of_font(f.key)), not_meiryo_in_japanese(f)));
        }
    }
    fonts
}

/// egui centres a fallback font's characters in the line by the font's line
/// height, line gap included, where a browser puts them on the line's
/// baseline. Yu Gothic's gap is half an em: its characters stood 4 px above
/// gg sans' baseline at 16 px, higher than "Windows" next to them. Drawn half
/// the gap lower, a CJK font sits on the baseline (within a pixel).
fn centred_without_line_gap(data: FontData) -> FontData {
    let Ok(face) = ttf_parser::Face::parse(&data.font, data.index) else { return data };
    let gap = f32::from(face.line_gap()) / f32::from(face.units_per_em());
    data.tweak(egui::FontTweak { y_offset_factor: 0.5 * gap, ..Default::default() })
}

/// The system fonts that fill in what gg sans lacks: (key, file, asked
/// before the others). On Windows, files in its font folder.
const SYSTEM_FALLBACKS: &[(&str, &str, bool)] = if cfg!(windows) {
    &[
        ("segoe-ui", "segoeui.ttf", true),
        ("segoe-symbol", "seguisym.ttf", false),
        ("segoe-emoji", "seguiemj.ttf", false),
        // Other scripts and the decorative characters servers put in
        // channel and server names (・ ┃ ꒰ ୨ ᐢ ꕤ ༺ 𓍯 etc.); without these
        // they show as boxes. The files are mapped, not read: only the
        // pages a lookup touches are loaded, and those stay Windows' file
        // cache rather than RustCord's own memory (a font's hinter is only
        // made once it draws a glyph).
        // Chinese, Japanese and Korean: in this order (Yu Gothic covers
        // most Chinese characters too), or the interface language's own
        // font first (see `Cjk`). Each is asked for what those before it
        // lack.
        ("yu-gothic", "YuGothR.ttc", false),
        // Discord's own for Japanese text in Japanese (`:lang(ja)`); Windows
        // has it with Japanese language support.
        ("meiryo", "meiryo.ttc", false),
        ("malgun", "malgun.ttf", false),
        ("microsoft-jhenghei", "msjh.ttc", false),
        ("microsoft-yahei", "msyh.ttc", false),
        // Yi (꒰ ꒱ ꒷) and ﹏.
        ("microsoft-yi-baiti", "msyi.ttf", false),
        // Canadian syllabics (ᐢ ᐟ ᘏ) and Cherokee.
        ("gadugi", "gadugi.ttf", false),
        // Vai (ꕤ ꔫ), N'Ko, Ethiopic, Tifinagh.
        ("ebrima", "ebrima.ttf", false),
        // Historic scripts (𓍯 𐭩), the Bamum supplement (𖦹), Syriac marks.
        ("segoe-ui-historic", "seguihis.ttf", false),
        // Indian scripts beyond the digits Segoe UI has (ৎ ൃ): Nirmala UI,
        // a .ttf on Windows 10 and in a collection on Windows 11.
        ("nirmala-ttf", "Nirmala.ttf", false),
        ("nirmala", "Nirmala.ttc", false),
        // Tibetan (༄ ༺ ༻), Tai Le (ᥴ), Mongolian (ᡣ).
        ("himalaya", "himalaya.ttf", false),
        ("tai-le", "taile.ttf", false),
        ("mongolian-baiti", "monbaiti.ttf", false),
        // Thai (none of the above has it): Leelawadee UI, which Chrome
        // picks for Thai on Windows.
        ("leelawadee-ui", "LeelawUI.ttf", false),
        // Burmese, Javanese (꧁ ꧂, around names), New Tai Lue, Phags-pa and
        // Thaana, each in a font of its own.
        ("myanmar-text", "mmrtext.ttf", false),
        ("javanese-text", "javatext.ttf", false),
        ("new-tai-lue", "ntailu.ttf", false),
        ("phagspa", "phagspa.ttf", false),
        ("mv-boli", "mvboli.ttf", false),
        // The rare Chinese characters (extensions B to G).
        ("simsun-ext-b", "simsunb.ttf", false),
        ("simsun-ext-g", "SimsunExtG.ttf", false),
        // Windows 11's catch-all for the rest (𐙚 ᭡ ꪆ ᰔ ᯓ 𖹭); Windows 10 lacks it.
        ("sans-serif-collection", "SansSerifCollection.ttf", false),
    ]
} else if cfg!(target_os = "linux") {
    // Symbols and other scripts, where each distribution keeps them
    // (Debian/Ubuntu, Arch, Fedora); the ones not installed are skipped.
    &[
        // Math letters ("𝐑𝐮𝐥𝐞𝐬", "𝒲ℯ𝓁𝒸ℴ𝓂ℯ"), which servers put in channel and
        // member names: Noto Sans Math, for those alone (see `math_letters`)
        // and before the others, so a name's letters all come from one font.
        // DejaVu Sans has two of its styles and most of the letters kept
        // among the Letterlike Symbols (ℯ ℴ), so asked first it mixed fonts
        // within a word; nothing else here has the rest (#286).
        ("noto-math", "/usr/share/fonts/truetype/noto/NotoSansMath-Regular.ttf", true),
        ("noto-math-arch", "/usr/share/fonts/noto/NotoSansMath-Regular.ttf", true),
        ("noto-math-fedora", "/usr/share/fonts/google-noto/NotoSansMath-Regular.ttf", true),
        ("dejavu-sans", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", false),
        ("dejavu-sans-arch", "/usr/share/fonts/TTF/DejaVuSans.ttf", false),
        ("dejavu-sans-fedora", "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf", false),
        // Noto Sans: Fedora's text font, which installs no DejaVu (small
        // capitals like "ᴡᴇʟᴄᴏᴍᴇ" were boxes there, #286), and what DejaVu
        // lacks elsewhere.
        ("noto-sans", "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", false),
        ("noto-sans-arch", "/usr/share/fonts/noto/NotoSans-Regular.ttf", false),
        ("noto-sans-fedora-vf", "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf", false),
        // Chinese, Japanese and Korean: one collection with a face for each
        // language's forms; the interface language's is used (see `Cjk`).
        ("noto-cjk", "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", false),
        ("noto-cjk-arch", "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", false),
        ("noto-cjk-fedora", "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc", false),
        // Thai.
        ("noto-thai", "/usr/share/fonts/truetype/noto/NotoSansThai-Regular.ttf", false),
        ("noto-thai-arch", "/usr/share/fonts/noto/NotoSansThai-Regular.ttf", false),
        ("noto-thai-fedora", "/usr/share/fonts/google-noto/NotoSansThai-Regular.ttf", false),
        // (Fedora installs the variable font by default.)
        ("noto-thai-fedora-vf", "/usr/share/fonts/google-noto-vf/NotoSansThai[wght].ttf", false),
        // Bengali.
        ("noto-bengali", "/usr/share/fonts/truetype/noto/NotoSansBengali-Regular.ttf", false),
        ("noto-bengali-arch", "/usr/share/fonts/noto/NotoSansBengali-Regular.ttf", false),
        ("noto-bengali-fedora", "/usr/share/fonts/google-noto/NotoSansBengali-Regular.ttf", false),
        ("noto-bengali-fedora-vf", "/usr/share/fonts/google-noto-vf/NotoSansBengali[wght].ttf", false),
        // Arabic and Hebrew (explicitly before DejaVu for crisp shaping on Arch/CachyOS, Debian, Fedora).
        ("noto-arabic", "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf", true),
        ("noto-arabic-arch", "/usr/share/fonts/noto/NotoSansArabic-Regular.ttf", true),
        ("noto-arabic-fedora", "/usr/share/fonts/google-noto/NotoSansArabic-Regular.ttf", true),
        ("noto-arabic-fedora-vf", "/usr/share/fonts/google-noto-vf/NotoSansArabic[wght].ttf", true),
        ("noto-hebrew", "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf", true),
        ("noto-hebrew-arch", "/usr/share/fonts/noto/NotoSansHebrew-Regular.ttf", true),
        ("noto-hebrew-fedora", "/usr/share/fonts/google-noto/NotoSansHebrew-Regular.ttf", true),
        ("noto-hebrew-fedora-vf", "/usr/share/fonts/google-noto-vf/NotoSansHebrew[wght].ttf", true),
    ]
} else if cfg!(target_os = "macos") {
    // The fonts every Mac has. Symbols, Chinese and Japanese (Hiragino Sans GB
    // has kana too) and Korean; in Korean, Apple SD Gothic Neo first (see
    // `Cjk`).
    &[
        ("apple-symbols", "/System/Library/Fonts/Apple Symbols.ttf", false),
        ("hiragino-sans-gb", "/System/Library/Fonts/Hiragino Sans GB.ttc", false),
        ("apple-sd-gothic-neo", "/System/Library/Fonts/AppleSDGothicNeo.ttc", false),
        ("geeza-pro", "/System/Library/Fonts/GeezaPro.ttc", true),
        ("arial-hebrew", "/System/Library/Fonts/Supplemental/ArialHB.ttc", true),
        // Thai: among the supplemental fonts on current macOS (#566), next to
        // the others on some older ones.
        ("thonburi", "/System/Library/Fonts/Supplemental/Thonburi.ttc", false),
        ("thonburi-older", "/System/Library/Fonts/Thonburi.ttc", false),
        // The rest as macOS itself falls back on them (Core Text's choice for
        // each script, macOS 15 and 26). Stars and hearts (✦ ❥), small
        // capitals ("ᴡᴇʟᴄᴏᴍᴇ"), Georgian.
        ("zapf-dingbats", "/System/Library/Fonts/ZapfDingbats.ttf", false),
        ("lucida-grande", "/System/Library/Fonts/LucidaGrande.ttc", false),
        ("helvetica", "/System/Library/Fonts/Helvetica.ttc", false),
        // India's scripts, Burmese, Armenian; Sinhala, Khmer, Lao, Tibetan,
        // Ethiopic (Kefa III since macOS 26), Thaana.
        ("kohinoor-devanagari", "/System/Library/Fonts/Kohinoor.ttc", false),
        ("kohinoor-bangla", "/System/Library/Fonts/KohinoorBangla.ttc", false),
        ("kohinoor-gujarati", "/System/Library/Fonts/KohinoorGujarati.ttc", false),
        ("kohinoor-telugu", "/System/Library/Fonts/KohinoorTelugu.ttc", false),
        ("mukta-mahee", "/System/Library/Fonts/MuktaMahee.ttc", false),
        ("noto-oriya", "/System/Library/Fonts/NotoSansOriya.ttc", false),
        ("noto-kannada", "/System/Library/Fonts/NotoSansKannada.ttc", false),
        ("noto-myanmar", "/System/Library/Fonts/NotoSansMyanmar.ttc", false),
        ("noto-armenian", "/System/Library/Fonts/NotoSansArmenian.ttc", false),
        ("tamil-sangam", "/System/Library/Fonts/Supplemental/Tamil Sangam MN.ttc", false),
        ("malayalam-sangam", "/System/Library/Fonts/Supplemental/Malayalam Sangam MN.ttc", false),
        ("sinhala-sangam", "/System/Library/Fonts/Supplemental/Sinhala Sangam MN.ttc", false),
        ("khmer-sangam", "/System/Library/Fonts/Supplemental/Khmer Sangam MN.ttf", false),
        ("lao-sangam", "/System/Library/Fonts/Supplemental/Lao Sangam MN.ttf", false),
        ("kailasa", "/System/Library/Fonts/Supplemental/Kailasa.ttc", false),
        ("kefa", "/System/Library/Fonts/Supplemental/Kefa.ttc", false),
        ("kefa-iii", "/System/Library/Fonts/Supplemental/KefaIII.ttf", false),
        ("noto-thaana", "/System/Library/Fonts/Supplemental/NotoSansThaana-Regular.ttf", false),
        // The other scripts servers and members decorate their names with
        // (ᗜ ꒰ ꕤ 𓆩 𖦹 ᥴ ᡣ 𐙚 ᭡ ꪆ ᰔ ᯓ ꧁ ꩜ 𒆜).
        ("euphemia", "/System/Library/Fonts/Supplemental/EuphemiaCAS.ttc", false),
        ("galvji", "/System/Library/Fonts/Supplemental/Galvji.ttc", false),
        ("noto-yi", "/System/Library/Fonts/Supplemental/NotoSansYi-Regular.ttf", false),
        ("noto-vai", "/System/Library/Fonts/Supplemental/NotoSansVai-Regular.ttf", false),
        ("noto-tifinagh", "/System/Library/Fonts/Supplemental/NotoSansTifinagh-Regular.otf", false),
        ("noto-nko", "/System/Library/Fonts/Supplemental/NotoSansNKo-Regular.ttf", false),
        ("noto-egyptian-hieroglyphs", "/System/Library/Fonts/Supplemental/NotoSansEgyptianHieroglyphs-Regular.ttf", false),
        ("noto-inscriptional-pahlavi", "/System/Library/Fonts/Supplemental/NotoSansInscriptionalPahlavi-Regular.ttf", false),
        ("noto-bamum", "/System/Library/Fonts/Supplemental/NotoSansBamum-Regular.ttf", false),
        ("noto-syriac", "/System/Library/Fonts/Supplemental/NotoSansSyriac-Regular.ttf", false),
        ("noto-tai-le", "/System/Library/Fonts/Supplemental/NotoSansTaiLe-Regular.ttf", false),
        ("noto-new-tai-lue", "/System/Library/Fonts/Supplemental/NotoSansNewTaiLue-Regular.ttf", false),
        ("noto-mongolian", "/System/Library/Fonts/Supplemental/NotoSansMongolian-Regular.ttf", false),
        ("noto-balinese", "/System/Library/Fonts/Supplemental/NotoSerifBalinese-Regular.ttf", false),
        ("noto-linear-a", "/System/Library/Fonts/Supplemental/NotoSansLinearA-Regular.ttf", false),
        ("noto-tai-viet", "/System/Library/Fonts/Supplemental/NotoSansTaiViet-Regular.ttf", false),
        ("noto-lepcha", "/System/Library/Fonts/Supplemental/NotoSansLepcha-Regular.ttf", false),
        ("noto-batak", "/System/Library/Fonts/Supplemental/NotoSansBatak-Regular.ttf", false),
        ("noto-javanese", "/System/Library/Fonts/Supplemental/NotoSansJavanese-Regular.otf", false),
        ("noto-cham", "/System/Library/Fonts/Supplemental/NotoSansCham-Regular.ttf", false),
        ("noto-tagbanwa", "/System/Library/Fonts/Supplemental/NotoSansTagbanwa-Regular.ttf", false),
        ("noto-buginese", "/System/Library/Fonts/Supplemental/NotoSansBuginese-Regular.ttf", false),
        ("noto-tai-tham", "/System/Library/Fonts/Supplemental/NotoSansTaiTham-Regular.ttf", false),
        ("noto-elbasan", "/System/Library/Fonts/Supplemental/NotoSansElbasan-Regular.ttf", false),
        ("noto-meroitic", "/System/Library/Fonts/Supplemental/NotoSansMeroitic-Regular.ttf", false),
        ("noto-linear-b", "/System/Library/Fonts/Supplemental/NotoSansLinearB-Regular.ttf", false),
        ("noto-saurashtra", "/System/Library/Fonts/Supplemental/NotoSansSaurashtra-Regular.ttf", false),
        ("noto-meetei-mayek", "/System/Library/Fonts/Supplemental/NotoSansMeeteiMayek-Regular.ttf", false),
        ("noto-old-italic", "/System/Library/Fonts/Supplemental/NotoSansOldItalic-Regular.ttf", false),
        ("noto-cuneiform", "/System/Library/Fonts/Supplemental/NotoSansCuneiform-Regular.ttf", false),
        ("noto-warang-citi", "/System/Library/Fonts/Supplemental/NotoSansWarangCiti-Regular.ttf", false),
        ("noto-chakma", "/System/Library/Fonts/Supplemental/NotoSansChakma-Regular.ttf", false),
        ("noto-coptic", "/System/Library/Fonts/Supplemental/NotoSansCoptic-Regular.ttf", false),
        ("noto-lisu", "/System/Library/Fonts/Supplemental/NotoSansLisu-Regular.ttf", false),
        ("noto-glagolitic", "/System/Library/Fonts/Supplemental/NotoSansGlagolitic-Regular.ttf", false),
        ("noto-gothic", "/System/Library/Fonts/Supplemental/NotoSansGothic-Regular.ttf", false),
        ("noto-old-turkic", "/System/Library/Fonts/Supplemental/NotoSansOldTurkic-Regular.ttf", false),
        ("noto-old-hungarian", "/System/Library/Fonts/Supplemental/NotoSansOldHungarian-Regular.ttf", false),
        ("noto-old-persian", "/System/Library/Fonts/Supplemental/NotoSansOldPersian-Regular.ttf", false),
        ("noto-ugaritic", "/System/Library/Fonts/Supplemental/NotoSansUgaritic-Regular.ttf", false),
        ("noto-phoenician", "/System/Library/Fonts/Supplemental/NotoSansPhoenician-Regular.ttf", false),
        ("noto-carian", "/System/Library/Fonts/Supplemental/NotoSansCarian-Regular.ttf", false),
        ("noto-lycian", "/System/Library/Fonts/Supplemental/NotoSansLycian-Regular.ttf", false),
        ("noto-limbu", "/System/Library/Fonts/Supplemental/NotoSansLimbu-Regular.ttf", false),
        ("noto-ol-chiki", "/System/Library/Fonts/Supplemental/NotoSansOlChiki-Regular.ttf", false),
        ("noto-sundanese", "/System/Library/Fonts/Supplemental/NotoSansSundanese-Regular.ttf", false),
        ("noto-osage", "/System/Library/Fonts/Supplemental/NotoSansOsage-Regular.ttf", false),
        ("noto-tagalog", "/System/Library/Fonts/Supplemental/NotoSansTagalog-Regular.ttf", false),
        ("noto-miao", "/System/Library/Fonts/Supplemental/NotoSansMiao-Regular.ttf", false),
        ("noto-phags-pa", "/System/Library/Fonts/Supplemental/NotoSansPhagsPa-Regular.ttf", false),
        ("noto-adlam", "/System/Library/Fonts/Supplemental/NotoSansAdlam-Regular.ttf", false),
    ]
} else {
    &[]
};

/// A family drawn in `font` (if it is there), then in `fallback`'s fonts.
fn add_display_font(fonts: &mut FontDefinitions, key: String, font: Option<FontData>, fallback: &[String]) {
    let mut family = fallback.to_vec();
    if let Some(font) = font {
        fonts.font_data.insert(key.clone(), font);
        family.insert(0, key.clone());
    }
    fonts.families.insert(FontFamily::Name(key.into()), family);
}

/// RustCord's fonts, with the theme's in front, for an interface language.
fn font_definitions(theme: &ThemeFont, language: Option<Cjk>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    // gg sans, or RustCord's own font, first; Segoe UI fills in anything it
    // lacks (other scripts, symbols).
    let [regular, medium_face, semibold, bold_face, italic_face, bold_italic] = interface_faces();
    fonts.font_data.insert("ui".into(), regular);
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
    let mut primary_pos = 1;
    // Hebrew and Arabic come from Arial, as in Chrome with Discord's font list
    // ("gg sans", "Noto Sans", "Helvetica Neue", Helvetica, Arial): gg sans
    // has neither, and on Windows and macOS Arial is the first of the rest
    // that does.
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(data) = arial("arial.ttf", "Arial.ttf") {
        fonts.font_data.insert(ARIAL_RTL.into(), data.only(hebrew_or_arabic));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(primary_pos, ARIAL_RTL.into());
        fonts.families.entry(FontFamily::Monospace).or_default().push(ARIAL_RTL.into());
        primary_pos += 1;
    }
    // Code blocks and `inline code` in gg sans mono, like Discord.
    if let Some(mono) = discord_font(&crate::discord_fonts::GG_MONO) {
        fonts.font_data.insert("gg-sans-mono".into(), mono);
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "gg-sans-mono".into());
    }
    for Fallback { key, path, primary, face } in fallback_fonts(language) {
        let file = if cfg!(windows) { windows_fonts().join(path) } else { std::path::PathBuf::from(path) };
        let Some(mut data) = font_file(file, face.map_or(Pick::Regular, Pick::Named)) else { continue };
        if Cjk::of_font(key).is_some() || key.starts_with("noto-cjk") {
            data = centred_without_line_gap(data);
        }
        if key.starts_with("noto-math") {
            data = data.only(math_letters);
        }
        if key.starts_with("noto-arabic") || key.starts_with("noto-hebrew") || key == "geeza-pro" || key == "arial-hebrew" {
            data = data.only(hebrew_or_arabic);
        }
        fonts.font_data.insert(key.to_string(), data);
        let family = fonts.families.entry(FontFamily::Proportional).or_default();
        if primary {
            family.insert(primary_pos, key.to_string());
            primary_pos += 1;
        } else {
            family.push(key.to_string());
        }
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(key.to_string());
    }
    // Math letters ("𝐑𝐮𝐥𝐞𝐬", U+1D400–1D7FF): none of the fonts above has
    // them on a Mac (Windows gets them from Segoe UI Symbol); STIX Two Math
    // does, and a few signs (⚝ ⭑). A book's font, it's asked last.
    #[cfg(target_os = "macos")]
    if let Some(data) = font_file("/System/Library/Fonts/Supplemental/STIXTwoMath.otf", Pick::At(0)) {
        fonts.font_data.insert("stix-two-math".into(), data);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push("stix-two-math".into());
        }
    }
    // Whatever the fonts above lack (another script's letters in a server
    // tag, a symbol) from the fonts fontconfig falls back on, in its order:
    // what GTK apps and browsers draw it with, wherever the distribution
    // keeps them. Debian's desktop, for one, installs Symbola for this, and
    // no Noto Sans Math or CJK (#330).
    #[cfg(target_os = "linux")]
    {
        let files = fontconfig_fallbacks();
        let added = add_last_resort_fonts(&mut fonts, files);
        log::info!("fonts: {added} of fontconfig's {} fallback fonts used", files.len());
    }

    // A real bold face for **bold**, names and headings. Always defined (it
    // falls back to the regular fonts) because egui panics on unknown families.
    let mut bold = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if cfg!(windows) {
        if let Some(data) = font_file(windows_fonts().join("segoeuib.ttf"), Pick::At(0)) {
            fonts.font_data.insert("segoe-ui-bold".into(), data);
            bold.insert(0, "segoe-ui-bold".into());
        }
        // Thai in bold; otherwise the regular Leelawadee UI is found first.
        if let Some(data) = font_file(windows_fonts().join("LeelaUIb.ttf"), Pick::At(0)) {
            fonts.font_data.insert("leelawadee-ui-bold".into(), data.only(thai));
            bold.insert(0, "leelawadee-ui-bold".into());
        }
    }
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(data) = arial("arialbd.ttf", "Arial Bold.ttf") {
        fonts.font_data.insert("arial-rtl-bold".into(), data.only(hebrew_or_arabic));
        bold.insert(0, "arial-rtl-bold".into());
    }
    fonts.font_data.insert("ui-semibold".into(), semibold);
    bold.insert(0, "ui-semibold".into());
    fonts.families.insert(FontFamily::Name(BOLD.into()), bold);
    // Medium (500).
    let mut medium = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.font_data.insert("ui-medium".into(), medium_face);
    medium.insert(0, "ui-medium".into());
    fonts.families.insert(FontFamily::Name(MEDIUM.into()), medium);

    // Message markup: Bold (700), Italic and Bold Italic.
    let regular = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let heavy = fonts.families.get(&FontFamily::Name(BOLD.into())).cloned().unwrap_or_default();
    let (mut strong, mut italic, mut strong_italic) = (heavy.clone(), regular, heavy);
    for (key, face, family) in [("ui-bold", bold_face, &mut strong), ("ui-italic", italic_face, &mut italic), ("ui-bold-italic", bold_italic, &mut strong_italic)] {
        fonts.font_data.insert(key.into(), face);
        family.insert(0, key.into());
    }
    fonts.families.insert(FontFamily::Name(STRONG.into()), strong.clone());
    fonts.families.insert(FontFamily::Name(ITALIC.into()), italic);
    fonts.families.insert(FontFamily::Name(STRONG_ITALIC.into()), strong_italic.clone());
    add_theme_fonts(&mut fonts, theme);

    // Discord's display face for badge names ("ABC Ginto Discord Nord": Bold,
    // Bold Italic and Black Italic), falling back to the interface font in the
    // same style, which alone draws them until Discord's files are here. (The
    // families are always there: egui panics on unknown ones.)
    for ((key, fallback), font) in [(GINTO_BOLD, &strong), (GINTO_BOLD_ITALIC, &strong_italic), (GINTO_BLACK_ITALIC, &strong_italic)].into_iter().zip(&crate::discord_fonts::GINTO) {
        add_display_font(&mut fonts, key.into(), discord_font(font), fallback);
    }

    // Nitro display-name fonts: a family per Discord font id, falling back to
    // the UI fonts for characters the display font lacks.
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (id, bytes) in DNS_FONTS {
        add_display_font(&mut fonts, format!("dns-{id}"), Some(FontData::from_static(bytes)), &fallback);
    }
    add_display_font(&mut fonts, format!("dns-{PRICEDOWN_ID}"), discord_font(&crate::discord_fonts::PRICEDOWN), &strong);

    // Discord's own icons first (built from its SVGs into a font, at the Segoe
    // code points RustCord uses plus a few new ones), then its nearest ones for
    // some more of those; anything they don't cover falls back to Windows'
    // Segoe Fluent Icons, then MDL2.
    let mut icons = Vec::new();
    for (key, font) in [("discord-icons", DISCORD_ICONS), ("discord-icons-fallback", DISCORD_ICONS_FALLBACK)] {
        fonts.font_data.insert(key.into(), FontData::from_static(font));
        icons.push(key.to_string());
    }
    #[cfg(windows)]
    for file in ["SegoeIcons.ttf", "segmdl2.ttf"] {
        if let Some(data) = font_file(windows_fonts().join(file), Pick::At(0)) {
            fonts.font_data.insert(file.into(), data);
            icons.push(file.to_string());
        }
    }
    icons.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name(ICONS.into()), icons);
    fonts
}

/// What people dress names up with, and the scripts they write in: a
/// character or two of each, since most stand in a font of their own.
#[cfg(any(target_os = "linux", test))]
const RARE: &str = concat!(
    // Canadian syllabics, Cherokee, Yi, Vai, Tifinagh, Ethiopic.
    "ᗜᐢᘏᏚ꒰ꉂꕤꔫⵣ፨",
    // Hieroglyphs, Bamum, Tibetan, Tai Le, New Tai Lue, Mongolian, Linear A.
    "𓆩𓍯𓂃ꛕ𖦹𖤐༺༒ᥴᦔᡣᠻ𐙚",
    // Balinese, Tai Viet, Lepcha, Batak, Medefaidrin, Javanese, Cham,
    // Tagbanwa, Buginese, Tai Tham.
    "᭡᭄ꪆꫂᰔᯓ𖹭꧁꩜ꨄᝰᨒᨳ",
    // Elbasan, Meroitic, Linear B, Deseret, Shavian, runes, Saurashtra,
    // Meetei Mayek, Old Italic, cuneiform, Brahmi, Warang Citi, Chakma.
    "𐔌𐦍𐂂𐐪𐑂ᛝ꣑ꯁ𐌔𒀱𒆜𑁍𑣲𑄝",
    // Coptic, Lisu, Glagolitic, Gothic, Old Persian, Ugaritic, Carian,
    // Lycian, Limbu, Ol Chiki, Sundanese, Osage, Tagalog, Miao, Phags-pa.
    "ⲁꓮⰰ𐌰𐎠𐎀𐊠𐊀ᤁᱚᮊ𐒰ᜀ𖼀ꡌ",
    // Stars, hearts, arrows, signs, braille, alchemy, music, math letters,
    // phonetic and small capital letters.
    "✦✧✩☾♡★⋆⚝❀❥➤⟡⟢⊹⫘⌗⛧⸸⸙⁂⛍⣿⌇⯎⧫⭑🜲🝮𝄞𝐀𝓐꙳┃◕ᴥᴡ˔ˬ",
    // India, Sri Lanka and South-East Asia.
    "कকৎகకಕೃകൃકકਕ୨කកກကၴႅก",
    // Armenian, Georgian; Chinese, Japanese, Korean.
    "աა中あ・가﹏",
    // Right to left: N'Ko, Syriac, Pahlavi, Arabic, Hebrew, Thaana, Old
    // Turkic, Old Hungarian, Phoenician, Adlam.
    "\u{7f7}\u{741}\u{10b69}\u{633}\u{6f6}\u{8ea}\u{5d0}\u{786}\u{10c00}\u{10c80}\u{10900}\u{1e900}",
);

/// A font fontconfig falls back on: its file, the face in it, and which of
/// [`RARE`]'s characters it draws.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct FallbackFile {
    path: std::path::PathBuf,
    index: u32,
    rare: Vec<char>,
}

/// The fonts fontconfig falls back on for sans-serif text, best first, each
/// with characters the ones before it lack (without `--all`, `fc-match
/// --sort` leaves out the fonts that add none). Asked once a run, and given
/// up on after 2 seconds (fontconfig rebuilding its cache, say) so the
/// window isn't held up; none where fontconfig's tools aren't installed.
#[cfg(target_os = "linux")]
fn fontconfig_fallbacks() -> &'static [FallbackFile] {
    static FILES: std::sync::OnceLock<Vec<FallbackFile>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("fc-match".into()).spawn(move || {
            let _ = tx.send(std::process::Command::new("fc-match").args(["--sort", "--format", "%{file}\t%{index}\t%{charset}\n", "sans-serif"]).output());
        });
        if let Err(e) = spawned {
            log::warn!("fonts: no fallback fonts from fontconfig ({e})");
            return Vec::new();
        }
        match rx.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(Ok(out)) if out.status.success() => fc_match_files(&String::from_utf8_lossy(&out.stdout)),
            Ok(Ok(out)) => {
                log::warn!("fonts: fc-match failed: {}", String::from_utf8_lossy(&out.stderr).trim());
                Vec::new()
            }
            Ok(Err(e)) => {
                log::info!("fonts: no fallback fonts from fontconfig (fc-match: {e})");
                Vec::new()
            }
            Err(_) => {
                log::warn!("fonts: fc-match took over 2 s; no fallback fonts from fontconfig this run");
                Vec::new()
            }
        }
    })
}

/// The font files in `fc-match --format '%{file}\t%{index}\t%{charset}\n'`
/// lines that egui can draw (TrueType and OpenType, collections too), once
/// each. (fontconfig numbers a variable font's named instances face + 65536 ×
/// instance; egui draws the face's default.)
#[cfg(any(target_os = "linux", test))]
fn fc_match_files(listing: &str) -> Vec<FallbackFile> {
    let mut files: Vec<FallbackFile> = Vec::new();
    for line in listing.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(file), Some(index)) = (parts.next(), parts.next()) else { continue };
        let Ok(index) = index.trim().parse::<u32>() else { continue };
        let lower = file.to_ascii_lowercase();
        if ![".ttf", ".otf", ".ttc", ".otc"].iter().any(|ext| lower.ends_with(ext)) {
            continue;
        }
        let (path, index) = (std::path::PathBuf::from(file), index & 0xFFFF);
        if !files.iter().any(|f| f.path == path && f.index == index) {
            files.push(FallbackFile { path, index, rare: rare_in(parts.next().unwrap_or_default()) });
        }
    }
    files
}

/// Those of [`RARE`]'s characters in a font's charset, as fontconfig writes
/// it: "20-7e a0 131-17f", in hexadecimal and in order.
#[cfg(any(target_os = "linux", test))]
fn rare_in(charset: &str) -> Vec<char> {
    let hex = |s: &str| u32::from_str_radix(s, 16).ok();
    let ranges: Vec<(u32, u32)> = charset
        .split_whitespace()
        .filter_map(|r| {
            let (first, last) = r.split_once('-').unwrap_or((r, r));
            Some((hex(first)?, hex(last)?))
        })
        .collect();
    RARE.chars()
        .filter(|c| {
            let next = ranges.partition_point(|&(_, last)| last < *c as u32);
            ranges.get(next).is_some_and(|&(first, _)| first <= *c as u32)
        })
        .collect()
}

/// How many fontconfig fallback fonts are used besides those needed for
/// [`RARE`]'s characters. Each is opened at the start, and asked for every
/// letter the ones before it lack. A desktop with all of Noto lists 100 and
/// more.
#[cfg(any(target_os = "linux", all(test, windows)))]
const MAX_LAST_RESORT_FONTS: usize = 32;

/// Fonts asked after all of RustCord's own, in this order, for characters
/// those lack. Faces already in the list and ones egui can't draw are left
/// out. The first with each of [`RARE`]'s characters is taken wherever it
/// stands (among all of Noto, the letters in "ᗜˬᗜ" came too late and stayed
/// boxes, #718), and up to [`MAX_LAST_RESORT_FONTS`] others. Returns how
/// many were added.
#[cfg(any(target_os = "linux", all(test, windows)))]
fn add_last_resort_fonts(fonts: &mut FontDefinitions, files: &[FallbackFile]) -> usize {
    let mut lacking: Vec<char> = RARE.chars().collect();
    for data in fonts.font_data.values().filter(|d| d.only.is_none()) {
        if let Ok(face) = ttf_parser::Face::parse(&data.font, data.index) {
            lacking.retain(|c| face.glyph_index(*c).is_none());
        }
    }
    // (`font_file` maps a file once, so a face already in the list has the
    // same bytes. One used for some characters alone, as Noto Sans Math is
    // for math letters, still has the rest to give.)
    let mut loaded: Vec<(*const u8, u32)> = fonts.font_data.values().filter(|d| d.only.is_none()).map(|d| (d.font.as_ptr(), d.index)).collect();
    let (mut added, mut others) = (0, 0);
    for FallbackFile { path, index, rare } in files {
        let needed = rare.iter().any(|c| lacking.contains(c));
        if !needed && others == MAX_LAST_RESORT_FONTS {
            continue;
        }
        let Some(data) = font_file(path, Pick::At(*index)) else { continue };
        if loaded.contains(&(data.font.as_ptr(), *index)) {
            continue;
        }
        loaded.push((data.font.as_ptr(), *index));
        lacking.retain(|c| !rare.contains(c));
        let key = format!("fallback:{}#{index}", path.display());
        fonts.font_data.insert(key.clone(), data);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(key.clone());
        }
        added += 1;
        others += usize::from(!needed);
    }
    added
}

/// The theme's font in front of RustCord's, in each weight and style
/// RustCord draws (the nearest face the font has, as a browser picks it); the
/// characters it lacks still come from RustCord's fonts.
fn add_theme_fonts(fonts: &mut FontDefinitions, theme: &ThemeFont) {
    let text = [(FontFamily::Proportional, 400, false), (FontFamily::Name(MEDIUM.into()), 500, false), (FontFamily::Name(BOLD.into()), 600, false), (FontFamily::Name(STRONG.into()), 700, false), (FontFamily::Name(ITALIC.into()), 400, true), (FontFamily::Name(STRONG_ITALIC.into()), 700, true)];
    let code = [(FontFamily::Monospace, 400, false)];
    for (family, uses) in [(&theme.text, &text[..]), (&theme.code, &code[..])] {
        let Some(family) = family else { continue };
        for (egui_family, weight, italic) in uses {
            let face = family.nearest(*weight, *italic);
            // (A variable font is there once for each weight.)
            let drawn = face.weights.map(|_| face.drawn_weight(*weight));
            let key = format!("theme:{}#{}@{}", face.path.display(), face.index, drawn.unwrap_or_default());
            if !fonts.font_data.contains_key(&key) {
                let Some(data) = font_file(&face.path, Pick::At(face.index)) else { continue };
                fonts.font_data.insert(key.clone(), FontData { weight: drawn, ..data });
            }
            fonts.families.entry(egui_family.clone()).or_default().insert(0, key);
        }
    }
}

/// Arial, for Hebrew and Arabic only (see `install_fonts`).
#[cfg(any(windows, target_os = "macos"))]
const ARIAL_RTL: &str = "arial-rtl";

/// One of Arial's files, by its name on Windows and on macOS.
#[cfg(any(windows, target_os = "macos"))]
fn arial(windows: &str, mac: &str) -> Option<FontData> {
    let dir = if cfg!(windows) { windows_fonts().join(windows) } else { std::path::Path::new("/System/Library/Fonts/Supplemental").join(mac) };
    font_file(dir, Pick::At(0))
}

/// Thai letters, vowels, tone marks and digits.
fn thai(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0E7F)
}

/// Hebrew and Arabic letters, marks, digits and presentation forms.
fn hebrew_or_arabic(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFE)
}

/// Mathematical Alphanumeric Symbols (bold, italic, script… letters), and
/// the letters of those styles Unicode had encoded before among the
/// Letterlike Symbols, which fill the block's holes (script ℯ, double-struck ℝ).
fn math_letters(c: char) -> bool {
    matches!(c as u32, 0x1D400..=0x1D7FF) || "ℎℬℰℱℋℐℒℳℛℯℊℴℭℌℑℜℨℂℍℕℙℚℝℤ".contains(c)
}

pub const BOLD: &str = "bold";
pub const MEDIUM: &str = "medium";
pub const STRONG: &str = "strong";
pub const ITALIC: &str = "italic";
pub const STRONG_ITALIC: &str = "strong-italic";
/// "ABC Ginto Discord Nord" Bold / Bold Italic / Black Italic (badge names).
/// Discord ships no upright Black: its upright heavy capitals are the Bold
/// face.
pub const GINTO_BOLD: &str = "ginto-700";
pub const GINTO_BOLD_ITALIC: &str = "ginto-700i";
pub const GINTO_BLACK_ITALIC: &str = "ginto-900i";

/// The family for message markup: regular, **bold** (gg sans 700), *italic*
/// (a real italic face) or both.
pub fn markup_family(bold: bool, italic: bool) -> FontFamily {
    match (bold, italic) {
        (false, false) => FontFamily::Proportional,
        (true, false) => FontFamily::Name(STRONG.into()),
        (false, true) => FontFamily::Name(ITALIC.into()),
        (true, true) => FontFamily::Name(STRONG_ITALIC.into()),
    }
}
pub const ICONS: &str = "icons";

/// gg sans Medium at `size` (Discord's font-weight 500).
pub fn medium(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

/// The dimmed app behind a dialog, in an area of its own at `order`. It takes
/// the pointer, so a click off the dialog stops here; the response says
/// whether there was one.
pub fn backdrop(ctx: &egui::Context, id: impl std::hash::Hash, order: egui::Order, alpha: u8) -> egui::Response {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new(id)).order(order).fixed_pos(screen.min).show(ctx, |ui| {
        let (rect, response) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
        ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(alpha));
        response
    })
    .inner
}

/// gg sans Semibold at `size` (Discord's font-weight 600).
pub fn bold_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(BOLD.into()))
}

/// Discord's icons (its 24×24 SVGs, as a font).
pub(crate) const DISCORD_ICONS: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fonts/discord-icons.ttf"));
/// Discord's nearest icons at some more of Segoe's code points (a few more of
/// them off Windows, which has no Segoe).
const DISCORD_ICONS_FALLBACK: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/fonts/discord-icons-fallback.ttf"));

pub fn icon_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(ICONS.into()))
}

/// Icon code points: Segoe Fluent Icons ones (most drawn with Discord's own
/// icon from `fonts/discord-icons.ttf`), plus Discord-only icons in U+F1001…
pub mod icon {
    pub const HASH: &str = "\u{F1001}";
    pub const ANNOUNCEMENT: &str = "\u{F1002}";
    pub const FORUM: &str = "\u{F1003}";
    pub const STAGE: &str = "\u{F1004}";
    pub const THREAD: &str = "\u{F1005}";
    /// Discord's header "Threads" button (spools of thread).
    pub const THREADS: &str = "\u{F1018}";
    pub const GIFT: &str = "\u{F1008}";
    pub const GIF: &str = "\u{F1009}";
    pub const STICKER: &str = "\u{F100A}";
    pub const BOOST: &str = "\u{F100B}";
    pub const FRIENDS: &str = "\u{F100C}";
    pub const USER_PLUS: &str = "\u{F100E}";
    /// A handset with sound waves (Discord's "Start Voice Call").
    pub const PHONE_CALL: &str = "\u{F1015}";
    /// People with a plus (Discord's "Add to DM"; the button isn't built yet).
    #[allow(dead_code)]
    pub const GROUP_PLUS: &str = "\u{F1016}";
    /// A filled person in a circle (Discord's "Show User Profile").
    pub const USER_CIRCLE: &str = "\u{F1017}";
    /// Discord's BadgeIcon (a rosette), OrbsIcon, UserCircleIcon (filled) and
    /// ChevronSmallRightIcon.
    pub const BADGE: &str = "\u{F1019}";
    pub const ORBS: &str = "\u{F101A}";
    pub const USER_CIRCLE_FILLED: &str = "\u{F101B}";
    pub const CHEVRON_SMALL_RIGHT: &str = "\u{F101C}";
    pub const CHEVRON_SMALL_LEFT: &str = "\u{F1035}";
    /// Discord's ArrowsUpDownIcon (the search results' Sort).
    pub const ARROWS_UP_DOWN: &str = "\u{F1034}";
    /// Discord's FiltersHorizontalIcon (the search results' Filters).
    pub const FILTERS: &str = "\u{F1036}";
    /// EmbedIcon, PollsIcon, RobotIcon, WebhookIcon and UserIcon (the
    /// search Filters window's Has and Author Type).
    pub const EMBED: &str = "\u{F1037}";
    pub const POLLS: &str = "\u{F1038}";
    pub const ROBOT: &str = "\u{F1039}";
    pub const WEBHOOK: &str = "\u{F103A}";
    pub const USER: &str = "\u{F103B}";
    /// Discord's VoiceLowIcon (a media player's volume under half).
    pub const SPEAKER_LOW: &str = "\u{F103C}";
    /// DenyIcon (messages from someone you blocked) and ChatXIcon (removed
    /// from a suspended account).
    pub const DENY: &str = "\u{F103D}";
    pub const CHAT_X: &str = "\u{F103E}";
    /// TimerIcon (slowmode, beside the typing line).
    pub const TIMER: &str = "\u{F103F}";
    /// MagnifyingGlassPlus/MinusIcon (the media viewer's Zoom In / Out).
    pub const ZOOM_IN: &str = "\u{F1040}";
    pub const ZOOM_OUT: &str = "\u{F1041}";
    /// WindowLaunchIcon and DownloadIcon in Discord's own shapes (OPEN_EXTERNAL
    /// and DOWNLOAD are Segoe's on Windows).
    pub const WINDOW_LAUNCH: &str = "\u{F1042}";
    pub const SAVE_MEDIA: &str = "\u{F1043}";
    /// The formatting bar's TextBold/Italic/Underline/Strikethrough, Quote
    /// and Code icons.
    pub const BOLD: &str = "\u{F1044}";
    pub const ITALIC: &str = "\u{F1045}";
    pub const UNDERLINE: &str = "\u{F1046}";
    pub const STRIKETHROUGH: &str = "\u{F1047}";
    pub const QUOTE: &str = "\u{F1048}";
    pub const CODE: &str = "\u{F1049}";
    /// HourglassIcon, ListViewIcon, XSmallBoldIcon, XSmallIcon (join applications).
    pub const HOURGLASS: &str = "\u{F104A}";
    pub const LIST_VIEW: &str = "\u{F104B}";
    pub const X_SMALL_BOLD: &str = "\u{F104C}";
    pub const X_SMALL: &str = "\u{F104D}";
    /// LanguageIcon (Translate).
    pub const LANGUAGE: &str = "\u{F104E}";
    /// ImagePlusIcon (a new forum post's "Add Media").
    pub const IMAGE_PLUS: &str = "\u{F104F}";
    /// BookmarkOutlineIcon, and BookmarkIcon on a message that has one.
    pub const BOOKMARK: &str = "\u{E8A4}";
    pub const BOOKMARKED: &str = "\u{F1050}";
    pub const CLOCK: &str = "\u{E823}";
    /// CircleInformationIcon, ArrowSmallLeft/Right, EyeSlashIcon.
    pub const CIRCLE_INFO: &str = "\u{F101D}";
    pub const ARROW_LEFT: &str = "\u{F101E}";
    pub const ARROW_RIGHT: &str = "\u{F101F}";
    pub const EYE_SLASH: &str = "\u{F1020}";
    /// GameControllerIcon, LightningIcon, FireIcon and the "New Player" sprout
    /// (Discord's recent-activity cards).
    pub const GAME_CONTROLLER: &str = "\u{F1021}";
    pub const BOLT: &str = "\u{F1022}";
    pub const FLAME: &str = "\u{F1023}";
    pub const SPROUT: &str = "\u{F1024}";
    /// MusicIcon, TvIcon and AppsIcon (what someone is doing, in the member
    /// and DM lists) and StickerSmallIcon (a sticker's tooltip).
    pub const MUSIC: &str = "\u{F1025}";
    pub const TV: &str = "\u{F1026}";
    pub const APPS: &str = "\u{F1027}";
    pub const STICKER_SMALL: &str = "\u{F1028}";
    /// CrownIcon: the group owner in a group DM's member list.
    pub const CROWN: &str = "\u{F1029}";
    /// ChatIcon, the solid bubble: everything about messages and chats.
    pub const CHAT: &str = "\u{F102A}";
    /// DpadIcon, UserPlayIcon and EyeIcon: the "+" menu's invites to play,
    /// listen along and watch.
    pub const DPAD: &str = "\u{F102B}";
    pub const USER_PLAY: &str = "\u{F102C}";
    pub const EYE: &str = "\u{F100D}";
    /// The platforms a game is on (beside "@game" results): Discord's
    /// screen, phone, controller and Roblox icons.
    pub const DESKTOP: &str = "\u{E7F4}";
    pub const MOBILE: &str = "\u{F102D}";
    pub const ROBLOX: &str = "\u{F102E}";
    /// A game invite's platforms: Discord's Xbox, PlayStation, Apple,
    /// Android and VR headset icons.
    pub const XBOX: &str = "\u{F102F}";
    pub const PLAYSTATION: &str = "\u{F1030}";
    pub const APPLE: &str = "\u{F1031}";
    pub const VR_HEADSET: &str = "\u{F1032}";
    pub const ANDROID: &str = "\u{F1033}";
    pub const INVITE: &str = "\u{E8FA}";
    pub const MIC_OFF: &str = "\u{F781}";
    pub const DEAFENED: &str = "\u{F100F}";
    pub const VOICE: &str = "\u{F1010}";
    /// LockIcon (Nitro-locked emoji in the picker).
    pub const LOCK: &str = "\u{E72E}";
    pub const TEXT_LOCK: &str = "\u{F1011}";
    pub const VOICE_LOCK: &str = "\u{F1012}";
    pub const ANNOUNCEMENT_LOCK: &str = "\u{F1013}";
    pub const FORUM_LOCK: &str = "\u{F1014}";
    pub const BELL_SLASH: &str = "\u{E7ED}";
    pub const BELL: &str = "\u{EA8F}";
    pub const CALENDAR: &str = "\u{E787}";
    pub const LEAVE: &str = "\u{E7E8}";
    pub const EDIT: &str = "\u{E70F}";
    pub const REPLY: &str = "\u{E7A7}";
    pub const FORWARD: &str = "\u{E7A6}";
    pub const COPY: &str = "\u{E8C8}";
    pub const PIN: &str = "\u{E718}";
    pub const UNPIN: &str = "\u{E77A}";
    pub const UNREAD: &str = "\u{F1006}";
    pub const LINK: &str = "\u{E71B}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const OPEN_EXTERNAL: &str = "\u{E8A7}";
    pub const SPEAK: &str = "\u{E767}";
    pub const DELETE: &str = "\u{E74D}";
    pub const ID: &str = "\u{E8EC}";
    pub const EMOJI: &str = "\u{E76E}";
    pub const CHEVRON: &str = "\u{E76C}";
    pub const ADD: &str = "\u{E710}";
    pub const MORE: &str = "\u{E712}";
    pub const PLUGIN: &str = "\u{EA86}";
    pub const FILE: &str = "\u{E8A5}";
    pub const AUDIO: &str = "\u{E8D6}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const PEOPLE: &str = "\u{E716}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CLOSE: &str = "\u{E711}";
    pub const MAIL: &str = "\u{F1006}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD_NAV: &str = "\u{E72A}";
    pub const INBOX: &str = "\u{E715}";
    pub const HELP: &str = "\u{E897}";
    pub const GAME: &str = "\u{E7FC}";
    pub const PROFILE: &str = "\u{E77B}";
    pub const SEARCH: &str = "\u{E721}";
    pub const MIC: &str = "\u{E720}";
    pub const HEADPHONES: &str = "\u{E7F6}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    /// Filled star (Discord's Favourites).
    pub const STAR: &str = "\u{E735}";
    /// Discord's StarOutlineIcon (a GIF that isn't a favourite yet).
    pub const STAR_OUTLINE: &str = "\u{E734}";
    pub const NITRO: &str = "\u{E945}";
    pub const SHOP: &str = "\u{E7BF}";
    pub const QUESTS: &str = "\u{F1007}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const MUTE: &str = "\u{E74F}";
}

/// `RichText` in the bold family.
/// Discord's translucent "mod" overlay, rgba(151,151,159,`a`), blended the
/// way a browser does (see [`rgba`]).
pub fn overlay(a: f32) -> Color32 {
    modc(a.clamp(0.0, 1.0))
}

pub fn bold(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).family(FontFamily::Name(BOLD.into()))
}

/// Discord's default-avatar palette, picked from the name.
pub fn color_for(name: &str) -> Color32 {
    const COLORS: [Color32; 6] = [
        rgb(0x5865f2),
        rgb(0x757e8a),
        rgb(0x3ba55c),
        rgb(0xfaa61a),
        rgb(0xed4245),
        rgb(0xeb459f),
    ];
    let h = name.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    COLORS[(h % 6) as usize]
}

#[cfg(test)]
mod tests {
    use eframe::egui::epaint::text::{FontData, FontDefinitions, LayoutJob, LayoutSection, TextFormat};
    use eframe::egui::epaint::Fonts;
    use eframe::egui::{FontFamily, FontId};

    /// The default theme's brand shades are exactly the values RustCord used
    /// to have written in, so it doesn't change by a pixel.
    #[test]
    fn default_accent_shades_are_discords() {
        use super::rgb;
        let t = super::Theme::default();
        assert_eq!(t.accent, rgb(0x5865f2));
        assert_eq!(t.accent_hover(), rgb(0x4752c4));
        assert_eq!(t.accent_fills(), [rgb(0x5865f2), rgb(0x4452bb), rgb(0x3a48a3)]);
        assert_eq!(t.accent_light(), rgb(0x7487f8));
        assert_eq!(t.accent_text(), rgb(0x949cf7));
        assert_eq!(t.brand_shade(rgb(0xb9c8ff)), rgb(0xb9c8ff));
        for a in [26, 40, 61, 255] {
            assert_eq!(t.accent_alpha(a), super::rgba(88, 101, 242, a));
        }
    }

    /// A see-through theme colour (Discord Mica's) keeps its alpha: solid,
    /// it lies over the base's own colour, and over the see-through window
    /// the panels keep it, a surface the theme leaves alone staying solid.
    #[test]
    fn see_through_theme_colours_keep_their_alpha() {
        use super::{laid_over, Theme};
        let mut p = rencord::theme::Palette::default();
        p.0.insert("bg_tertiary", [255, 255, 255, 15]);
        p.0.insert("bg_primary", [0, 0, 0, 0]);
        p.0.insert("bg_floating", [30, 30, 30, 255]);
        let dark = Theme::preset("dark");
        let t = Theme::from_palette("dark", &p);
        assert_eq!(t.bg_primary, dark.bg_primary, "a clear chat shows the base's");
        assert_eq!(t.bg_tertiary, laid_over(dark.bg_tertiary, [255, 255, 255, 15]));
        assert!(t.bg_tertiary.r() > dark.bg_tertiary.r() && t.bg_tertiary.r() < 60, "{:?}", t.bg_tertiary);
        assert_eq!(t.bg_floating, super::rgb(0x1e1e1e));
        let g = t.with_theme_glass(&p, [32, 32, 32]);
        let glass = g.theme_glass.expect("glass");
        assert_eq!((glass.frame, glass.chat), ([255, 255, 255, 15], [0, 0, 0, 0]));
        assert_eq!(glass.sidebar, dark.bg_secondary.to_array(), "left alone, solid");
        assert_eq!(g.bg_primary, super::rgb(0x202020));
    }

    /// Cards (the profile popout, the account card, the DM profile) follow a
    /// CSS theme, see-through or not (#564): its colour for them, else its
    /// menus', else the base's own.
    #[test]
    fn cards_follow_the_css_theme() {
        use super::{rgb, Theme};
        let cards = |css: &str| {
            let p = rencord::theme::translate(css).palette;
            let solid = Theme::from_palette("dark", &p);
            let glass = solid.clone().with_theme_glass(&p, [32, 32, 32]);
            (solid.surface_high, glass.surface_high, solid.bg_floating)
        };
        let (menus, both) = (rgb(0x1e1e2e), rgb(0x313244));
        assert_eq!(cards(":root { --background-floating: #1e1e2e; }"), (menus, menus, menus));
        assert_eq!(cards(":root { --background-surface-high: #1e1e2e; }"), (menus, menus, menus));
        assert_eq!(cards(":root { --background-floating: #1e1e2e; --background-surface-high: #313244; }"), (both, both, menus));
        assert_eq!(cards(".menu_M3qk4j { background: #1e1e2e } .user-profile-popout { background: #313244 }").0, both, "the popout's class rule");
        let own = Theme::preset("dark").surface_high;
        assert_eq!(cards(":root { --background-primary: #101010; }").0, own, "left alone");
    }

    /// A theme's own accent gets shades of itself: a red accent hovers a
    /// darker red and its brand text is a lighter red.
    #[test]
    fn brand_shades_follow_the_accent() {
        let t = super::Theme { accent: super::rgb(0xe0403c), ..Default::default() };
        let hover = t.accent_hover();
        assert!(hover.r() < t.accent.r() && hover.r() > hover.g() && hover.r() > hover.b(), "{hover:?}");
        let text = t.accent_text();
        assert!(text.r() >= t.accent.r() && text.g() > t.accent.g() && text.r() > text.b(), "{text:?}");
        let [rest, hovered, pressed] = t.accent_fills();
        assert!(rest == t.accent && pressed.r() < hovered.r() && hovered.r() < rest.r());
    }

    /// An icon only Windows' own icon font has would be an empty box on Linux
    /// and macOS: each one written in the code is in RustCord's fonts.
    #[test]
    fn every_icon_is_in_rustcords_own_fonts() {
        /// (Ends of ranges, and macOS's codes for its arrow and function keys.)
        const NO_ICONS: [u32; 5] = [0xE000, 0xF700, 0xF8FF, 0xF0000, 0xFFFFD];
        let fonts = [super::DISCORD_ICONS, super::DISCORD_ICONS_FALLBACK].map(|font| ttf_parser::Face::parse(font, 0).unwrap());
        let (mut folders, mut icons) = (vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")], 0);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let Some(code) = path.extension().filter(|e| *e == "rs").and_then(|_| std::fs::read_to_string(&path).ok()) else { continue };
                for written in code.split("\\u{").skip(1) {
                    let icon = written.split('}').next().and_then(|hex| u32::from_str_radix(hex, 16).ok()).filter(|c| matches!(c, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD) && !NO_ICONS.contains(c));
                    let Some(icon) = icon.and_then(char::from_u32) else { continue };
                    icons += 1;
                    assert!(fonts.iter().any(|font| font.glyph_index(icon).is_some()), "{icon:?} in {}", path.display());
                }
            }
        }
        assert!(icons > 100, "{icons}");
    }

    /// The decorative characters servers put in their names (issue #3) have a
    /// font: Yi, Canadian syllabics, Vai, Tibetan, Bengali, historic scripts,
    /// and Windows 11's catch-all for the rest.
    #[cfg(windows)]
    #[test]
    fn decorative_characters_have_a_font() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let mut chars = String::from("꒰꒱꒷୨୧⊹⋆⟡ᐢᐟᘏꕤꔫ༄༺༻ৎ𓍯𐭩﹏・┃");
        if super::windows_fonts().join("SansSerifCollection.ttf").exists() {
            chars.push_str("𐙚᭡ꪆᰔᯓ");
        }
        let missing: String = chars.chars().filter(|c| !ctx.fonts(|f| f.has_glyph(&FontId::proportional(16.0), *c))).collect();
        assert!(missing.is_empty(), "no font for {missing}");
    }

    /// Thai letters, vowels, tone marks and digits have a font on a Mac,
    /// where Thonburi isn't in the same folder on every version (#566).
    #[cfg(target_os = "macos")]
    #[test]
    fn thai_has_a_font() {
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(super::font_definitions(&Default::default(), None));
        let _ = ctx.run(Default::default(), |_| {});
        let missing: String = "สวัสดีครับน้ำที่๑๒๓".chars().filter(|c| !ctx.fonts(|f| f.has_glyph(&FontId::proportional(16.0), *c))).collect();
        assert!(missing.is_empty(), "no font for {missing}");
    }

    /// Scripts that stand in a font of their own on Windows (only those this
    /// computer has).
    #[cfg(windows)]
    #[test]
    fn scripts_with_a_font_of_their_own_are_drawn() {
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(super::font_definitions(&Default::default(), None));
        let _ = ctx.run(Default::default(), |_| {});
        for (file, chr) in [
            ("mmrtext.ttf", 'က'),
            ("javatext.ttf", '꧁'),
            ("ntailu.ttf", 'ᦔ'),
            ("phagspa.ttf", 'ꡌ'),
            ("mvboli.ttf", '\u{786}'),
            ("simsunb.ttf", '𠀀'),
            ("SimsunExtG.ttf", '𰀀'),
        ] {
            let here = super::windows_fonts().join(file).exists();
            assert!(!here || ctx.fonts(|f| f.has_glyph(&FontId::proportional(16.0), chr)), "{chr} isn't drawn though {file} is there");
        }
    }

    /// Every script macOS has a font for has one in RustCord on a Mac, those
    /// people only decorate their names with too: Arabic, Hebrew, Hindi and
    /// most others were boxes there.
    #[cfg(target_os = "macos")]
    #[test]
    fn rare_letters_have_a_font() {
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(super::font_definitions(&Default::default(), None));
        let _ = ctx.run(Default::default(), |_| {});
        // (macOS has none for these, or one that isn't for reading.)
        let without = "\u{2e38}\u{2e19}\u{2bce}\u{16e6d}\u{a673}\u{8ea}";
        let missing: String = super::RARE.chars().filter(|c| !without.contains(*c) && !ctx.fonts(|f| f.has_glyph(&FontId::proportional(16.0), *c))).collect();
        assert!(missing.is_empty(), "no font for {missing} ({})", missing.escape_unicode());
    }

    /// A variable font (every weight in one file) is drawn in the weight
    /// asked for, hinted too: bold came out regular.
    #[test]
    #[cfg(windows)]
    fn a_variable_font_is_hinted_in_its_weight() {
        use eframe::egui::epaint::text::hinted::Hinted;
        // (Windows 10 and 11 come with it.)
        let Ok(file) = std::fs::read(r"C:\Windows\Fonts\bahnschrift.ttf") else { return };
        let file: &'static [u8] = file.leak();
        let ink = |weight| {
            let hinted = Hinted::new(file, 0, 16.0, Some(weight)).expect("Bahnschrift carries hinting");
            hinted.raster(hinted.glyph_id('n').unwrap(), 1.0).unwrap().coverage.iter().sum::<f32>()
        };
        let (regular, bold) = (ink(400), ink(700));
        assert!(bold > regular * 1.2, "{regular} regular, {bold} bold");
    }

    /// Hinting makes letters a whole number of pixels tall, as Chrome draws
    /// Discord's text: Journal's x-height at 16 px is 9 px (8.66 px unhinted).
    #[test]
    fn hinted_letters_fill_whole_pixels() {
        use eframe::egui::epaint::text::hinted::Hinted;
        let hinted = Hinted::new(include_bytes!("../fonts/dns/dns16-Journal.ttf"), 0, 16.0, None).expect("Journal carries hinting");
        let x = hinted.raster(hinted.glyph_id('x').unwrap(), 1.0).unwrap();
        assert_eq!((x.min_y, x.height), (-9, 9));
    }

    /// A glyph drawn a quarter, half or three quarters of a pixel to the
    /// right (subpixel positioning) has the same amount of ink as the
    /// unshifted one. The "Y" and "V" at 12.5 px used to come out as a filled
    /// box with the letter cut out when shifted by 0.75 px: their left edge
    /// then sits exactly on a pixel border.
    #[test]
    fn shifted_glyphs_keep_their_ink() {
        for (face, bytes) in super::HANKEN_GROTESK.into_iter().enumerate() {
            let mut defs = FontDefinitions::default();
            defs.font_data.insert("ui".into(), FontData::from_static(bytes));
            defs.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
            let fonts = Fonts::new(1.0, 8192, defs);
            let ink = |c: char, size: f32, shift: f32| -> f32 {
                let text = c.to_string();
                let job = LayoutJob {
                    sections: vec![LayoutSection {
                        leading_space: shift,
                        byte_range: 0..text.len(),
                        format: TextFormat { font_id: FontId::proportional(size), ..Default::default() },
                    }],
                    text,
                    ..Default::default()
                };
                let galley = fonts.layout_job(job);
                let uv = galley.rows[0].glyphs[0].uv_rect;
                let image = fonts.image();
                let mut sum = 0.0;
                for y in uv.min[1]..uv.max[1] {
                    for x in uv.min[0]..uv.max[0] {
                        // (The atlas keeps opacity: back to coverage.)
                        let opacity = image.pixels[y as usize * image.size[0] + x as usize];
                        sum += (opacity as f32 / 255.0).powf(1.0 / eframe::egui::epaint::FontImage::GAMMA);
                    }
                }
                sum
            };
            for size in [10.0, 11.0, 12.0, 12.5, 13.0, 14.0, 15.0, 16.0, 20.0, 24.0] {
                for c in ('A'..='Z').chain('a'..='z').chain('0'..='9') {
                    let base = ink(c, size, 0.0);
                    for shift in [0.25, 0.5, 0.75] {
                        let shifted = ink(c, size, shift);
                        assert!(
                            (shifted - base).abs() <= base * 0.1 + 0.5,
                            "face {face}: {c:?} at {size} px shifted {shift} px has ink {shifted}, unshifted {base}"
                        );
                    }
                }
            }
        }
    }

    /// A right-to-left word inside left-to-right text runs right to left,
    /// and the cursor goes on the side of a character it starts on. (egui's
    /// own fonts have no Hebrew: its letters are replacement boxes, which is
    /// enough for their order.)
    #[test]
    fn right_to_left_text_is_reordered() {
        let fonts = Fonts::new(1.0, 1024, FontDefinitions::default());
        let text = "ab \u{5d0}\u{5d1}\u{5d2} cd";
        let galley = fonts.layout_job(LayoutJob::single_section(text.into(), TextFormat::default()));
        let row = &galley.rows[0];
        assert_eq!(row.text(), text);
        let x: Vec<f32> = row.glyphs.iter().map(|g| g.pos.x).collect();
        assert!(x[0] < x[1] && x[1] < x[2] && x[2] < x[5] && x[5] < x[4] && x[4] < x[3] && x[3] < x[6], "{x:?}");
        assert!(row.glyphs[3].is_rtl() && !row.glyphs[0].is_rtl() && !row.glyphs[6].is_rtl());
        assert_eq!(row.x_offset(3), row.glyphs[3].max_x());
        // A right-to-left letter's right half is before it, its left half after.
        assert_eq!(row.char_at(row.glyphs[3].max_x() - 0.5), 3);
        assert_eq!(row.char_at(row.glyphs[3].pos.x + 0.5), 4);
        assert_eq!(row.char_at(row.glyphs[5].pos.x + 0.5), 6);

        // Left-to-right text keeps its order and level.
        let galley = fonts.layout_job(LayoutJob::single_section("Hello, world".into(), TextFormat::default()));
        assert!(galley.rows[0].glyphs.iter().all(|g| g.bidi_level == 0));
        assert!(galley.rows[0].glyphs.windows(2).all(|w| w[0].pos.x < w[1].pos.x));
    }

    /// An emoji is one character to the mouse and the keyboard, whatever it is
    /// written with: a cursor has two places around it and none inside.
    #[test]
    fn an_emoji_is_one_character() {
        use eframe::egui::{epaint::text::cursor::CCursor, TextBuffer as _};
        let fonts = Fonts::new(1.0, 1024, FontDefinitions::default());
        for (text, stops) in [
            // One of seven characters and one of two, then two flags.
            ("a\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}\u{2764}\u{fe0f}b", vec![0, 1, 8, 10, 11]),
            ("\u{1f1e9}\u{1f1ea}\u{1f1eb}\u{1f1f7}", vec![0, 2, 4]),
            // Hands that are only an emoji with a skin tone behind them.
            ("a\u{270c}\u{1f3fd}\u{261d}\u{1f3ff}b", vec![0, 1, 3, 5, 6]),
            // Between Hebrew letters: it starts on its right.
            ("\u{5d0}\u{1f468}\u{200d}\u{1f469}\u{5d1}", vec![0, 1, 4, 5]),
        ] {
            let galley = fonts.layout_job(LayoutJob::single_section(text.into(), TextFormat::default()));
            let row = &galley.rows[0];
            let at = |i| galley.from_ccursor(CCursor::new(i));
            for side in stops.windows(2) {
                let (before, after) = (row.x_offset(side[0]), row.x_offset(side[1]));
                assert!((after - before).abs() > 4.0, "{text}, {side:?}: no room");
                // A click goes to the nearer side.
                let inward = (after - before).signum();
                assert_eq!((row.char_at(before + inward), row.char_at(after - inward)), (side[0], side[1]), "{text}");
                assert_eq!(galley.cursor_right_one_character(&at(side[0])).ccursor.index, side[1], "{text}");
                assert_eq!(galley.cursor_left_one_character(&at(side[1])).ccursor.index, side[0], "{text}");
                let rest: String = text.chars().enumerate().filter(|(i, _)| !(side[0]..side[1]).contains(i)).map(|(_, c)| c).collect();
                let (mut backspace, mut delete) = (text.to_string(), text.to_string());
                assert_eq!(backspace.delete_previous_char(CCursor::new(side[1])).index, side[0]);
                assert_eq!(delete.delete_next_char(CCursor::new(side[0])).index, side[0]);
                assert_eq!((backspace, delete), (rest.clone(), rest));
            }
        }
        // A joiner with nothing to join takes no line break or letter with it.
        for (after, left) in [("\n", ""), ("x", "")] {
            let mut text = format!("\u{1f44d}\u{200d}{after}");
            assert_eq!(text.delete_previous_char(CCursor::new(3)).index, 2);
            assert_eq!(text, format!("\u{1f44d}\u{200d}{left}"));
        }
    }

    /// The up and down arrows stop beside an emoji as well, where the same
    /// column or x of the other row is inside one.
    #[test]
    fn up_and_down_stop_beside_an_emoji() {
        use eframe::egui::epaint::{emoji::emoji_at, text::cursor::CCursor};
        let fonts = Fonts::new(1.0, 1024, FontDefinitions::default());
        let layout = |text: &str| fonts.layout_job(LayoutJob::single_section(text.into(), TextFormat::default()));
        let galley = layout("x\n\u{1f1e9}\u{1f1ea}");
        assert_eq!(galley.cursor_down_one_row(&galley.from_ccursor(CCursor::new(1))).ccursor.index, 2);
        let galley = layout("\u{1f1e9}\u{1f1ea}\nx");
        assert_eq!(galley.cursor_up_one_row(&galley.from_ccursor(CCursor::new(4))).ccursor.index, 0);
        let text = "ab\u{1f1e9}\u{1f1ea}cde\n\u{1f468}\u{200d}\u{1f469}\u{1f467}xyz\nw\u{270c}\u{1f3fd}\u{2764}\u{fe0f}";
        let galley = layout(text);
        for i in 0..=text.chars().count() {
            let from = galley.from_ccursor(CCursor::new(i));
            for to in [galley.cursor_up_one_row(&from), galley.cursor_down_one_row(&from)] {
                let to = to.ccursor.index;
                assert!(emoji_at(text, to).is_none_or(|emoji| emoji.start == to), "from {i} to {to}");
            }
        }
    }

    /// The same for text drawn as one picture (a custom emoji in the message
    /// box), which never breaks over two rows either.
    #[test]
    fn a_picture_in_text_is_one_character() {
        for (before, zoom) in ["some words ", "word"].into_iter().flat_map(|b| [0.75, 1.0, 1.1, 1.25, 1.5].map(|z| (b, z))) {
            let fonts = Fonts::new(zoom, 1024, FontDefinitions::default());
            let mut job = LayoutJob::default();
            job.append(before, 0.0, TextFormat::default());
            job.append("<:smile_a:123>", 0.0, TextFormat { picture: 22.0, ..Default::default() });
            job.append("and more.", 0.0, TextFormat::default());
            let first = before.len();
            let end = first + "<:smile_a:123>".len();
            for width in (40..=240).step_by(4) {
                job.wrap.max_width = width as f32;
                let galley = fonts.layout_job(job.clone());
                let mut start = 0;
                for row in &galley.rows {
                    let next = start + row.glyphs.len();
                    assert!(next <= first || end <= next, "{before:?} breaks inside at {width}, zoom {zoom}");
                    if (start..next).contains(&first) {
                        let left = row.x_offset(first - start);
                        assert_eq!(row.glyphs[end - 1 - start].max_x(), left + 22.0);
                        assert_eq!((row.char_at(left + 1.0), row.char_at(left + 21.0)), (first - start, end - start));
                    }
                    start = next;
                }
                assert_eq!(start, job.text.len());
            }
        }
        // Seven that fill the row to the last point.
        let one = "<:smile:123>";
        let mut job = LayoutJob::default();
        for _ in 0..7 {
            job.append(one, 0.0, TextFormat { picture: 22.0, ..Default::default() });
        }
        job.wrap.max_width = 154.0;
        for zoom in [0.75, 1.0, 1.1, 1.25, 1.5] {
            let galley = Fonts::new(zoom, 1024, FontDefinitions::default()).layout_job(job.clone());
            assert!(galley.rows.iter().all(|row| row.glyphs.len() % one.len() == 0), "zoom {zoom}");
        }
        // Between Hebrew letters its brackets aren't drawn turned round, with
        // a width of their own.
        let mut job = LayoutJob::default();
        job.append("\u{5d0}", 0.0, TextFormat::default());
        job.append("<:12:123>", 0.0, TextFormat { picture: 22.0, ..Default::default() });
        job.append("\u{5d1}", 0.0, TextFormat::default());
        let galley = Fonts::new(1.0, 1024, FontDefinitions::default()).layout_job(job);
        let widths = galley.rows[0].glyphs.iter().filter(|g| g.section_index == 1).map(|g| g.advance_width);
        assert_eq!(widths.sum::<f32>(), 22.0);
    }

    /// A word taken with a double-click or Ctrl and an arrow ends beside an
    /// emoji, not between its characters (these start with punctuation).
    #[test]
    fn a_word_ends_beside_an_emoji() {
        use eframe::egui::{epaint::text::cursor::CCursor, text_selection::text_cursor_state::*};
        let text = "hi \u{203c}\u{fe0f} #\u{fe0f}\u{20e3} you";
        for (at, word) in [(0, 0..2), (3, 3..5), (4, 3..5), (6, 6..9), (7, 6..9), (8, 6..9), (10, 10..13)] {
            let [start, end] = select_word_at(text, CCursor::new(at)).sorted();
            assert_eq!(start.index..end.index, word, "at {at}");
        }
        let inside = |i| (4..5).contains(&i) || (7..9).contains(&i);
        for i in 0..=text.chars().count() {
            assert!(!inside(ccursor_next_word(text, CCursor::new(i)).index), "next from {i}");
            assert!(!inside(ccursor_previous_word(text, CCursor::new(i)).index), "previous from {i}");
        }
    }

    /// A font a theme names is drawn in front of RustCord's, its own bold
    /// and italic faces for bold and italic text, and in code too (#45).
    #[cfg(windows)]
    #[test]
    fn a_theme_font_is_drawn() {
        use crate::system_fonts::{Found, Lookup, Use};
        let Found::Family(times) = Lookup::new().find(&["Times New Roman".into()], Use::Text) else { panic!("Times New Roman is installed on Windows") };
        let width = |ctx: &eframe::egui::Context, family: FontFamily| {
            let _ = ctx.run(Default::default(), |_| {});
            let text = "The quick brown fox jumps over the lazy dog";
            ctx.fonts(|f| f.layout_job(LayoutJob::simple_singleline(text.into(), FontId::new(16.0, family), Default::default())).rect.width())
        };
        let themed = eframe::egui::Context::default();
        // (Not install_fonts: that would change the fonts of the other tests.)
        super::install_font_definitions(&themed, &super::ThemeFont { text: Some(times.clone()), code: Some(times.clone()), ..Default::default() });
        // The same text in one of Times New Roman's faces alone.
        let alone = |weight, italic| {
            let mut fonts = FontDefinitions::default();
            fonts.font_data.insert("face".into(), FontData::from_owned(std::fs::read(&times.nearest(weight, italic).path).unwrap()));
            fonts.families.insert(FontFamily::Proportional, vec!["face".into()]);
            let ctx = eframe::egui::Context::default();
            ctx.set_fonts(fonts);
            width(&ctx, FontFamily::Proportional)
        };
        let (regular, bold, italic) = (alone(400, false), alone(700, false), alone(400, true));
        assert!((bold - regular).abs() > 1.0 && (italic - regular).abs() > 1.0, "{regular} {bold} {italic}");
        for (family, face) in [
            (FontFamily::Proportional, regular),
            // Semibold (600) and bold (700) both take Times' bold, as in a browser.
            (FontFamily::Name(super::BOLD.into()), bold),
            (FontFamily::Name(super::STRONG.into()), bold),
            (FontFamily::Name(super::ITALIC.into()), italic),
            (FontFamily::Monospace, regular),
        ] {
            let drawn = width(&themed, family.clone());
            assert!((drawn - face).abs() < 0.01, "{family:?}: {drawn}, Times New Roman's face {face}");
        }
    }

    /// Chinese, Japanese and Korean characters come from the interface
    /// language's font first, as Chrome draws Discord in your locale; in the
    /// other languages the fonts keep their order.
    #[test]
    fn cjk_fonts_follow_the_language() {
        use super::{fallback_fonts, Cjk, Fallback};
        #[cfg(not(target_os = "linux"))]
        let cjk = |language| fallback_fonts(language).into_iter().filter(|f| Cjk::of_font(f.key).is_some()).map(|f| f.key).collect::<Vec<_>>();
        let others = |fonts: &[Fallback]| fonts.iter().filter(|f| Cjk::of_font(f.key).is_none()).map(|f| f.key).collect::<Vec<_>>();
        // Only the CJK fonts move, and they stand together.
        for language in [None].into_iter().chain(Cjk::ALL.map(Some)) {
            let fonts = fallback_fonts(language);
            let at: Vec<usize> = (0..fonts.len()).filter(|&i| Cjk::of_font(fonts[i].key).is_some()).collect();
            assert!(at.windows(2).all(|w| w[1] == w[0] + 1), "{language:?}: {at:?}");
            assert_eq!(others(&fonts), others(&fallback_fonts(None)), "{language:?}");
        }
        assert_eq!(fallback_fonts(None).iter().map(|f| (f.key, f.path, f.primary)).collect::<Vec<_>>(), super::SYSTEM_FALLBACKS);
        #[cfg(windows)]
        {
            assert_eq!(cjk(None), ["yu-gothic", "meiryo", "malgun", "microsoft-jhenghei", "microsoft-yahei"]);
            assert_eq!(cjk(Some(Cjk::Japanese)), ["meiryo", "yu-gothic", "malgun", "microsoft-jhenghei", "microsoft-yahei"]);
            assert_eq!(cjk(Some(Cjk::Korean)), ["malgun", "yu-gothic", "meiryo", "microsoft-jhenghei", "microsoft-yahei"]);
            assert_eq!(cjk(Some(Cjk::TraditionalChinese)), ["microsoft-jhenghei", "microsoft-yahei", "yu-gothic", "meiryo", "malgun"]);
            assert_eq!(cjk(Some(Cjk::SimplifiedChinese)), ["microsoft-yahei", "microsoft-jhenghei", "yu-gothic", "meiryo", "malgun"]);
            let meiryo = fallback_fonts(Some(Cjk::Japanese)).into_iter().find(|f| f.key == "meiryo").and_then(|f| f.face);
            assert_eq!(meiryo, Some("Meiryo"));
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(cjk(None), ["hiragino-sans-gb", "apple-sd-gothic-neo"]);
            assert_eq!(cjk(Some(Cjk::Korean)), ["apple-sd-gothic-neo", "hiragino-sans-gb"]);
            assert_eq!(cjk(Some(Cjk::TraditionalChinese)), cjk(None));
        }
        #[cfg(target_os = "linux")]
        {
            let face = |language| fallback_fonts(language).into_iter().find(|f| f.key == "noto-cjk").and_then(|f| f.face);
            assert_eq!(face(None), Some("Noto Sans CJK JP"));
            assert_eq!(face(Some(Cjk::Japanese)), face(None));
            assert_eq!(face(Some(Cjk::TraditionalChinese)), Some("Noto Sans CJK TC"));
        }
    }

    /// A Chinese sentence is drawn in one font, so its characters are all
    /// the same height: in Traditional Chinese 查 (Yu Gothic lacks it) used
    /// to come from JhengHei between Yu Gothic's characters (on the zh-TW
    /// Notifications settings), in Simplified 请求 from YaHei.
    #[cfg(windows)]
    #[test]
    fn chinese_is_drawn_in_one_font() {
        use super::Cjk;
        let fonts_drawing = |language, text: &str| {
            let ctx = eframe::egui::Context::default();
            ctx.set_fonts(super::font_definitions(&Default::default(), language));
            fonts_drawing(&ctx, text)
        };
        for (language, text) in [(Cjk::TraditionalChinese, "當你沒有查看私人訊息"), (Cjk::SimplifiedChinese, "已接受你的好友请求。")] {
            assert!(fonts_drawing(None, text) > 1, "{text}: two fonts in English");
            assert_eq!(fonts_drawing(Some(language), text), 1, "{text}");
        }
    }

    /// How many fonts draw `text` (each has an ascent and a height of its own).
    #[cfg(windows)]
    fn fonts_drawing(ctx: &eframe::egui::Context, text: &str) -> usize {
        let _ = ctx.run(Default::default(), |_| {});
        let galley = ctx.fonts(|f| f.layout_job(LayoutJob::simple_singleline(text.into(), FontId::proportional(16.0), Default::default())));
        let mut fonts: Vec<(u32, u32)> = galley.rows[0].glyphs.iter().map(|g| (g.font_impl_ascent.to_bits(), g.font_impl_height.to_bits())).collect();
        fonts.sort_unstable();
        fonts.dedup();
        fonts.len()
    }

    /// Discord's locale arrives with READY, after the fonts were first
    /// installed in English: they are installed again for it.
    #[cfg(windows)]
    #[test]
    fn fonts_follow_a_language_that_arrives_later() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts_for(&ctx, &Default::default(), None);
        let text = "當你沒有查看私人訊息";
        assert!(fonts_drawing(&ctx, text) > 1);
        super::follow_language(&ctx, Some(super::Cjk::TraditionalChinese));
        assert_eq!(fonts_drawing(&ctx, text), 1);
    }

    /// Japanese next to Latin letters sits on gg sans' baseline, not 4 px
    /// above it: Yu Gothic (whose line gap is half an em) is drawn half its
    /// gap lower; the CJK fonts without a gap are left where they were.
    #[cfg(windows)]
    #[test]
    fn cjk_fonts_sit_on_the_baseline() {
        let lowered = |file: &str| super::centred_without_line_gap(super::font_file(super::windows_fonts().join(file), super::Pick::At(0)).unwrap()).tweak.y_offset_factor;
        assert!((lowered("YuGothR.ttc") - 0.25).abs() < 0.001, "{}", lowered("YuGothR.ttc"));
        for file in ["malgun.ttf", "msjh.ttc", "msyh.ttc"] {
            assert_eq!(lowered(file), 0.0, "{file}");
        }
        let fonts = super::font_definitions(&Default::default(), None);
        assert_eq!(fonts.font_data["yu-gothic"].tweak.y_offset_factor, lowered("YuGothR.ttc"));
    }

    /// A collection's face is found by its family name (on Linux, Noto Sans
    /// CJK's face for the language).
    #[cfg(windows)]
    #[test]
    fn a_face_is_found_by_its_name() {
        let jhenghei = super::font_file(super::windows_fonts().join("msjh.ttc"), super::Pick::At(0)).unwrap();
        assert_eq!(super::face_named(&jhenghei.font, "Microsoft JhengHei"), Some(0));
        assert_eq!(super::face_named(&jhenghei.font, "Microsoft JhengHei UI"), Some(1));
        assert_eq!(super::face_named(&jhenghei.font, "Noto Sans CJK TC"), None);
    }

    /// Noto Sans CJK, where installed, has a face for each language.
    #[cfg(target_os = "linux")]
    #[test]
    fn noto_sans_cjk_has_each_languages_face() {
        use super::Cjk;
        let installed = super::SYSTEM_FALLBACKS.iter().filter(|(key, ..)| key.starts_with("noto-cjk")).find_map(|(_, path, _)| super::font_file(path, super::Pick::At(0)));
        let Some(noto) = installed else { return };
        for language in Cjk::ALL {
            assert!(super::face_named(&noto.font, Cjk::noto_face(Some(language))).is_some(), "{language:?}");
        }
    }

    /// The letters of "fancy text" names (𝐑𝐮𝐥𝐞𝐬, 𝒲ℯ𝓁𝒸ℴ𝓂ℯ, 𝕎𝕖𝕝𝕔𝕠𝕞𝕖) are math
    /// letters, those kept among the Letterlike Symbols too; other symbols
    /// and small capitals are not (#286).
    #[test]
    fn fancy_letters_are_math_letters() {
        assert!("𝐑𝐮𝐥𝐞𝐬𝒲𝓁𝒸𝓂𝕎𝕖𝕝𝕔𝕠𝕞𝔚𝔢𝙒𝙚𝚆𝚎𝟘𝟿".chars().all(super::math_letters));
        assert!("ℎℬℰℱℋℐℒℳℛℯℊℴℭℌℑℜℨℂℍℕℙℚℝℤ".chars().all(super::math_letters));
        assert!(!"Rules ™ ℃ № ℹ ᴡᴇʟᴄᴏᴍᴇ ・ ✦".chars().any(super::math_letters));
    }

    /// Noto Sans Math is asked before the other fallbacks (DejaVu Sans has
    /// some math letters) and, where installed, has every letter of a fancy
    /// name, so the name is drawn in one font (#286).
    #[cfg(target_os = "linux")]
    #[test]
    fn noto_sans_math_draws_fancy_names() {
        let first: Vec<&str> = super::SYSTEM_FALLBACKS.iter().take_while(|(_, _, primary)| *primary).map(|(key, ..)| *key).collect();
        assert_eq!(first, ["noto-math", "noto-math-arch", "noto-math-fedora"]);
        let installed = super::SYSTEM_FALLBACKS.iter().filter(|(key, ..)| key.starts_with("noto-math")).find_map(|(_, path, _)| super::font_file(path, super::Pick::At(0)));
        let Some(math) = installed else { return };
        let face = ttf_parser::Face::parse(&math.font, 0).unwrap();
        for c in "𝐑𝐮𝐥𝐞𝐬𝒲ℯ𝓁𝒸ℴ𝓂𝕎𝕖𝕝𝕔𝕠𝕞𝔚𝔢𝙒𝙚𝚆𝚎".chars() {
            assert!(face.glyph_index(c).is_some(), "{c}");
        }
    }

    /// Files as fontconfig would list them, with the characters given.
    #[cfg(windows)]
    fn fallback(path: std::path::PathBuf, index: u32, rare: &str) -> super::FallbackFile {
        super::FallbackFile { path, index, rare: rare.chars().collect() }
    }

    /// fontconfig's fallback list, read: the files egui can draw, each face
    /// once (a variable font's named instances are its one face), in order,
    /// with which of the rare characters each draws.
    #[test]
    fn fontconfig_lists_the_fonts_egui_can_draw() {
        let listing = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf\t0\t20-7e a0-ff 2605 2720-27ff 1d400-1d7ff\n\
            /usr/share/fonts/truetype/ancient-scripts/Symbola_hint.ttf\t0\t\n\
            /usr/share/fonts/X11/misc/6x13-ISO8859-1.pcf.gz\t0\n\
            /usr/share/fonts/X11/Type1/c0648bt_.pfb\t0\n\
            /usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc\t2\n\
            /usr/share/fonts/google-noto-vf/NotoSans[wght].ttf\t65536\n\
            /usr/share/fonts/google-noto-vf/NotoSans[wght].ttf\t131072\n\
            /usr/share/fonts/noto/NotoSansCanadianAboriginal-Regular.ttf\t0\t20 1400-167f 18b0-18f5\n\
            /usr/share/fonts/truetype/droid/DroidSansFallbackFull.TTF\t0\n\
            \n\
            not a line fc-match writes\n";
        let files: Vec<(String, u32, String)> = super::fc_match_files(listing).into_iter().map(|f| (f.path.display().to_string(), f.index, f.rare.into_iter().collect())).collect();
        let expected = [
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0, "✦✧✩★❀❥➤⟡⟢𝐀𝓐"),
            ("/usr/share/fonts/truetype/ancient-scripts/Symbola_hint.ttf", 0, ""),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2, ""),
            ("/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf", 0, ""),
            ("/usr/share/fonts/noto/NotoSansCanadianAboriginal-Regular.ttf", 0, "ᗜᐢᘏ"),
            ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.TTF", 0, ""),
        ];
        assert_eq!(files, expected.map(|(path, index, rare)| (path.to_string(), index, rare.to_string())));
    }

    /// The last-resort fonts come after all of RustCord's own: a face already
    /// there (Segoe UI Symbol) isn't added twice, one used for a script alone
    /// (Arial, for Hebrew and Arabic) is, and files egui can't read are left out.
    #[cfg(windows)]
    #[test]
    fn last_resort_fonts_come_after_the_others() {
        let mut fonts = super::font_definitions(&Default::default(), None);
        let proportional = fonts.families[&FontFamily::Proportional].clone();
        let monospace = fonts.families[&FontFamily::Monospace].clone();
        let dir = super::windows_fonts();
        let not_a_font = std::env::current_exe().unwrap();
        let files = [(dir.join("seguisym.ttf"), 0), (dir.join("cambria.ttc"), 1), (dir.join("no-such-font.ttf"), 0), (not_a_font, 0), (dir.join("cambria.ttc"), 1), (dir.join("arial.ttf"), 0)].map(|(path, index)| fallback(path, index, ""));
        assert_eq!(super::add_last_resort_fonts(&mut fonts, &files), 2);
        let added = [format!("fallback:{}#1", dir.join("cambria.ttc").display()), format!("fallback:{}#0", dir.join("arial.ttf").display())];
        for (family, before) in [(FontFamily::Proportional, proportional), (FontFamily::Monospace, monospace)] {
            let after = &fonts.families[&family];
            assert_eq!(after[..before.len()], before[..], "{family:?}");
            assert_eq!(after[before.len()..], added, "{family:?}");
        }
        assert_eq!(fonts.font_data[&added[0]].index, 1);
        // egui loads every face in the list as it lays text out, and panics
        // on one it can't read.
        let ctx = eframe::egui::Context::default();
        ctx.set_fonts(fonts);
        assert_eq!(fonts_drawing(&ctx, "abc"), 1);
    }

    /// However many fallback fonts fontconfig lists, at most
    /// `MAX_LAST_RESORT_FONTS` are added, besides one that alone has a rare
    /// letter, last as it is (#718).
    #[cfg(windows)]
    #[test]
    fn last_resort_fonts_are_capped() {
        let mut files: Vec<super::FallbackFile> = std::fs::read_dir(super::windows_fonts())
            .unwrap()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ttf")) && !p.ends_with("gadugi.ttf"))
            .map(|p| fallback(p, 0, ""))
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        assert!(files.len() > 2 * super::MAX_LAST_RESORT_FONTS, "{} fonts", files.len());
        let mut fonts = super::font_definitions(&Default::default(), None);
        let before = fonts.families[&FontFamily::Proportional].len();
        assert_eq!(super::add_last_resort_fonts(&mut fonts, &files), super::MAX_LAST_RESORT_FONTS);
        assert_eq!(fonts.families[&FontFamily::Proportional].len(), before + super::MAX_LAST_RESORT_FONTS);

        // Gadugi, which has the Canadian syllabics, after all of those.
        let gadugi = super::windows_fonts().join("gadugi.ttf");
        files.push(fallback(gadugi.clone(), 0, "ᗜᐢᘏ"));
        // (A file that isn't one after all, though listed with them, doesn't count.)
        files.insert(0, fallback(std::env::current_exe().unwrap(), 0, "ᗜᐢᘏ"));
        let mut fonts = FontDefinitions::default();
        assert_eq!(super::add_last_resort_fonts(&mut fonts, &files), super::MAX_LAST_RESORT_FONTS + 1);
        assert_eq!(fonts.families[&FontFamily::Proportional].last(), Some(&format!("fallback:{}#0", gadugi.display())));
    }

    /// egui panics on a font it can't read or that has no height, and a
    /// damaged collection can claim billions of faces.
    #[test]
    fn damaged_fonts_are_left_out() {
        let endless = b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff\x00\x00\x00\x0c";
        assert!(super::regular_face(endless).is_none() && super::face_named(endless, "Arial").is_none() && !super::drawable(endless, 0));
        let whole = super::HANKEN_GROTESK[0];
        assert!(super::drawable(whole, 0));
        // Its height, in each place a font gives one.
        let mut flat = whole.to_vec();
        for (tag, at) in [(b"hhea", 4), (b"OS/2", 68), (b"OS/2", 74)] {
            let records = ttf_parser::RawFace::parse(whole, 0).unwrap().table_records;
            let table = records.into_iter().find(|r| r.tag == ttf_parser::Tag::from_bytes(tag)).unwrap().offset as usize;
            flat[table + at..][..4].fill(0);
        }
        assert!(ttf_parser::Face::parse(&flat, 0).is_ok() && !super::drawable(&flat, 0));
    }

    /// fontconfig's fallback fonts are files on this PC.
    #[cfg(target_os = "linux")]
    #[test]
    fn fontconfig_fallbacks_are_installed_fonts() {
        let files = super::fontconfig_fallbacks();
        for file in files {
            assert!(file.path.is_file(), "{}", file.path.display());
        }
        // (Its charsets are read as it writes them: some font has a star.)
        assert!(files.is_empty() || files.iter().any(|f| !f.rare.is_empty()));
    }

    /// Arabic letters join (issue #13: a word came out as separate letters):
    /// shaped, from Arial as in Chrome, and laid out right to left.
    #[cfg(windows)]
    #[test]
    fn arabic_letters_join() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: FontId::proportional(16.0), ..Default::default() };
        let layout = |text: &str| ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format.clone())));

        let word = "\u{633}\u{644}\u{627}\u{645}"; // salam
        let galley = layout(word);
        let row = &galley.rows[0];
        assert_eq!(row.text(), word);
        assert!(row.glyphs.iter().all(|g| g.is_rtl()));
        // The first letter is the rightmost.
        let lefts: Vec<f32> = row.glyphs.iter().filter(|g| 0.0 < g.advance_width).map(|g| g.pos.x).collect();
        assert!(lefts.windows(2).all(|w| w[0] > w[1]), "{lefts:?}");
        // Joined letters take other forms, so other widths, than alone.
        let alone: f32 = word.chars().map(|c| layout(&c.to_string()).rows[0].glyphs[0].advance_width).sum();
        let joined: f32 = row.glyphs.iter().map(|g| g.advance_width).sum();
        assert!((joined - alone).abs() > 1.0, "joined {joined}, alone {alone}");
        // As wide as Chrome draws it with Discord's font list (measured on
        // Discord web: 30.188 px).
        let galley = layout("\u{645}\u{631}\u{62d}\u{628}\u{627}");
        assert!((galley.rows[0].rect.width() - 30.188).abs() < 0.6, "{}", galley.rows[0].rect.width());
    }

    /// Arabic still joins when its colour changes letter by letter: a styled
    /// display name is a section per letter (`ui::name_job`), and each letter
    /// was shaped alone, so a name came out as standalone letters. Now a word
    /// lays out exactly as in one section, right to left inside
    /// left-to-right text, and each letter keeps its own section (colour).
    #[cfg(windows)]
    #[test]
    fn arabic_joins_across_sections() {
        use eframe::egui::Color32;
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let font = FontId::proportional(16.0);
        let format = |color| TextFormat::simple(font.clone(), color);
        // "ab اخر حباية cd"
        let text = "ab \u{627}\u{62e}\u{631} \u{62d}\u{628}\u{627}\u{64a}\u{629} cd";
        let whole = ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format(Color32::WHITE))));
        let mut job = LayoutJob::default();
        for (i, c) in text.chars().enumerate() {
            job.append(&c.to_string(), 0.0, format(if i % 2 == 0 { Color32::RED } else { Color32::BLUE }));
        }
        let split = ctx.fonts(|f| f.layout_job(job));
        let (one, per_letter) = (&whole.rows[0], &split.rows[0]);
        assert_eq!(per_letter.text(), text);
        for (i, (a, b)) in one.glyphs.iter().zip(&per_letter.glyphs).enumerate() {
            assert_eq!(b.section_index as usize, i, "{:?} keeps its own colour", b.chr);
            assert_eq!(a.bidi_level, b.bidi_level, "{:?}", b.chr);
            // (Latin letters in sections of their own aren't kerned, so only
            // the right-to-left run is compared picture for picture.)
            if b.is_rtl() {
                assert_eq!((a.pos.x, a.advance_width, a.uv_rect), (b.pos.x, b.advance_width, b.uv_rect), "{:?}", b.chr);
            }
        }
        // The Arabic is right to left (level 1), the rest left to right, and
        // a word's first letter is its rightmost.
        let level = |c: char| per_letter.glyphs[text.chars().position(|x| x == c).unwrap()].bidi_level;
        assert_eq!((level('a'), level('\u{627}'), level('\u{62d}'), level('c')), (0, 1, 1, 0));
        let x = |i: usize| per_letter.glyphs[i].pos.x;
        assert!(x(3) > x(4) && x(4) > x(5) && x(7) > x(8), "{:?}", per_letter.glyphs.iter().map(|g| g.pos.x).collect::<Vec<_>>());
        // Joined forms: beh between two letters is far narrower than alone.
        let alone = ctx.fonts(|f| f.layout_job(LayoutJob::single_section("\u{628}".into(), format(Color32::WHITE)))).rows[0].glyphs[0].advance_width;
        assert!(per_letter.glyphs[8].advance_width < alone - 2.0, "beh joined {}, alone {alone}", per_letter.glyphs[8].advance_width);
    }

    /// Where the font changes inside an Arabic word (part of it bold), the
    /// letters on both sides keep the forms the whole word gives them, as in
    /// a browser, instead of ending and starting the word there.
    #[cfg(windows)]
    #[test]
    fn arabic_joins_across_a_font_change() {
        use eframe::egui::Color32;
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let regular = TextFormat::simple(FontId::proportional(16.0), Color32::WHITE);
        let bold = TextFormat::simple(super::bold_font(16.0), Color32::WHITE);
        // "كلمة", its last two letters bold.
        let (head, tail) = ("\u{643}\u{644}", "\u{645}\u{629}");
        let mut job = LayoutJob::default();
        job.append(head, 0.0, regular.clone());
        job.append(tail, 0.0, bold.clone());
        let advances = |job: LayoutJob| ctx.fonts(|f| f.layout_job(job)).rows[0].glyphs.iter().map(|g| g.advance_width).collect::<Vec<f32>>();
        let mixed = advances(job);
        let word = |format: &TextFormat| advances(LayoutJob::single_section(format!("{head}{tail}"), format.clone()));
        let (all_regular, all_bold) = (word(&regular), word(&bold));
        // Lam joins on to meem, meem on to lam (their forms inside the word).
        assert_eq!(mixed[1], all_regular[1], "{mixed:?} {all_regular:?}");
        assert_eq!(mixed[2], all_bold[2], "{mixed:?} {all_bold:?}");
        // At a word's end the same letters take other forms.
        let ended = advances(LayoutJob::single_section(head.into(), regular.clone()));
        assert_ne!(ended[1], mixed[1]);
    }

    /// Bengali and the other scripts of South and South-East Asia are shaped
    /// (PR #11): a conjunct, or a consonant with its vowel sign, is one
    /// picture while each character keeps a glyph of its own (for the cursor
    /// and copying), and words are as wide as Chrome draws them in the same
    /// font (measured on Discord web, 2026-12-04).
    #[cfg(windows)]
    #[test]
    fn brahmic_letters_are_shaped() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: FontId::proportional(16.0), ..Default::default() };
        let layout = |text: &str| ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format.clone())));

        // "ki" (the vowel sign goes before the consonant) and "ksha" (a conjunct).
        for (text, chars) in [("\u{995}\u{9bf}", 2), ("\u{995}\u{9cd}\u{9b7}", 3)] {
            let galley = layout(text);
            let glyphs = &galley.rows[0].glyphs;
            assert_eq!(glyphs.len(), chars, "{text}: a glyph per character");
            assert_eq!(glyphs.iter().filter(|g| !g.uv_rect.is_nothing()).count(), 1, "{text}: one picture");
        }
        for (text, chrome) in [
            // Bengali and Tamil: Nirmala UI, in Chrome with Discord's font list too.
            ("\u{9ac}\u{9be}\u{982}\u{9b2}\u{9be}", 36.766),
            ("\u{9af}\u{9be}\u{99a}\u{9cd}\u{99b}\u{9c7}", 37.922),
            ("\u{9ae}\u{9c2}\u{9b2}\u{9cd}\u{9af}\u{9be}\u{9af}\u{9bc}\u{9a8}", 53.75),
            ("\u{ba4}\u{bae}\u{bbf}\u{bb4}\u{bcd}", 47.5),
            // Hindi in Nirmala UI. (Discord web draws Devanagari in its own
            // Noto Sans instead, 26.766 px wide.)
            ("\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}", 32.594),
        ] {
            let width = layout(text).rows[0].rect.width();
            // (Within a pixel: a row ends at the whole pixel its last letter
            // is drawn from, plus that letter's width.)
            assert!((width - chrome).abs() < 1.0, "{text}: {width} px (Chrome {chrome})");
        }
    }

    /// Arabic, Latin, Hebrew and digits in one line land where Chrome puts
    /// them (Discord web's message font, measured 2026-12-03: the left edge
    /// of each character below, in gg sans: what the built-in font's Latin
    /// words and spaces are wider or narrower by is allowed for).
    #[cfg(windows)]
    #[test]
    fn mixed_directions_match_chrome() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: FontId::proportional(16.0), ..Default::default() };
        let text = "\u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{639}\u{627}\u{644}\u{645}\u{60c} \u{643}\u{64a}\u{641} \u{62d}\u{627}\u{644}\u{643}\u{61f} \u{2014} Hello \u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd} 123";
        let galley = ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format)));
        let row = &galley.rows[0];
        let left = |c: char| {
            let i = text.chars().position(|x| x == c).unwrap();
            row.glyphs[i].pos.x
        };
        let width = |word: &str| -> f32 { word.chars().map(|c| ctx.fonts(|f| f.glyph_width(&FontId::proportional(16.0), c))).sum() };
        // (Each with the Latin word and spaces between it and the one before, and
        // their width in gg sans.)
        let mut wider = 0.0;
        for (c, chrome, (before, gg_sans)) in [
            ('\u{61f}', 0.0, ("", 0.0)),
            ('\u{645}', 122.7, ("   ", 10.6)),
            ('\u{2014}', 132.6, (" ", 3.5)),
            ('H', 148.7, ("\u{2014} ", 16.1)),
            ('1', 187.3, ("Hello ", 38.9)),
            ('\u{5e2}', 234.5, ("123 ", 26.3)),
            ('\u{5e9}', 267.4, (" ", 3.5)),
        ] {
            wider += width(before) - gg_sans;
            let expected = chrome + wider;
            assert!((left(c) - expected).abs() < 2.5, "{c:?} at {} (Chrome {expected})", left(c));
        }
    }

    /// With `BidiMode::Start`, an Arabic-first mixed line resolves to an RTL
    /// paragraph, placing Arabic on the right, Latin to its left, trailing
    /// punctuation/whitespace at the left edge, and keeping Arabic joining
    /// across style changes next to a picture placeholder.
    #[cfg(windows)]
    #[test]
    fn mixed_arabic_start_direction_and_l1() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: FontId::proportional(16.0), ..Default::default() };

        let text = "\u{645}\u{631}\u{62d}\u{628}\u{627} world? ";
        let mut job = LayoutJob::single_section(text.into(), format.clone());
        job.bidi = eframe::egui::epaint::text::BidiMode::Start;
        let galley = ctx.fonts(|f| f.layout_job(job));
        let row = &galley.rows[0];
        let x = |c: char| row.glyphs[text.chars().position(|ch| ch == c).unwrap()].pos.x;
        assert!(row.paragraph_rtl, "Arabic-first line should resolve paragraph_rtl");
        assert!(x('\u{645}') > x('w'), "Arabic should sit right of Latin: {:?}", row.glyphs.iter().map(|g| (g.chr, g.pos.x, g.bidi_level)).collect::<Vec<_>>());
        assert!(x('?') < x('w'), "Trailing '?' in RTL paragraph should sit left of Latin: {:?}", row.glyphs.iter().map(|g| (g.chr, g.pos.x, g.bidi_level)).collect::<Vec<_>>());
        let trailing = row.glyphs.last().unwrap();
        assert!(trailing.chr.is_whitespace());
        assert_eq!(trailing.bidi_level, 1);

        let mut pic_job = LayoutJob::default();
        pic_job.bidi = eframe::egui::epaint::text::BidiMode::Start;
        pic_job.append("\u{633}\u{644}", 0.0, format.clone());
        pic_job.append("\u{627}\u{645}", 0.0, TextFormat::simple(super::bold_font(16.0), eframe::egui::Color32::WHITE));
        pic_job.append(" ", 0.0, format.clone());
        pic_job.append("\u{FFFC}", 0.0, TextFormat { picture: 20.0, ..format.clone() });
        pic_job.append(" hi", 0.0, format);
        let pg = ctx.fonts(|f| f.layout_job(pic_job));
        let prow = &pg.rows[0];
        let ar_x = prow.glyphs[0].pos.x;
        let pic_x = prow.glyphs.iter().find(|g| g.chr == '\u{FFFC}').unwrap().pos.x;
        let hi_x = prow.glyphs.iter().find(|g| g.chr == 'h').unwrap().pos.x;
        assert!(ar_x > pic_x && pic_x > hi_x, "Expected Arabic > emoji > Latin in RTL line: ar={ar_x} pic={pic_x} hi={hi_x}");
    }

    /// Brackets inside right-to-left text are drawn mirrored, as in a browser:
    /// there "(" shows the ")" picture. In left-to-right text they stay as typed.
    #[test]
    fn brackets_in_right_to_left_text_are_mirrored() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: FontId::proportional(16.0), ..Default::default() };
        // Where a character's picture is in the font atlas, give or take the
        // texel or two it moves by to sit between pixels.
        let picture = |text: &str, c: char| {
            let galley = ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format.clone())));
            let uv = galley.rows[0].glyphs.iter().find(|g| g.chr == c).unwrap().uv_rect;
            (uv.min[1], uv.max[1], uv.min[0])
        };
        let same = |a: (u16, u16, u16), b: (u16, u16, u16)| a.0 == b.0 && a.1 == b.1 && a.2.abs_diff(b.2) <= 2;
        // Hebrew on both sides makes the pair right-to-left.
        let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} (\u{5e2}\u{5d5}\u{5dc}\u{5dd})";
        assert!(same(picture(hebrew, '('), picture("a)", ')')));
        assert!(same(picture(hebrew, ')'), picture("a(", '(')));
        assert!(same(picture("a (b) \u{5e9}", '('), picture("a(", '(')));
    }

    /// A letter's combining marks, stacked "Zalgo" marks too, are shaped
    /// with it into one picture while each character keeps a glyph of its
    /// own (for the cursor and copying), and an extreme stack neither
    /// panics nor overflows the font atlas (PR #245).
    #[test]
    fn combining_marks_are_shaped() {
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: super::medium(16.0), ..Default::default() };
        let layout = |text: &str| ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format.clone())));

        // "o" with a ring and a dot above.
        let accented = "o\u{30a}\u{307}";
        let galley = layout(accented);
        let glyphs = &galley.rows[0].glyphs;
        assert_eq!(galley.rows[0].text(), accented);
        assert_eq!(glyphs.len(), 3, "a glyph per character");
        assert_eq!(glyphs.iter().filter(|g| !g.uv_rect.is_nothing()).count(), 1, "one picture");
        let bare = layout("o");
        assert!((galley.rows[0].rect.width() - bare.rows[0].rect.width()).abs() < 0.5, "the marks take no room");
        assert!(glyphs[0].uv_rect.size.y > bare.rows[0].glyphs[0].uv_rect.size.y, "the marks sit above the letter");

        let extreme: String = std::iter::once('a').chain(std::iter::repeat_n('\u{307}', 80)).collect();
        assert_eq!(layout(&extreme).rows[0].glyphs.len(), 81);

        // A whole Zalgo name: every character keeps its glyph whatever the fonts.
        let zalgo = "P\u{314}\u{34b}\u{334}u\u{314}\u{365}\u{31a}r\u{305}\u{304}\u{35e}g\u{35b}\u{363}\u{314}a\u{36d}\u{346}\u{335}t\u{36d}\u{304}\u{352}o\u{30a}\u{307}rio";
        let galley = layout(zalgo);
        let row = &galley.rows[0];
        assert_eq!(row.text(), zalgo);
        assert_eq!(row.glyphs.len(), zalgo.chars().count());
        // "Purgatorio": a picture per letter, its marks included, where one
        // font draws every mark of a letter. Segoe UI does on Windows. On
        // Linux it depends on the fonts installed: DejaVu Sans lacks some of
        // these rarer marks, and a letter with one keeps its marks as
        // pictures of their own, as it did before.
        if cfg!(windows) {
            assert_eq!(row.glyphs.iter().filter(|g| !g.uv_rect.is_nothing()).count(), 10);
            let plain = layout("Purgatorio").rows[0].rect.width();
            assert!((row.rect.width() - plain).abs() < 15.0, "{} wide, {plain} without the marks", row.rect.width());
        }
    }

    /// The layout looks for combining marks only from U+0300 on (a byte
    /// from 0xCC on in UTF-8; the first mark is U+0300), so other text pays
    /// a compare per character: everything before it is laid out a
    /// character at a time as before, and U+0300 joins its letter.
    #[test]
    fn combining_mark_fast_path() {
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            let mut utf8 = [0; 4];
            assert_eq!(c.encode_utf8(&mut utf8).as_bytes()[0] >= 0xCC, c >= '\u{300}', "{c:?}");
        }
        let ctx = eframe::egui::Context::default();
        super::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = TextFormat { font_id: super::medium(16.0), ..Default::default() };
        let layout = |text: &str| ctx.fonts(|f| f.layout_job(LayoutJob::single_section(text.into(), format.clone())));
        for c in ('\u{21}'..'\u{300}').filter(|c| !c.is_control()) {
            let alone = layout(&c.to_string()).rows[0].glyphs[0].advance_width;
            let after_a = layout(&format!("a{c}")).rows[0].glyphs[1].advance_width;
            assert!((after_a - alone).abs() < 0.01, "{c:?}: {after_a} after a letter, {alone} alone");
        }
        assert_eq!(layout("a\u{300}").rows[0].glyphs[1].advance_width, 0.0);
    }
}
