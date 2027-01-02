//! The right-click menu of a server channel or category, and the channel
//! mute and notification actions it shares with the voice call's bell menu
//! (folding is in `user_guild_settings`). Items, order and strings
//! follow Discord's web app (channels read 2026-12-03, categories 2026-12-05
//! from its "channel-context" menu; Favorites, Pin Channel to Top, Move to…,
//! Duplicate Channel and Hide Names 2026-12-14).

use super::guild_menu::{draw_menu, item, level_label, mute_until_label, sub_path_id, Row, MUTE_FOR_GOOD, MUTE_TIMES};
use crate::app::RustCord;
use crate::store::GuildNotify;
use crate::style::icon;
use discord::model::{channel_kind, permissions, Channel, Id};
use eframe::egui::{self, Key, Pos2, Rect};
use serde_json::json;

/// Menu groups with a separator between each two that have rows.
fn join_groups<const N: usize>(groups: [Vec<Row<ChannelAct>>; N]) -> Vec<Row<ChannelAct>> {
    let mut rows = Vec::new();
    for group in groups.into_iter().filter(|g| !g.is_empty()) {
        if !rows.is_empty() {
            rows.push(Row::Sep);
        }
        rows.extend(group);
    }
    rows
}

/// Something a channel menu row does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ChannelAct {
    Thread(super::thread::ThreadAct),
    MarkRead,
    /// Forget what MessageLogger kept of its messages.
    ClearLog,
    Invite,
    CopyLink,
    OpenChat,
    /// Mute for this many seconds (-1: until unmuted).
    Mute(i64),
    Unmute,
    /// 0 all, 1 @mentions, 2 nothing, 3 the category's (or server's) setting.
    Notify(u8),
    /// A sound of your own for its messages.
    Sound,
    Edit,
    /// Create a channel of this kind beside it (0 text, 2 voice).
    Create(u8),
    Delete,
    CopyId,
    Export,
    Gallery,
    CopyRaw,
    /// Category: fold it in the channel list, or unfold it.
    Collapse,
    /// Category: fold every category of the server.
    CollapseAll,
    /// Category: move it above every other category.
    MoveFirst,
    /// Category: move it below every other category.
    MoveLast,
    /// Category, while the server's "Show All Channels" is off: add it to
    /// (true) or remove it from your channel list.
    ChannelList(bool),
    /// Add to Favorites, at the top or in this Favorites category.
    Favorite(Option<Id>),
    Unfavorite,
    /// "Pin Channel to Top" (true) / "Unpin Channel".
    Pin(bool),
    /// Add or remove this channel from the title bar's chat tabs.
    ToggleChatTab,
    /// Voice: show its people as avatars only, or with names again.
    HideNames,
    HideThreads,
    /// Voice: join without playing your entrance sound.
    JoinQuiet,
    /// From the channel's title in the header: its topic to the clipboard.
    CopyTopic,
    Duplicate,
    /// Move to… ▸ Category ▸ this one (None: Uncategorized), last in it.
    MoveTo(Option<Id>),
    /// Move to… ▸ First (true) / Last in Category (or in the list).
    MovePlace(bool),
    /// In the Favorites server: the channel in its own server.
    GoToServer,
    /// In the Favorites server: into this Favorites category (None: out).
    FavoriteMoveTo(Option<Id>),
    /// In the Favorites server: first (true) or last in its group there.
    FavoritePlace(bool),
    /// In the Favorites server: Change Nickname.
    Nickname,
}

/// Set while the channel menu was opened from the header's title.
fn title_menu_id() -> egui::Id {
    egui::Id::new("channel_title_menu")
}

impl RustCord {
    /// A voice channel's chat, without joining its call.
    pub(super) fn open_voice_chat(&mut self, channel: Id) {
        self.guild_pages.open = None;
        self.select_channel(Some(channel));
        self.golive_ui.chat_open = true;
    }

    /// Right-click on a channel in the server's channel list.
    pub fn open_channel_menu(&mut self, channel: Id, at: Pos2) {
        self.server_menu = None;
        self.guild_menu = None;
        self.folder_menu = None;
        self.dm_menu = None;
        self.channel_list_menu = None;
        self.channel_menu = Some((channel, at, self.ctx.cumulative_pass_nr()));
        self.ctx.data_mut(|d| {
            d.remove::<Vec<usize>>(sub_path_id());
            d.remove::<bool>(title_menu_id());
        });
    }

    /// Right-click on the channel's name in the header: the same menu, with
    /// "Copy Topic" where its notification row was (Discord's title menu).
    pub fn open_channel_title_menu(&mut self, channel: Id, at: Pos2) {
        self.open_channel_menu(channel, at);
        self.ctx.data_mut(|d| d.insert_temp(title_menu_id(), true));
    }

    /// Discord's channel context menu (called every frame).
    pub fn channel_menu_ui(&mut self, ctx: &egui::Context) {
        let Some((ch, at, opened)) = self.channel_menu else { return };
        let Some(rows) = self.channel_menu_rows(ch) else {
            self.channel_menu = None;
            return;
        };
        let t = self.theme.clone();
        let mut picked = None;
        let mut rects = Vec::new();
        draw_menu(ctx, &t, egui::Id::new("channel_menu"), at, &rows, 0, &mut picked, &mut rects);
        let now = ctx.cumulative_pass_nr();
        let outside = now > opened + 1
            && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r: &Rect| r.contains(p))));
        if picked.is_some() || outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.channel_menu = None;
        }
        if let Some(act) = picked {
            self.channel_act(ch, act);
        }
    }

    /// "Clear Message Log" while MessageLogger holds something of `ch`.
    pub(super) fn clear_log_row<A>(&self, ch: Id, act: A) -> Option<Row<A>> {
        self.has_message_log(ch).then(|| Row::Item { glyph: None, label: crate::i18n::tr("Clear Message Log").into(), sub: None, act, danger: true, enabled: true })
    }

    /// The menu's rows for `ch`, from your permissions there and your
    /// notification settings. None once the channel is gone.
    fn channel_menu_rows(&self, ch: Id) -> Option<Vec<Row<ChannelAct>>> {
        let c = self.store.channels.get(&ch)?;
        let guild = c.guild_id?;
        if channel_kind::is_thread(c.kind) {
            return Some(self.thread_menu_rows(c));
        }
        if c.kind == channel_kind::GUILD_CATEGORY {
            return Some(self.category_menu_rows(c, guild));
        }
        let voice = channel_kind::is_voice(c.kind);
        let thread = channel_kind::is_thread(c.kind);
        let perms = self.store.channel_perms(c).unwrap_or(0);
        let has = |p: u64| perms & p != 0;
        let unread = self.store.is_unread(ch) || self.store.row_unread(ch) || self.store.mentions(ch) > 0;
        let favorite = self.store.is_favorite(ch);

        let mut read = vec![Row::Item { glyph: None, label: crate::i18n::tr("Mark As Read").into(), sub: None, act: ChannelAct::MarkRead, danger: false, enabled: unread }];
        read.extend(self.clear_log_row(ch, ChannelAct::ClearLog));

        // Add to Favorites: not for a server you're only previewing; with
        // Favorites categories, a submenu to pick where.
        let mut favorites = Vec::new();
        if !favorite && !self.store.lurking.contains(&guild) {
            let label = "Add to Favourites";
            let cats: Vec<Row<ChannelAct>> = self
                .store
                .favorites
                .channels
                .iter()
                .filter(|f| f.category)
                .map(|f| Row::Item { glyph: None, label: f.nickname.clone().unwrap_or_default(), sub: None, act: ChannelAct::Favorite(Some(f.id)), danger: false, enabled: true })
                .collect();
            if cats.is_empty() {
                favorites.push(item(Some(icon::STAR), label, ChannelAct::Favorite(None)));
            } else {
                let mut rows = vec![item(None, "Favourites", ChannelAct::Favorite(None)), Row::Sep];
                rows.extend(cats);
                favorites.push(Row::Sub { glyph: Some(icon::STAR), label: label.into(), sub: None, rows });
            }
        }

        let mut actions = Vec::new();
        if has(permissions::CREATE_INSTANT_INVITE) {
            actions.push(item(None, if voice { "Invite to Voice" } else { "Invite to Channel" }, ChannelAct::Invite));
        }
        if !thread {
            let pinned = self.store.is_pinned_channel(ch);
            actions.push(item(None, crate::i18n::tr(if pinned { "Unpin Channel" } else { "Pin Channel to Top" }), ChannelAct::Pin(!pinned)));
        }
        if !channel_kind::is_forum(c.kind) && !self.store.is_hidden(c) {
            let tabbed = self.has_chat_tab(ch);
            actions.push(item(None, crate::i18n::tr(if tabbed { "Remove chat tab" } else { "Add as a chat tab" }), ChannelAct::ToggleChatTab));
        }
        actions.push(item(None, "Copy Link", ChannelAct::CopyLink));

        let mut voice_rows = Vec::new();
        if voice {
            // (Shown with an entrance sound picked, here or for All Servers.)
            let in_it = self.voice.as_ref().is_some_and(|v| v.channel == ch);
            if has(1 << 20) && !in_it && (self.join_sound().is_some() || self.account_proto.join_sound(guild).or_else(|| self.account_proto.join_sound(Id(0))).is_some()) {
                voice_rows.push(item(None, crate::i18n::tr("Join Without Entrance Sound"), ChannelAct::JoinQuiet));
            }
            if has(1 << 20) {
                voice_rows.push(item(None, crate::i18n::tr("Open Chat"), ChannelAct::OpenChat));
            }
            voice_rows.push(Row::Check { glyph: None, label: crate::i18n::tr("Hide Names").into(), on: self.voice_names_hidden.contains(&ch), act: ChannelAct::HideNames });
        } else if self.lists_threads(guild, ch) {
            let label = crate::i18n::tr(if channel_kind::is_forum(c.kind) { "Hide Posts" } else { "Hide Threads" });
            voice_rows.push(Row::Check { glyph: None, label: label.into(), on: self.threads_hidden.contains(&ch), act: ChannelAct::HideThreads });
        }

        // Voice channels have no Notification Settings in Discord's menu.
        let mut notify = vec![self.mute_row(ch, "Mute Channel", "Unmute Channel")];
        let title = self.ctx.data(|d| d.get_temp::<bool>(title_menu_id())).unwrap_or(false);
        if title && c.topic.as_deref().is_some_and(|s| !s.is_empty()) {
            notify.push(item(None, crate::i18n::tr("Copy Topic"), ChannelAct::CopyTopic));
        } else if !voice {
            notify.push(self.notify_row(ch, "Use Category Default"));
            notify.push(item(None, crate::i18n::tr("Notification Sound…"), ChannelAct::Sound));
        }

        let unfavorite = if favorite { vec![Row::Item { glyph: None, label: crate::i18n::tr("Remove from Favourites").into(), sub: None, act: ChannelAct::Unfavorite, danger: true, enabled: true }] } else { Vec::new() };
        let mut copy = vec![item(Some(icon::ID), "Copy Channel ID", ChannelAct::CopyId)];
        if !channel_kind::is_forum(c.kind) && !self.store.is_hidden(c) {
            copy.insert(0, item(Some(icon::DOWNLOAD), crate::i18n::tr("Export Chat…"), ChannelAct::Export));
            copy.insert(0, item(Some(icon::FOLDER), crate::i18n::tr("Media, Files and Links"), ChannelAct::Gallery));
        }
        if self.rencord.enabled(rencord::plugins::view_raw::ID).is_some() {
            copy.push(item(None, crate::i18n::tr("Copy Channel JSON"), ChannelAct::CopyRaw));
        }

        // Opened in the Favorites server: Discord's Favorites rows instead of
        // the server's (Go to Server, Move to… within Favorites, a nickname).
        if favorite && self.current_guild == Some(crate::app::FAVORITES) {
            let mut nav = vec![item(None, "Go to Server", ChannelAct::GoToServer)];
            nav.extend(self.favorite_move_row(ch, ChannelAct::FavoriteMoveTo, ChannelAct::FavoritePlace));
            nav.push(item(None, "Change Nickname", ChannelAct::Nickname));
            let link = vec![item(None, "Copy Link", ChannelAct::CopyLink)];
            return Some(join_groups([read, nav, link, voice_rows, notify, unfavorite, copy]));
        }

        let move_to: Vec<Row<ChannelAct>> = self.move_to_row(c, guild).into_iter().collect();

        let mut admin = Vec::new();
        if has(permissions::MANAGE_CHANNELS) {
            admin.push(item(None, "Edit Channel", ChannelAct::Edit));
            if !thread {
                admin.push(item(None, crate::i18n::tr("Duplicate Channel"), ChannelAct::Duplicate));
            }
            let kind = if voice { 2 } else { 0 };
            admin.push(item(None, crate::i18n::tr(if voice { "Create Voice Channel" } else { "Create Text Channel" }), ChannelAct::Create(kind)));
            admin.push(Row::Item { glyph: None, label: "Delete Channel".into(), sub: None, act: ChannelAct::Delete, danger: true, enabled: true });
        } else if self.channel_has_integrations(c) {
            admin.push(item(None, "Edit Channel", ChannelAct::Edit));
        }

        Some(join_groups([read, favorites, actions, voice_rows, notify, move_to, admin, unfavorite, copy]))
    }

    /// "Move to… ▸": Category ▸ (Uncategorized | each category you may move
    /// it into), then First / Last in Category, like Discord. None where
    /// Discord leaves it out: threads, pinned channels, "Show All Channels"
    /// off, no Manage Channels where it is, or nowhere to go.
    fn move_to_row(&self, c: &Channel, guild: Id) -> Option<Row<ChannelAct>> {
        let can_manage = |cat: Option<Id>| match cat.and_then(|p| self.store.channels.get(&p)) {
            Some(cat) => self.store.channel_perms(cat).is_some_and(|p| p & permissions::MANAGE_CHANNELS != 0),
            None => self.store.has_perm(guild, permissions::MANAGE_CHANNELS),
        };
        if channel_kind::is_thread(c.kind) || self.store.is_pinned_channel(c.id) || self.store.picks_channels(guild) || !can_manage(c.parent_id) {
            return None;
        }
        let can_view = |cat: &Channel| self.store.channel_perms(cat).is_none_or(|p| p & permissions::VIEW_CHANNEL != 0);
        let mut destinations = vec![Row::Item { glyph: None, label: crate::i18n::tr("Uncategorized").into(), sub: None, act: ChannelAct::MoveTo(None), danger: false, enabled: c.parent_id.is_some() && can_manage(None) }];
        let cats: Vec<Row<ChannelAct>> = self
            .guild_categories(guild)
            .into_iter()
            .filter_map(|id| self.store.channels.get(&id))
            .filter(|cat| can_view(cat))
            .map(|cat| Row::Item { glyph: None, label: crate::store::Store::channel_label(cat), sub: None, act: ChannelAct::MoveTo(Some(cat.id)), danger: false, enabled: c.parent_id != Some(cat.id) && can_manage(Some(cat.id)) })
            .collect();
        let any_destination = destinations.iter().chain(&cats).any(|r| matches!(r, Row::Item { enabled: true, .. }));
        let siblings = self.same_kind_siblings(c);
        let mut rows = Vec::new();
        if any_destination && !cats.is_empty() {
            destinations.push(Row::Sep);
            destinations.extend(cats);
            rows.push(Row::Sub { glyph: None, label: crate::i18n::tr("Category").into(), sub: None, rows: destinations });
        }
        if siblings.len() > 1 {
            if !rows.is_empty() {
                rows.push(Row::Sep);
            }
            let in_list = c.parent_id.is_none();
            let place = |label: &str, first: bool, at: Option<&Id>| Row::Item { glyph: None, label: crate::i18n::tr(label).into(), sub: None, act: ChannelAct::MovePlace(first), danger: false, enabled: at != Some(&c.id) };
            rows.push(place(if in_list { "First in List" } else { "First in Category" }, true, siblings.first()));
            rows.push(place(if in_list { "Last in List" } else { "Last in Category" }, false, siblings.last()));
        }
        (!rows.is_empty()).then(|| Row::Sub { glyph: None, label: crate::i18n::tr("Move to...").into(), sub: None, rows })
    }

    /// The channels beside `c` in its category (or uncategorized) that keep
    /// their order with it (text-like with text-like, voice with voice), in
    /// the list's order, `c` included.
    fn same_kind_siblings(&self, c: &Channel) -> Vec<Id> {
        let Some(g) = c.guild_id.and_then(|g| self.store.guilds.get(&g)) else { return Vec::new() };
        let voice = channel_kind::is_voice(c.kind);
        let mut list: Vec<&Channel> = g
            .channels
            .iter()
            .filter_map(|id| self.store.channels.get(id))
            .filter(|o| o.parent_id == c.parent_id && o.kind != channel_kind::GUILD_CATEGORY && channel_kind::is_listed(o.kind) && channel_kind::is_voice(o.kind) == voice)
            .collect();
        list.sort_by_key(|o| (o.position, o.id));
        list.into_iter().map(|o| o.id).collect()
    }

    /// A category's menu, in Discord's groups: Mark As Read | Add to /
    /// Remove from Channel List, Collapse Category, Collapse All Categories
    /// | Mute, Notification Settings | Move to… | Edit, Delete | Copy ID.
    /// An empty group leaves no separator.
    fn category_menu_rows(&self, cat: &Channel, guild: Id) -> Vec<Row<ChannelAct>> {
        let perms = self.store.channel_perms(cat).unwrap_or(0);
        let has = |p: u64| perms & p != 0;
        let categories = self.guild_categories(guild);
        let picking = self.store.picks_channels(guild);
        let unread = self.category_channels(cat.id).iter().any(|&c| self.store.row_unread(c) || self.store.mentions(c) > 0);

        let read = vec![Row::Item { glyph: None, label: crate::i18n::tr("Mark As Read").into(), sub: None, act: ChannelAct::MarkRead, danger: false, enabled: unread }];

        let mut list = Vec::new();
        if picking {
            let listed = self.store.channel_flags.get(&cat.id).is_some_and(|f| f & GuildNotify::CHANNEL_OPT_IN != 0);
            list.push(item(None, crate::i18n::tr(if listed { "Remove from Channel List" } else { "Add to Channel List" }), ChannelAct::ChannelList(!listed)));
        }
        list.push(Row::Check { glyph: None, label: crate::i18n::tr("Collapse Category").into(), on: self.collapsed.contains(&cat.id), act: ChannelAct::Collapse });
        // Gone once every category is folded.
        if !categories.iter().all(|c| self.collapsed.contains(c)) {
            list.push(item(None, crate::i18n::tr("Collapse All Categories"), ChannelAct::CollapseAll));
        }

        let notify = vec![self.mute_row(cat.id, "Mute Category", "Unmute Category"), self.notify_row(cat.id, "Use Server Default")];

        // Like Discord: with Manage Channels, more than one category, and
        // not while you pick your own channels.
        let mut move_to = Vec::new();
        if has(permissions::MANAGE_CHANNELS) && !picking && categories.len() > 1 {
            let place = |label: &str, act, at: Option<&Id>| Row::Item { glyph: None, label: crate::i18n::tr(label).into(), sub: None, act, danger: false, enabled: at != Some(&cat.id) };
            let rows = vec![place("First in List", ChannelAct::MoveFirst, categories.first()), place("Last in List", ChannelAct::MoveLast, categories.last())];
            move_to.push(Row::Sub { glyph: None, label: crate::i18n::tr("Move to...").into(), sub: None, rows });
        }

        // Edit opens Channel Settings, which has a page for either permission.
        let mut admin = Vec::new();
        if has(permissions::MANAGE_CHANNELS | permissions::MANAGE_ROLES) {
            admin.push(item(None, crate::i18n::tr("Edit Category"), ChannelAct::Edit));
        }
        if has(permissions::MANAGE_CHANNELS) {
            admin.push(Row::Item { glyph: None, label: crate::i18n::tr("Delete Category").into(), sub: None, act: ChannelAct::Delete, danger: true, enabled: true });
        }

        let mut copy = vec![item(Some(icon::ID), crate::i18n::tr("Copy Category ID"), ChannelAct::CopyId)];
        if self.rencord.enabled(rencord::plugins::view_raw::ID).is_some() {
            copy.push(item(None, crate::i18n::tr("Copy Category JSON"), ChannelAct::CopyRaw));
        }

        join_groups([read, list, notify, move_to, admin, copy])
    }

    /// "Mute Channel ▸" with Discord's lengths (clicked itself: until you
    /// turn it back on), or "Unmute Channel" with when the mute ends.
    pub(super) fn mute_row(&self, ch: Id, mute: &str, unmute: &str) -> Row<ChannelAct> {
        if let Some(end) = self.store.thread_mutes.get(&ch).filter(|_| self.store.thread_muted(ch)) {
            let sub = end.as_ref().and_then(|end| mute_until_label(end));
            Row::Item { glyph: None, label: crate::i18n::tr(unmute).into(), sub, act: ChannelAct::Unmute, danger: false, enabled: true }
        } else if self.store.muted_itself(ch) && !self.is_thread(ch) {
            let sub = self.store.channel_mute_until.get(&ch).and_then(|end| mute_until_label(end));
            Row::Item { glyph: None, label: crate::i18n::tr(unmute).into(), sub, act: ChannelAct::Unmute, danger: false, enabled: true }
        } else {
            let times = MUTE_TIMES.iter().map(|(s, l)| item(None, crate::i18n::tr(l), ChannelAct::Mute(*s))).collect();
            Row::SubAct { label: crate::i18n::tr(mute).into(), act: ChannelAct::Mute(MUTE_FOR_GOOD), rows: times }
        }
    }

    /// "Notification Settings ▸": follow the level above (`default`, with
    /// what that is), or a level of its own.
    fn notify_row(&self, ch: Id, default: &str) -> Row<ChannelAct> {
        let own = self.store.channel_notify.get(&ch).copied();
        let inherited = self.inherited_notify(ch);
        let mut levels = vec![Row::Radio { label: crate::i18n::tr(default).into(), sub: Some(crate::i18n::tr(level_label(inherited)).into()), on: own.is_none(), act: ChannelAct::Notify(3) }];
        for (v, label) in [(0u8, "All Messages"), (1, "Only @mentions"), (2, "Nothing")] {
            levels.push(Row::Radio { label: crate::i18n::tr(label).into(), sub: None, on: own == Some(v), act: ChannelAct::Notify(v) });
        }
        let current = level_label(own.unwrap_or(inherited));
        Row::Sub { glyph: None, label: crate::i18n::tr("Notification Settings").into(), sub: Some(crate::i18n::tr(current).into()), rows: levels }
    }

    /// A server's categories, top to bottom.
    fn guild_categories(&self, guild: Id) -> Vec<Id> {
        let mut cats: Vec<&Channel> = self
            .store
            .guilds
            .get(&guild)
            .map(|g| g.channels.iter().filter_map(|c| self.store.channels.get(c)).filter(|c| c.kind == channel_kind::GUILD_CATEGORY).collect())
            .unwrap_or_default();
        cats.sort_by_key(|c| (c.position, c.id));
        cats.into_iter().map(|c| c.id).collect()
    }

    /// A category's channels and their threads (what its Mark As Read acks).
    fn category_channels(&self, cat: Id) -> Vec<Id> {
        let children: Vec<Id> = self.store.channels.values().filter(|c| c.parent_id == Some(cat)).map(|c| c.id).collect();
        let threads = self.store.channels.values().filter(|c| channel_kind::is_thread(c.kind) && c.parent_id.is_some_and(|p| children.contains(&p)));
        let threads: Vec<Id> = threads.map(|c| c.id).collect();
        children.into_iter().chain(threads).collect()
    }


    /// The level a channel without its own setting follows: its category's,
    /// else the server's.
    fn inherited_notify(&self, ch: Id) -> u8 {
        let c = self.store.channels.get(&ch);
        let category = c.and_then(|c| c.parent_id).and_then(|p| self.store.channel_notify.get(&p).copied());
        category.or_else(|| c.and_then(|c| c.guild_id).and_then(|g| self.store.notify_level.get(&g).copied())).unwrap_or(0)
    }

    /// Do what a channel menu row asked.
    fn channel_act(&mut self, ch: Id, act: ChannelAct) {
        let Some(c) = self.store.channels.get(&ch) else { return };
        let (guild, parent, kind) = (c.guild_id, c.parent_id, c.kind);
        let category = kind == channel_kind::GUILD_CATEGORY;
        match act {
            ChannelAct::Export => self.open_chat_export(ch),
            ChannelAct::Gallery => self.show_gallery(ch),
            ChannelAct::ClearLog => self.clear_message_log(ch),
            ChannelAct::Thread(action) => self.thread_action(ch, action),
            // A category: each of its channels and threads, one ack each like Discord.
            ChannelAct::MarkRead if category => {
                for c in self.category_channels(ch) {
                    self.mark_read_from_menu(c);
                }
            }
            ChannelAct::MarkRead => self.mark_read_from_menu(ch),
            ChannelAct::Invite => self.open_invite(ch, "Context Menu"),
            ChannelAct::CopyLink => {
                let g = guild.map_or_else(|| "@me".to_string(), |g| g.to_string());
                // (Copied without a toast, as on Discord; the same for IDs.)
                self.ctx.copy_text(format!("https://discord.com/channels/{g}/{ch}"));
            }
            ChannelAct::OpenChat => self.open_voice_chat(ch),
            ChannelAct::Mute(secs) => {
                // Discord folds a category as it mutes it.
                if category {
                    self.set_category_collapsed(ch, true);
                }
                self.mute_channel(ch, Some(secs));
            }
            ChannelAct::Unmute => self.mute_channel(ch, None),
            ChannelAct::Notify(n) => self.set_channel_notify(ch, n),
            ChannelAct::Sound => self.open_sound_dialog(super::notify_sounds::SoundFor::Channel(ch)),
            ChannelAct::Edit => self.open_channel_settings(ch),
            ChannelAct::Create(kind) => {
                if let Some(guild) = guild {
                    self.server_dialog = Some(crate::features::ServerDialog::CreateChannel { guild, parent, name: String::new(), kind, private: false, category: false, clone: None });
                }
            }
            ChannelAct::Delete => self.server_dialog = Some(crate::features::ServerDialog::DeleteChannel { channel: ch, category }),
            ChannelAct::CopyId => self.ctx.copy_text(ch.to_string()),
            ChannelAct::CopyRaw => {
                if self.rencord.enabled(rencord::plugins::view_raw::ID).is_some() {
                    if let Ok(json) = serde_json::to_string_pretty(c) { self.ctx.copy_text(json); }
                }
            }
            ChannelAct::Collapse => self.set_category_collapsed(ch, !self.collapsed.contains(&ch)),
            ChannelAct::CollapseAll => {
                if let Some(guild) = guild {
                    for cat in self.guild_categories(guild) {
                        self.set_category_collapsed(cat, true);
                    }
                }
            }
            ChannelAct::MoveFirst | ChannelAct::MoveLast => {
                let Some(guild) = guild else { return };
                let others: Vec<Id> = self.guild_categories(guild).into_iter().filter(|c| *c != ch).collect();
                let target = if act == ChannelAct::MoveFirst { others.first() } else { others.last() };
                if let Some(&target) = target {
                    self.move_channel(guild, ch, target, true, act == ChannelAct::MoveLast);
                }
            }
            ChannelAct::ChannelList(add) => self.set_in_channel_list(ch, add),
            ChannelAct::Favorite(parent) => self.add_to_favorites(&[ch], parent.map_or(discord::settings_proto::FavoriteTarget::Top, discord::settings_proto::FavoriteTarget::Category)),
            ChannelAct::GoToServer => self.go_to_server(ch),
            ChannelAct::FavoriteMoveTo(cat) => self.move_favorite_to(ch, cat),
            ChannelAct::FavoritePlace(first) => self.move_favorite_place(ch, first),
            ChannelAct::Nickname => self.open_favorite_nickname(ch),
            ChannelAct::Unfavorite => self.remove_from_favorites(ch),
            ChannelAct::Pin(pin) => self.pin_channel(ch, pin),
            ChannelAct::ToggleChatTab => {
                if self.has_chat_tab(ch) {
                    self.close_chat_tab(ch);
                } else {
                    self.add_chat_tab(ch);
                }
            }
            ChannelAct::CopyTopic => {
                if let Some(topic) = self.store.channels.get(&ch).and_then(|c| c.topic.clone()) {
                    self.ctx.copy_text(topic);
                }
            }
            ChannelAct::JoinQuiet => {
                self.soundboard.quiet_join = Some(ch);
                self.join_voice(ch);
                // (Not joined after all: screening, preview, the demo.)
                if self.voice.as_ref().is_none_or(|v| v.channel != ch) {
                    self.soundboard.quiet_join = None;
                }
            }
            ChannelAct::HideNames => {
                if !self.voice_names_hidden.remove(&ch) {
                    self.voice_names_hidden.insert(ch);
                }
                self.nav_dirty.set(Some(std::time::Instant::now()));
            }
            ChannelAct::HideThreads => self.fold_threads(ch),
            ChannelAct::Duplicate => {
                if let Some(guild) = guild {
                    let name = self.store.channels.get(&ch).map(crate::store::Store::channel_label).unwrap_or_default();
                    self.server_dialog = Some(crate::features::ServerDialog::CreateChannel { guild, parent, name, kind, private: false, category: false, clone: Some(ch) });
                }
            }
            ChannelAct::MoveTo(cat) => self.move_channel_to(ch, cat, false),
            ChannelAct::MovePlace(first) => self.move_channel_to(ch, parent, first),
        }
    }

    /// Put a channel first or last among its kind in `category` (None:
    /// uncategorized), like the menu's Move to…: PATCH /guilds/{id}/channels.
    fn move_channel_to(&mut self, ch: Id, category: Option<Id>, first: bool) {
        let Some(c) = self.store.channels.get(&ch).cloned() else { return };
        let Some(guild) = c.guild_id else { return };
        let moved = Channel { parent_id: category, ..c };
        let mut order: Vec<Id> = self.same_kind_siblings(&moved).into_iter().filter(|id| *id != ch).collect();
        if first {
            order.insert(0, ch);
        } else {
            order.push(ch);
        }
        self.apply_channel_order(guild, ch, category, &order);
    }

    /// "Pin Channel to Top" / "Unpin Channel": the FAVORITED flag on the
    /// channel's notification override (pinning also lists it while "Show
    /// All Channels" is off), here and on Discord.
    fn pin_channel(&mut self, ch: Id, pin: bool) {
        let Some(g) = self.store.channels.get(&ch).and_then(|c| c.guild_id) else { return };
        self.before_notify_change(g);
        let mut flags = self.store.channel_flags.get(&ch).copied().unwrap_or(0);
        if pin {
            flags |= crate::store::DM_PINNED | GuildNotify::CHANNEL_OPT_IN;
        } else {
            flags &= !crate::store::DM_PINNED;
        }
        self.store.channel_flags.insert(ch, flags);
        let patch = json!({ "channel_overrides": { ch.to_string(): { "flags": flags } } });
        self.save_guild_settings(g, patch);
    }

    /// "Add to / Remove from Channel List" while "Show All Channels" is off:
    /// the opt-in flag on the channel's override, here and on Discord.
    /// Removing also clears its pin (FAVORITED), like Discord's web client.
    fn set_in_channel_list(&mut self, ch: Id, add: bool) {
        let Some(g) = self.store.channels.get(&ch).and_then(|c| c.guild_id) else { return };
        self.before_notify_change(g);
        let mut flags = self.store.channel_flags.get(&ch).copied().unwrap_or(0);
        if add {
            flags |= GuildNotify::CHANNEL_OPT_IN;
        } else {
            flags &= !(GuildNotify::CHANNEL_OPT_IN | crate::store::DM_PINNED);
        }
        self.store.channel_flags.insert(ch, flags);
        let patch = json!({ "channel_overrides": { ch.to_string(): { "flags": flags } } });
        self.save_guild_settings(g, patch);
    }

    /// Mute a server channel, DM or group DM for `secs` seconds (-1: until
    /// unmuted), or unmute it (None), here and on Discord.
    pub fn mute_channel(&mut self, ch: Id, secs: Option<i64>) {
        let Some(c) = self.store.channels.get(&ch) else { return };
        if channel_kind::is_thread(c.kind) {
            // A thread's mute is your membership's (Discord web's
            // THREAD_MEMBER_SETTINGS), not the server's settings.
            let body = match secs {
                None => {
                    self.store.thread_mutes.remove(&ch);
                    json!({ "muted": false })
                }
                Some(secs) => {
                    let end = (secs > 0).then(|| (chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                    self.store.thread_mutes.insert(ch, end.clone());
                    json!({ "muted": true, "mute_config": { "selected_time_window": secs, "end_time": end } })
                }
            };
            self.save_thread_settings(ch, body);
            return;
        }
        let guild = c.guild_id;
        if let Some(g) = guild {
            self.before_notify_change(g);
        }
        let over = match secs {
            None => {
                self.store.muted_channels.remove(&ch);
                self.store.channel_mute_until.remove(&ch);
                json!({ "muted": false })
            }
            Some(secs) => {
                self.store.muted_channels.insert(ch);
                let end = (secs > 0).then(|| (chrono::Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                match &end {
                    Some(e) => self.store.channel_mute_until.insert(ch, e.clone()),
                    None => self.store.channel_mute_until.remove(&ch),
                };
                json!({ "muted": true, "mute_config": { "selected_time_window": secs, "end_time": end } })
            }
        };
        let patch = json!({ "channel_overrides": { ch.to_string(): over } });
        match guild {
            Some(g) => self.save_guild_settings(g, patch),
            // A DM or group DM: Discord saves it in the settings without a
            // server, as the DM menu's Pin does.
            None => self.api("dm-mute", reqwest::Method::PATCH, "/users/@me/guilds/@me/settings", Some(patch)),
        }
    }

    /// A server channel's notification level (3: back to the category's or
    /// server's), here and on Discord.
    pub fn set_channel_notify(&mut self, ch: Id, n: u8) {
        if self.is_thread(ch) {
            // Your membership's flags: 2 all, 4 @mentions, 8 nothing.
            let Some(flag) = [2u64, 4, 8].get(n as usize).copied() else { return };
            let kept = self.store.thread_flags.get(&ch).copied().unwrap_or(0) & !(2 | 4 | 8);
            self.store.thread_flags.insert(ch, kept | flag);
            self.save_thread_settings(ch, json!({ "flags": flag }));
            return;
        }
        let Some(g) = self.store.channels.get(&ch).and_then(|c| c.guild_id) else { return };
        self.before_notify_change(g);
        if n == 3 {
            self.store.channel_notify.remove(&ch);
        } else {
            self.store.channel_notify.insert(ch, n);
        }
        let patch = json!({ "channel_overrides": { ch.to_string(): { "message_notifications": n } } });
        self.save_guild_settings(g, patch);
    }
}
