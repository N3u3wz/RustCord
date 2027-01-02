//! egui rendering. Each submodule adds `impl RustCord` blocks.

mod badge_notice;
mod call;
mod captcha;
pub(crate) mod channel_access;
pub(crate) mod call_popout;
pub(crate) mod chat;
mod code_view;
mod conversation;
pub(crate) mod create_channel;
mod crop;
pub(crate) mod picture_editor;
pub(crate) mod chat_cache;
mod channel_rank;
mod channel_start;
mod chat_placeholder;
pub mod account_alerts;
pub mod checks;
pub mod emoji_frecency;
pub(crate) mod compose_tools;
mod format_bar;
pub mod applications;
mod connections;
pub(crate) mod embeds;
pub mod reactions;
mod expression;
mod picker_keys;
pub mod fake_nitro;
pub mod forum;
mod forward_source;
pub(crate) mod friends;
pub(crate) mod context_apps;
pub mod friend_nickname;
mod vencord_extras;
pub mod person_look;
mod picture_text;
pub mod theme_builder;
pub mod pin_dms;
pub mod follow;
pub mod voice_status;
pub mod guild_pages;
mod onboarding;
pub mod boosts;
pub mod button;
mod christmas;
pub mod new_year;
pub mod interactions;
pub(crate) mod lock_window;
mod login;
mod members;
mod mentions;
pub(crate) use mentions::query_at;
pub(crate) mod mic_notice;
pub(crate) mod report;
pub mod mcp;
mod mcp_page;
pub mod message_keys;
pub mod picked_messages;
mod plugin_icons;
mod plugin_page;
mod plugin_profiles;
pub mod quests;
mod plugin_use;
pub mod plugin_search;
mod plugin_window;
mod vencord_import;
pub mod search;
pub mod select;
pub mod motion;
pub mod message_motion;
pub mod press;
mod popups;
mod user_history;
mod verify;
mod new_guild_settings;
mod view_as;
mod message_log;
pub(crate) mod own_look;
mod rpc_profiles;
mod media_viewer;
mod gallery;
mod chat_export;
mod image_zoom;
pub mod process_viewer;
pub mod ram_board;
mod profile;
mod wishlist;
pub use profile::ReplySource;
pub use profile::ProfileMore;
pub use profile::TAB_FIRST;
pub mod profile_editor;
mod profile_library;
pub use settings::mic_meter;
mod profile_effect;
mod profile_frame;
pub(crate) mod profile_theme;
mod server;
pub use create_channel::name_id as new_channel_name_id;
pub(crate) mod server_settings;
pub mod tag_badges;
pub mod guild_badge;
pub mod home_button;
pub mod home_rows;
pub mod favorites;
mod staff;
mod viewers;
mod call_faces;
mod chat_cover;
mod region;
pub use chat_cover::ChatCovers;
pub mod stage;
pub mod gate;
pub mod super_reactions;
pub mod switcher;
mod game_mode;
mod message_box;
mod overflow_menu;

mod system_lines;
pub mod emoji_popout;
pub mod role_popout;
pub mod profile_roles;
mod marquee;
pub mod command_media;
pub mod expression_favorites;
mod gif_star;
pub(crate) mod gif_folders;
pub mod inbox;
pub use guild_badge::GuildBadge;
pub mod tag_adopt;
pub(crate) mod settings;
pub(crate) mod nitro;
mod nitro_home;
mod nitro_settings;
mod nitro_subscriber;
pub mod notify_sounds;
mod gradient;
mod role_style;
mod settings_icons;
mod backup;
mod palette;
mod shortcuts;
mod brand_icons;
pub mod sidebar;
mod spine;
pub(crate) mod slash;
mod typing_dots;
mod typing_fx;
pub mod typing_style;
pub mod speaking_ring;
pub mod friend_list_tools;
pub mod folder_icon;
pub mod window_layouts;
pub mod ui_theme;
pub mod app_icon;
pub mod own_icon;
pub mod easter_eggs;
mod dock;
pub mod layout;
pub mod voice_menu;
pub mod voice_warning;
pub mod sensitive;
mod official_notice;
pub mod standing;
pub mod soundboard;
pub mod badges;
pub mod invite;
pub mod gift_card;
pub mod invite_card;
mod store;
pub mod switch_accounts;
pub mod moderation;
pub mod guild_menu;
pub mod channel_menu;
pub(crate) mod text_preview;
pub(crate) mod activity_invite;
mod alerts;
pub(crate) mod game_mentions;
pub(crate) mod thread;
pub mod user_guild_settings;
pub mod group_dm;
pub mod autoscroll;
pub mod scroll;
pub mod steady;
pub mod selection;
mod slider_keys;
pub mod add_server;
pub mod request_log;
mod experimental;
mod registered_games;
pub mod spam_warnings;
pub mod leaving;
pub mod spotify_player;
pub mod spotify_card;
pub mod app_directory;
pub mod discover;
pub mod voice_notice;
pub mod streamer_notice;
pub mod updates;
mod quote_line;
mod sub_line;
pub mod team_message;
pub mod whats_new;
pub mod typed_shortcuts;
pub mod toast;
mod translate_send;
pub mod voice_message;
pub mod fake_message_ui;
pub use sub_line::{paint_line_emoji, InVoice, Size as LineSize, SubLine};

use crate::app::{RustCord, Screen};
use crate::dates::{Format, Relative, Shown};
use crate::style::{bold_font, color_for, icon, icon_font, rgb, Theme};
use discord::model::channel_kind;
use eframe::egui::{
    self, pos2, vec2, viewport::ResizeDirection, Align2, CentralPanel, Color32, CursorIcon, FontId, Frame, Margin,
    Order, Rect, Response, Sense, SidePanel, Stroke, TopBottomPanel, Ui, ViewportCommand,
};

/// Layout sizes from Discord's own CSS (visual refresh).
pub const TITLE_BAR: f32 = 32.0;
pub const GUILD_BAR: f32 = 72.0;
/// Server list + channel list together (Discord's --custom-guild-sidebar-width):
/// 375 by default, resizable between 264 and 432 by dragging its edge.
pub const SIDEBAR_DEFAULT: f32 = 375.0;
pub const SIDEBAR_MIN: f32 = 264.0;
pub const SIDEBAR_MAX: f32 = 432.0;
/// The channel list's default width.
pub const SIDEBAR: f32 = SIDEBAR_DEFAULT - GUILD_BAR;
pub const MEMBERS: f32 = 264.0;
/// The split thread's grip (its width is kept under the same ID).
fn split_grip_id() -> egui::Id {
    egui::Id::new("thread_split_grip")
}

/// How wide a thread beside its channel is when `wanted` is asked for, in the
/// `room` beside the channel list. As in Discord: 450 px at least, and the
/// channel keeps 315.
fn split_width(wanted: f32, room: f32) -> f32 {
    wanted.min(room - 315.0).max(450.0).min(room)
}

/// The channel list's grip.
fn sidebar_grip_id() -> egui::Id {
    egui::Id::new("channel_sidebar_grip")
}

/// The grip of a column's edge over `band`, placed after the channel's
/// contents so that it is on top of them, as in Discord: egui's own grip of a
/// resizable panel lay under the channel, whose scroll bar ends at that edge
/// and took the drag (the list scrolled instead).
fn edge_grip(ctx: &egui::Context, id: egui::Id, band: Rect) {
    let ui = Ui::new(ctx.clone(), egui::LayerId::background(), id.with("ui"), egui::UiBuilder::new().max_rect(band));
    let grip = ui.interact(band, id, Sense::drag());
    if grip.hovered() || grip.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
}

/// The member list's slide in, started as it's opened.
pub fn members_slide() -> egui::Id {
    egui::Id::new("members_slide")
}
pub const HEADER: f32 = 48.0;
/// Space kept free under the server and channel lists for the floating user panel.
pub const USER_PANEL_SPACE: f32 = 72.0;

impl RustCord {
    /// Discord-style title bar: where you are in the middle, window buttons on
    /// the right; drag to move, double-click to maximise.
    pub fn title_bar(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let location: Option<(Option<String>, String)> = match self.screen {
            Screen::Login => Some((None, "RustCord".into())),
            Screen::Main if self.account_held() => Some((None, "RustCord".into())),
            Screen::Main if self.discover.is_some() => Some((Some("discover:".into()), crate::i18n::tr("Discover").into())),
            Screen::Main if crate::hibernate::active() => Some((None, crate::i18n::tr("Game Mode").into())),
            Screen::Main => match self.current_guild {
                Some(crate::app::FAVORITES) => Some((Some(format!("glyph:{}", icon::STAR)), crate::i18n::tr("Favourites").into())),
                // A server without an icon gets its acronym tile, as in Discord.
                Some(g) => self.store.guilds.get(&g).map(|gs| (gs.guild.icon_url(32).or_else(|| Some(format!("acronym:{}", acronym(&gs.guild.name)))), gs.guild.name.clone())),
                None if self.friends_open || self.current_channel.is_none() => {
                    use crate::features::StorePage;
                    // Discord: the page's own icon before its name.
                    let (glyph, title) = match (self.requests_open, self.store_page) {
                        (true, _) => (icon::MAIL, "Message Requests"),
                        (_, Some(StorePage::Nitro)) => (icon::NITRO, "Nitro"),
                        (_, Some(StorePage::Shop)) => (icon::SHOP, "Shop"),
                        (_, Some(StorePage::Quests)) => (icon::QUESTS, "Quests"),
                        _ => (icon::FRIENDS, "Friends"),
                    };
                    Some((Some(format!("glyph:{glyph}")), crate::i18n::tr(title).into()))
                }
                // Discord: every DM and group DM is titled "Direct Messages",
                // after its logo.
                None => Some((Some("logo:".into()), crate::i18n::tr("Direct Messages").into())),
            },
        };
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        TopBottomPanel::top("title_bar")
            .exact_height(TITLE_BAR)
            .show_separator_line(false)
            .frame(Frame::none().fill(t.page(t.bg_tertiary)))
            .show(ctx, |ui| {
                let bar = ui.max_rect();
                paint_theme_surface(ctx, ui.painter(), bar, 0.0, surface::FRAME, &t);
                // Window buttons. macOS has the window's own traffic lights,
                // at the left end instead; Windows' own title bar has its own.
                let mut x = bar.right();
                // Nor under a tiling window manager (Linux), which has no use for them.
                let own_buttons = if cfg!(target_os = "macos") || self.native_frame || !crate::window_buttons::shown(self.prefs.window_buttons) { 0 } else { 3 };
                for (tip, cmd) in [("Close", 0), (if maximized { "Restore" } else { "Maximize" }, 1), ("Minimize", 2)].into_iter().take(own_buttons) {
                    // (Discord's are 36 px apart; Close goes on to the window's edge.)
                    let w = if cmd == 0 { 38.0 } else { 36.0 };
                    let r = Rect::from_min_max(pos2(x - w, bar.top()), pos2(x, bar.bottom()));
                    x -= w;
                    let b = ui.interact(r, egui::Id::new(("window_btn", cmd)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if b.hovered() {
                        ui.painter().rect_filled(r, 0.0, if cmd == 0 { Color32::from_rgb(0xda, 0x37, 0x3c) } else { t.bg_hover });
                    }
                    let c = if b.hovered() && cmd == 0 { Color32::WHITE } else { t.interactive_normal };
                    paint_caption_glyph(ui.painter(), ui.painter().round_pos_to_pixels(r.center()), cmd, maximized, c);
                    if b.on_hover_text(crate::i18n::tr(tip)).clicked() {
                        match cmd {
                            0 => ctx.send_viewport_cmd(ViewportCommand::Close),
                            1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                            _ => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                        }
                    }
                }
                // (Game Mode shows one chat: nothing to go to.)
                let main = self.screen == Screen::Main && !crate::hibernate::active() && !self.account_held();
                // Help and Inbox, left of the window buttons.
                let mut open_inbox = None;
                if main {
                    // A line between them and the window buttons.
                    if own_buttons > 0 {
                        x -= 6.5;
                        ui.painter().vline(x, bar.center().y - 9.0..=bar.center().y + 9.0, Stroke::new(1.0_f32, t.border_subtle));
                        x -= 9.0;
                    }
                    x -= 4.0;
                    for (glyph, tip, which) in [(icon::HELP, "Help", 0), (icon::INBOX, "Inbox", 1)] {
                        let r = Rect::from_center_size(pos2(x - 14.0, bar.center().y), vec2(28.0, 24.0));
                        x -= 36.0;
                        let b = ui.interact(r, egui::Id::new(("title_tool", which)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        let active = which == 1 && self.inbox.is_some();
                        if b.hovered() || active {
                            ui.painter().rect_filled(r, 4.0, t.bg_hover);
                        }
                        // (A shade darker than the window buttons, as Discord's.)
                        let c = if b.hovered() || active { t.header_primary } else { t.interactive_normal.gamma_multiply(0.86) };
                        // (Inbox notices hang from the Inbox button, which pulses for each.)
                        let grow = if which == 1 { self.toasts.inbox_button(r) } else { 1.0 };
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(17.0 * grow), c);
                        if b.on_hover_text(crate::i18n::tr(tip)).clicked() {
                            if which == 0 {
                                ctx.open_url(egui::OpenUrl::new_tab("https://support.discord.com"));
                            } else {
                                open_inbox = Some(pos2(r.right(), bar.bottom() + 4.0));
                            }
                        }
                    }
                }
                // Discord's update button, green, left of them: clickable once
                // an update is installed or out, greyed while it downloads.
                let mut update = false;
                if let Some(ready) = self.updater.as_ref().and_then(|u| u.title_bar_button()) {
                    let r = Rect::from_center_size(pos2(x - 14.0, bar.center().y), vec2(28.0, 24.0));
                    x -= 32.0;
                    let b = ui.interact(r, egui::Id::new("title_update"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if ready && b.hovered() {
                        ui.painter().rect_filled(r, 4.0, t.bg_hover);
                    }
                    let green = updates::GREEN;
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::DOWNLOAD, icon_font(15.0), if ready { green } else { green.gamma_multiply(0.5) });
                    use crate::updater::Status;
                    let tip = match self.updater.as_ref().map(|u| u.status()) {
                        Some(Status::Available(version) | Status::Found { version, .. }) => crate::i18n::trf("RustCord {version} is out", &[("version", &version)]),
                        _ => crate::i18n::tr(if ready { updates::READY } else { updates::DOWNLOADING }).to_string(),
                    };
                    update = ready && b.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                }
                if update {
                    self.update_now(ctx);
                }
                // Back / forward, far left (on macOS after the traffic lights,
                // which full screen hides).
                let traffic_lights = cfg!(target_os = "macos") && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                let mut left = bar.left() + if traffic_lights { 76.0 } else { 8.0 };
                let mut nav = None;
                if main {
                    for (glyph, tip, fwd, enabled) in [
                        (icon::BACK, "Back", false, !self.nav_back.is_empty()),
                        (icon::FORWARD_NAV, "Forward", true, !self.nav_forward.is_empty()),
                    ] {
                        let r = Rect::from_min_size(pos2(left, bar.center().y - 12.0), vec2(28.0, 24.0));
                        left += 30.0;
                        let b = ui.interact(r, egui::Id::new(("title_nav", fwd)), if enabled { Sense::click() } else { Sense::hover() }).on_hover_cursor(if enabled { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default });
                        if enabled && b.hovered() {
                            ui.painter().rect_filled(r, 4.0, t.bg_hover);
                        }
                        let c = if !enabled { t.interactive_normal.gamma_multiply(0.35) } else if b.hovered() { t.header_primary } else { t.interactive_normal };
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(12.0), c);
                        if enabled && b.on_hover_text(crate::i18n::tr(tip)).clicked() {
                            nav = Some(fwd);
                        }
                    }
                }
                if let Some(fwd) = nav {
                    self.navigate_history(fwd);
                }
                // Chat tabs pinned next to Back / Forward arrows (right-click a
                // channel or DM → "Add as a chat tab").
                if main && !self.chat_tabs.is_empty() && x > left + 40.0 {
                    let room = (x - left - 8.0).max(0.0);
                    let count = self.chat_tabs.len();
                    let tab_w = ((room - 4.0 * count.saturating_sub(1) as f32) / count as f32).clamp(56.0, 156.0);
                    let mut switch_tab: Option<discord::Id> = None;
                    let mut close_tab: Option<discord::Id> = None;
                    let mut close_others: Option<discord::Id> = None;
                    let mut close_all = false;
                    let mut swap_tabs: Option<(usize, usize)> = None;
                    let drag_id = egui::Id::new("chat_tab_drag");
                    let mut dragging: Option<usize> = ctx.data(|d| d.get_temp(drag_id));
                    let mut tx = left + 4.0;
                    for (i, tab) in self.chat_tabs.iter().enumerate() {
                        if tx + 48.0 > x {
                            break;
                        }
                        let w = tab_w.min(x - tx);
                        let r = Rect::from_min_size(pos2(tx, bar.center().y - 12.0), vec2(w, 24.0));
                        tx += w + 4.0;
                        let active = self.current_channel == Some(tab.channel);
                        let unread = self.store.is_unread(tab.channel);
                        let ch_info = self.store.channels.get(&tab.channel);
                        let is_dm = ch_info.is_some_and(|c| c.guild_id.is_none());
                        let label = ch_info.map(crate::store::Store::channel_label).unwrap_or_else(|| self.store.channel_name(tab.channel));
                        let glyph = if is_dm { "@" } else { "#" };
                        let resp = ui
                            .interact(r, egui::Id::new(("chat_tab", tab.channel.0)), Sense::click_and_drag())
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(&label);
                        if resp.drag_started() {
                            dragging = Some(i);
                            ctx.data_mut(|d| d.insert_temp(drag_id, i));
                        }
                        if resp.drag_stopped() {
                            dragging = None;
                            ctx.data_mut(|d| d.remove::<usize>(drag_id));
                        }
                        if let Some(from) = dragging.filter(|&f| f != i && resp.hovered()) {
                            swap_tabs = Some((from, i));
                            ctx.data_mut(|d| d.insert_temp(drag_id, i));
                        }
                        let bg = if active {
                            t.bg_selected
                        } else if resp.hovered() {
                            t.bg_hover
                        } else {
                            t.bg_secondary.gamma_multiply(0.55)
                        };
                        ui.painter().rect_filled(r, 6.0, bg);
                        if active {
                            ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 6.0, r.bottom() - 2.0), pos2(r.right() - 6.0, r.bottom())), 1.0, t.accent);
                        }
                        let show_close = active || resp.hovered();
                        let close_w = if show_close { 18.0 } else { 0.0 };
                        let fg = if active || unread { t.header_primary } else { t.interactive_normal };
                        let prefix = if unread && !active { format!("• {glyph} ") } else { format!("{glyph} ") };
                        let text_room = (r.width() - 12.0 - close_w).max(16.0);
                        let mut job = egui::text::LayoutJob::simple_singleline(format!("{prefix}{label}"), crate::style::medium(12.5), fg);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(text_room);
                        let g = ui.painter().layout_job(job);
                        ui.painter().galley(pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0), g, fg);

                        let mut close_clicked = false;
                        if show_close {
                            let cr = Rect::from_center_size(pos2(r.right() - 9.0, r.center().y), vec2(14.0, 14.0));
                            let cresp = ui.interact(cr, egui::Id::new(("chat_tab_close", tab.channel.0)), Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if cresp.hovered() {
                                ui.painter().rect_filled(cr, 3.0, t.bg_selected);
                            }
                            ui.painter().text(cr.center(), Align2::CENTER_CENTER, "×", FontId::proportional(13.0), if cresp.hovered() { t.header_primary } else { t.text_muted });
                            if cresp.clicked() {
                                close_clicked = true;
                                close_tab = Some(tab.channel);
                            }
                        }
                        if !close_clicked && resp.clicked() {
                            switch_tab = Some(tab.channel);
                        }
                        if resp.middle_clicked() {
                            close_tab = Some(tab.channel);
                        }
                        resp.context_menu(|ui| {
                            if ui.button(crate::i18n::tr("Close")).clicked() {
                                close_tab = Some(tab.channel);
                                ui.close_menu();
                            }
                            if ui.button(crate::i18n::tr("Close Others")).clicked() {
                                close_others = Some(tab.channel);
                                ui.close_menu();
                            }
                            if ui.button(crate::i18n::tr("Close All")).clicked() {
                                close_all = true;
                                ui.close_menu();
                            }
                        });
                    }
                    left = tx.min(x);
                    if let Some((from, to)) = swap_tabs {
                        self.move_chat_tab(from, to);
                    }
                    if let Some(ch) = close_tab {
                        self.close_chat_tab(ch);
                    } else if let Some(ch) = close_others {
                        self.close_other_chat_tabs(ch);
                    } else if close_all {
                        self.close_all_chat_tabs();
                    } else if let Some(ch) = switch_tab {
                        self.switch_chat_tab(ch);
                    }
                }
                if let Some(at) = open_inbox {
                    if self.inbox.take().is_none() {
                        self.open_inbox(at);
                    }
                }
                // Drag area (everything else). Under Windows' title bar this
                // is Discord's bar as a browser shows it: it doesn't move the
                // window.
                if !self.native_frame {
                    let drag = Rect::from_min_max(pos2(left, bar.top()), pos2(x, bar.bottom()));
                    let d = ui.interact(drag, egui::Id::new("title_drag"), Sense::click_and_drag());
                    if d.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if d.double_clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                }
                // Where you are, centred (hidden if chat tabs occupy the center).
                // Discord: 14 px medium, a 16 px icon (4 px corners) 8 px before it.
                let mut free = Rect::from_min_max(pos2(left, bar.top()), pos2(x, bar.bottom()));
                if let Some((icon_url, label)) = location {
                    let galley = ui.painter().layout_no_wrap(label, crate::style::medium(14.0), t.text_normal);
                    let w = galley.size().x + if icon_url.is_some() { 24.0 } else { 0.0 };
                    let mut pos = pos2(bar.center().x - w / 2.0, bar.center().y);
                    if self.chat_tabs.is_empty() || (pos.x >= left + 8.0 && pos.x + w <= x - 8.0) {
                        if let Some(u) = icon_url {
                            let r = Rect::from_center_size(pos2(pos.x + 8.0, pos.y), vec2(16.0, 16.0));
                            if let Some(a) = u.strip_prefix("acronym:") {
                                ui.painter().rect_filled(r, 4.0, Color32::from_rgb(15, 15, 29));
                                ui.painter().with_clip_rect(r).text(r.center(), Align2::CENTER_CENTER, a, crate::style::medium(6.0), t.text_normal);
                            } else if let Some(g) = u.strip_prefix("glyph:") {
                                paint_icon(ui.painter(), r, g, t.interactive_normal);
                            } else if u == "discover:" {
                                egui::Image::new(add_server::tinted_svg("title-discover", add_server::RAIL_DISCOVER, t.interactive_normal)).paint_at(ui, r);
                            } else if u == "logo:" {
                                let c = t.interactive_normal;
                                let rgb = (c.r() as u32) << 16 | (c.g() as u32) << 8 | c.b() as u32;
                                egui::Image::new(brand_icons::discord_logo(rgb)).paint_at(ui, r);
                            } else {
                                egui::Image::new(u).rounding(4.0).paint_at(ui, r);
                            }
                            pos.x += 24.0;
                        }
                        free.min.x = pos.x + galley.size().x;
                        ui.painter().galley(pos2(pos.x, pos.y - galley.size().y / 2.0), galley, t.text_normal);
                    }
                }
                if main && self.prefs.usage_in_title {
                    self.usage_readout(ui, &t, free);
                }
            });
        self.resize_edges(ctx);
    }

    /// Windows handles the edges in WM_NCHITTEST. macOS keeps its frame.
    fn resize_edges(&self, ctx: &egui::Context) {
        if cfg!(any(windows, target_os = "macos")) || ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let r = ctx.screen_rect();
        const E: f32 = 5.0;
        let (l, rt, tp, b) = (p.x - r.left() < E, r.right() - p.x < E, p.y - r.top() < E, r.bottom() - p.y < E);
        let dir = match (l, rt, tp, b) {
            (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
            (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
            (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
            (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
            (true, ..) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
            (_, true, ..) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
            (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
            (.., true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
            _ => None,
        };
        if let Some((d, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
            }
        }
    }

    pub fn main_ui(&mut self, ctx: &egui::Context, hidden: bool) {
        if self.folders_last_guild != self.current_guild {
            self.better_folders_switched();
        }
        self.applications_tick();
        self.onboarding_tick();
        // The popout can receive a frame for every video frame. Keep the
        // request handlers running without laying out the hidden chat.
        if hidden {
            self.discover_tick();
        } else {
            self.main_panels(ctx);
        }
        self.main_overlays(ctx);
    }

    fn main_panels(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let start = std::time::Instant::now();
        let fill = |c: Color32| t.page(c);
        // The Horizontal UI theme: the server list runs along the top, over
        // the channel list and the chat.
        let horizontal = ui_theme::current().horizontal();
        let rail_frame = Frame::none().fill(fill(t.bg_tertiary));
        let guild_bar = |ui: &mut Ui| {
            paint_theme_surface(ctx, ui.painter(), ui.max_rect(), 0.0, surface::FRAME, &t);
            self.guild_bar(ui)
        };
        if horizontal {
            TopBottomPanel::top("guild_row").exact_height(GUILD_BAR).show_separator_line(false).frame(rail_frame).show(ctx, guild_bar);
        } else {
            SidePanel::left("guild_bar")
                .exact_width(GUILD_BAR)
                .resizable(false)
                .show_separator_line(false)
                .frame(rail_frame)
                .show(ctx, guild_bar);
        }
        self.perf.add("servers", start);
        // BetterFolders: the servers of the folders that are open, in a column
        // of their own between the server list and the channel list. It is
        // extra width, not part of the saved sidebar width, so turning the
        // plugin on and off leaves the channel list where it was.
        let bf = self.rencord.enabled(rencord::plugins::better_folders::ID).map(|e| {
            (
                rencord::plugins::better_folders::shows_column(&e.settings),
                rencord::plugins::better_folders::animates(&e.settings),
            )
        });
        if let Some((column, anim)) = bf {
            if column && !horizontal {
                let open = self.store.folders.iter().any(|f| {
                    f.id.is_some_and(|id| self.expanded_folders.contains(&id))
                        && f.guild_ids.iter().any(|g| self.store.guilds.contains_key(g))
                });
                let target = if open { GUILD_BAR } else { 0.0 };
                // The slide costs egui a second pass per frame while it runs:
                // the chat re-wraps at each width, and `ui::chat` asks for a
                // discard to stay pinned to the bottom (see `chat height
                // changed` in chat.rs). Debug builds print that as a red
                // "request_discard has been called N frames in a row" — it is
                // that diagnostic, not a fault. `sidebarAnim` turns the slide
                // off for anyone who wants a quiet console.
                let width = if anim {
                    ctx.animate_value_with_time(egui::Id::new("better_folders_width"), target, 0.16)
                } else {
                    target
                };
                if width >= 1.0 {
                    let start = std::time::Instant::now();
                    SidePanel::left("better_folders")
                        .exact_width(width)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(Frame::none().fill(fill(t.bg_tertiary)))
                        .show(ctx, |ui| {
                            let full = ui.max_rect();
                            paint_theme_surface(ctx, ui.painter(), full, 0.0, surface::FRAME, &t);
                            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(full).layout(*ui.layout()));
                            inner.set_clip_rect(full.intersect(ui.clip_rect()));
                            self.folder_bar(&mut inner);
                            ui.advance_cursor_after_rect(full);
                        });
                    self.perf.add("folders", start);
                }
            }
        }
        // A Discover preview opened once it arrives, or left for elsewhere.
        self.discover_tick();
        // Notices sit above the channel list and chat, right of the server list.
        let limited = self.limited_notice_ui(ctx);
        let notice = limited || self.voice_notice_shown();
        if !limited {
            self.voice_notice_ui(ctx);
        }
        let notice = (!notice && self.mic_notice_ui(ctx)) || notice;
        let notice = (!notice && self.safe_mode_notice_ui(ctx)) || notice;
        let notice = self.preview_bar(ctx) || notice;
        let notice = self.view_as_bar(ctx) || notice;
        let notice = self.streamer_notice_ui(ctx, notice) || notice;
        let notice = self.team_message_ui(ctx, !notice) || notice;
        let notice = (!notice && self.update_notice_ui(ctx)) || notice;
        // One notice at a time: the badge's waits for the others.
        let notice = if !notice && self.badge_notice_shown() {
            self.badge_notice_ui(ctx);
            true
        } else {
            notice
        };
        let start = std::time::Instant::now();
        // Like Discord's, the channel list's right edge drags (the whole
        // sidebar 264–432 wide); the width is remembered. (Under the
        // Horizontal UI theme the channel list alone is at least 264 wide,
        // so the user panel under it keeps room for its buttons.)
        let least = if horizontal { SIDEBAR_MIN } else { SIDEBAR_MIN - GUILD_BAR };
        let saved = (self.prefs.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX) - GUILD_BAR).max(least);
        // The edge has a grip of RustCord's own, beside the list's scroll bar
        // rather than over it (see `edge_grip`); its last drag is read here so
        // that the column follows the pointer in the same frame.
        let grip = ctx.read_response(sidebar_grip_id());
        let dropped = grip.as_ref().is_some_and(|r| r.drag_stopped());
        let dragged = grip.filter(|r| r.dragged()).and_then(|r| r.interact_pointer_pos()).map(|p| (p.x - ctx.available_rect().left()).clamp(least, SIDEBAR_MAX - GUILD_BAR).round());
        let width = dragged.unwrap_or(saved);
        // An application's page takes the channel list's place too, as in
        // Discord (the user panel keeps its width over it), and so does a
        // new member's onboarding (with no user panel).
        let application = self.application_guild();
        let onboarding = self.onboarding_shown();
        let full_page = application.is_some() || onboarding.is_some();
        let sidebar_rect = if full_page {
            let left = ctx.available_rect();
            Rect::from_min_size(left.min, vec2(0.0, left.height()))
        } else {
            let sidebar = SidePanel::left("channel_sidebar")
                .exact_width(width)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(fill(t.bg_secondary)))
                .show(ctx, |ui| {
                    let full = ui.max_rect();
                    paint_theme_surface(ctx, ui.painter(), full, 0.0, surface::SIDEBAR, &t);
                    // Contents in a child that can't widen the panel.
                    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(full).layout(*ui.layout()));
                    inner.set_clip_rect(full.intersect(ui.clip_rect()));
                    self.channel_sidebar(&mut inner);
                    ui.advance_cursor_after_rect(full);
                });
            // Only a drag of the edge changes the width; saved when it's let go.
            if let Some(width) = dragged {
                self.prefs.sidebar_width = width + GUILD_BAR;
            }
            if dropped {
                crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
            }
            sidebar.response.rect
        };
        self.perf.add("sidebar", start);
        let start = std::time::Instant::now();
        // Members / Server Boosts / Server Shop replace the chat.
        let guild_page = self.guild_page_active() && !full_page;
        // (The member list and the DM profile sit under the chat header, as in
        // Discord: see `chat_side_panel`.)
        let mut split_edge = None;
        if full_page || self.onboarding_blocked().is_some() {
            // (Nothing beside an application's page or onboarding: not a
            // split thread of a server whose onboarding holds it back.)
        } else if self.showing_call_view() && self.search_sent.as_ref().is_some_and(|s| s.gallery.is_some()) {
            // A voice channel's pictures and files, beside its call.
            SidePanel::right("call_gallery")
                .exact_width(search::RESULTS_WIDTH)
                .resizable(false)
                .frame(Frame::none().fill(t.bg_secondary))
                .show(ctx, |ui| self.search_panel(ui));
        } else if self.search.is_some() && !self.showing_call_view() && !guild_page {
            // (What a search found is under the chat's header, in the member
            // list's place: see `chat_side_panel`.)
        } else if self.compose.new_thread.as_ref().is_some_and(|d| Some(d.channel) == self.current_channel) {
            // (Under a colour theme, its gradient: Discord's chat background.)
            SidePanel::right("new_thread")
                .exact_width(420.0)
                .resizable(false)
                .frame(Frame::none().fill(fill(t.bg_primary)))
                .show(ctx, |ui| {
                    paint_theme_surface(ctx, ui.painter(), ui.max_rect(), 0.0, surface::CHAT, &t);
                    self.new_thread_panel(ui)
                });
        } else if let Some(th) = self.split_thread().filter(|_| !guild_page) {
            // "Open threads in split view": the thread beside its channel.
            // Its edge is dragged with a grip of RustCord's own, placed over
            // the channel (see `edge_grip`); its last drag is read here so
            // that the panel follows the pointer in the same frame.
            let room = ctx.available_rect();
            let mut width = ctx.data(|d| d.get_temp::<f32>(split_grip_id())).unwrap_or(450.0);
            if let Some(p) = ctx.read_response(split_grip_id()).filter(|r| r.dragged()).and_then(|r| r.interact_pointer_pos()) {
                width = room.right() - p.x;
            }
            let width = split_width(width, room.width());
            ctx.data_mut(|d| d.insert_temp(split_grip_id(), width));
            let panel = SidePanel::right("thread_split")
                .exact_width(width)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(fill(t.bg_primary)))
                .show(ctx, |ui| {
                    let r = ui.max_rect();
                    ui.painter().vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                    if self.voice_chat_panel(ui, th) {
                        self.thread_panel = None;
                    }
                });
            split_edge = Some(panel.response.rect);
        }
        // The search's Filters window: from its results, or from the list
        // under the search box ("More filters") before any search.
        self.search_filters_ui(ctx);
        self.perf.add("right panel", start);
        let start = std::time::Instant::now();
        CentralPanel::default()
            .frame(Frame::none().fill(fill(t.bg_primary)))
            .show(ctx, |ui| {
                paint_theme_surface(ctx, ui.painter(), ui.max_rect(), 0.0, surface::CHAT, &t);
                if let Some(g) = onboarding {
                    self.onboarding_page_ui(ui, g)
                } else if let Some(g) = application {
                    self.application_page_ui(ui, g)
                } else if guild_page {
                    self.guild_page_ui(ui)
                } else if let Some(g) = self.onboarding_blocked() {
                    // (Before a voice channel's view too: its Open Chat
                    // would show the chat onboarding holds back.)
                    self.onboarding_blocked_ui(ui, g)
                } else if self.showing_call_view() {
                    if let Some(channel) = self.current_channel {
                        self.call_view_ui(ui, channel);
                    }
                } else {
                    self.chat_ui(ui)
                }
            });
        let grab = ctx.style().interaction.resize_grab_radius_side;
        if let Some(edge) = split_edge {
            edge_grip(ctx, split_grip_id(), Rect::from_x_y_ranges(edge.left() - grab..=edge.left() + grab, edge.y_range()));
        }
        if !full_page {
            edge_grip(ctx, sidebar_grip_id(), Rect::from_x_y_ranges(sidebar_rect.right() - 1.0..=sidebar_rect.right() + grab, sidebar_rect.y_range()));
        }
        self.perf.add("chat", start);

        // The refreshed layout's content panel: hairline border with a rounded
        // top-left corner around the channel list + chat.
        let content = Rect::from_min_max(sidebar_rect.min, ctx.screen_rect().max + vec2(2.0, 2.0));
        // (Stopping above the floating user panel: this layer can end up over that
        // card, and its left edge then ran down between your avatar and your name.)
        let above_panel = if onboarding.is_some() { ctx.screen_rect() } else { ctx.screen_rect().with_max_y(ctx.screen_rect().bottom() - 8.0 - self.user_panel_height()) };
        let frame = ctx.layer_painter(egui::LayerId::new(Order::Middle, egui::Id::new("content_frame"))).with_clip_rect(above_panel);
        let border = Stroke::new(1.0_f32, t.border_subtle);
        if notice {
            // Under a notice (Discord): square corners, and the line under the
            // notice runs along the channel list only.
            let (l, top) = (content.left() + 0.5, content.top() + 0.5);
            if !horizontal {
                frame.line_segment([pos2(l, content.top()), pos2(l, content.bottom())], border);
            }
            frame.line_segment([pos2(content.left(), top), pos2(sidebar_rect.right(), top)], border);
        } else if horizontal {
            // (Under the Horizontal UI theme's server list: the content meets
            // the window's left edge, so only its top has a line.)
            let top = content.top() + 0.5;
            frame.line_segment([pos2(content.left(), top), pos2(content.right(), top)], border);
        } else {
            frame.rect_stroke(content, egui::Rounding { nw: 8.0, ..Default::default() }, border);
        }

        // (Over an application's page: as wide as over the channel list.)
        let panel_right = if application.is_some() { sidebar_rect.right() + saved } else { sidebar_rect.right() };
        if onboarding.is_none() {
            self.floating_user_panel(ctx, panel_right);
        }
    }

    fn main_overlays(&mut self, ctx: &egui::Context) {
        self.applications_ui(ctx);
        self.voice_menu_ui(ctx);
        self.soundboard_ui(ctx);
        self.pins_popout(ctx);
        self.result_menu_ui(ctx);
        self.stranger_confirm_ui(ctx);
        self.call_refused_ui(ctx);
        self.sound_question_ui(ctx);
        self.plain_question_ui(ctx);
        self.message_too_long_ui(ctx);
        self.channel_topic_ui(ctx);
        self.follow_ui(ctx);
        self.update_confirm_ui(ctx);
        self.friend_nickname_ui(ctx);
        self.report_ui(ctx);
        self.person_look_ui(ctx);
        self.pin_dms_ui(ctx);
        self.voice_status_ui(ctx);
        self.hide_own_video_alert_ui(ctx);
        self.group_invite_ui(ctx);
        self.leave_group_ui(ctx);
        self.bot_modal_ui(ctx);
        self.threads_popout_ui(ctx);
        self.inbox_keys(ctx);
        self.inbox_popout(ctx);
        self.saved_limit_ui(ctx);
        self.favorites_menu_ui(ctx);
        self.favorites_dialogs_ui(ctx);
        if self.call_popout.is_none() {
            self.stage_dialogs_ui(ctx);
        }
        self.gate_dialogs_ui(ctx);
        self.tts_pump(ctx);
        self.permission_sync_ui(ctx);
        self.context_menu_ui(ctx);
        self.moderation_ui(ctx);
        self.guild_dialog_ui(ctx);
        self.profile_save_answers();
        self.dm_menu_ui(ctx);
        self.group_admin_ui(ctx);
        self.app_directory_ui(ctx);
        self.attachment_dialogs_ui(ctx);
        self.plus_menu_ui(ctx);
        if !matches!((&self.call_popout, &self.compose.poll), (Some(window), Some(poll)) if window.channel == poll.channel) {
            self.poll_dialog_ui(ctx);
        }
        self.schedule_dialog_ui(ctx);
        self.translate_modal_ui(ctx);
        self.fake_modal_ui(ctx);
        self.expression_picker_ui(ctx);
        self.app_launcher_ui(ctx);
        self.mention_list_ui(ctx);
        self.emoji_picker_ui(ctx);
        self.picker_favorites_menu_ui(ctx);
        self.forward_ui(ctx);
        self.profile_ui(ctx);
        self.full_profile_ui(ctx);
        self.profile_more_ui(ctx);
        self.recent_activity_menu_ui(ctx);
        self.remove_friend_ui(ctx);
        self.share_picker_ui(ctx);
        self.stream_card_ui(ctx);
        if self.call_popout.is_none() {
            self.watching_fullscreen_ui(ctx);
            self.watching_pip_ui(ctx);
            self.camera_fullscreen_ui(ctx);
        }
        self.server_settings_ui(ctx);
        self.quest_video_ui(ctx);
        self.account_menu_ui(ctx);
        self.manage_accounts_ui(ctx);
        self.custom_status_dialog_ui(ctx);
        self.reactions_dialog_ui(ctx);
        self.switcher_ui(ctx);
        self.tag_popout_ui(ctx);
        self.tag_adopt_ui(ctx);
        self.sticker_popout_ui(ctx);
        self.sound_dialog_ui(ctx);
        self.emoji_popout_ui(ctx);
        self.role_popout_ui(ctx);
        self.add_role_ui(ctx);
        self.command_media_tidy(ctx);
        self.super_reaction_dialogs_ui(ctx);
        self.server_dialog_ui(ctx);
        self.join_prompt_ui(ctx);
        self.add_server_ui(ctx);
        self.badges_ui(ctx);
        self.christmas_ui(ctx);
        self.new_year_ui(ctx);
        self.whats_new_ui(ctx);
        self.team_question_ui(ctx);
        self.fetch_wanted_badges();
        self.fetch_wanted_registry();
        self.media_viewer_ui(ctx);
        self.code_window(ctx);
        self.violation_ui(ctx);
        self.chat_export_ui(ctx);
        if self.call_popout.is_none() {
            self.camera_confirm_ui(ctx);
        }
        self.video_fullscreen_ui(ctx);
        self.fake_incoming_ui(ctx);
        self.drop_overlay(ctx);
        self.handle_dropped_files(ctx);
    }

    /// The refreshed user panel: a card floating over the bottom of the server
    /// and channel lists.
    /// Under the chat header, beside the chat: what a search found, else the
    /// member list (server text channels and group DMs) or the DM's profile,
    /// unless a new thread has the window's right side.
    pub(crate) fn chat_side_panel(&mut self, ui: &mut Ui) {
        let t = self.theme.clone();
        if self.search.is_some() {
            let ctx = ui.ctx().clone();
            SidePanel::right("search_panel")
                .exact_width(search::RESULTS_WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_secondary)).inner_margin(Margin { left: 1.0, ..Default::default() }))
                .show_inside(ui, |ui| {
                    let r = ui.max_rect().with_min_x(ui.max_rect().left() - 1.0);
                    if !t.glass {
                        paint_theme_surface(&ctx, ui.painter(), r, 0.0, surface::SIDEBAR, &t);
                    }
                    ui.painter().vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                    self.search_panel(ui);
                });
            return;
        }
        if self.compose.new_thread.as_ref().is_some_and(|d| Some(d.channel) == self.current_channel) || self.split_thread().is_some() {
            return;
        }
        let in_guild_text = self.current_guild.is_some()
            && self.current_channel.and_then(|c| self.store.channels.get(&c)).is_some_and(|c| channel_kind::is_text(c.kind));
        let group = self.current_channel.filter(|c| self.store.channels.get(c).is_some_and(|c| c.kind == channel_kind::GROUP_DM));
        let ctx = ui.ctx().clone();
        // Opened from the header, the list slides in from its edge of the
        // window (Phoenix); the chat makes room for it at once.
        let slide = MEMBERS * (1.0 - motion::progress(&ctx, members_slide(), motion::Spring::SLIDE));
        let left = self.prefs.member_list_side == layout::Side::Left;
        let slide = if left { -slide } else { slide };
        if in_guild_text && self.mod_view_shown() {
            // Mod View takes the member list's place while it's open.
            SidePanel::right("mod_view")
                .exact_width(server_settings::MOD_VIEW_WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)))
                .show_inside(ui, |ui| {
                    side_surface(&ctx, ui, &t);
                    let r = ui.max_rect();
                    ui.painter().vline(r.left() + 0.5, r.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                    self.mod_view_ui(ui);
                });
        } else if let Some(ch) = group.filter(|_| self.prefs.show_group_members) {
            let region = ui.available_rect_before_wrap();
            let panel = if left { SidePanel::left("group_members") } else { SidePanel::right("group_members") };
            panel
                .exact_width(MEMBERS)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)))
                .show_inside(ui, |ui| {
                    slid_in(ui, slide, |ui| {
                        side_surface(&ctx, ui, &t);
                        let r = ui.max_rect();
                        let x = if left { r.right() - 0.5 } else { r.left() + 0.5 };
                        ui.painter().vline(x, r.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                        self.group_member_list_ui(ui, ch)
                    });
                    self.member_list_grip(ui, region);
                });
        } else if in_guild_text && self.current_channel.is_some_and(|ch| {
            if self.is_thread(ch) { self.thread_roster_open(ch) } else { self.prefs.show_members }
        }) {
            let region = ui.available_rect_before_wrap();
            let panel = if left { SidePanel::left("member_list") } else { SidePanel::right("member_list") };
            panel
                .exact_width(MEMBERS)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)))
                .show_inside(ui, |ui| {
                    slid_in(ui, slide, |ui| {
                        side_surface(&ctx, ui, &t);
                        // Discord's hairline down the chat side of the panel.
                        let r = ui.max_rect();
                        let x = if left { r.right() - 0.5 } else { r.left() + 0.5 };
                        ui.painter().vline(x, r.y_range(), Stroke::new(1.0_f32, t.border_subtle));
                        if let Some(ch) = self.current_channel.filter(|&ch| self.is_thread(ch)) {
                            self.thread_roster_ui(ui, ch);
                        } else {
                            self.member_list_ui(ui);
                        }
                    });
                    self.member_list_grip(ui, region);
                });
        } else if let Some(user) = self.dm_recipient().filter(|_| self.prefs.show_dm_profile && dm_profile_fits(&ctx)) {
            // Discord's 320 px aside over the chat's own background, the
            // profile card floating inside it.
            SidePanel::right("dm_profile")
                .exact_width(320.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)))
                .show_inside(ui, |ui| {
                    side_surface(&ctx, ui, &t);
                    self.dm_profile_panel(ui, &user)
                });
        }
    }

    /// The floating user panel's height (Discord's --custom-app-panels-height):
    /// the 56 px account row inside a 1 px border, plus "Voice Connected" in a
    /// call (a line more with Rencord's CallTimer).
    pub fn user_panel_height(&self) -> f32 {
        58.0 + self.voice_panel_full() * self.voice_panel_risen() + self.spotify_panel_height()
    }

    /// "Voice Connected"'s full height in the user panel (0 outside a call).
    fn voice_panel_full(&self) -> f32 {
        let timer = if self.call_timer_since().is_some() { crate::voice_call::CALL_TIMER_LINE } else { 0.0 };
        if self.voice.is_some() { crate::voice_call::VOICE_PANEL_H + timer + self.call_faces_height() } else { 0.0 }
    }

    /// How far "Voice Connected" has risen into the user panel, 0 to 1: as
    /// you join a call it slides up from behind your account row (Phoenix).
    /// The same all through a frame, however often it's asked.
    fn voice_panel_risen(&self) -> f32 {
        let (rise, shown) = (egui::Id::new("voice_panel_rise"), egui::Id::new("voice_panel_shown"));
        let in_voice = self.voice.is_some();
        if self.ctx.data(|d| d.get_temp::<bool>(shown)).unwrap_or(false) != in_voice {
            self.ctx.data_mut(|d| d.insert_temp(shown, in_voice));
            if in_voice {
                motion::start(&self.ctx, rise);
            }
        }
        if in_voice {
            motion::progress(&self.ctx, rise, motion::Spring::SLIDE)
        } else {
            0.0
        }
    }

    /// Space the server and channel lists stop short of the window's bottom:
    /// their scrollers end a little under the panel's top edge (Discord: the
    /// panel's height + 8 − 16), so nothing shows beside or below the panel.
    /// Over the see-through window they end at its top edge instead: the
    /// card lets the window show through, not the rows under it.
    pub fn lists_bottom_gap(&self) -> f32 {
        let under = if self.theme.glass { 0.0 } else { 16.0 };
        self.user_panel_height() + 8.0 - under
    }

    /// (A part of the page, though it has a layer of its own.)
    pub(crate) fn user_panel_layer() -> egui::LayerId {
        egui::LayerId::new(Order::Middle, egui::Id::new("floating_user_panel"))
    }

    fn floating_user_panel(&mut self, ctx: &egui::Context, sidebar_right: f32) {
        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        // In a call, Discord's "Voice Connected" box sits on top of it.
        let in_voice = self.voice.is_some();
        // 8 px in from the window's left edge and the sidebar's right edge.
        let w = (sidebar_right - screen.left() - 16.0).max(200.0);
        self.call_faces_width(w - 12.0);
        let h = self.user_panel_height();
        let rect = Rect::from_min_size(pos2(screen.left() + 8.0, screen.bottom() - 8.0 - h), vec2(w, h));
        let layer = Self::user_panel_layer();
        egui::Area::new(layer.id)
            .order(layer.order)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                motion::tag(ui, motion::Motion::Still, 0);
                // The whole card takes the pointer: nothing under it reacts.
                let _ = ui.allocate_rect(rect, Sense::hover());
                gray_text(ui, true);
                // Discord: --background-gradient-highest (the theme gradient with
                // a 0.497 black overlay), else --background-base-low.
                // (Softer corners under a pill UI theme.)
                let round = if ui_theme::current().pills() { 12.0 } else { 8.0 };
                if !paint_theme_surface(ctx, ui.painter(), rect, round, surface::PANEL, &t) {
                    ui.painter().rect_filled(rect, round, t.bg_secondary_alt);
                }
                ui.painter().rect_stroke(rect, round, Stroke::new(1.0_f32, t.border_subtle));
                let account = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 58.0), rect.max);
                // Top down: the Spotify controller, the call, your account.
                let spotify_h = self.spotify_panel_height();
                if spotify_h > 0.0 {
                    let area = Rect::from_min_size(rect.min, vec2(rect.width(), spotify_h));
                    self.spotify_panel_ui(ui, area, &t);
                    ui.painter().hline(rect.x_range(), area.bottom(), Stroke::new(1.0_f32, t.border_subtle));
                }
                if in_voice {
                    // Laid out at its full height on your account row, and
                    // cut off at the card's top while it rises.
                    let top = Rect::from_min_max(pos2(rect.left() + 6.0, account.top() - self.voice_panel_full() + 6.0), pos2(rect.right() - 6.0, account.top()));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::top_down(egui::Align::Min)));
                    child.set_clip_rect(Rect::from_min_max(pos2(rect.left(), rect.top() + spotify_h), rect.max).intersect(ui.clip_rect()));
                    self.voice_panel(&mut child, &t);
                    ui.painter().hline(rect.x_range(), account.top(), Stroke::new(1.0_f32, t.border_subtle));
                }
                self.user_panel(ui, account, &t);
                gray_text(ui, false);
            });
    }

    /// While files are dragged over the window: "Upload to #channel".
    fn drop_overlay(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) || self.bot_modal.is_some() || self.onboarding_covers_chat() {
            return;
        }
        // (A slash command's file option shows its own box.)
        if self.command_file_target().is_some() {
            return;
        }
        let Some(ch) = self.current_channel else { return };
        let t = &self.theme;
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Foreground, egui::Id::new("drop_overlay")));
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(160));
        let card = Rect::from_center_size(screen.center(), vec2(320.0, 200.0));
        painter.rect(card, 12.0, t.accent.gamma_multiply(0.9), Stroke::new(1.5_f32, Color32::WHITE));
        let name = self.destination_name(ch);
        painter.text(card.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, crate::i18n::trf("Upload to {name}", &[("name", &name)]), bold_font(20.0), Color32::WHITE);
        painter.text(card.center() + vec2(0.0, 18.0), Align2::CENTER_CENTER, crate::i18n::tr("Up to 10 files"), FontId::proportional(14.0), Color32::WHITE);
    }
}

/// Lays `add` out `dx` points right of where `ui` would put it, cut off at
/// `ui`'s edge: a side panel sliding in. (Always in a child, so the panel's
/// widgets keep their ids when the slide ends.)
fn slid_in<R>(ui: &mut Ui, dx: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let full = ui.max_rect();
    let mut inner = ui.new_child(egui::UiBuilder::new().id_salt("slid_in").max_rect(full.translate(vec2(dx.round(), 0.0))).layout(*ui.layout()));
    inner.set_clip_rect(full.intersect(ui.clip_rect()));
    let r = add(&mut inner);
    ui.advance_cursor_after_rect(full);
    r
}

/// A title bar button's glyph (`cmd` 0 close, 1 maximize or restore, 2
/// minimize), centred on `m`. Painted rather than typed on every platform:
/// Segoe's caption glyphs exist only on Windows. The shapes are Segoe Fluent
/// Icons' at 10 px: a 10 px box, lines one pixel thick, slightly rounded
/// corners, minimize one row above the middle.
fn paint_caption_glyph(p: &egui::Painter, m: egui::Pos2, cmd: u8, maximized: bool, c: Color32) {
    let stroke = Stroke::new(1.0_f32, c);
    // (A path, not `rect_stroke`: that rounds the corners to whole pixels,
    // which puts a one pixel line across two.)
    let window = |rect: Rect| {
        let mut points = Vec::new();
        egui::epaint::tessellator::path::rounded_rectangle(&mut points, rect, egui::Rounding::same(1.0));
        egui::Shape::closed_line(points, stroke)
    };
    match cmd {
        0 => {
            p.line_segment([m + vec2(-5.0, -5.0), m + vec2(5.0, 5.0)], stroke);
            p.line_segment([m + vec2(-5.0, 5.0), m + vec2(5.0, -5.0)], stroke);
        }
        1 if maximized => {
            // The window in front, lower left...
            p.add(window(Rect::from_min_max(m + vec2(-4.5, -2.5), m + vec2(2.5, 4.5))));
            // ...and the top and right edges of the one behind it.
            let corner = m + vec2(3.0, -3.0);
            let arc = (0..=4).map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_8;
                corner + 1.5 * vec2(a.sin(), -a.cos())
            });
            let points = std::iter::once(m + vec2(-2.5, -4.5)).chain(arc).chain([m + vec2(4.5, 2.5)]).collect();
            p.add(egui::Shape::line(points, stroke));
        }
        1 => {
            p.add(window(Rect::from_center_size(m, vec2(9.0, 9.0))));
        }
        _ => {
            p.rect_filled(Rect::from_min_max(m + vec2(-5.0, -1.0), m + vec2(5.0, 0.0)), 0.0, c);
        }
    }
}

/// Whether GIFs / animated emoji play right now (only while RustCord is the
/// focused window, like Discord's default; a playing GIF redraws the window
/// many times a second).
static ANIMATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_animating(on: bool) {
    ANIMATE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn animating() -> bool {
    ANIMATE.load(std::sync::atomic::Ordering::Relaxed)
        && !REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed)
        && !crate::hibernate::active()
}

/// Whether a sticker that should move now does. With "Animate on
/// interaction" (which High Performance Mode turns on) one moves because you
/// point at it, so Reduced Motion doesn't stop it.
pub fn sticker_plays() -> bool {
    let relaxed = std::sync::atomic::Ordering::Relaxed;
    ANIMATE.load(relaxed) && !crate::hibernate::active() && (!REDUCED_MOTION.load(relaxed) || sticker_animation() == 1)
}

/// Settings → Accessibility → Reduced motion: nothing animates.
pub static REDUCED_MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Settings → Process Viewer → High Performance Mode: extras that cost
/// memory, processor or downloads are off (see `LocalPrefs::high_performance`).
pub static HIGH_PERFORMANCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn high_performance() -> bool {
    HIGH_PERFORMANCE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether a mouse button went down on `resp` this frame: the moment
/// Discord starts loading what the click will open (its popouts' "preload").
/// Never on hover, and never for a touch, which may be a swipe to scroll:
/// passing the pointer over rows asks Discord for nothing.
pub fn pressed_with_mouse(resp: &egui::Response) -> bool {
    resp.is_pointer_button_down_on() && resp.ctx.input(|i| i.pointer.any_pressed() && !i.any_touches())
}
/// Settings → Chat → "Play animated emoji" (Discord's animate_emoji).
pub static ANIMATE_EMOJI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Settings → Chat → "Play GIFs when RustCord is focused" (Discord's
/// gif_auto_play). Off: a GIF in chat plays only while the pointer is on it.
pub static GIF_AUTO_PLAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Discord's "Play sticker animations": 0 always, 1 on hover, 2 never.
pub static STICKER_ANIM: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn sticker_animation() -> u8 {
    STICKER_ANIM.load(std::sync::atomic::Ordering::Relaxed)
}
/// Accessibility choices read all over the UI (set by `features::apply_prefs`).
pub static CHAT_TEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(16.0f32.to_bits());
pub static GROUP_SPACING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(16.0f32.to_bits());
pub static UNDERLINE_LINKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static SWITCH_ICONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static NAME_STYLES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// Accessibility → Chat Message Display → Compact, and its small avatars.
pub static COMPACT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub static COMPACT_AVATARS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Accessibility → UI Density: 0 compact, 1 default, 2 spacious.
pub static DENSITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

/// A list row's height (channels, DMs, members) at the chosen UI Density.
pub fn dense(h: f32) -> f32 {
    match DENSITY.load(std::sync::atomic::Ordering::Relaxed) {
        0 => h - 6.0,
        2 => h + 6.0,
        _ => h,
    }
}
/// Appearance → other people's profiles in their own colours.
pub static PROFILE_THEMES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// What people wear on their profiles and beside their names. Each can be switched off in
/// Appearance, and isn't loaded then. (The profile editor and the shop show everything.)
#[derive(Clone, Copy)]
pub enum Worn {
    Banner,
    Decoration,
    Nameplate,
    Effect,
    Frame,
}

static WORN: [std::sync::atomic::AtomicBool; 5] = [const { std::sync::atomic::AtomicBool::new(true) }; 5];

impl Worn {
    pub fn shown(self) -> bool {
        WORN[self as usize].load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn show(self, on: bool) {
        WORN[self as usize].store(on, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Streamer Mode is hiding invite links.
pub static HIDE_INVITES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The "ALT" tag on pictures with a description.
pub static IMAGE_ALT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// The legacy (plain) message box.
pub static LEGACY_INPUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Saturation for custom colours (role colours), 0–1 as f32 bits (1: untouched).
pub static CUSTOM_SATURATION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// A custom colour (0xRRGGBB) with Accessibility → Saturation applied, when
/// "Apply saturation setting to custom colours" is on.
pub fn custom_color(c: u32) -> u32 {
    let k = f32::from_bits(CUSTOM_SATURATION.load(std::sync::atomic::Ordering::Relaxed));
    if k >= 0.995 {
        return c;
    }
    let (r, g, b) = ((c >> 16 & 255) as f32, (c >> 8 & 255) as f32, (c & 255) as f32);
    let grey = 0.299 * r + 0.587 * g + 0.114 * b;
    let mix = |v: f32| (grey + (v - grey) * k).round() as u32;
    // (Never 0: that means "no colour".)
    (mix(r) << 16 | mix(g) << 8 | mix(b)).max(1)
}
/// Role colours: 0 in names, 1 a dot next to names, 2 not shown.
pub static ROLE_COLORS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// "Show spoiler content": 0 on click, 1 on servers I moderate, 2 always.
pub static SPOILERS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The chat text size in px (Accessibility → Text size in chat).
pub fn chat_text() -> f32 {
    f32::from_bits(CHAT_TEXT.load(std::sync::atomic::Ordering::Relaxed))
}

/// URI to draw a GIF with: the frame the shared player (`video`) is on while
/// animations play, its first frame while they don't or until it's decoded.
/// Anything that isn't a GIF comes back as it is. (A GIF's bare address
/// shows its first frame too; nothing but the player plays GIFs.)
pub fn anim(url: &str) -> String {
    anim_if(url, animating())
}

/// [`anim`] for a picture in chat drawn at `rect`, where GIFs follow
/// [`GIF_AUTO_PLAY`]. A file being sent (`bytes://`) stays as it is: only
/// egui's own loader has it.
pub fn chat_anim(ui: &Ui, rect: Rect, url: &str) -> String {
    if url.starts_with("bytes://") {
        return url.to_string();
    }
    anim_sized(url, chat_gif_plays(ui, rect), None, ui.is_rect_visible(rect))
}

/// [`chat_anim`] for a picture that is shown whole at `rect`: a GIF then has
/// as many pixels as the screen has there.
fn chat_anim_whole(ui: &Ui, rect: Rect, url: &str) -> String {
    if url.starts_with("bytes://") {
        return url.to_string();
    }
    anim_sized(url, chat_gif_plays(ui, rect), Some(rect.size() * ui.ctx().pixels_per_point()), ui.is_rect_visible(rect))
}

/// Whether a GIF in chat drawn at `rect` plays right now.
pub fn chat_gif_plays(ui: &Ui, rect: Rect) -> bool {
    // (The pointer's place, not a response's hover: the star and the ALT tag
    // on a GIF take that from it.)
    gif_plays_now(eframe::pointer_over(ui, rect))
}

/// Whether a GIF plays right now, by itself or as you point at it.
pub fn gif_plays_now(pointed_at: bool) -> bool {
    let on = |v: &std::sync::atomic::AtomicBool| v.load(std::sync::atomic::Ordering::Relaxed);
    gif_plays(on(&ANIMATE) && !crate::hibernate::active(), on(&GIF_AUTO_PLAY) && !on(&REDUCED_MOTION), pointed_at)
}

/// `awake`: RustCord is the focused window. By itself a GIF plays with
/// Discord's setting on and Reduced Motion (High Performance Mode) off; the
/// one you point at plays either way, as Discord's do.
fn gif_plays(awake: bool, by_itself: bool, pointed_at: bool) -> bool {
    awake && (by_itself || pointed_at)
}

/// A picture Discord was asked to send with all its frames (as a WebP), or a USRBG banner:
/// about half of those are GIFs, and their addresses don't say which.
fn asks_for_frames(url: &str) -> bool {
    let address = url.split('#').next().unwrap_or(url);
    let usrbg = address.strip_prefix("https://").and_then(|a| a.strip_prefix(rencord::plugins::usrbg::HOST));
    address.split_once('?').is_some_and(|(_, query)| query.split('&').any(|q| q == "animated=true")) || usrbg.is_some_and(|rest| rest.starts_with('/'))
}

fn anim_if(url: &str, play: bool) -> String {
    anim_sized(url, play, None, true)
}

/// [`anim_if`], playing at the size it is `shown` at (px of the screen).
fn anim_sized(url: &str, play: bool, shown: Option<egui::Vec2>, visible: bool) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    if !path.ends_with(".gif") && !asks_for_frames(url) {
        return url.to_string();
    }
    let base = url.split('#').next().unwrap_or(url);
    // First frame as a plain image (decoded in the background) while the
    // animation loads, or when animations are paused. Discord's CDN serves
    // that frame as its own small PNG for avatars, banners, icons and emoji,
    // so the card fills in at once instead of waiting for the whole GIF.
    let cdn_still = path.ends_with(".gif")
        && base.starts_with("https://cdn.discordapp.com/")
        && ["/avatars/", "/banners/", "/icons/", "/emojis/", "/role-icons/", "/guild-tag-badges/"].iter().any(|p| base.contains(p));
    let still = if cdn_still {
        match base.split_once('?') {
            Some((p, q)) => format!("{}.png?{q}", p.trim_end_matches(".gif")),
            None => format!("{}.png", base.trim_end_matches(".gif")),
        }
    } else {
        // (The same file the player fetches: one download for both.)
        format!("{}#still", crate::video::clip_key(base))
    };
    if !play {
        return still;
    }
    // Playing: through the shared animation player (bounded memory, one clock).
    let key = shown.map_or(base.into(), |px| crate::video::shown_key(base, px.x, px.y));
    let frame = if visible { crate::video::frame_uri(&key, true) } else { crate::video::nearby_frame(&key) };
    frame.unwrap_or(still)
}

/// The surfaces Discord lays its client-theme overlays on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Surface {
    /// Server list, title bar (Discord's app frame).
    Frame,
    /// The channel list: the frame, except under a see-through CSS theme
    /// that gives it its own colour.
    Sidebar,
    /// Chat, member list and other main pages.
    Chat,
    /// The floating user panel (--background-gradient-highest).
    Panel,
    /// The message box: the panel's, except under a see-through CSS theme
    /// that gives it its own colour.
    Input,
}

/// Names for the surfaces (`surface::FRAME`, …).
pub mod surface {
    pub const FRAME: super::Surface = super::Surface::Frame;
    pub const SIDEBAR: super::Surface = super::Surface::Sidebar;
    pub const CHAT: super::Surface = super::Surface::Chat;
    pub const PANEL: super::Surface = super::Surface::Panel;
    pub const INPUT: super::Surface = super::Surface::Input;
}

/// The overlay colour (black / white at the theme's strength) for `s`.
fn overlay_color(t: &crate::style::Theme, s: Surface) -> Color32 {
    let o = &t.overlays;
    let a = match s {
        Surface::Frame | Surface::Sidebar => o.frame,
        Surface::Chat => o.chat,
        Surface::Panel | Surface::Input => o.panel,
    };
    let c = o.color;
    crate::style::rgba(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// The theme's gradient rendered once for the window's shape, reused by every
/// surface until the theme or the window's proportions change. 64 px wide:
/// a gradient is straight lines between its stops, which linear filtering
/// draws back exactly (only a stop's corner softens, within half a texel),
/// and RGB's turning one is drawn again on every step.
fn gradient_texture(ctx: &egui::Context, g: &crate::style::Gradient) -> egui::TextureId {
    use std::hash::{Hash, Hasher};
    let screen = ctx.screen_rect();
    let w = 64usize;
    let h = ((w as f32 * screen.height() / screen.width().max(1.0)).round() as usize).clamp(32, 512);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for (c, p) in &g.stops {
        c.to_array().hash(&mut hasher);
        p.to_bits().hash(&mut hasher);
    }
    g.angle.to_bits().hash(&mut hasher);
    h.hash(&mut hasher);
    let key = hasher.finish();
    let id = egui::Id::new("theme_gradient_texture");
    if let Some((k, tex)) = ctx.data(|d| d.get_temp::<(u64, egui::TextureHandle)>(id)) {
        if k == key {
            return tex.id();
        }
    }
    // Sample in a box of the window's proportions (the angle depends on them).
    // (RGB's turning gradient is drawn again every frame it moves.)
    let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(w as f32, h as f32));
    let (dir, len) = g.axis(area);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            pixels.push(g.color_along(0.5 + (pos2(x as f32 + 0.5, y as f32 + 0.5) - area.center()).dot(dir) / len));
        }
    }
    let image = egui::ColorImage { size: [w, h], pixels };
    let tex = ctx.load_texture("theme-gradient", image, egui::TextureOptions::LINEAR);
    let tid = tex.id();
    ctx.data_mut(|d| d.insert_temp(id, (key, tex)));
    tid
}

/// Under a client theme, paint the theme's gradient (fixed to the window, as
/// Discord's is) under `rect`, then Discord's overlay for the surface.
/// False (nothing drawn) without one: the caller fills as usual.
pub fn paint_theme_surface(ctx: &egui::Context, painter: &egui::Painter, rect: Rect, rounding: f32, surface: Surface, t: &crate::style::Theme) -> bool {
    match theme_surface_shapes(ctx, rect, rounding, surface, t) {
        Some(shapes) => {
            painter.extend(shapes);
            true
        }
        None => false,
    }
}

/// A theme's wallpaper behind everything, covering the window as CSS's
/// `background-size: cover` does (centred, cut to the window's shape).
pub fn paint_wallpaper(ctx: &egui::Context, picture: &egui::TextureHandle) {
    let screen = ctx.screen_rect();
    let size = picture.size_vec2();
    if size.x < 1.0 || size.y < 1.0 || screen.width() < 1.0 || screen.height() < 1.0 {
        return;
    }
    let scale = (screen.width() / size.x).max(screen.height() / size.y);
    let shown = vec2(screen.width() / (size.x * scale), screen.height() / (size.y * scale));
    let uv = Rect::from_center_size(pos2(0.5, 0.5), shown);
    ctx.layer_painter(egui::LayerId::background()).image(picture.id(), screen, uv, Color32::WHITE);
}

/// [`paint_theme_surface`]'s shapes (for a slot reserved under a frame).
pub fn theme_surface_shapes(ctx: &egui::Context, rect: Rect, rounding: f32, surface: Surface, t: &crate::style::Theme) -> Option<Vec<egui::Shape>> {
    if t.gradient.is_none() && t.glass {
        return Some(vec![egui::Shape::rect_filled(rect, rounding, glass_color(t, surface))]);
    }
    theme_overlay_shapes(ctx, rect, rounding, overlay_color(t, surface), t)
}

/// A surface over the see-through window: its colour, letting part of the
/// backdrop through. The frame lets the most through, the chat less (for
/// reading). At the default transparency (50 %) the frame is half solid, the
/// chat 72 % and panels 60 %; the macOS card's setting scales all three.
/// A see-through CSS theme's surfaces are its own colours instead.
fn glass_color(t: &crate::style::Theme, s: Surface) -> Color32 {
    let clear = t.glass_clear;
    if let Some(g) = &t.theme_glass {
        let c = match s {
            Surface::Frame => g.frame,
            Surface::Sidebar => g.sidebar,
            Surface::Chat => g.chat,
            Surface::Panel => g.panel,
            Surface::Input => g.input,
        };
        return crate::style::ThemeGlass::at(c, clear);
    }
    match s {
        Surface::Frame | Surface::Sidebar => t.bg_tertiary.gamma_multiply(1.0 - clear),
        Surface::Chat => t.bg_primary.gamma_multiply(1.0 - clear * 0.56),
        // (Panels lie on another surface, so they stack: the floating
        // account card over the lists comes out about 80 % solid.)
        Surface::Panel | Surface::Input => t.bg_secondary_alt.gamma_multiply(1.0 - clear * 0.8),
    }
}

/// What the bars on top of the message box are painted in (`plain` in an
/// ordinary window): as see-through as the box is, or they'd be black bars
/// over the see-through window (#736).
fn box_bar(t: &crate::style::Theme, plain: Color32) -> Color32 {
    if t.gradient.is_none() && t.glass {
        glass_color(t, Surface::Input)
    } else {
        plain
    }
}

/// The member list's / DM profile's background: the chat's surface again,
/// except over the see-through window, where the chat's own already lies
/// under it (a second coat would make this part nearly solid).
fn side_surface(ctx: &egui::Context, ui: &Ui, t: &crate::style::Theme) {
    if !t.glass {
        paint_theme_surface(ctx, ui.painter(), ui.max_rect(), 0.0, surface::CHAT, t);
    }
}

/// How much of a client theme's gradient covers the see-through window's
/// backdrop (its overlays are laid on top as usual): 60 % by default.
fn glass_gradient(t: &crate::style::Theme) -> f32 {
    1.0 - t.glass_clear * 0.8
}

/// Under a client theme, paint the gradient under `rect` with the theme's
/// overlay colour at `strength` (0-1): Discord's --background-gradient-lowest
/// / -lower surfaces, which no [`Surface`] names. False without a client theme.
pub fn paint_theme_overlay(ctx: &egui::Context, painter: &egui::Painter, rect: Rect, rounding: f32, strength: f32, t: &crate::style::Theme) -> bool {
    if t.gradient.is_none() && t.glass {
        painter.rect_filled(rect, rounding, glass_color(t, Surface::Chat));
        return true;
    }
    let c = t.overlays.color;
    let overlay = crate::style::rgba(c.r(), c.g(), c.b(), (strength.clamp(0.0, 1.0) * 255.0).round() as u8);
    match theme_overlay_shapes(ctx, rect, rounding, overlay, t) {
        Some(shapes) => {
            painter.extend(shapes);
            true
        }
        None => false,
    }
}

/// The theme's gradient under `rect` with `overlay` laid over it.
fn theme_overlay_shapes(ctx: &egui::Context, rect: Rect, rounding: f32, overlay: Color32, t: &crate::style::Theme) -> Option<Vec<egui::Shape>> {
    let g = t.gradient.as_ref().filter(|g| !g.stops.is_empty())?;
    let tex = gradient_texture(ctx, g);
    let tint = if t.glass { Color32::WHITE.gamma_multiply(glass_gradient(t)) } else { Color32::WHITE };
    let screen = ctx.screen_rect();
    let uv = |p: egui::Pos2| pos2((p.x - screen.left()) / screen.width().max(1.0), (p.y - screen.top()) / screen.height().max(1.0));
    let mut mesh = egui::Mesh::with_texture(tex);
    if rounding <= 0.0 {
        for p in [rect.left_top(), rect.right_top(), rect.left_bottom(), rect.right_bottom()] {
            mesh.vertices.push(egui::epaint::Vertex::new(p, uv(p), tint));
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
    } else {
        let mut outline = Vec::new();
        egui::epaint::tessellator::path::rounded_rectangle(&mut outline, rect, egui::Rounding::same(rounding));
        mesh.vertices.push(egui::epaint::Vertex::new(rect.center(), uv(rect.center()), tint));
        for p in &outline {
            mesh.vertices.push(egui::epaint::Vertex::new(*p, uv(*p), tint));
        }
        let n = outline.len() as u32;
        for i in 0..n {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
        }
    }
    Some(vec![egui::Shape::mesh(mesh), egui::Shape::rect_filled(rect, rounding, overlay)])
}

/// A server's icon to draw: its animated GIF through the shared animation
/// player while animations play, its still PNG otherwise.
pub fn guild_icon_uri(guild: &discord::model::Guild, size: u32) -> Option<String> {
    guild.icon_animated_url(size).map(|url| anim(&url))
}

/// A user's avatar to draw: an animated one plays while `playing` (Discord
/// plays them on hover, and always in profiles), still otherwise.
pub fn avatar_uri(user: &discord::model::User, size: u32, playing: bool) -> String {
    if playing && user.avatar.as_deref().is_some_and(|h| h.starts_with("a_")) {
        anim(&user.avatar_animated(size))
    } else {
        user.avatar_or_default(size)
    }
}

/// A user's avatar decoration (frame): Discord's animated PNG while `playing`
/// (played by the animation player), the still otherwise or while it loads.
/// None while decorations are switched off.
pub fn decoration_uri(user: &discord::model::User, playing: bool) -> Option<String> {
    Worn::Decoration.shown().then(|| any_decoration_uri(user, playing)).flatten()
}

/// The same with decorations switched off, for the one being picked.
pub fn any_decoration_uri(user: &discord::model::User, playing: bool) -> Option<String> {
    let d = user.avatar_decoration_data.as_ref().filter(|d| !d.asset.is_empty())?;
    let still = format!("https://cdn.discordapp.com/avatar-decoration-presets/{}.png?size=96&passthrough=false", d.asset);
    if playing && animating() && d.asset.starts_with("a_") {
        let moving = format!("https://cdn.discordapp.com/avatar-decoration-presets/{}.png?size=96&passthrough=true", d.asset);
        if let Some(frame) = crate::video::frame_uri(&moving, true) {
            return Some(frame);
        }
    }
    Some(still)
}

/// Image for an emoji given the way Discord's APIs do: a custom emoji ID, or
/// a name that is either the emoji itself ("🪖") or its shortcode
/// ("military_helmet").
pub fn emoji_image(id: Option<discord::model::Id>, name: Option<&str>, animated: bool) -> Option<String> {
    if let Some(id) = id.filter(|i| i.0 != 0) {
        return Some(emoji_img(id, animated, 48));
    }
    let name = name?.trim().trim_matches(':');
    if let Some((base, tone)) = name.split_once("::skin-tone-") {
        let emoji = crate::emoji::toned(crate::emoji::by_any_name(base)?, tone.parse().ok()?)?;
        return Some(crate::emoji::twemoji_url(emoji));
    }
    let chars: Vec<char> = name.chars().collect();
    if crate::emoji::emoji_len(&chars, 0).is_some() {
        return Some(crate::emoji::twemoji_url(name));
    }
    if let Some(e) = crate::emoji::from_shortcode(name) {
        return Some(crate::emoji::twemoji_url(&e));
    }
    crate::emoji_data::CATEGORIES
        .iter()
        .flat_map(|(_, items)| items.iter())
        .find(|(_, n)| *n == name)
        .map(|(e, _)| crate::emoji::twemoji_url(e))
}

/// Custom emoji image, animated when it is.
pub fn emoji_img(id: discord::model::Id, animated: bool, size: u32) -> String {
    let animated = animated && ANIMATE_EMOJI.load(std::sync::atomic::Ordering::Relaxed) && !crate::hibernate::active();
    anim(&discord::model::emoji_url(id, animated, size))
}

/// A picture in chat drawn at `rect` that should play if it's a GIF: shows
/// `still` until (or unless) the animated version loads.
pub fn animated_or_still(ui: &Ui, rect: Rect, animated: Option<&str>, still: &str) -> String {
    if let Some(a) = animated {
        let uri = chat_anim_whole(ui, rect, a);
        match egui::Image::new(uri.clone()).load_for_size(ui.ctx(), rect.size()) {
            Ok(egui::load::TexturePoll::Ready { .. }) => return uri,
            Ok(egui::load::TexturePoll::Pending { .. }) | Err(_) => {}
        }
    }
    still.to_string()
}

/// Paint a single line of text with its emoji as Twemoji images (like
/// Discord's channel names), left edge at `pos.x`, centred on `pos.y`.
/// Returns the drawn rect.
pub fn paint_text_emoji(ui: &Ui, painter: &egui::Painter, pos: egui::Pos2, text: &str, font: FontId, color: Color32) -> Rect {
    paint_emoji_line(ui, painter, pos, text, font, color, false, None)
}

/// A channel topic on one line, as Discord's header shows it: its emoji
/// (custom ones too) as pictures, newlines as spaces, cut with "…" to fit
/// `max_w`. Returns the drawn rect and whether it was cut.
pub fn paint_topic(ui: &Ui, painter: &egui::Painter, pos: egui::Pos2, topic: &str, font: FontId, color: Color32, max_w: f32) -> (Rect, bool) {
    let one_line = topic.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown = elide_emoji_line(ui, &one_line, &font, max_w, true);
    let cut = shown != one_line;
    (paint_emoji_line(ui, painter, pos, &shown, font, color, true, None), cut)
}

/// Lays out `add` without letting it widen `ui`: what is too wide (a long name
/// in a narrow panel) is cut at the edge, and what follows still wraps there.
pub(super) fn within_width<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let room = ui.available_rect_before_wrap();
    let layout = *ui.layout();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout));
    let out = add(&mut child);
    let used = child.min_rect();
    ui.advance_cursor_after_rect(used.with_max_x(used.right().min(room.right())));
    out
}

/// Emoji at `chars[i]`: (char count, Some((ID, animated)) for a custom one).
/// With `custom`, also Discord's `<:name:id>` / `<a:name:id>`, which names
/// show as typed. No image URL here: layout runs inside `ui.fonts`, and an
/// animated emoji's URL asks the context for its frame, which deadlocks there.
fn emoji_at(chars: &[char], i: usize, custom: bool) -> Option<(usize, Option<(discord::model::Id, bool)>)> {
    if custom && chars[i] == '<' {
        if let Some((n, id, animated)) = chat::custom_emoji_parts(&chars[i..]) {
            return Some((n, Some((id, animated))));
        }
    }
    Some((crate::emoji::emoji_len(chars, i)?, None))
}

/// A piece of a line [`paint_emoji_line`] draws: text, an emoji (its
/// picture's URL), or a separator it draws itself (see [`bracket_separator`]
/// and [`separator_bar`]).
enum LinePiece {
    Text(String),
    Emoji(String),
    Bracket { closing: bool },
    Bar { stroke: f32 },
}

fn paint_emoji_line(ui: &Ui, painter: &egui::Painter, mut pos: egui::Pos2, text: &str, font: FontId, color: Color32, custom: bool, right: Option<f32>) -> Rect {
    let chars: Vec<char> = text.chars().collect();
    let size = font.size * 1.15;
    // With right-to-left text, each character's bidi level: the pieces are
    // drawn in the order a browser lays the line out (an emoji between two
    // Arabic words goes between them, right to left). None for other text,
    // which is drawn in its own order.
    let levels = if let Some(right) = right {
        emoji_line_bidi(text, &chars, custom, true).map(|(rtl, levels)| {
            if rtl {
                pos.x = right - text_emoji_width(ui, text, &font);
            }
            levels
        })
    } else {
        emoji_line_levels(text, &chars, custom)
    };
    let level = |i: usize| levels.as_ref().map_or(0, |l| l[i]);
    // Each piece with its bidi level; text is cut where its direction changes.
    let mut pieces: Vec<(LinePiece, u8)> = Vec::new();
    let mut run = String::new();
    let mut run_level = 0;
    let flush = |run: &mut String, run_level: u8, pieces: &mut Vec<(LinePiece, u8)>| {
        if !run.is_empty() {
            pieces.push((LinePiece::Text(std::mem::take(run)), run_level));
        }
    };
    let mut i = 0;
    let mut after_emoji = false;
    while i < chars.len() {
        if let Some((n, found)) = emoji_at(&chars, i, custom) {
            flush(&mut run, run_level, &mut pieces);
            let url = match found {
                Some((id, animated)) => emoji_img(id, animated, 48),
                None => crate::emoji::twemoji_url(&chars[i..i + n].iter().collect::<String>()),
            };
            pieces.push((LinePiece::Emoji(url), level(i)));
            i += n;
            after_emoji = true;
            continue;
        }
        let c = chars[i];
        if let Some(closing) = bracket_separator(&chars, i, after_emoji) {
            flush(&mut run, run_level, &mut pieces);
            pieces.push((LinePiece::Bracket { closing }, level(i)));
        } else if let Some(stroke) = separator_bar(c) {
            flush(&mut run, run_level, &mut pieces);
            pieces.push((LinePiece::Bar { stroke }, level(i)));
        } else {
            // A joiner goes with the letter it joins: the one after it when
            // it starts a word (see `joins_next_letter`), else the one before.
            let piece_level = match c {
                _ if joins_next_letter(&chars, i) => level(i + 1),
                '\u{200C}' | '\u{200D}' => run_level,
                _ => level(i),
            };
            if piece_level != run_level {
                flush(&mut run, run_level, &mut pieces);
                run_level = piece_level;
            }
            match c {
                // Variation selectors on their own have no glyph. (Joiners
                // have none either, but they stay: they choose the forms of
                // the Arabic letters beside them, as they do when measured.)
                '\u{FE0F}' | '\u{FE0E}' => {}
                // The full-width "・" servers use as a separator: the fallback
                // font draws it small and high; Discord shows a centred dot.
                '\u{30FB}' | '\u{FF65}' => run.push_str(" · "),
                c => run.push(c),
            }
        }
        after_emoji = false;
        i += 1;
    }
    flush(&mut run, run_level, &mut pieces);

    let mut x = pos.x;
    // A galley's size is rounded to a whole point. With right-to-left text,
    // cut where its direction changes, the pieces go by their exact widths
    // instead, so the cuts add no gaps and the line is as wide as measured.
    let exact = levels.is_some();
    let mut draw = |(piece, level): &mut (LinePiece, u8)| match piece {
        LinePiece::Text(run) => {
            // A right-to-left piece between right-to-left marks, so the
            // spaces at its ends stay on its right-to-left sides.
            let run = if *level % 2 == 1 { format!("\u{200F}{run}\u{200F}") } else { std::mem::take(run) };
            if exact {
                let galley = painter.layout_no_wrap(run, font.clone(), color);
                let width = galley.rows.iter().map(|row| row.rect.width()).fold(0.0, f32::max);
                painter.galley(Align2::LEFT_CENTER.anchor_size(pos2(x, pos.y), galley.size()).min, galley, color);
                x += width;
            } else {
                x = painter.text(pos2(x, pos.y), Align2::LEFT_CENTER, run, font.clone(), color).right();
            }
        }
        LinePiece::Emoji(url) => {
            let r = Rect::from_min_size(pos2(x + 1.0, pos.y - size / 2.0), vec2(size, size));
            if painter.clip_rect().contains_rect(r) {
                paint_contained(ui, r, egui::Image::new(std::mem::take(url)));
            }
            x = r.right() + 1.0;
        }
        // A corner bracket beside an emoji ("📢」news"): the CJK font draws
        // it small, pressed against the emoji, with a full-width gap after
        // it, so it reads as "┘". Discord shows a bracket with room on both
        // sides, drawn here the same way.
        LinePiece::Bracket { closing } => {
            let adv = font.size * BRACKET_ADVANCE;
            let (h, hook) = (font.size * 0.8, font.size * 0.22);
            let cx = x + adv / 2.0;
            let (top, bottom) = (pos.y - h / 2.0, pos.y + h / 2.0);
            let s = egui::Stroke::new(1.3_f32, color);
            painter.line_segment([pos2(cx, top), pos2(cx, bottom)], s);
            if *closing {
                painter.line_segment([pos2(cx - hook, bottom), pos2(cx, bottom)], s);
            } else {
                painter.line_segment([pos2(cx, top), pos2(cx + hook, top)], s);
            }
            x += adv;
        }
        // The vertical bars servers put between an emoji and the name
        // ("📢┃news"): the fallback font hangs them below the line, beside
        // the emoji like a corner. Discord shows a bar centred on the text.
        LinePiece::Bar { stroke } => {
            let adv = font.size * BAR_ADVANCE;
            let (h, cx) = (font.size * 0.95, x + adv / 2.0);
            painter.line_segment([pos2(cx, pos.y - h / 2.0), pos2(cx, pos.y + h / 2.0)], egui::Stroke::new(*stroke, color));
            x += adv;
        }
    };
    match levels {
        Some(_) => {
            for k in egui::epaint::text::visual_order(&pieces.iter().map(|(_, level)| *level).collect::<Vec<_>>()) {
                draw(&mut pieces[k]);
            }
        }
        None => pieces.iter_mut().for_each(&mut draw),
    }
    Rect::from_min_max(pos2(pos.x, pos.y - size / 2.0), pos2(x, pos.y + size / 2.0))
}

/// Each character's bidi level in a line [`paint_emoji_line`] draws, `None`
/// when nothing in it runs right to left (see
/// [`egui::epaint::text::bidi_levels`]). Each emoji counts as one neutral
/// object (U+FFFC), as a browser counts a picture: the name and ID in a
/// custom emoji's `<:name:id>`, or a flag's letters, would run left to right
/// and split the right-to-left text around it.
fn emoji_line_levels(text: &str, chars: &[char], custom: bool) -> Option<Vec<u8>> {
    emoji_line_bidi(text, chars, custom, false).map(|(_, levels)| levels)
}

fn emoji_line_bidi(text: &str, chars: &[char], custom: bool, plaintext: bool) -> Option<(bool, Vec<u8>)> {
    if !egui::epaint::text::has_right_to_left(text) {
        return None;
    }
    // The line as the algorithm reads it, and where each character is in it.
    let (mut line, mut at) = (String::with_capacity(text.len()), Vec::with_capacity(chars.len()));
    let (mut i, mut n) = (0, 0);
    while i < chars.len() {
        match emoji_at(chars, i, custom) {
            Some((len, _)) => {
                line.push('\u{FFFC}');
                at.extend(std::iter::repeat_n(n, len));
                i += len;
            }
            None => {
                line.push(chars[i]);
                at.push(n);
                i += 1;
            }
        }
        n += 1;
    }
    let (rtl, levels) = if plaintext {
        egui::epaint::text::plaintext_levels(&line)?
    } else {
        (false, egui::epaint::text::bidi_levels(&line)?)
    };
    Some((rtl, at.into_iter().map(|k| levels[k]).collect()))
}

/// A joiner (ZWJ, ZWNJ) before a letter that joins (Arabic): it chooses that
/// letter's form, so it goes with it, measured and drawn as one word.
fn joins_next_letter(chars: &[char], i: usize) -> bool {
    matches!(chars[i], '\u{200C}' | '\u{200D}') && chars.get(i + 1).is_some_and(|&c| egui::epaint::text::starts_shaped_run(c))
}

/// How wide a corner-bracket separator is drawn, in multiples of the font size.
const BRACKET_ADVANCE: f32 = 0.6;
/// How wide a vertical-bar separator is drawn, in multiples of the font size.
const BAR_ADVANCE: f32 = 0.5;

/// A CJK corner bracket used as a separator beside an emoji ("📢」news"):
/// Some(true) for a closing one (」』), Some(false) for an opening one
/// (「『). Quotes in Japanese text, not beside an emoji, stay text.
fn bracket_separator(chars: &[char], i: usize, after_emoji: bool) -> Option<bool> {
    let closing = match chars[i] {
        '\u{300D}' | '\u{300F}' => true,
        '\u{300C}' | '\u{300E}' => false,
        _ => return None,
    };
    let before_emoji = i + 1 < chars.len() && crate::emoji::emoji_len(chars, i + 1).is_some();
    (after_emoji || before_emoji).then_some(closing)
}

/// A vertical-bar separator `paint_text_emoji` draws itself, and its stroke
/// width: heavy "┃", light "│", "︱" and the full-width "｜".
fn separator_bar(c: char) -> Option<f32> {
    match c {
        '\u{2503}' => Some(2.0),
        '\u{2502}' | '\u{FE31}' | '\u{FF5C}' => Some(1.2),
        _ => None,
    }
}

/// Lays `chars` out the way `paint_text_emoji` draws them, without drawing:
/// calls `step(end, x, split)` after each emoji or character with the index
/// reached and the width so far, and returns the whole width. `split` says
/// the step cuts a word whose letters join or combine: cut there, its last
/// letter takes another form, and so another width. Every measurement of
/// such text goes through here, so measuring and drawing can't drift apart.
fn text_emoji_layout(f: &egui::text::Fonts, chars: &[char], font: &FontId, custom: bool, mut step: impl FnMut(usize, f32, bool)) -> f32 {
    let emoji_w = font.size * 1.15 + 2.0;
    let (mut x, mut i, mut after_emoji) = (0.0, 0, false);
    while i < chars.len() {
        if let Some((n, _)) = emoji_at(chars, i, custom) {
            x += emoji_w;
            i += n;
            after_emoji = true;
        } else if egui::epaint::text::starts_shaped_run(chars[i]) || joins_next_letter(chars, i) {
            // Letters that join (Arabic) or combine (Bengali…) are as wide as
            // their word shapes them, not as each one alone.
            let end = i + chars[i..].iter().take_while(|&&c| egui::epaint::text::continues_shaped_run(c)).count();
            let galley = shaped_word(f, &chars[i..end], font);
            let glyphs = galley.rows.first().map_or(&[][..], |row| &row.glyphs[..]);
            let start_x = x;
            for (k, glyph) in glyphs.iter().enumerate() {
                x += glyph.advance_width;
                // A step after each cluster (a letter with its marks; the
                // others take no room), so "…" never cuts one, nor a joiner
                // from its letter. (The word's end gets its step below.)
                if x > start_x && glyphs.get(k + 1).is_some_and(|next| next.advance_width > 0.0) {
                    step(i + k + 1, x, true);
                }
            }
            i = end;
            after_emoji = false;
        } else {
            x += match chars[i] {
                _ if bracket_separator(chars, i, after_emoji).is_some() => font.size * BRACKET_ADVANCE,
                c if separator_bar(c).is_some() => font.size * BAR_ADVANCE,
                '\u{FE0F}' | '\u{FE0E}' | '\u{200D}' => 0.0,
                '\u{30FB}' | '\u{FF65}' => f.glyph_width(font, ' ') * 2.0 + f.glyph_width(font, '·'),
                c => f.glyph_width(font, c),
            };
            after_emoji = false;
            i += 1;
            // A letter's combining marks go with it, so "…" never cuts between them.
            while chars.get(i).is_some_and(|&c| is_combining_diacritic(c)) {
                x += f.glyph_width(font, chars[i]);
                i += 1;
            }
        }
        step(i, x, false);
    }
    x
}

/// A word whose letters join or combine, laid out as one (a galley from the
/// cache): its glyphs' advances are its letters' widths.
fn shaped_word(f: &egui::text::Fonts, word: &[char], font: &FontId) -> std::sync::Arc<egui::Galley> {
    f.layout_no_wrap(word.iter().collect(), font.clone(), Color32::WHITE)
}

/// The combining diacritical mark blocks (accents, stacked "Zalgo" marks),
/// which the text layout draws on the letter before them.
fn is_combining_diacritic(c: char) -> bool {
    c >= '\u{300}' && matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// Width of `text` as `paint_text_emoji` draws it on one line.
pub fn text_emoji_width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    let chars: Vec<char> = text.chars().collect();
    ui.fonts(|f| text_emoji_layout(f, &chars, font, false, |_, _, _| {}))
}

/// Draws `widget` over what is already laid out, at `rect`, and leaves the
/// layout as it is. ([`Ui::put`] moves it to just under the widget: with a
/// button in the middle of a header, what comes next covers the rest of it.)
pub fn put_over(ui: &mut Ui, rect: Rect, widget: impl egui::Widget) -> Response {
    let layout = egui::Layout::centered_and_justified(ui.layout().main_dir());
    ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout)).add(widget)
}

/// Puts `insert` at the caret of the text box `id`, whose text is `text`,
/// and the caret after it; nothing if that makes it longer than `limit`.
pub fn insert_at_caret(ctx: &egui::Context, id: egui::Id, text: &mut String, insert: &str, limit: usize) {
    let len = text.chars().count();
    if len + insert.chars().count() > limit {
        return;
    }
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let at = state.cursor.char_range().map_or(len, |r| r.primary.index.max(r.secondary.index).min(len));
    let byte = text.char_indices().nth(at).map_or(text.len(), |(b, _)| b);
    text.insert_str(byte, insert);
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at + insert.chars().count()))));
    state.store(ctx, id);
}

/// A field's emoji button (`size` px square), which opens a picker.
pub fn emoji_button(ui: &mut Ui, t: &Theme, id: egui::Id, size: f32) -> Response {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let resp = ui.interact(r, id, Sense::click()).on_hover_text(crate::i18n::tr("Select emoji")).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, crate::style::overlay(0.12));
    }
    paint_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(20.0, 20.0)), icon::EMOJI, if resp.hovered() { t.header_primary } else { t.interactive_normal });
    resp
}

/// `text` as `paint_text_emoji` draws it, cut with "…" to fit `max_w`
/// (Discord's `text-overflow: ellipsis`). Emoji and a letter's combining
/// marks are never split.
pub fn elide_text_emoji<'a>(ui: &Ui, text: &'a str, font: &FontId, max_w: f32) -> std::borrow::Cow<'a, str> {
    elide_emoji_line(ui, text, font, max_w, false)
}

fn elide_emoji_line<'a>(ui: &Ui, text: &'a str, font: &FontId, max_w: f32, custom: bool) -> std::borrow::Cow<'a, str> {
    let chars: Vec<char> = text.chars().collect();
    // (end index in `chars`, width up to there, whether it cuts a word whose
    // letters join, see `text_emoji_layout`)
    let mut ends: Vec<(usize, f32, bool)> = Vec::with_capacity(chars.len());
    let (dots, total) = ui.fonts(|f| (f.glyph_width(font, '…'), text_emoji_layout(f, &chars, font, custom, |end, x, split| ends.push((end, x, split)))));
    // (Half a pixel of slack: kerning and rounding.)
    if total <= max_w + 0.5 {
        return text.into();
    }
    let fit = ends.iter().take_while(|(_, w, _)| w + dots <= max_w).count();
    let mut keep = fit.checked_sub(1).map_or(0, |k| ends[k].0);
    if fit > 0 && ends[fit - 1].2 {
        // Cut inside a word whose letters join, its last letter kept takes
        // its end form, often a wider one (a final beh is far wider than a
        // middle one). The cut word is measured again, a step back at a time
        // (a few steps at most); failing that, the cut goes before the word.
        let word = ends[..fit].iter().rposition(|e| !e.2);
        let (start, x) = word.map_or((0, 0.0), |k| (ends[k].0, ends[k].1));
        keep = start;
        ui.fonts(|f| {
            for &(end, _, _) in ends[word.map_or(0, |k| k + 1)..fit].iter().rev().take(3) {
                let cut = shaped_word(f, &chars[start..end], font);
                if x + cut.rows.iter().flat_map(|row| &row.glyphs).map(|g| g.advance_width).sum::<f32>() + dots <= max_w {
                    keep = end;
                    break;
                }
            }
        });
    }
    let head: String = chars[..keep].iter().collect();
    format!("{}…", head.trim_end()).into()
}

/// Blurred previews kept (a few KB each): past this many, the ones shown
/// longest ago go. They used to stay for the whole session, one for every
/// picture ever scrolled past.
const THUMBS_KEPT: usize = 256;

/// Blurred preview textures, by placeholder, and the pass each was last drawn.
type Thumbs = std::collections::HashMap<String, (Option<egui::TextureHandle>, u64)>;
static THUMBS: std::sync::Mutex<Option<Thumbs>> = std::sync::Mutex::new(None);

/// Let go of the blurred preview textures (Game Mode, or RustCord in the tray).
pub(crate) fn forget_thumb_textures() {
    *THUMBS.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Discord's blurred preview for a picture, as a small texture (cached per
/// preview, see [`THUMBS_KEPT`]).
fn thumb_texture(ctx: &egui::Context, placeholder: &str) -> Option<egui::TextureHandle> {
    use base64::Engine;
    let pass = ctx.cumulative_pass_nr();
    let mut thumbs = THUMBS.lock().unwrap_or_else(|e| e.into_inner());
    let thumbs = thumbs.get_or_insert_with(Thumbs::new);
    if let Some((known, shown)) = thumbs.get_mut(placeholder) {
        *shown = pass;
        return known.clone();
    }
    if thumbs.len() >= THUMBS_KEPT {
        let mut by_age: Vec<u64> = thumbs.values().map(|(_, shown)| *shown).collect();
        by_age.sort_unstable();
        let cut = by_age[THUMBS_KEPT / 4];
        thumbs.retain(|_, (_, shown)| *shown > cut);
    }
    let texture = base64::engine::general_purpose::STANDARD
        .decode(placeholder.trim_end_matches('='))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(placeholder.trim_end_matches('=')))
        .ok()
        .and_then(|hash| thumbhash::thumb_hash_to_rgba(&hash).ok())
        .filter(|(w, h, rgba)| *w > 0 && *h > 0 && rgba.len() == w * h * 4)
        .map(|(w, h, rgba)| ctx.load_texture(format!("thumbhash-{placeholder}"), egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba), egui::TextureOptions::LINEAR));
    thumbs.insert(placeholder.to_string(), (texture.clone(), pass));
    texture
}

/// Where a right-clicked picture waits for the message menu that opens on it.
const MENU_MEDIA_CLICK: &str = "menu_media_click";
const MENU_MEDIA: &str = "menu_media";

/// A right-click landed on this picture: remember it (the file to copy and
/// the link to share) for the message menu's Copy Image / Save Image /
/// Copy Link / Open Link.
pub fn note_media(ui: &Ui, resp: &egui::Response, image: &str, link: &str) {
    if ui.input(|i| i.pointer.secondary_clicked()) && ui.rect_contains_pointer(resp.rect) {
        let frame = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(MENU_MEDIA_CLICK), (image.to_string(), link.to_string(), frame)));
    }
}

/// Where a right-clicked video waits for the message menu.
const MENU_VIDEO_CLICK: &str = "menu_video_click";
const MENU_VIDEO: &str = "menu_video";

/// A right-click landed on this video: remember its file for the message
/// menu's Save Video / Copy Link / Open Link.
pub fn note_video(ui: &Ui, rect: Rect, url: &str) {
    if ui.input(|i| i.pointer.secondary_clicked()) && ui.rect_contains_pointer(rect) {
        let frame = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(MENU_VIDEO_CLICK), (url.to_string(), frame)));
    }
}

/// The open message menu's video, if it was opened on one.
pub fn menu_video(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp(egui::Id::new(MENU_VIDEO)))
}

/// Where a right-clicked link in a message's text waits for the message menu.
const MENU_LINK_CLICK: &str = "menu_link_click";
const MENU_LINK: &str = "menu_link";

/// A right-click landed on this link in a message's text: remember it for
/// the message menu's Copy Link / Open Link (which opens it in the browser,
/// even a Discord link a click would follow in RustCord).
pub fn note_link(ui: &Ui, resp: &egui::Response, link: &str) {
    if ui.input(|i| i.pointer.secondary_clicked()) && ui.rect_contains_pointer(resp.rect) {
        let frame = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(MENU_LINK_CLICK), (link.to_string(), frame)));
    }
}

/// The message menu is opening: it gets the picture, video or link
/// right-clicked just now, if any.
pub fn claim_menu_media(ctx: &egui::Context) {
    let frame = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let click = d.remove_temp::<(String, String, u64)>(egui::Id::new(MENU_MEDIA_CLICK));
        match click.filter(|c| c.2 + 1 >= frame) {
            Some((image, link, _)) => d.insert_temp(egui::Id::new(MENU_MEDIA), (image, link)),
            None => d.remove::<(String, String)>(egui::Id::new(MENU_MEDIA)),
        }
        let click = d.remove_temp::<(String, u64)>(egui::Id::new(MENU_LINK_CLICK));
        match click.filter(|c| c.1 + 1 >= frame) {
            Some((link, _)) => d.insert_temp(egui::Id::new(MENU_LINK), link),
            None => d.remove::<String>(egui::Id::new(MENU_LINK)),
        }
        let click = d.remove_temp::<(String, u64)>(egui::Id::new(MENU_VIDEO_CLICK));
        match click.filter(|c| c.1 + 1 >= frame) {
            Some((video, _)) => d.insert_temp(egui::Id::new(MENU_VIDEO), video),
            None => d.remove::<String>(egui::Id::new(MENU_VIDEO)),
        }
    });
}

/// The open message menu's link in the text, if it was opened on one.
pub fn menu_link(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp(egui::Id::new(MENU_LINK)))
}

/// The open message menu's picture: (file, link).
pub fn menu_media(ctx: &egui::Context) -> Option<(String, String)> {
    ctx.data(|d| d.get_temp(egui::Id::new(MENU_MEDIA)))
}

/// A clickable picture in chat of `size` (a GIF plays: see [`chat_anim`]). While it loads, Discord's blurred preview of it
/// (`placeholder`) fills its place, or a quiet grey box, instead of a spinner;
/// when it arrives it fades in over that preview (95 % in 0.2 s), unless it
/// was already loaded or motion is off.
pub fn media_image(ui: &mut Ui, url: &str, size: egui::Vec2, rounding: f32, placeholder: Option<&str>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let url = chat_anim_whole(ui, rect, url);
    let ready = matches!(egui::Image::new(url.as_str()).load_for_size(ui.ctx(), size), Ok(egui::load::TexturePoll::Ready { .. }));
    let fade = egui::Id::new(("media_fade", url.as_str()));
    if ready && vencord_extras::cover_blurred(ui, rect, rounding, placeholder) {
        return resp;
    }
    if ready {
        let alpha = media_fade_in(ui, fade);
        if alpha < 1.0 {
            ui.painter().add(media_stand_in(ui.ctx(), rect, rounding, placeholder));
        }
        egui::Image::new(url).rounding(rounding).tint(Color32::WHITE.gamma_multiply(alpha)).paint_at(ui, rect);
        return resp;
    }
    // (Waiting for it: it fades in when it comes.)
    ui.ctx().data_mut(|d| d.insert_temp(fade, f64::NAN));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().add(media_stand_in(ui.ctx(), rect, rounding, placeholder));
    resp
}

/// How far a picture that just arrived has faded in (kept under `fade`): 1
/// once it's done, or when nothing was waiting for it.
fn media_fade_in(ui: &Ui, fade: egui::Id) -> f32 {
    let Some(since) = ui.ctx().data(|d| d.get_temp::<f64>(fade)) else { return 1.0 };
    let now = ui.input(|i| i.time);
    let t = if since.is_nan() {
        // It was waiting and is here: the fade starts now.
        if !animating() {
            ui.ctx().data_mut(|d| d.remove::<f64>(fade));
            return 1.0;
        }
        ui.ctx().data_mut(|d| d.insert_temp(fade, now));
        0.0
    } else {
        (now - since) as f32
    };
    let (p, done) = motion::Spring::FADE.progress(t);
    if done {
        ui.ctx().data_mut(|d| d.remove::<f64>(fade));
        return 1.0;
    }
    ui.ctx().request_repaint();
    p.clamp(0.0, 1.0)
}

/// What stands in for a picture that isn't here (or is fading in): its
/// blurred preview, or a quiet grey box.
fn media_stand_in(ctx: &egui::Context, rect: Rect, rounding: impl Into<egui::Rounding>, placeholder: Option<&str>) -> egui::Shape {
    match placeholder.and_then(|p| thumb_texture(ctx, p)) {
        Some(texture) => {
            let mut shape = egui::epaint::RectShape::filled(rect, rounding, Color32::WHITE);
            shape.fill_texture_id = texture.id();
            shape.uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            shape.into()
        }
        None => egui::Shape::rect_filled(rect, rounding, crate::style::overlay(0.06)),
    }
}

/// Paint an image filling `rect`, cropped to keep its proportions (CSS
/// `object-fit: cover`, how Discord shows banners).
pub fn paint_cover(ui: &Ui, rect: Rect, uri: &str, rounding: egui::Rounding) {
    let img = egui::Image::new(uri);
    if let Ok(egui::load::TexturePoll::Ready { texture }) = img.load_for_size(ui.ctx(), rect.size()) {
        let (tw, th) = (texture.size.x.max(1.0), texture.size.y.max(1.0));
        let scale = (rect.width() / tw).max(rect.height() / th);
        let (vw, vh) = ((rect.width() / scale / tw).min(1.0), (rect.height() / scale / th).min(1.0));
        let uv = Rect::from_min_max(pos2((1.0 - vw) / 2.0, (1.0 - vh) / 2.0), pos2((1.0 + vw) / 2.0, (1.0 + vh) / 2.0));
        img.uv(uv).rounding(rounding).paint_at(ui, rect);
    }
}

/// Paint an image whole inside `rect`, centred, keeping its proportions (CSS
/// `object-fit: contain`). How Discord shows emoji: a custom one needn't be
/// square.
pub fn paint_contained(ui: &Ui, rect: Rect, img: egui::Image<'_>) {
    match img.load_for_size(ui.ctx(), rect.size()) {
        Ok(egui::load::TexturePoll::Ready { texture }) => egui::widgets::paint_texture_at(ui.painter(), contained(rect, texture.size), img.image_options(), &texture),
        // (Loading, or it failed: what egui shows then.)
        _ => img.paint_at(ui, rect),
    }
}

/// The largest rect of `size`'s proportions that fits in `rect`, centred.
pub fn contained(rect: Rect, size: egui::Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return rect;
    }
    Rect::from_center_size(rect.center(), size * (rect.width() / size.x).min(rect.height() / size.y))
}

/// A shape at `alpha` of its strength (meshes and filled rects; others as is).
pub fn fade_shape(shape: egui::Shape, alpha: f32) -> egui::Shape {
    match shape {
        egui::Shape::Mesh(mut m) => {
            for v in &mut m.vertices {
                v.color = v.color.gamma_multiply(alpha);
            }
            egui::Shape::Mesh(m)
        }
        egui::Shape::Rect(mut r) => {
            r.fill = r.fill.gamma_multiply(alpha);
            egui::Shape::Rect(r)
        }
        other => other,
    }
}

/// For floating areas pinned by their bottom edge above what opens them.
pub trait SizedOffScreen {
    /// The area's first frame laid out off screen.
    ///
    /// egui lays out an area it hasn't shown before once, invisibly, to learn
    /// its size, placing it as though it were 400 px tall. An area pinned by
    /// its bottom then lands too low, over the button that was just clicked.
    /// egui works out what the pointer is over from the last frame's widgets,
    /// so on the next frame a row of the area takes the hover from that
    /// button: a row that opens a flyout on hover opens it (the account
    /// menu's status picker), and the button loses its hover for a frame.
    fn sized_off_screen(self, ctx: &egui::Context) -> Self;
}

impl SizedOffScreen for egui::Area {
    fn sized_off_screen(self, ctx: &egui::Context) -> Self {
        if ctx.memory(|m| m.area_rect(self.layer().id).is_some()) {
            return self;
        }
        self.fixed_pos(pos2(-100_000.0, -100_000.0)).constrain(false)
    }
}

/// Discord's server-icon shape ("blob mask"): a squircle whose corners are
/// three cubic curves, from its 40 × 40 SVG path, as a convex outline of `r`.
/// Rounded Corners (Settings → Accessibility) makes them smaller below 100%,
/// and above it turns the shape into a circle.
pub fn squircle(r: Rect) -> Vec<egui::Pos2> {
    let corners = egui::epaint::tessellator::CORNERS.load(std::sync::atomic::Ordering::Relaxed);
    if corners == 0 {
        return vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
    }
    // Top-left corner, from the left edge up to the top edge (units of 40).
    const SEGS: [[(f32, f32); 4]; 3] = [
        [(0.0, 17.4545), (0.0, 11.3449), (0.0, 8.29005), (1.18902, 5.95647)],
        [(1.18902, 5.95647), (2.23491, 3.90379), (3.90379, 2.23491), (5.95647, 1.18902)],
        [(5.95647, 1.18902), (8.29005, 0.0), (11.3449, 0.0), (17.4545, 0.0)],
    ];
    let mut tl: Vec<(f32, f32)> = Vec::new();
    for s in SEGS {
        for i in 0..6 {
            let t = i as f32 / 6.0;
            let u = 1.0 - t;
            let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            tl.push(((w0 * s[0].0 + w1 * s[1].0 + w2 * s[2].0 + w3 * s[3].0) / 40.0, (w0 * s[0].1 + w1 * s[1].1 + w2 * s[2].1 + w3 * s[3].1) / 40.0));
        }
    }
    tl.push((17.4545 / 40.0, 0.0));
    if corners != 100 {
        let (much, last) = (f32::from(corners) / 100.0, (tl.len() - 1) as f32);
        for (i, (x, y)) in tl.iter_mut().enumerate() {
            if much < 1.0 {
                (*x, *y) = (*x * much, *y * much);
            } else {
                let (sin, cos) = (i as f32 / last * std::f32::consts::FRAC_PI_2).sin_cos();
                (*x, *y) = (egui::lerp(*x..=0.5 - 0.5 * cos, much - 1.0), egui::lerp(*y..=0.5 - 0.5 * sin, much - 1.0));
            }
        }
    }
    let at = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    let mut out: Vec<egui::Pos2> = tl.iter().map(|&(x, y)| at(x, y)).collect();
    out.extend(tl.iter().rev().map(|&(x, y)| at(1.0 - x, y)));
    out.extend(tl.iter().map(|&(x, y)| at(1.0 - x, 1.0 - y)));
    out.extend(tl.iter().rev().map(|&(x, y)| at(x, 1.0 - y)));
    out
}

/// A squircle filled with `color`.
pub fn fill_squircle(painter: &egui::Painter, r: Rect, color: Color32) {
    painter.add(egui::Shape::convex_polygon(squircle(r), color, Stroke::NONE));
}

/// Text painted in `ui`'s layer after `gray_text(ui, true)` and before
/// `gray_text(ui, false)` is antialiased in grayscale instead of per LCD
/// subpixel (ClearType). Discord's app (Chromium) only uses ClearType where a
/// layer has an opaque background: the server and channel lists, the headers
/// and the member list do, the messages, the message box and the account
/// panel don't, and their text is visibly softer and free of colour fringes.
pub fn gray_text(ui: &Ui, on: bool) {
    use eframe::egui_glow::painter::TextGray;
    use std::sync::{Arc, LazyLock};
    static SWITCHES: LazyLock<[Arc<TextGray>; 2]> = LazyLock::new(|| [Arc::new(TextGray(true)), Arc::new(TextGray(false))]);
    let [start, end] = &*SWITCHES;
    // Over the whole window, so the switch is never clipped away.
    let rect = ui.ctx().screen_rect();
    let callback = if on { start.clone() } else { end.clone() };
    ui.painter().with_clip_rect(rect).add(egui::PaintCallback { rect, callback });
}

/// An image (server icon) cut to Discord's squircle. False while it loads.
/// Texture filtering for downscaled pictures (server icons, avatars):
/// trilinear with mipmaps, so a 128 px icon shrunk to 40 px stays smooth
/// instead of aliasing.
pub const SMOOTH: egui::TextureOptions = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };

/// The smallest size Discord's CDN serves that covers `px` physical pixels.
/// Asking for the drawn size keeps pictures sharp: the CDN resizes them
/// well (like a browser does), and they're drawn 1:1 instead of blended
/// from a big image's mipmaps, which looks soft.
pub fn cdn_size(px: f32) -> u32 {
    const SIZES: [u32; 26] = [16, 20, 22, 24, 28, 32, 40, 44, 48, 56, 60, 64, 80, 96, 100, 128, 160, 240, 256, 300, 320, 480, 512, 600, 640, 1024];
    let px = px.round() as u32;
    SIZES.iter().copied().find(|&s| s >= px).unwrap_or(1024)
}

/// A CDN URL with its `size=` set to `size`.
pub fn sized(url: &str, size: u32) -> String {
    match url.find("size=") {
        Some(i) => {
            let end = url[i + 5..].find(|c: char| !c.is_ascii_digit()).map_or(url.len(), |j| i + 5 + j);
            format!("{}size={size}{}", &url[..i], &url[end..])
        }
        None => url.to_string(),
    }
}

pub fn paint_squircle_image(ui: &Ui, r: Rect, uri: &str) -> bool {
    // On whole pixels: a picture fetched at the size it's drawn is then
    // sampled texel for pixel. At a fractional position (a list scrolled by
    // a fraction, as touchpads and smooth scrolling leave it) every pixel
    // blends two texels and the icon goes soft.
    let r = ui.painter().round_rect_to_pixels(r);
    let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(uri.to_string()).texture_options(SMOOTH).load_for_size(ui.ctx(), r.size()) else { return false };
    let mut mesh = egui::Mesh::with_texture(texture.id);
    let uv = |p: egui::Pos2| pos2((p.x - r.left()) / r.width(), (p.y - r.top()) / r.height());
    mesh.vertices.push(egui::epaint::Vertex::new(r.center(), uv(r.center()), Color32::WHITE));
    // The edge is feathered the way egui antialiases its own shapes: opaque
    // half a pixel inside the outline, transparent half a pixel outside. (A
    // bare mesh has hard, stair-stepped edges.)
    let outline = squircle(r);
    let n = outline.len();
    let feather = 0.5 / ui.ctx().pixels_per_point();
    for i in 0..n {
        let (prev, p, next) = (outline[(i + n - 1) % n], outline[i], outline[(i + 1) % n]);
        // The outline runs clockwise on screen: the outward normal of a
        // direction (x, y) is (y, −x).
        let d = (next - prev).normalized();
        let out = vec2(d.y, -d.x) * feather;
        mesh.vertices.push(egui::epaint::Vertex::new(p - out, uv(p - out), Color32::WHITE));
        mesh.vertices.push(egui::epaint::Vertex::new(p + out, uv(p + out), Color32::TRANSPARENT));
    }
    let n = n as u32;
    for i in 0..n {
        let j = (i + 1) % n;
        let (inner_i, outer_i, inner_j, outer_j) = (1 + 2 * i, 2 + 2 * i, 1 + 2 * j, 2 + 2 * j);
        mesh.add_triangle(0, inner_i, inner_j);
        mesh.add_triangle(inner_i, outer_i, outer_j);
        mesh.add_triangle(inner_i, outer_j, inner_j);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    true
}

/// Where a nameplate is shown; Discord tints and fades it differently in each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plate {
    /// The user panel (bottom left).
    Account,
    /// A DM row in the Direct Messages list.
    Channel,
    MemberList,
}

/// Fill the convex outline of `rect` (rounded by `rounding`) as a mesh whose
/// colour (and texture coordinates) vary piecewise-linearly in x, breaking at
/// `xs`: the outline is cut into vertical strips at each break so every
/// triangle interpolates exactly. Used for Discord's nameplate gradients,
/// masks and pictures inside rounded rows.
fn strip_mesh(
    rect: Rect,
    rounding: f32,
    xs: &[f32],
    color_at: impl Fn(f32) -> Color32,
    texture: Option<(egui::TextureId, Rect, Rect)>,
) -> egui::Mesh {
    let mut outline = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(&mut outline, rect, egui::Rounding::same(rounding));
    let mut mesh = match texture {
        Some((id, ..)) => egui::Mesh::with_texture(id),
        None => egui::Mesh::default(),
    };
    let uv_at = |p: egui::Pos2| match texture {
        Some((_, img, uv)) => pos2(
            egui::emath::remap(p.x, img.x_range(), uv.x_range()),
            egui::emath::remap(p.y, img.y_range(), uv.y_range()),
        ),
        None => egui::epaint::WHITE_UV,
    };
    // Clip a convex polygon to a ≤ x ≤ b.
    let clip = |poly: &[egui::Pos2], x: f32, keep_right: bool| -> Vec<egui::Pos2> {
        let inside = |p: &egui::Pos2| if keep_right { p.x >= x } else { p.x <= x };
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            match (inside(&a), inside(&b)) {
                (true, true) => out.push(b),
                (true, false) | (false, true) => {
                    let t = (x - a.x) / (b.x - a.x);
                    let cut = pos2(x, a.y + (b.y - a.y) * t);
                    out.push(cut);
                    if inside(&b) {
                        out.push(b);
                    }
                }
                (false, false) => {}
            }
        }
        out
    };
    let mut cuts: Vec<f32> = xs.iter().copied().filter(|x| *x > rect.left() && *x < rect.right()).collect();
    cuts.sort_by(f32::total_cmp);
    let mut edges = vec![rect.left()];
    edges.extend(cuts);
    edges.push(rect.right());
    for w in edges.windows(2) {
        let poly = clip(&clip(&outline, w[0], true), w[1], false);
        if poly.len() < 3 {
            continue;
        }
        let base = mesh.vertices.len() as u32;
        for p in &poly {
            mesh.vertices.push(egui::epaint::Vertex::new(*p, uv_at(*p), color_at(p.x)));
        }
        for i in 1..poly.len() as u32 - 1 {
            mesh.add_triangle(base, base + i, base + i + 1);
        }
    }
    mesh
}

/// The frame a nameplate as tall as `rect` shows now (`None` until it's decoded).
fn moving_nameplate(ui: &Ui, rect: Rect, user: &discord::model::User) -> Option<String> {
    // (Discord's are 672 × 126; decoded no larger than they're drawn.)
    let width = rect.height() * 672.0 / 126.0 * ui.ctx().pixels_per_point();
    crate::video::frame_uri(&crate::video::effect_key(&user.nameplate_animated_url()?, width), true)
}

/// A user's nameplate (shop cosmetic) behind `rect`, the way Discord draws
/// it: a horizontal tint in the nameplate's palette colour, and the picture
/// fitted to the row's height on the right at the placement's opacity. In
/// lists the whole plate is faded to 30 % behind the name (`name_right`) and
/// comes in fully 50 px after it. It moves while `hovered`, as on Discord.
pub fn paint_nameplate(ui: &Ui, rect: Rect, rounding: f32, user: &discord::model::User, place: Plate, hovered: bool, selected: bool, name_right: Option<f32>) {
    for s in nameplate_shapes(ui, rect, rounding, user, place, hovered, selected, name_right) {
        ui.painter().add(s);
    }
}

/// [`paint_nameplate`]'s shapes, for rows that know where their name ends
/// only after drawing it (put them in a slot reserved beforehand).
pub fn nameplate_shapes(ui: &Ui, rect: Rect, rounding: f32, user: &discord::model::User, place: Plate, hovered: bool, selected: bool, name_right: Option<f32>) -> Vec<egui::Shape> {
    let mut out = Vec::new();
    let Some(still) = user.nameplate_url() else { return out };
    if !ui.is_rect_visible(rect) {
        return out;
    }
    let url = if hovered && animating() { moving_nameplate(ui, rect, user) } else { None }.unwrap_or(still);
    let tint = user.nameplate_color().map(rgb);
    let a = |hex: u8| hex as f32 / 255.0;
    let with_alpha = |c: Color32, alpha: f32| crate::style::rgba(c.r(), c.g(), c.b(), (alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
    // The list fade: 0.3 behind the name, 1 from 50 px after it.
    // (Discord's member list shows the plate unfaded.)
    let mask_x = name_right.filter(|_| place == Plate::Channel).map(|r| r - 5.0);
    let mask = |x: f32| match (place, mask_x) {
        (Plate::Account, _) | (_, None) => 1.0,
        (_, Some(m)) => 0.3 + 0.7 * ((x - m) / 50.0).clamp(0.0, 1.0),
    };
    let mut xs: Vec<f32> = Vec::new();
    if let Some(m) = mask_x {
        xs.extend([m, m + 50.0]);
    }
    // Palette tint.
    if let Some(c) = tint {
        let (l, w) = (rect.left(), rect.width().max(1.0));
        let alpha_at = |x: f32| {
            let f = ((x - l) / w).clamp(0.0, 1.0);
            match place {
                Plate::Account => egui::lerp(a(0x1A)..=a(if hovered { 0x4D } else { 0x66 }), f),
                _ => {
                    let end = a(if selected { 0x80 } else if hovered && place == Plate::MemberList { 0x4D } else { 0x33 });
                    if f < 0.2 {
                        egui::lerp(0.0..=a(0x14), f / 0.2)
                    } else if f < 0.5 {
                        a(0x14)
                    } else {
                        egui::lerp(a(0x14)..=end, (f - 0.5) / 0.5)
                    }
                }
            }
        };
        let mut stops = xs.clone();
        if place != Plate::Account {
            stops.extend([l + w * 0.2, l + w * 0.5]);
        }
        out.push(egui::Shape::mesh(strip_mesh(rect, rounding, &stops, |x| with_alpha(c, alpha_at(x) * mask(x)), None)));
    }
    // The picture: full height, right-aligned, keeping its proportions.
    let opacity = match place {
        Plate::Account => 0.4,
        _ if selected => 0.9,
        Plate::Channel if hovered => 0.4,
        _ => 0.6,
    };
    if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(url).load_for_size(ui.ctx(), rect.size()) {
        let aspect = texture.size.x.max(1.0) / texture.size.y.max(1.0);
        let img = Rect::from_min_max(pos2(rect.right() - rect.height() * aspect, rect.top()), rect.max);
        let shown = rect.intersect(img);
        if shown.width() > 0.5 {
            let mut stops = xs.clone();
            stops.push(shown.left());
            let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            // Cut the rounded outline to the picture's columns.
            let mesh = strip_mesh(rect, rounding, &stops, |x| Color32::WHITE.gamma_multiply(opacity * mask(x)), Some((texture.id, img, full)));
            let keep = shown.left() - 0.01;
            let mut kept = egui::Mesh::with_texture(texture.id);
            for tri in mesh.indices.chunks(3) {
                if tri.iter().all(|&i| mesh.vertices[i as usize].pos.x >= keep) {
                    let base = kept.vertices.len() as u32;
                    for &i in tri {
                        kept.vertices.push(mesh.vertices[i as usize]);
                    }
                    kept.add_triangle(base, base + 1, base + 2);
                }
            }
            out.push(egui::Shape::mesh(kept));
        }
    }
    out
}

/// The colour a status-dot ring should be over the user panel: the panel's
/// own surface where the dot sits (Discord cuts the ring out of the avatar).
pub fn theme_surface_color(ctx: &egui::Context, at: egui::Pos2, surface: Surface, t: &crate::style::Theme, plain: Color32) -> Color32 {
    let Some(g) = t.gradient.as_ref().filter(|g| !g.stops.is_empty()) else {
        // (Over the see-through window what is behind isn't known: the
        // surface's own translucent colour.)
        return if t.glass { glass_color(t, surface) } else { plain };
    };
    let c = g.color_at(at, ctx.screen_rect());
    // The overlay is premultiplied: lay it over the gradient's colour.
    let o = overlay_color(t, surface);
    let a = o.a() as f32 / 255.0;
    let mix = |g: u8, o: u8| (g as f32 * (1.0 - a) + o as f32).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(mix(c.r(), o.r()), mix(c.g(), o.g()), mix(c.b(), o.b()))
}

impl RustCord {
    /// `user` as they appear in `guild`: Discord lets a member set a display
    /// name style per server, which replaces their own one there.
    pub(crate) fn user_in<'a>(&self, user: &'a discord::model::User, guild: Option<discord::model::Id>) -> std::borrow::Cow<'a, discord::model::User> {
        match self.store.member_style(guild, user.id) {
            Some(style) => {
                let mut user = user.clone();
                user.display_name_styles = Some(style.clone());
                std::borrow::Cow::Owned(user)
            }
            None => std::borrow::Cow::Borrowed(user),
        }
    }
}

/// `font` in the user's Nitro display-name font (when they have one and
/// RustCord has it), same size.
pub fn name_font(user: &discord::model::User, font: FontId) -> FontId {
    if !NAME_STYLES.load(std::sync::atomic::Ordering::Relaxed) {
        return font;
    }
    match user.display_name_styles.as_ref().and_then(|s| crate::style::dns_family(s.font_id)) {
        Some(family) => FontId::new(font.size, family),
        None => font,
    }
}

/// The user's Nitro display-name colours, unless Accessibility → Display
/// Name Styles is off (then names keep their plain or role colour).
pub fn name_style_colors(user: &discord::model::User) -> Option<&[u32]> {
    user.name_colors().filter(|_| NAME_STYLES.load(std::sync::atomic::Ordering::Relaxed))
}

/// Extra letter spacing (px) Discord gives a display-name font at `size`.
fn name_spacing(user: &discord::model::User, size: f32) -> f32 {
    user.display_name_styles.as_ref().filter(|_| NAME_STYLES.load(std::sync::atomic::Ordering::Relaxed)).map_or(0.0, |s| crate::style::dns_letter_spacing(s.font_id) * size)
}

/// Discord's shades of a display-name colour: (light1, light2, dark1, dark2,
/// toon stroke, neon stroke).
fn name_shades(c: Color32) -> (Color32, Color32, Color32, Color32, Color32, Color32) {
    let (h, s, l) = crate::style::hsl_of(c);
    (
        crate::style::hsl(h, s, (1.2 * l).min(1.0)),
        crate::style::hsl(h, s, (1.6 * l).min(1.0)),
        crate::style::hsl(h, s, (0.6 * l).max(0.0)),
        crate::style::hsl(h, s, (0.2 * l).max(0.0)),
        crate::style::hsl(h, s, (0.4 * l).max(0.12)),
        crate::style::hsl(h, (1.2 * s).min(1.0), (l + 0.1).min(0.6)),
    )
}

/// A name's letters, with their places in it. An emoji made of several
/// characters (a flag, a skin tone) counts as one: it's one picture.
fn name_letters(name: &str) -> impl Iterator<Item = (usize, &str)> {
    let chars: Vec<char> = name.chars().collect();
    let (mut at, mut rest) = (0, name);
    std::iter::from_fn(move || {
        let n = crate::emoji::emoji_len(&chars, at).unwrap_or(1);
        let bytes = chars.get(at..at + n)?.iter().map(|c| c.len_utf8()).sum();
        let (letter, after) = rest.split_at(bytes);
        (at, rest) = (at + n, after);
        Some((at - n, letter))
    })
}

/// Lay out `text` with per-character colours from `color_at(i, n)`, on lines
/// of at most `width`.
fn name_job(text: &str, font: &FontId, spacing: f32, width: f32, color_at: impl Fn(usize, usize) -> Color32) -> egui::text::LayoutJob {
    let n = text.chars().count();
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    for (i, letter) in name_letters(text) {
        let mut fmt = egui::TextFormat::simple(font.clone(), color_at(i, n));
        fmt.extra_letter_spacing = spacing;
        job.append(letter, 0.0, fmt);
    }
    job
}

/// Colour at `t` (0–1) along evenly spaced stops.
fn along(stops: &[Color32], t: f32) -> Color32 {
    match stops.len() {
        0 => Color32::WHITE,
        1 => stops[0],
        n => {
            let x = t.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (x.floor() as usize).min(n - 2);
            stops[i].lerp_to_gamma(stops[i + 1], x - i as f32)
        }
    }
}

/// Discord's gradient name: `linear-gradient(to right bottom, first 10 %,
/// … last 90 %)` over the name's box, clipped to its letters. "To right
/// bottom" runs at right angles to the box's bottom-left → top-right
/// diagonal, so on a wide name it changes mostly down each letter and a
/// little along the name. Each glyph corner gets its colour, which the GPU
/// blends across the letter as the browser does.
///
/// The letters are a mask the gradient shows through, as in the browser:
/// drawn with plain antialiasing and without the weight ordinary text gets
/// (the renderer's mask marker: u moved up by the font texture's width × 2).
fn diagonal_gradient(painter: &egui::Painter, galley: &std::sync::Arc<egui::Galley>, stops: &[Color32]) -> std::sync::Arc<egui::Galley> {
    let size = galley.size();
    mask_fill(painter, galley, |p| along(stops, ((to_right_bottom(p, size) - 0.1) / 0.8).clamp(0.0, 1.0)))
}

/// `galley` as a CSS `background-clip: text` mask: each glyph corner takes
/// the fill's colour at that point (`fill_at`, in the galley's own
/// coordinates), which the GPU blends across the letter, and the letters
/// carry the renderer's mask marker (see [`diagonal_gradient`]).
pub(crate) fn mask_fill(painter: &egui::Painter, galley: &std::sync::Arc<egui::Galley>, fill_at: impl Fn(egui::Pos2) -> Color32) -> std::sync::Arc<egui::Galley> {
    let mask_shift = 2.0 * painter.ctx().fonts(|f| f.font_image_size())[0] as f32;
    let mut out = (**galley).clone();
    for row in &mut out.rows {
        for v in &mut row.visuals.mesh.vertices {
            v.color = fill_at(v.pos);
            v.uv.x += mask_shift;
            v.uv.y = -v.uv.y.abs();
        }
    }
    std::sync::Arc::new(out)
}

/// Where `p` falls (0 at the top-left corner, 1 at the bottom-right) on a
/// CSS `to right bottom` gradient over a box of `size`.
fn to_right_bottom(p: egui::Pos2, size: egui::Vec2) -> f32 {
    let (w, h) = (size.x.max(1.0), size.y.max(1.0));
    let diagonal = (w * w + h * h).sqrt();
    let length = 2.0 * w * h / diagonal;
    ((p.x - w / 2.0) * h / diagonal + (p.y - h / 2.0) * w / diagonal) / length + 0.5
}

/// A display name the way Discord draws Nitro "Display Name Styles": the
/// user's font, and their effect — solid, gradient, neon (white with a glow),
/// toon (outlined), pop (offset shadow), glow, prism or gummy — in their
/// colours; `fallback` colour without a style. Returns the drawn rect.
pub fn paint_styled_name(
    painter: &egui::Painter,
    pos: egui::Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    user: &discord::model::User,
    fallback: Color32,
) -> Rect {
    paint_styled_name_in(painter, (pos, align), text, font, user, fallback, f32::INFINITY)
}

/// [`paint_styled_name`] on as many lines of `width` as the name needs. (Every
/// layer of an effect has to break at the same places.)
fn paint_styled_name_in(
    painter: &egui::Painter,
    (pos, align): (egui::Pos2, Align2),
    text: &str,
    font: FontId,
    user: &discord::model::User,
    fallback: Color32,
    width: f32,
) -> Rect {
    let font = name_font(user, font);
    let spacing = name_spacing(user, font.size);
    // (With Display Name Styles off there are no colours, so no effect either.)
    let colors: Vec<Color32> = name_style_colors(user).map(|c| c.iter().map(|&c| rgb(c)).collect()).unwrap_or_default();
    let effect = user.display_name_styles.as_ref().map(|s| s.effect_id).unwrap_or(0);
    let Some(&main) = colors.first() else {
        let galley = painter.layout_job(name_job(text, &font, spacing, width, |_, _| fallback));
        let rect = align.anchor_size(pos, galley.size());
        painter.galley(rect.min, galley, fallback);
        return rect;
    };
    let (light1, _light2, _dark1, dark2, toon_stroke, neon_stroke) = name_shades(main);
    let solid = |c: Color32| name_job(text, &font, spacing, width, move |_, _| c);
    // The fill's layout gives the size every layer shares.
    let fill_job = match effect {
        // Gradient / glow: coloured below, corner by corner.
        2 | 6 => solid(main),
        // Prism: the colours cycle along the name.
        7 => name_job(text, &font, spacing, width, |i, _| {
            let cycle = colors.len() as f32 + 1.0;
            let t = (i as f32 * 0.5) % cycle / cycle;
            let mut ring = colors.clone();
            ring.push(colors[0]);
            along(&ring, t)
        }),
        // Gummy: each letter in the next colour.
        8 => name_job(text, &font, spacing, width, |i, _| colors[i % colors.len()]),
        3 | 5 => solid(Color32::WHITE),
        4 => solid(light1),
        _ => solid(main),
    };
    let mut galley = painter.layout_job(fill_job);
    if matches!(effect, 2 | 6) {
        galley = diagonal_gradient(painter, &galley, &colors);
    }
    let rect = align.anchor_size(pos, galley.size());
    let at = rect.min;
    let ring = |r: f32| [(-r, 0.0), (r, 0.0), (0.0, -r), (0.0, r), (-r, -r), (r, r), (-r, r), (r, -r)];
    match effect {
        // Neon: white letters, a coloured outline, and a soft glow around them.
        3 => {
            let glow = painter.layout_job(solid(main));
            for r in [3.5_f32, 2.0] {
                for (dx, dy) in ring(r) {
                    painter.galley_with_override_text_color(at + vec2(dx, dy), glow.clone(), main.gamma_multiply(0.10));
                }
            }
            let stroke = painter.layout_job(solid(neon_stroke));
            for (dx, dy) in ring(1.0) {
                painter.galley(at + vec2(dx, dy), stroke.clone(), neon_stroke);
            }
        }
        // Toon: a thick dark outline under lighter letters.
        4 => {
            let stroke = painter.layout_job(solid(toon_stroke));
            for r in [1.6_f32, 0.8] {
                for (dx, dy) in ring(r) {
                    painter.galley(at + vec2(dx, dy), stroke.clone(), toon_stroke);
                }
            }
        }
        // Pop: a solid copy dropped below, both outlined in the darkest shade.
        5 => {
            let drop = vec2(0.0, (font.size * 0.08).max(1.0) + 1.0);
            let outline = painter.layout_job(solid(dark2));
            for (dx, dy) in ring(1.2) {
                painter.galley(at + drop + vec2(dx, dy), outline.clone(), dark2);
            }
            painter.galley(at + drop, painter.layout_job(solid(main)), main);
            for (dx, dy) in ring(1.2) {
                painter.galley(at + vec2(dx, dy), outline.clone(), dark2);
            }
        }
        // Glow: the gradient with a halo in its first colour.
        6 => {
            let glow = painter.layout_job(solid(main));
            for (dx, dy) in ring(2.0) {
                painter.galley_with_override_text_color(at + vec2(dx, dy), glow.clone(), main.gamma_multiply(0.12));
            }
        }
        _ => {}
    }
    painter.galley(at, galley, main);
    rect
}

/// A name's layout on lines of `width`, as [`paint_styled_name_in`] draws it.
fn name_galley(ui: &Ui, name: &str, font: &FontId, user: &discord::model::User, width: f32) -> std::sync::Arc<egui::Galley> {
    let job = name_job(name, &name_font(user, font.clone()), name_spacing(user, font.size), width, |_, _| Color32::PLACEHOLDER);
    ui.fonts(|f| f.layout_job(job))
}

/// Where each line of a name from [`paint_styled_name_in`] is, for a layout at
/// `min`: without the space it broke at, as CSS underlines it.
fn name_lines(min: egui::Pos2, galley: &egui::Galley) -> Vec<Rect> {
    let line = |row: &egui::epaint::text::Row| {
        let right = row.glyphs.iter().rev().find(|g| !g.chr.is_whitespace()).map_or(row.rect.left(), |g| g.max_x());
        row.rect.with_max_x(right).translate(min.to_vec2())
    };
    galley.rows.iter().map(line).collect()
}

/// A name cut with "…" to fit `max_w`, measured as [`paint_styled_name`] draws
/// it for `user` in `font` (as `Painter::text` does without one).
pub fn elide_name<'a>(ui: &Ui, name: &'a str, font: &FontId, user: Option<&discord::model::User>, max_w: f32) -> std::borrow::Cow<'a, str> {
    let width = |text: &str| {
        let job = match user {
            Some(user) => name_job(text, &name_font(user, font.clone()), name_spacing(user, font.size), f32::INFINITY, |_, _| Color32::PLACEHOLDER),
            None => egui::text::LayoutJob::simple_singleline(text.into(), font.clone(), Color32::PLACEHOLDER),
        };
        ui.fonts(|f| f.layout_job(job)).size().x
    };
    // (Half a pixel of slack for rounding.)
    if width(name) <= max_w + 0.5 {
        return name.into();
    }
    let cut = |end: usize| format!("{}…", name[..end].trim_end());
    let mut end = 0;
    let ends: Vec<usize> = name_letters(name)
        .map(|(_, letter)| {
            end += letter.len();
            end - letter.len()
        })
        .collect();
    let fit = ends.partition_point(|&end| width(&cut(end)) <= max_w);
    cut(fit.checked_sub(1).map_or(0, |last| ends[last])).into()
}

/// How wide [`paint_tag_chip`] draws a server tag.
pub fn tag_chip_width(painter: &egui::Painter, tag: &str, badge: bool) -> f32 {
    let text = painter.layout_no_wrap(tag.to_string(), bold_font(11.0), Color32::PLACEHOLDER).size().x;
    4.0 + if badge { 15.0 } else { 0.0 } + text + 5.0
}

/// A painted server tag chip (badge + tag) starting at `left` x, centred on
/// `y`. Returns the chip's width.
pub fn paint_tag_chip(ui: &Ui, painter: &egui::Painter, left: f32, y: f32, tag: &str, badge: Option<&str>, t: &Theme) -> f32 {
    let font = bold_font(11.0);
    let galley = painter.layout_no_wrap(tag.to_string(), font, t.header_primary);
    let badge_w = if badge.is_some() { 15.0 } else { 0.0 };
    let w = 4.0 + badge_w + galley.size().x + 5.0;
    let rect = Rect::from_min_size(pos2(left, y - 9.0), vec2(w, 18.0));
    painter.rect_filled(rect, 4.0, crate::style::overlay(0.16));
    if let Some(b) = badge {
        let r = Rect::from_center_size(pos2(left + 4.0 + 6.0, y), vec2(12.0, 12.0));
        if painter.clip_rect().contains_rect(r) {
            egui::Image::new(b.to_string()).paint_at(ui, r);
        }
    }
    painter.galley(pos2(left + 4.0 + badge_w, y - galley.size().y / 2.0), galley, t.header_primary);
    w
}

/// Round avatar (image if available, otherwise a coloured initial).
pub fn paint_avatar(ui: &Ui, rect: Rect, url: Option<String>, name: &str) {
    let r = rect.width() / 2.0;
    match url {
        Some(url) => egui::Image::new(url).texture_options(SMOOTH).rounding(r).paint_at(ui, rect),
        None => {
            ui.painter().circle_filled(rect.center(), r, color_for(name));
            let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                initial,
                FontId::proportional(rect.width() * 0.45),
                Color32::WHITE,
            );
        }
    }
}

/// Discord's pictures for a group DM without one of its own (web's
/// DEFAULT_GROUP_DM_AVATARS, in its order): a coloured square with two
/// people, drawn round like any avatar.
const GROUP_DM_AVATARS: [(&str, &[u8]); 8] = [
    ("bytes://group-dm-0.png", include_bytes!("../../assets/group-dm/0.png")),
    ("bytes://group-dm-1.png", include_bytes!("../../assets/group-dm/1.png")),
    ("bytes://group-dm-2.png", include_bytes!("../../assets/group-dm/2.png")),
    ("bytes://group-dm-3.png", include_bytes!("../../assets/group-dm/3.png")),
    ("bytes://group-dm-4.png", include_bytes!("../../assets/group-dm/4.png")),
    ("bytes://group-dm-5.png", include_bytes!("../../assets/group-dm/5.png")),
    ("bytes://group-dm-6.png", include_bytes!("../../assets/group-dm/6.png")),
    ("bytes://group-dm-7.png", include_bytes!("../../assets/group-dm/7.png")),
];

/// A group DM's picture for [`paint_avatar`]: its own icon at `size` px, or
/// else Discord's default for it, picked as Discord web picks it (by when
/// the group was made).
pub fn group_dm_icon(ctx: &egui::Context, c: &discord::model::Channel, size: u32) -> String {
    match c.icon.as_deref().filter(|h| !h.is_empty()) {
        Some(h) => format!("https://cdn.discordapp.com/channel-icons/{}/{h}.png?size={size}", c.id.0),
        None => {
            let (uri, bytes) = GROUP_DM_AVATARS[(c.id.timestamp_ms() % GROUP_DM_AVATARS.len() as u64) as usize];
            // (Static bytes: kept once, a lookup after that.)
            ctx.include_bytes(uri, bytes);
            uri.to_owned()
        }
    }
}

/// Discord's name badges: "✓ OFFICIAL" for Discord's system account, "APP" for
/// bots ("✓ APP" when verified). Nothing for normal users.
pub fn bot_badge(ui: &mut Ui, t: &Theme, user: &discord::model::User) {
    let label = if user.system {
        "\u{E73E} OFFICIAL"
    } else if user.verified_bot() {
        "\u{E73E} APP"
    } else if user.bot {
        "APP"
    } else {
        return;
    };
    Frame::none().fill(t.accent).rounding(4.0).inner_margin(Margin::symmetric(4.0, 1.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.horizontal(|ui| {
            for (i, part) in label.split(' ').enumerate() {
                if part == "\u{E73E}" {
                    ui.label(egui::RichText::new(part).font(icon_font(9.0)).color(Color32::WHITE));
                } else {
                    if i > 0 {
                        ui.add_space(1.0);
                    }
                    ui.label(crate::style::bold(part).size(10.0).color(Color32::WHITE));
                }
            }
        });
    });
}

/// Whether a user's name badge has the tick, and its word.
fn bot_badge_text(user: &discord::model::User) -> Option<(bool, &'static str)> {
    if user.system {
        Some((true, "OFFICIAL"))
    } else if user.verified_bot() {
        Some((true, "APP"))
    } else {
        user.bot.then_some((false, "APP"))
    }
}

/// How wide [`paint_bot_badge`] draws a user's badge, if they have one.
pub fn bot_badge_width(painter: &egui::Painter, user: &discord::model::User) -> Option<f32> {
    let (check, word) = bot_badge_text(user)?;
    Some(painter.layout_no_wrap(word.to_string(), bold_font(10.0), Color32::PLACEHOLDER).size().x + if check { 20.0 } else { 8.0 })
}

/// [`bot_badge`] for painter-drawn rows (DM list, member list). Returns the
/// badge's right edge, or None for normal users.
pub fn paint_bot_badge(painter: &egui::Painter, left: f32, y: f32, user: &discord::model::User, t: &Theme) -> Option<f32> {
    let (check, word) = bot_badge_text(user)?;
    let font = bold_font(10.0);
    let g = painter.layout_no_wrap(word.to_string(), font, Color32::WHITE);
    let check_w = if check { 12.0 } else { 0.0 };
    let rect = Rect::from_min_size(pos2(left, y - 8.0), vec2(g.size().x + check_w + 8.0, 16.0));
    painter.rect_filled(rect, 4.0, t.accent);
    if check {
        painter.text(pos2(rect.left() + 9.0, y), Align2::CENTER_CENTER, icon::CHECK, icon_font(9.0), Color32::WHITE);
    }
    painter.galley(pos2(rect.left() + 4.0 + check_w, y - g.size().y / 2.0), g, Color32::WHITE);
    Some(rect.right())
}

pub fn status_color(status: &str) -> Color32 {
    match status {
        // Discord web's current status colours (read 2026-11-23).
        "online" | "mobile" => Color32::from_rgb(0x45, 0xa3, 0x66),
        "idle" => Color32::from_rgb(0xff, 0xc0, 0x4e),
        "dnd" => Color32::from_rgb(0xda, 0x3e, 0x44),
        _ => Color32::from_rgb(0x80, 0x84, 0x8e),
    }
}

pub fn status_label(status: &str) -> &'static str {
    match status {
        "online" | "mobile" => crate::i18n::tr("Online"),
        "idle" => crate::i18n::tr("Idle"),
        "dnd" => crate::i18n::tr("Do Not Disturb"),
        "invisible" => crate::i18n::tr("Invisible"),
        _ => crate::i18n::tr("Offline"),
    }
}

/// Discord's channel hashtag (its 24×24 icon), filling `rect`.
pub fn paint_hashtag(painter: &egui::Painter, rect: Rect, color: Color32) {
    paint_icon(painter, rect, crate::style::icon::HASH, color);
}

/// Discord's icon for a channel type (#, speaker, megaphone, forum, stage, thread).
pub fn channel_icon(kind: u8) -> &'static str {
    use discord::model::channel_kind;
    use crate::style::icon;
    match kind {
        k if k == channel_kind::GUILD_STAGE_VOICE => icon::STAGE,
        k if channel_kind::is_voice(k) => icon::VOICE,
        channel_kind::GUILD_ANNOUNCEMENT => icon::ANNOUNCEMENT,
        channel_kind::GUILD_FORUM | channel_kind::GUILD_MEDIA => icon::FORUM,
        k if channel_kind::is_thread(k) => icon::THREAD,
        _ => icon::HASH,
    }
}

/// Discord's locked variant of a channel icon (private channels).
pub fn locked_icon(glyph: &str) -> &str {
    use crate::style::icon;
    match glyph {
        icon::HASH => icon::TEXT_LOCK,
        icon::VOICE => icon::VOICE_LOCK,
        icon::ANNOUNCEMENT => icon::ANNOUNCEMENT_LOCK,
        icon::FORUM => icon::FORUM_LOCK,
        g => g,
    }
}

/// Icon-font characters: Segoe's Private Use Area and RustCord's U+F1001….
pub fn is_icon_char(c: char) -> bool {
    ('\u{E000}'..='\u{F8FF}').contains(&c) || ('\u{F0000}'..='\u{FFFFD}').contains(&c)
}

/// One of the icon font's glyphs filling `rect` (Discord's icons are drawn
/// edge to edge in a 24×24 box, so `rect` is that box).
pub fn paint_icon(painter: &egui::Painter, rect: Rect, glyph: &str, color: Color32) {
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, glyph, crate::style::icon_font(rect.height()), color);
}

/// `top` painted over an opaque `base`: the colour a row's see-through
/// hover or selection highlight makes, for a status dot's ring and cut-outs.
/// (Painted in the highlight itself, the offline dot's hole showed the grey
/// dot through it, #352.)
pub fn over(base: Color32, top: Color32) -> Color32 {
    let k = 255 - top.a() as u16;
    let mix = |b: u8, t: u8| (t as u16 + b as u16 * k / 255).min(255) as u8;
    Color32::from_rgb(mix(base.r(), top.r()), mix(base.g(), top.g()), mix(base.b(), top.b()))
}

/// Discord's status dot: filled (online), crescent (idle), bar (dnd), hollow
/// (offline), or a little phone ("mobile": online only on their phone).
/// `ring` is opaque: it is also the colour of the cut-outs.
pub fn paint_status_dot(ui: &Ui, center: egui::Pos2, r: f32, status: &str, ring: Color32) {
    let p = ui.painter();
    let c = status_color(status);
    if status == "mobile" {
        // Taller than the dot, bottom-aligned with where the dot would be.
        let w = r * 1.6;
        let h = r * 2.8;
        let body = Rect::from_min_max(pos2(center.x - w / 2.0, center.y + r - h), pos2(center.x + w / 2.0, center.y + r));
        p.rect_filled(body.expand(2.5), w * 0.4, ring);
        p.rect_filled(body, w * 0.25, c);
        // screen cutout, scaled off the body so it stays proportional (yummers)
        let screen = Rect::from_min_size(pos2(body.left() + w * 0.125, body.top() + h * 0.1667), vec2(w * 0.75, h * 0.5));
        p.rect_filled(screen, 0.0, ring);
        // home button dot
        p.circle_filled(pos2(body.center().x, body.top() + h * 0.8333), w * 0.125, ring);
        return;
    }
    p.circle_filled(center, r + 2.5, ring);
    p.circle_filled(center, r, c);
    match status {
        "idle" => {
            p.circle_filled(center - vec2(r * 0.45, r * 0.45), r * 0.62, ring);
        }
        "dnd" => {
            p.rect_filled(Rect::from_center_size(center, vec2(r * 1.2, r * 0.45)), r * 0.2, ring);
        }
        "online" => {}
        _ => {
            p.circle_filled(center, r * 0.45, ring);
        }
    }
}

fn active_platforms(client: &discord::model::ClientStatus) -> Vec<(u8, &'static str, &str)> {
    let mut out = Vec::new();
    for (kind, label, status) in [
        (0u8, "Desktop", client.desktop.as_deref()),
        (1u8, "Mobile", client.mobile.as_deref()),
        (2u8, "Web", client.web.as_deref()),
        (3u8, "Console", client.embedded.as_deref()),
    ] {
        if let Some(st) = status.filter(|s| *s != "offline" && !s.is_empty()) {
            out.push((kind, label, st));
        }
    }
    out
}

fn paint_platform_icon(p: &egui::Painter, rect: Rect, kind: u8, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.3_f32, color);
    match kind {
        // Desktop monitor.
        0 => {
            let screen = Rect::from_center_size(pos2(c.x, c.y - 1.2), vec2(10.0, 7.0));
            p.rect_stroke(screen, 1.5, s);
            p.line_segment([pos2(c.x, screen.bottom()), pos2(c.x, screen.bottom() + 2.0)], s);
            p.line_segment([pos2(c.x - 2.8, screen.bottom() + 2.0), pos2(c.x + 2.8, screen.bottom() + 2.0)], s);
        }
        // Mobile phone.
        1 => {
            let body = Rect::from_center_size(c, vec2(6.5, 10.5));
            p.rect_stroke(body, 1.5, s);
            p.circle_filled(pos2(c.x, body.bottom() - 1.8), 0.75, color);
        }
        // Web globe.
        2 => {
            let r = 4.8;
            p.circle_stroke(c, r, s);
            p.line_segment([pos2(c.x - r, c.y), pos2(c.x + r, c.y)], s);
            p.line_segment([pos2(c.x, c.y - r), pos2(c.x, c.y + r)], s);
        }
        // Console controller.
        _ => {
            let body = Rect::from_center_size(c, vec2(10.5, 6.5));
            p.rect_stroke(body, 2.5, s);
            p.circle_filled(pos2(c.x - 2.3, c.y), 0.85, color);
            p.circle_filled(pos2(c.x + 2.3, c.y - 0.7), 0.7, color);
            p.circle_filled(pos2(c.x + 2.3, c.y + 0.9), 0.7, color);
        }
    }
}

/// The room [`paint_platform_indicators`] takes after a name, with its gap.
pub(crate) fn platform_indicators_width(client: &discord::model::ClientStatus) -> f32 {
    match active_platforms(client).len() {
        0 => 0.0,
        n => 5.0 + n as f32 * 15.0 - 3.0,
    }
}

/// Paints active platform icons at `(x, y)` inside an existing painter and returns width used.
pub(crate) fn paint_platform_indicators(
    ui: &Ui,
    painter: &egui::Painter,
    x: f32,
    y: f32,
    client: &discord::model::ClientStatus,
    color_by_status: bool,
    muted: Color32,
    resp: &Response,
) -> f32 {
    let active = active_platforms(client);
    if active.is_empty() {
        return 0.0;
    }
    const SIZE: f32 = 12.0;
    const GAP: f32 = 3.0;
    let total_w = active.len() as f32 * SIZE + (active.len().saturating_sub(1)) as f32 * GAP;
    let strip = Rect::from_min_size(pos2(x, y - SIZE / 2.0), vec2(total_w, SIZE));
    let mut cx = x;
    for &(kind, _, st) in &active {
        let r = Rect::from_min_size(pos2(cx, y - SIZE / 2.0), vec2(SIZE, SIZE));
        let col = if color_by_status { status_color(st) } else { muted };
        paint_platform_icon(painter, r, kind, col);
        cx += SIZE + GAP;
    }
    if eframe::pointer_over(ui, strip) {
        let tip = active.iter().map(|(_, name, st)| format!("{name}: {st}")).collect::<Vec<_>>().join(" · ");
        resp.clone().on_hover_text(tip);
    }
    total_w
}

/// Inline platform icons for `ui.horizontal` message headers.
pub(crate) fn platform_indicators_ui(
    ui: &mut Ui,
    client: &discord::model::ClientStatus,
    color_by_status: bool,
    muted: Color32,
) {
    let active = active_platforms(client);
    if active.is_empty() {
        return;
    }
    const SIZE: f32 = 12.0;
    const GAP: f32 = 3.0;
    let total_w = active.len() as f32 * SIZE + (active.len().saturating_sub(1)) as f32 * GAP;
    let (strip, resp) = ui.allocate_exact_size(vec2(total_w, SIZE), Sense::hover());
    let mut cx = strip.left();
    for &(kind, _, st) in &active {
        let r = Rect::from_min_size(pos2(cx, strip.center().y - SIZE / 2.0), vec2(SIZE, SIZE));
        let col = if color_by_status { status_color(st) } else { muted };
        paint_platform_icon(ui.painter(), r, kind, col);
        cx += SIZE + GAP;
    }
    let tip = active.iter().map(|(_, name, st)| format!("{name}: {st}")).collect::<Vec<_>>().join(" · ");
    resp.on_hover_text(tip);
}

/// Server-icon text for a server without an icon, by Discord's rule (its
/// getAcronym): "'s " counts as a space, each run of ASCII letters, digits
/// and underscores (JavaScript's \w) becomes its first character, anything
/// else stays, and the spaces go. "Rust Lounge" → "RL", "Ferris's Café" →
/// "FCé". There's no limit: icons cut it off at their edge, as Discord's do.
pub fn acronym(name: &str) -> String {
    let mut out = String::new();
    let mut in_word = false;
    for c in name.replace("'s ", " ").chars() {
        let word = c.is_ascii_alphanumeric() || c == '_';
        if !(c.is_whitespace() || (word && in_word)) {
            out.push(c);
        }
        in_word = word;
    }
    if out.is_empty() {
        "?".into()
    } else {
        out
    }
}

/// Forgets what was typed in a field for passwords or codes: Ctrl + Z must
/// not bring it back, there or in the next window with that field.
pub(super) fn no_undo(ctx: &egui::Context, field: egui::Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, field) {
        state.clear_undoer();
        state.store(ctx, field);
    }
}

/// Clicking off a dialog closes it: true when the mouse button went down
/// outside `rect` this frame (on the dimmed app behind it), unless one of the
/// dialog's own drop-downs is open (those reach outside it), or a window of
/// `checks.rs` is over it.
pub fn pressed_outside(ctx: &egui::Context, rect: Rect) -> bool {
    !ctx.memory(|m| m.any_popup_open()) && !checks::in_front(ctx) && ctx.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)))
}

/// An on/off switch. Returns a response that is `changed()` when toggled.
pub fn toggle_switch(ui: &mut Ui, on: &mut bool, t: &Theme) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let how_on = ui.ctx().animate_bool(resp.id, *on);
    let bg = if *on { Color32::from_rgb(0x23, 0xa5, 0x5a) } else { t.interactive_muted };
    ui.painter().rect_filled(rect, 12.0, bg);
    let x = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), how_on);
    ui.painter().circle_filled(pos2(x, rect.center().y), 9.0, Color32::WHITE);
    switch_mark(ui, pos2(x, rect.center().y), *on, bg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Accessibility → "Show on/off indicators": a tick or a cross in a switch's knob.
pub fn switch_mark(ui: &Ui, c: egui::Pos2, on: bool, color: Color32) {
    if !SWITCH_ICONS.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let s = Stroke::new(1.6_f32, color);
    let p = ui.painter();
    if on {
        p.line_segment([c + vec2(-3.5, 0.0), c + vec2(-1.0, 2.5)], s);
        p.line_segment([c + vec2(-1.0, 2.5), c + vec2(3.5, -2.5)], s);
    } else {
        p.line_segment([c + vec2(-3.0, -3.0), c + vec2(3.0, 3.0)], s);
        p.line_segment([c + vec2(-3.0, 3.0), c + vec2(3.0, -3.0)], s);
    }
}

/// A message's time as its header shows it, in RustCord's language: the time
/// today, "Yesterday at 5:51 PM", else the date and time (Discord web's).
pub fn format_timestamp(ts: &str) -> std::rc::Rc<str> {
    crate::dates::cached_iso(ts, Shown::Relative(Relative::Message))
}

/// Just the time of a message: "5:51 PM".
pub fn short_time(ts: &str) -> std::rc::Rc<str> {
    crate::dates::cached_iso(ts, Shown::Format(Format::Time))
}

/// Discord `<t:unix:style>` timestamps, as Discord web writes each style.
pub fn format_unix(unix: i64, style: char) -> std::rc::Rc<str> {
    let format = match style {
        't' => Format::Time,
        'T' => Format::TimeSeconds,
        'd' => Format::Date,
        'D' => Format::LongDate,
        'F' => Format::FullDateTime,
        's' => Format::DateTime,
        'S' => Format::DateTimeSeconds,
        // "in 3 days": changes as time passes, so it isn't kept.
        'R' => return relative_time(unix.saturating_sub(chrono::Utc::now().timestamp())).into(),
        _ => Format::LongDateTime,
    };
    match crate::dates::local(unix) {
        Some(_) => crate::dates::cached(unix, Shown::Format(format)),
        None => unix.to_string().into(),
    }
}

/// Discord's `<t:…:R>` wording (moment.js thresholds): "a few seconds ago",
/// "a minute ago", "5 minutes ago", "an hour ago", "a day ago", "in 3 days"…
pub fn relative_time(secs: i64) -> String {
    let s = secs.unsigned_abs() as f64;
    let (m, h, d) = (s / 60.0, s / 3600.0, s / 86_400.0);
    // Whole sentences, not pieces: the word order differs by language.
    let when = |future: &'static str, past: &'static str, n: Option<i64>| {
        let template = if secs > 0 { future } else { past };
        match n {
            Some(n) => crate::i18n::trf(template, &[("n", &n)]),
            None => crate::i18n::tr(template).to_string(),
        }
    };
    if s < 45.0 {
        when("in a few seconds", "a few seconds ago", None)
    } else if s < 90.0 {
        when("in a minute", "a minute ago", None)
    } else if m < 45.0 {
        when("in {n} minutes", "{n} minutes ago", Some(m.round() as i64))
    } else if m < 90.0 {
        when("in an hour", "an hour ago", None)
    } else if h < 22.0 {
        when("in {n} hours", "{n} hours ago", Some(h.round() as i64))
    } else if h < 36.0 {
        when("in a day", "a day ago", None)
    } else if d < 26.0 {
        when("in {n} days", "{n} days ago", Some(d.round() as i64))
    } else if d < 45.0 {
        when("in a month", "a month ago", None)
    } else if d < 320.0 {
        when("in {n} months", "{n} months ago", Some((d / 30.4).round().max(2.0) as i64))
    } else if d < 548.0 {
        when("in a year", "a year ago", None)
    } else {
        when("in {n} years", "{n} years ago", Some((d / 365.0).round() as i64))
    }
}

pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1_048_576.0 {
        crate::i18n::trf("{n} MB", &[("n", &format!("{:.1}", b / 1_048_576.0))])
    } else if b >= 1024.0 {
        crate::i18n::trf("{n} KB", &[("n", &format!("{:.1}", b / 1024.0))])
    } else {
        crate::i18n::trf("{n} bytes", &[("n", &bytes)])
    }
}

/// Discord's context menus (read from its web app 2026-11-22): surface-higher
/// card, 1 px border-strong, 8 px corners, 8 px padding all round and a
/// 0 12 24 rgba(0,0,0,.24) shadow.
pub fn ctx_menu_frame(t: &Theme) -> Frame {
    Frame::none()
        .fill(t.bg_floating)
        .rounding(8.0)
        .stroke(Stroke::new(1.0_f32, ctx_menu_border(t)))
        .shadow(egui::epaint::Shadow { offset: vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(61) })
        .inner_margin(Margin::same(8.0))
}

/// Discord's --border-strong (rgba(143,143,153,.44) over dark surfaces).
pub fn ctx_menu_border(t: &Theme) -> Color32 {
    if t.light {
        crate::style::rgba(0, 0, 0, 40)
    } else {
        crate::style::rgba(143, 143, 153, 112)
    }
}

/// Discord's red menu label (Block, Leave, Delete…).
pub const MENU_DANGER: Color32 = Color32::from_rgb(251, 155, 152);

/// A [`ctx_row`] right slot left empty for a checkbox or radio the caller
/// paints there (the row is then 36 px tall, like Discord's).
pub const CTX_CONTROL: &str = "";

/// Name a control RustCord draws itself for screen readers (egui's AccessKit
/// tree). Unnamed, Narrator and NVDA read each one as just "custom", where
/// Discord's controls are labelled. The label is only turned into text when
/// egui asks for it (AccessKit on, or the control clicked or focused), so
/// naming a control costs nothing per frame: pass `format_args!` rather
/// than a `format!`ted string.
pub fn a11y(resp: &Response, kind: egui::WidgetType, label: impl std::fmt::Display) {
    let enabled = resp.enabled();
    resp.widget_info(|| egui::WidgetInfo::labeled(kind, enabled, &label));
}

/// The widest a menu's rows get: Discord's menus are at most 320 px wide,
/// 8 px of padding and a 1 px border on each side included.
const MENU_MAX: f32 = 320.0 - 18.0;

/// What the rows of the menu on a layer need, and the pass it was last drawn in.
#[derive(Clone, Copy, Default)]
struct MenuRows {
    pass: u64,
    width: f32,
}

fn menu_rows_id(ui: &Ui) -> egui::Id {
    egui::Id::new(("menu_rows", ui.layer_id()))
}

/// How wide a menu made of [`ctx_row`]s is: `least` as in Discord's, or what
/// its longest label needs in your language. The rows say so as they're
/// drawn; when one doesn't fit, the frame is laid out again before it's seen.
pub fn menu_width(ui: &mut Ui, least: f32) {
    let (id, pass) = (menu_rows_id(ui), ui.ctx().cumulative_pass_nr());
    let needed = ui.data_mut(|d| {
        let rows = d.get_temp_mut_or_default::<MenuRows>(id);
        if rows.pass + 2 < pass {
            // (It was closed in between, and may be another one now.)
            rows.width = 0.0;
        }
        rows.pass = pass;
        rows.width
    });
    ui.set_width(least.max(needed));
}

/// A row that needs `width`, for the [`menu_width`] of the menu it's in.
pub(crate) fn menu_row_needs(ui: &Ui, width: f32) {
    let width = width.min(MENU_MAX).ceil();
    if width <= ui.available_width() {
        return;
    }
    let (id, pass) = (menu_rows_id(ui), ui.ctx().cumulative_pass_nr());
    let wider = ui.data_mut(|d| {
        let rows = d.get_temp_mut_or_default::<MenuRows>(id);
        let wider = rows.pass == pass && rows.width < width;
        if wider {
            rows.width = width;
        }
        wider
    });
    if wider {
        ui.ctx().request_discard("a menu's label is longer than the menu");
    }
}

/// One context-menu row as Discord draws it: label in 14/18 medium,
/// text-strong (red for danger); an optional 20 px icon 8 px in on the left
/// (text-subtle, white while hovered) and an optional glyph on the right
/// (`icon::CHEVRON`, a submenu arrow, is Discord's small caret in
/// text-muted, white while hovered); 34 px tall, 36 with an icon; hover fill
/// mod 12 % with 4 px corners.
pub fn ctx_row(ui: &mut Ui, t: &Theme, left: Option<&str>, label: &str, right: Option<&str>, danger: bool, enabled: bool) -> Response {
    let label = crate::i18n::tr(label);
    let text = ui.painter().layout_no_wrap(label.to_owned(), crate::style::medium(14.0), Color32::PLACEHOLDER);
    menu_row_needs(ui, 8.0 + left.map_or(0.0, |_| 28.0) + text.size().x + right.map_or(8.0, |_| 32.0));
    let h = if left.is_some() || right.is_some() { 36.0 } else { 34.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), dense(h)), if enabled { Sense::click() } else { Sense::hover() });
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    a11y(&resp, egui::WidgetType::Button, label);
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.painter().rect_filled(r, 4.0, if danger { t.danger } else { t.bg_hover });
    }
    let (fg, icon_c) = if !enabled {
        (t.text_muted.gamma_multiply(0.6), t.text_muted.gamma_multiply(0.6))
    } else if danger {
        if hovered { (Color32::WHITE, Color32::WHITE) } else { (MENU_DANGER, MENU_DANGER) }
    } else if hovered {
        (t.header_primary, t.header_primary)
    } else {
        (t.header_primary, t.interactive_normal)
    };
    let mut x = r.left() + 8.0;
    if let Some(g) = left {
        paint_icon(ui.painter(), Rect::from_center_size(pos2(x + 10.0, r.center().y), vec2(20.0, 20.0)), g, icon_c);
        x += 28.0;
    }
    let clip = ui.painter().with_clip_rect(r.with_max_x(r.right() - if right.is_some() { 32.0 } else { 8.0 }).intersect(ui.clip_rect()));
    clip.galley(pos2(x, r.center().y - text.size().y / 2.0), text, fg);
    if let Some(g) = right.filter(|g| *g != CTX_CONTROL) {
        let slot = Rect::from_center_size(pos2(r.right() - 18.0, r.center().y), vec2(20.0, 20.0));
        if g == icon::CHEVRON {
            let c = if !enabled {
                icon_c
            } else if hovered {
                Color32::WHITE
            } else {
                t.text_muted
            };
            paint_icon(ui.painter(), slot, icon::CHEVRON_SMALL_RIGHT, c);
        } else {
            paint_icon(ui.painter(), slot, g, icon_c);
        }
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// The line between groups of menu rows: 8 px above and below, 1 px
/// border-subtle.
pub fn ctx_separator(ui: &mut Ui, t: &Theme) {
    ui.add_space(8.0);
    let y = ui.cursor().top() + 0.5;
    let x = ui.max_rect().x_range();
    ui.painter().hline(x, y, Stroke::new(1.0_f32, t.border_subtle));
    ui.add_space(9.0);
}

/// Discord's --border-normal around modals (rgba(143,143,152,.2)).
pub fn modal_border(t: &Theme) -> Color32 {
    if t.light {
        crate::style::rgba(0, 0, 0, 30)
    } else {
        crate::style::rgba(143, 143, 152, 51)
    }
}

/// Discord shows a DM's profile panel only while the window is at least
/// 1132 px wide (`window.innerWidth >= 1132` in its web app).
pub fn dm_profile_fits(ctx: &egui::Context) -> bool {
    ctx.screen_rect().width() >= 1132.0
}

#[cfg(test)]
mod animation_url_tests {
    use super::anim_if;

    #[test]
    fn paused_gifs_fall_back_to_still_pngs() {
        assert_eq!(
            anim_if("https://cdn.discordapp.com/icons/42/a_icon.gif?size=128", false),
            "https://cdn.discordapp.com/icons/42/a_icon.png?size=128"
        );
        assert_eq!(
            anim_if("https://cdn.discordapp.com/banners/42/a_banner.gif?size=480", false),
            "https://cdn.discordapp.com/banners/42/a_banner.png?size=480"
        );
        assert_eq!(
            anim_if("https://cdn.discordapp.com/icons/42/icon.png?size=128", false),
            "https://cdn.discordapp.com/icons/42/icon.png?size=128"
        );
        assert_eq!(
            anim_if("https://example.com/a.gif", false),
            "https://example.com/a.gif?#still"
        );
    }
}

#[cfg(test)]
mod split_width_tests {
    #[test]
    fn a_thread_beside_its_channel_stays_in_the_window() {
        use super::split_width;
        assert_eq!(split_width(700.0, 1400.0), 700.0);
        // Dragged over the channel list, or nearly shut.
        assert_eq!(split_width(1600.0, 1400.0), 1085.0);
        assert_eq!(split_width(0.0, 1400.0), 450.0);
        // (Small windows.)
        assert_eq!(split_width(600.0, 630.0), 450.0);
        assert_eq!(split_width(600.0, 400.0), 400.0);
    }
}

#[cfg(test)]
mod acronym_tests {
    #[test]
    fn acronyms_are_discords() {
        use super::acronym;
        assert_eq!(acronym("Rust Lounge"), "RL");
        assert_eq!(acronym("RustCord Testing Branch V2"), "RTBV");
        assert_eq!(acronym("Ferris's Café"), "FCé");
        assert_eq!(acronym("🦀 Crab Rave"), "🦀CR");
        assert_eq!(acronym("my-cool_server"), "m-c");
        assert_eq!(acronym("A B C D E F G"), "ABCDEFG");
        assert_eq!(acronym("   "), "?");
    }
}

#[cfg(test)]
mod name_gradient_tests {
    #[test]
    fn long_names_wrap_only_when_given_a_width() {
        use eframe::egui::{self, Color32, FontId};
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            let layout = |width| ctx.fonts(|f| f.layout_job(super::name_job("Long friend nickname", &FontId::proportional(20.0), 0.0, width, |_, _| Color32::WHITE)));
            assert_eq!(layout(f32::INFINITY).rows.len(), 1);
            let wrapped = layout(110.0);
            assert!(wrapped.rows.len() > 1);
            assert!(wrapped.size().x <= 110.0);
            // Each line is underlined by itself, and not under its last space.
            let lines = super::name_lines(egui::pos2(5.0, 7.0), &wrapped);
            assert_eq!(lines.len(), wrapped.rows.len());
            assert!(lines.windows(2).all(|l| l[0].bottom() <= l[1].top() + 0.5));
            assert!(wrapped.rows[0].text().ends_with(' '));
            assert!(lines[0].right() < 5.0 + wrapped.rows[0].rect.right());
            // No letter is lost, and a name without spaces wraps too.
            let text = |g: &egui::Galley| g.rows.iter().map(|r| r.text()).collect::<String>();
            assert_eq!(text(&wrapped), "Long friend nickname");
            let unbroken = ctx.fonts(|f| f.layout_job(super::name_job("Longfriendnickname", &FontId::proportional(20.0), 0.0, 60.0, |_, _| Color32::WHITE)));
            assert!(unbroken.rows.len() > 1 && unbroken.size().x <= 60.0);
            assert_eq!(text(&unbroken), "Longfriendnickname");
        });
    }

    #[test]
    fn name_gradient_runs_like_css() {
        use super::to_right_bottom;
        use eframe::egui;
        let size = egui::vec2(139.0, 24.0);
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        // Corners: the gradient's ends; the other two corners share its middle.
        assert!(near(to_right_bottom(egui::pos2(0.0, 0.0), size), 0.0));
        assert!(near(to_right_bottom(egui::pos2(139.0, 24.0), size), 1.0));
        assert!(near(to_right_bottom(egui::pos2(139.0, 0.0), size), 0.5));
        assert!(near(to_right_bottom(egui::pos2(0.0, 24.0), size), 0.5));
        // Halfway down a wide name, it runs a quarter to three quarters.
        assert!(near(to_right_bottom(egui::pos2(0.0, 12.0), size), 0.25));
    }
}

#[cfg(test)]
mod long_word_tests {
    /// A word too long for a line, some way after an emoji: its lines begin where the text
    /// does. They began left of it, which moved the whole chat to the left with them.
    #[test]
    fn a_long_word_after_an_emoji_starts_at_the_left_edge() {
        use eframe::egui::{self, Color32, FontId};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let format = egui::TextFormat::simple(FontId::proportional(14.0), Color32::WHITE);
        let text = format!(" Gather, craft and fight all night long! {} The end", "▬".repeat(60));
        // (The space before it is where the line's first words and the emoji are.)
        for before in [0.0, 100.0, 299.0] {
            let mut job = egui::text::LayoutJob::default();
            job.append(&text, before, format.clone());
            job.wrap.max_width = 300.0;
            let galley = ctx.fonts(|f| f.layout_job(job));
            assert!(galley.rows.len() > 3);
            for row in &galley.rows {
                assert!(row.rect.left() >= 0.0 && row.rect.right() <= 300.5, "{before}: {:?} at {:?}", row.text(), row.rect);
            }
            assert_eq!(galley.rows.iter().map(|r| r.text()).collect::<String>(), text);
        }
    }
}

#[cfg(test)]
mod arabic_text_tests {
    /// An Arabic name in a Nitro display-name font, coloured letter by
    /// letter (a section per letter, as `name_job` lays every styled name
    /// out), joins and runs right to left exactly like the same name in one
    /// colour. The DM list drew such a name as standalone letters.
    #[cfg(windows)]
    #[test]
    fn arabic_names_join_in_display_name_fonts() {
        use eframe::egui::{self, Color32, FontId};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        // "اخر حباية كوسه"
        let name = "\u{627}\u{62e}\u{631} \u{62d}\u{628}\u{627}\u{64a}\u{629} \u{643}\u{648}\u{633}\u{647}";
        let colors = [Color32::RED, Color32::GREEN, Color32::BLUE];
        let fonts: Vec<(u32, egui::FontFamily)> = (0..32).filter_map(|id| Some((id, crate::style::dns_family(id)?))).collect();
        assert!(fonts.len() >= 10, "display-name fonts: {fonts:?}");
        for (id, family) in fonts {
            let font = FontId::new(16.0, family);
            let spacing = crate::style::dns_letter_spacing(id) * font.size;
            let styled = ctx.fonts(|f| f.layout_job(super::name_job(name, &font, spacing, f32::INFINITY, |i, _| colors[i % colors.len()])));
            let plain = ctx.fonts(|f| f.layout_job(egui::text::LayoutJob::single_section(name.into(), egui::TextFormat::simple(font.clone(), Color32::WHITE))));
            let (styled, plain) = (&styled.rows[0], &plain.rows[0]);
            assert_eq!(styled.text(), name);
            for (i, (a, b)) in plain.glyphs.iter().zip(&styled.glyphs).enumerate() {
                assert_eq!(b.section_index as usize, i, "font {id}: {:?} keeps its colour", b.chr);
                assert_eq!((a.pos.x, a.advance_width, a.uv_rect), (b.pos.x, b.advance_width, b.uv_rect), "font {id}: {:?}", b.chr);
                assert!(b.is_rtl(), "font {id}: {:?} is right to left", b.chr);
            }
            // Words and letters run right to left.
            let x = |i: usize| styled.glyphs[i].pos.x;
            assert!(x(0) > x(1) && x(1) > x(2) && x(2) > x(4) && x(4) > x(10), "font {id}");
            // Beh between two letters takes its joined form, far narrower than alone.
            let alone = ctx.fonts(|f| f.layout_job(egui::text::LayoutJob::single_section("\u{628}".into(), egui::TextFormat::simple(font.clone(), Color32::WHITE))));
            let alone = alone.rows[0].glyphs[0].advance_width;
            assert!(styled.glyphs[5].advance_width < alone - 2.0, "font {id}: beh joined {}, alone {alone}", styled.glyphs[5].advance_width);
        }
    }

    /// Arabic words are measured as they are drawn, joined: elision and the
    /// widths of chips and pills used to add up each letter alone.
    #[cfg(windows)]
    #[test]
    fn arabic_is_measured_joined() {
        use eframe::egui::{self, Color32};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let font = crate::style::medium(16.0);
        // "اخر حباية كوسه", alone and in Latin text.
        let name = "\u{627}\u{62e}\u{631} \u{62d}\u{628}\u{627}\u{64a}\u{629} \u{643}\u{648}\u{633}\u{647}";
        for text in [name.to_string(), format!("ab {name} cd")] {
            let chars: Vec<char> = text.chars().collect();
            let mut steps = Vec::new();
            let measured = ctx.fonts(|f| super::text_emoji_layout(f, &chars, &font, false, |end, x, _| steps.push((end, x))));
            let drawn = ctx.fonts(|f| f.layout_no_wrap(text.clone(), font.clone(), Color32::WHITE)).rect.width();
            let alone: f32 = ctx.fonts(|f| chars.iter().map(|&c| f.glyph_width(&font, c)).sum());
            assert!((measured - drawn).abs() < 1.5, "{text}: measured {measured}, drawn {drawn} (letters alone {alone})");
            assert!((alone - drawn).abs() > 3.0, "{text}: alone {alone}, drawn {drawn}");
            // Steps only ever grow, and end with the text.
            assert!(steps.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1), "{steps:?}");
            assert_eq!(steps.last().map(|s| s.0), Some(chars.len()));
        }
        // "…" doesn't cut between a letter and its vowel mark: "بِسم".
        let marked: Vec<char> = "\u{628}\u{650}\u{633}\u{645}".chars().collect();
        let mut ends = Vec::new();
        ctx.fonts(|f| super::text_emoji_layout(f, &marked, &font, false, |end, _, _| ends.push(end)));
        assert!(!ends.contains(&1), "{ends:?}");
    }

    /// An emoji between two Arabic words is drawn between them, the words
    /// right to left (the first on the right), as a browser lays the line
    /// out; it used to put the first word on the left. The line is as wide
    /// as it is measured.
    #[cfg(windows)]
    #[test]
    fn emoji_between_arabic_words_keeps_their_order() {
        use eframe::egui::{self, pos2, Color32};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        // "اخر 🌻 حباية"
        let (first, second) = ("\u{627}\u{62e}\u{631}", "\u{62d}\u{628}\u{627}\u{64a}\u{629}");
        let text = format!("{first} \u{1f33b} {second}");
        let font = crate::style::medium(16.0);
        let mut drawn = egui::Rect::NOTHING;
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                drawn = super::paint_text_emoji(ui, ui.painter(), pos2(10.0, 50.0), &text, font.clone(), Color32::WHITE);
            });
        });
        let x_of = |word: &str| {
            output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains(word) => Some(t.pos.x),
                _ => None,
            })
        };
        let (first_x, second_x) = (x_of(first).expect("first word"), x_of(second).expect("second word"));
        assert!(second_x < first_x, "second word at {second_x}, first at {first_x}");
        let chars: Vec<char> = text.chars().collect();
        let measured = ctx.fonts(|f| super::text_emoji_layout(f, &chars, &font, false, |_, _, _| {}));
        assert!((drawn.width() - measured).abs() < 1.0, "drawn {}, measured {measured}", drawn.width());

        // Left-to-right text keeps its order.
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::paint_text_emoji(ui, ui.painter(), pos2(10.0, 50.0), "ab \u{1f33b} cd", font.clone(), Color32::WHITE);
            });
        });
        let x: Vec<f32> = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().contains("ab") || t.galley.text().contains("cd") => Some(t.pos.x),
            _ => None,
        }).collect();
        assert_eq!(x.len(), 2);
        assert!(x[0] < x[1], "{x:?}");
    }

    /// Text cut with "…" inside an Arabic word is never drawn wider than
    /// allowed. Cut, the word's last letter takes its end form, wider than
    /// the joined one it was measured as: where two joined behs and "…" just
    /// fit, "بب…" used to overflow.
    #[cfg(windows)]
    #[test]
    fn arabic_elision_never_overflows() {
        use eframe::egui::{self, pos2, Color32};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let font = crate::style::medium(16.0);
        let behs = "\u{628}".repeat(8);
        let chars: Vec<char> = behs.chars().collect();
        let mut steps = Vec::new();
        ctx.fonts(|f| super::text_emoji_layout(f, &chars, &font, false, |end, x, _| steps.push((end, x))));
        let two_joined = steps.iter().find(|s| s.0 == 2).expect("a step after two letters").1;
        let two_cut = ctx.fonts(|f| super::text_emoji_layout(f, &chars[..2], &font, false, |_, _, _| {}));
        assert!(two_cut > two_joined + 0.5, "two behs cut {two_cut}, joined {two_joined}");
        let dots = ctx.fonts(|f| f.glyph_width(&font, '…'));
        // "اخر حباية كوسه"
        let name = "\u{627}\u{62e}\u{631} \u{62d}\u{628}\u{627}\u{64a}\u{629} \u{643}\u{648}\u{633}\u{647}";
        let latin = format!("ab {name}");
        for text in [behs.as_str(), name, latin.as_str()] {
            let full = ctx.fonts(|f| super::text_emoji_layout(f, &text.chars().collect::<Vec<_>>(), &font, false, |_, _, _| {}));
            // Every width from "…" alone to the whole text, and the one above.
            let widths = (0..).map(|k| dots.ceil() + k as f32 * 0.5).take_while(|&w| w < full).chain([two_joined + dots]);
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for max_w in widths.clone() {
                        let shown = super::elide_text_emoji(ui, text, &font, max_w);
                        let drawn = super::paint_text_emoji(ui, ui.painter(), pos2(10.0, 50.0), &shown, font.clone(), Color32::WHITE).width();
                        assert!(drawn <= max_w + 0.5, "{text:?} in {max_w}: {shown:?} drawn {drawn} wide");
                    }
                });
            });
        }
    }

    /// A name cut with "…" is never drawn wider than allowed, nor cut where
    /// it fits: its emoji and wide signs are the fonts' own there.
    #[cfg(windows)]
    #[test]
    fn a_cut_name_is_drawn_as_wide_as_measured() {
        use eframe::egui::{self, pos2, Align2, Color32};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let font = crate::style::medium(16.0);
        let dots = ctx.fonts(|f| f.glyph_width(&font, '…')).ceil();
        let someone = discord::model::User::default();
        for name in ["Alexander the Great", "neko｜｜misaki｜🎮🎮", "Sam 👍🏽❤️🇬🇧", "\u{627}\u{62e}\u{631} \u{62d}\u{628}\u{627}\u{64a}\u{629}"] {
            for user in [None, Some(&someone)] {
                let _ = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (at, painter) = (pos2(10.0, 50.0), ui.painter());
                        let drawn = |text: &str| match user {
                            Some(user) => super::paint_styled_name(painter, at, Align2::LEFT_CENTER, text, font.clone(), user, Color32::WHITE).width(),
                            None => painter.text(at, Align2::LEFT_CENTER, text, font.clone(), Color32::WHITE).width(),
                        };
                        let full = drawn(name);
                        assert_eq!(super::elide_name(ui, name, &font, user, full), name);
                        for max_w in (0..).map(|k| dots + k as f32 * 0.5).take_while(|&w| w + 0.5 < full) {
                            let shown = super::elide_name(ui, name, &font, user, max_w);
                            assert!(shown.ends_with('…') && drawn(&shown) <= max_w, "{name:?} in {max_w}: {shown:?} drawn {} wide", drawn(&shown));
                        }
                    });
                });
            }
        }
    }

    #[test]
    fn an_emoji_in_a_name_stays_whole() {
        let letters = |name| super::name_letters(name).collect::<Vec<_>>();
        assert_eq!(letters("a❤️🇬🇧👍🏽1️⃣b"), [(0, "a"), (1, "❤️"), (3, "🇬🇧"), (5, "👍🏽"), (7, "1️⃣"), (10, "b")]);
        assert_eq!(letters("é1"), [(0, "é"), (1, "1")]);
        assert!(letters("").is_empty());
    }

    /// A custom emoji between two Arabic words in a topic goes between them,
    /// the words right to left: the picture counts as one neutral object, not
    /// the letters and digits of its `<:name:id>` (which split the Arabic in
    /// two). A flag's letters don't count either.
    #[cfg(windows)]
    #[test]
    fn custom_emoji_between_arabic_words_keeps_their_order() {
        use eframe::egui::{self, pos2, Color32};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        // "مرحبا <:wave:123456789> عالم"
        let (first, second) = ("\u{645}\u{631}\u{62d}\u{628}\u{627}", "\u{639}\u{627}\u{644}\u{645}");
        let topic = format!("{first} <:wave:123456789> {second}");
        let font = crate::style::medium(16.0);
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::paint_topic(ui, ui.painter(), pos2(10.0, 50.0), &topic, font.clone(), Color32::WHITE, 1000.0);
            });
        });
        let x_of = |word: &str| {
            output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains(word) => Some(t.pos.x),
                _ => None,
            })
        };
        let (first_x, second_x) = (x_of(first).expect("first word"), x_of(second).expect("second word"));
        assert!(second_x < first_x, "second word at {second_x}, first at {first_x}");
        assert!(x_of("wave").is_none(), "the emoji is drawn as a picture");
        // Every character is right to left, the emoji's too.
        for (text, custom) in [(topic.clone(), true), (format!("{first} \u{1f1f8}\u{1f1e6} {second}"), false)] {
            let chars: Vec<char> = text.chars().collect();
            let levels = super::emoji_line_levels(&text, &chars, custom).expect("right-to-left text");
            assert_eq!(levels.len(), chars.len());
            assert!(levels.iter().all(|l| l % 2 == 1), "{text:?}: {levels:?}");
        }
        // Text with no right-to-left letters has no levels.
        let latin: Vec<char> = "ab <:wave:123456789> cd".chars().collect();
        assert_eq!(super::emoji_line_levels("ab <:wave:123456789> cd", &latin, true), None);
    }

    /// Joiners (ZWJ, ZWNJ) are drawn as they are measured. "ب\u{200D}" is a
    /// beh in its first form both times; drawing used to drop the joiner
    /// and draw a lone beh. A joiner in an emoji sequence still goes with it.
    #[cfg(windows)]
    #[test]
    fn joiners_are_drawn_as_measured() {
        use eframe::egui::{self, pos2, Color32};
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let font = crate::style::medium(16.0);
        let draw = |text: &str| {
            let mut drawn = 0.0;
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    drawn = super::paint_text_emoji(ui, ui.painter(), pos2(10.0, 50.0), text, font.clone(), Color32::WHITE).width();
                });
            });
            (drawn, output.shapes)
        };
        for text in [
            "\u{628}\u{200D}",
            "\u{200D}\u{628}",
            "a\u{200D}\u{628}",
            "\u{628}\u{200D}a",
            "\u{628}\u{200C}\u{628}",
            "\u{628} \u{200D}\u{628}",
            "\u{628}\u{200D}\u{1f33b}",
            "a\u{200D}b",
        ] {
            let chars: Vec<char> = text.chars().collect();
            let measured = ctx.fonts(|f| super::text_emoji_layout(f, &chars, &font, false, |_, _, _| {}));
            let (drawn, _) = draw(text);
            assert!((drawn - measured).abs() < 0.5, "{text:?}: drawn {drawn}, measured {measured}");
        }
        // The joiner gives the beh another form (so the check above means something).
        let (joined, _) = draw("\u{628}\u{200D}");
        let (alone, _) = draw("\u{628}");
        assert!((joined - alone).abs() > 0.5, "joined {joined}, alone {alone}");
        // A family emoji is one picture, its joiners with it: one picture
        // wide, no joiner in any text drawn. (Without image loaders, egui
        // draws a "⚠" where the picture goes.)
        let (drawn, shapes) = draw("\u{1f468}\u{200D}\u{1f469}\u{200D}\u{1f467}");
        assert!((drawn - (font.size * 1.15 + 2.0)).abs() < 0.01, "drawn {drawn}");
        assert!(!shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains('\u{200D}'))));
    }
}

#[cfg(test)]
mod status_ring_tests {
    use eframe::egui::Color32;

    /// A selected or hovered row's highlight is see-through: the status
    /// dot's ring and cut-outs get the opaque colour it makes over the row's
    /// background, so the offline dot keeps its hole (#352).
    #[test]
    fn a_highlight_over_its_background_is_opaque() {
        let base = Color32::from_rgb(30, 31, 34);
        let selected = crate::style::rgba(151, 151, 159, 41);
        assert_eq!(super::over(base, selected), Color32::from_rgb(49, 50, 54));
        assert_eq!(super::over(base, Color32::TRANSPARENT), base);
        assert_eq!(super::over(base, Color32::from_rgb(1, 2, 3)), Color32::from_rgb(1, 2, 3));
    }
}

#[cfg(test)]
mod separator_tests {
    use super::{bracket_separator, emoji_at};

    #[test]
    fn custom_emoji_only_where_asked() {
        let chars: Vec<char> = "<a:pepe_pog:1126160979865120818>x".chars().collect();
        assert!(emoji_at(&chars, 0, false).is_none());
        let (n, found) = emoji_at(&chars, 0, true).unwrap();
        assert_eq!(n, 32);
        assert_eq!(found, Some((discord::model::Id(1126160979865120818), true)));
        assert!(emoji_at(&"<not emoji>".chars().collect::<Vec<_>>(), 0, true).is_none());
    }

    #[test]
    fn corner_brackets_are_separators_only_beside_an_emoji() {
        let named: Vec<char> = "📢」announcements".chars().collect();
        let i = named.iter().position(|c| *c == '」').unwrap();
        assert_eq!(bracket_separator(&named, i, true), Some(true), "after the emoji: a separator");
        let quoted: Vec<char> = "「こんにちは」".chars().collect();
        assert_eq!(bracket_separator(&quoted, 0, false), None, "Japanese quotes stay text");
        assert_eq!(bracket_separator(&quoted, quoted.len() - 1, false), None);
    }
}

#[cfg(test)]
mod group_dm_icon_tests {
    use discord::model::{channel_kind, Channel, Id};

    #[test]
    fn a_group_without_a_picture_gets_discords_default_for_its_age() {
        let ctx = eframe::egui::Context::default();
        // Discord web: DEFAULT_GROUP_DM_AVATARS[extractTimestamp(id) % 8].
        // This id was made 3 ms after Discord's epoch, which is a multiple of 8.
        let mut group = Channel { id: Id(3 << 22), kind: channel_kind::GROUP_DM, ..Default::default() };
        assert_eq!(super::group_dm_icon(&ctx, &group, 64), "bytes://group-dm-3.png");
        group.icon = Some(String::new());
        assert_eq!(super::group_dm_icon(&ctx, &group, 64), "bytes://group-dm-3.png", "an empty hash is no picture");
        group.icon = Some("abc".into());
        assert_eq!(super::group_dm_icon(&ctx, &group, 64), format!("https://cdn.discordapp.com/channel-icons/{}/abc.png?size=64", 3u64 << 22));
    }
}

#[cfg(test)]
mod gif_auto_play_tests {
    use super::{anim_if, gif_plays};

    #[test]
    fn gifs_in_chat_follow_the_setting_and_the_pointer() {
        // On: every GIF plays. Off: only the one the pointer is on.
        assert!(gif_plays(true, true, false));
        assert!(!gif_plays(true, false, false));
        assert!(gif_plays(true, false, true));
        // Another window focused: none, pointer or not.
        for (auto_play, pointed_at) in [(true, false), (true, true), (false, false), (false, true)] {
            assert!(!gif_plays(false, auto_play, pointed_at));
        }
    }

    #[test]
    fn a_gif_that_does_not_play_shows_its_first_frame() {
        assert_eq!(anim_if("https://example.org/a.gif", false), "https://example.org/a.gif?#still");
        assert_eq!(anim_if("https://cdn.discordapp.com/attachments/1/2/cat.gif?ex=1", false), "https://cdn.discordapp.com/attachments/1/2/cat.gif?ex=1#still");
        assert_eq!(anim_if("https://cdn.discordapp.com/attachments/1/2/cat.png", false), "https://cdn.discordapp.com/attachments/1/2/cat.png");
        // Nor another moving picture; one Discord wasn't asked to send moving is left alone.
        let webp = "https://media.discordapp.net/attachments/1/2/cat.webp?ex=1&animated=true&width=400&height=300";
        assert_eq!(anim_if(webp, false), format!("{webp}#still"));
        assert_eq!(anim_if("https://media.discordapp.net/attachments/1/2/cat.webp?ex=1&width=400", true), "https://media.discordapp.net/attachments/1/2/cat.webp?ex=1&width=400");
        assert_eq!(anim_if("https://example.org/a.png?q=animated=true", true), "https://example.org/a.png?q=animated=true");
    }
}

#[cfg(test)]
mod put_over_tests {
    use super::*;

    /// #improve-rustcord: a button in a header pulled the list up over it.
    #[test]
    fn a_widget_put_over_a_header_leaves_what_comes_next_below_it() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let (head, _) = ui.allocate_exact_size(vec2(200.0, 86.0), Sense::hover());
                let button = Rect::from_min_size(head.min + vec2(150.0, 16.0), vec2(32.0, 32.0));
                let resp = put_over(ui, button, egui::Label::new("x"));
                assert!(button.expand(1.0).contains_rect(resp.rect));
                assert_eq!(ui.cursor().top(), head.bottom());
            });
        });
    }
}

#[cfg(test)]
mod contained_tests {
    use super::*;

    /// A wide or tall emoji keeps its shape, centred in its square.
    #[test]
    fn a_picture_that_isnt_square_keeps_its_proportions() {
        let cell = Rect::from_min_size(pos2(10.0, 20.0), vec2(40.0, 40.0));
        assert_eq!(contained(cell, vec2(96.0, 96.0)), cell);
        assert_eq!(contained(cell, vec2(96.0, 48.0)), Rect::from_min_size(pos2(10.0, 30.0), vec2(40.0, 20.0)));
        assert_eq!(contained(cell, vec2(24.0, 96.0)), Rect::from_min_size(pos2(25.0, 20.0), vec2(10.0, 40.0)));
        assert_eq!(contained(cell, vec2(0.0, 96.0)), cell);
    }
}
