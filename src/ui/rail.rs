//! Rail des serveurs : colonne de pastilles, ou liste avec les noms ;
//! dossiers de serveurs (repliés avec leurs mini-icônes, ou dépliés), ordre
//! réglable par glisser-déposer (`rail_dnd.rs`), bouton « Ajouter un serveur ».

use super::{
    guild_create::{color_of, folder_key, FolderEdit, Page},
    rail_dnd::{Dragged, Spot},
    settings::NotifTarget,
    util::{initials, paint_avatar, paint_image, paint_initials},
    App,
};
use crate::i18n::table::guilds::t as gx;
use crate::i18n::t;
use crate::state::guild_folders::{Edit, Item};
use crate::state::model::ImageRef;
use crate::theme::{icons, icons::Icon, RailStyle};
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Rect, RichText, Stroke, Vec2};

/// Choix d'un menu du clic droit, appliqué après la liste.
enum Pick {
    MarkRead(Vec<u64>),
    /// « Tout marquer comme lu » : tous les serveurs et les conversations.
    MarkAll,
    Invite(u64),
    Invites(u64),
    Leave(u64),
    FolderSettings(FolderEdit),
    Ungroup(usize),
    /// Fenêtre « Paramètres du serveur » (phase 3).
    GuildSettings(u64),
    /// Fenêtre « Règles et vérification » (lot ND).
    Rules(u64),
    /// Fenêtre « Paramètres de confidentialité » du serveur.
    Privacy(u64),
}

/// Menu du clic droit à ouvrir après la liste.
enum Menu {
    Dm(egui::Response),
    /// MP non lu du rail : le même menu que sa ligne dans la colonne des salons.
    DmChat(u64, egui::Response),
    Guild(u64, egui::Response),
    Folder { entry: usize, guilds: Vec<u64>, name: Option<String>, color: Option<u64>, resp: egui::Response },
}

/// Ce que montre une pastille du rail.
#[derive(Clone, Copy)]
enum Tile<'a> {
    /// Messages privés : une bulle (son libellé sert au rail en liste).
    Home(&'a str),
    /// Serveur : initiales, et icône dessinée par-dessus dès qu'elle est prête.
    Guild(&'a str, Option<ImageRef>),
}

/// Durée du déroulement d'un dossier (ouverture et fermeture), hors préréglages calqués (`Tokens::rail_secs`).
const FOLD_SECS: f32 = 0.18;

/// Part de la couleur choisie par l'utilisateur dans le fond sombre d'un dossier
/// déplié : très atténuée, elle reste reconnaissable sans écraser les icônes.
/// Un dossier replié en prend davantage (`Tokens::folder_tint`).
const FOLDER_TINT: f32 = 0.22;
/// Pastilles gardées prêtes au-dessus et au-dessous de la vue du rail (en hauteurs
/// de pastille) : leur icône est déjà chargée quand le défilement les amène.
const RAIL_MARGIN: f32 = 4.0;

impl App {
    pub(super) fn guild_rail(&mut self, ui: &mut egui::Ui) {
        let list = self.theme.layout.rail_style == RailStyle::List;
        self.servers.cache.refresh(&self.store.account.snapshot().folders, &self.store.guilds);
        // Amis en vocal par serveur (pastilles et infobulles), refaits quand quelque chose change.
        self.servers.voice.refresh(&self.store, self.theme.calque());
        // Le bas du rail reste libre : la carte du panneau utilisateur y passe (`channels.rs`).
        let foot = if self.mobile_active() { 0.0 } else { (self.place.foot - self.theme.spacing.rail_y).max(0.0) };
        let room = (ui.available_height() - foot).max(0.0);
        // Barres « mentions » et « non-lus » : où sont les entrées cachées, et l'entrée visée par un clic.
        let jump = super::jump_bar::rail_id();
        let target = super::jump_bar::begin(ui.ctx(), jump);
        let rail = egui::ScrollArea::vertical().max_height(room).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            super::jump_bar::follow(ui, target);
            let body = |ui: &mut egui::Ui| {
                // Pastilles : même écart entre toutes les entrées (8 dans le client) ; les espaces que le
                // rail ajoutait en plus d'un écart de `item_y` en tiennent compte.
                let step = self.theme.rail_step();
                let more = step - self.theme.spacing.item_y;
                if !list {
                    ui.spacing_mut().item_spacing.y = step;
                }
                // Les MP non lus ont leur avatar en haut du rail : l'accueil ne garde sa marque
                // (sans rouge) que pour un non-lu qui n'y est pas (sans compte, ou au-delà de 20).
                let animate = ui.ctx().input(|i| i.focused) && super::motion::level(ui.ctx()) != super::motion::Level::None;
                let mut dms = std::mem::take(&mut self.servers.dms);
                dms.refresh(&self.store, self.lang, animate, |c| self.dm_title(c));
                let dm_unread = dms.unlisted_unread;
                self.servers.dms = dms;
                let s = &self.store;
                let lang = self.lang;
                let dm_pill = self.rail_item(ui, Tile::Home(t::DM_PILL.get(lang)), t::DIRECT_MESSAGES.get(lang), s.guild.is_none(), dm_unread, false);
                dm_pill.widget_info(|| super::a11y::row_info(lang, t::DIRECT_MESSAGES.get(lang), super::a11y::RowState { unread: dm_unread, ..Default::default() }, s.guild.is_none()));
                // Menus du clic droit, ouverts après la liste : « Marquer le serveur
                // comme lu » (lot S3 + T9), actions du serveur (lot A1), puis
                // notifications (lot C1).
                let mut menus = vec![Menu::Dm(dm_pill.clone())];
                if dm_pill.clicked() {
                    self.store.select_dms();
                }
                let dm_open = self.dm_entries(ui, &mut menus);
                self.rail_divider(ui);
                let mut clicked = None;
                let mut toggled = None;
                let mut drag = None;
                let mut hits: Vec<(Rect, Spot)> = Vec::new();
                let items = std::mem::take(&mut self.servers.cache.items);
                for item in &items {
                    match item {
                        Item::Guild { guild, entry } => {
                            let Some((resp, shown)) = self.guild_entry(ui, *guild, None, true) else { continue };
                            hits.push((resp.rect, Spot::Top { entry: *entry, guild: Some(*guild), open: false }));
                            if resp.drag_started() {
                                drag = Some(Dragged::Guild(*guild));
                            }
                            if resp.clicked() {
                                clicked = Some(*guild);
                            }
                            if shown {
                                menus.push(Menu::Guild(*guild, resp));
                            }
                        }
                        Item::Folder { entry, id, name, color, guilds } => {
                            let key = folder_key(*id, guilds);
                            let open = self.servers.open_folders.contains(&key);
                            let tint = color.map(color_of);
                            let shade = tint.unwrap_or(self.theme.colors.accent);
                            let ids: Vec<u64> = guilds.iter().map(|g| g.0).collect();
                            // Ouverture et fermeture : les serveurs se déroulent vers le bas en
                            // glissant, puis se replient. L'animation s'arrête seule (rien n'est
                            // redessiné au repos) et le réglage « réduire les animations » la coupe.
                            let k = super::motion::toward(ui.ctx(), egui::Id::unique(("dossier-du-rail", key)), open, self.theme.rail_secs(FOLD_SECS));
                            let shown = k > 0.0;
                            // Fond du dossier déplié, posé sous ses serveurs une fois leur place connue.
                            let bg = shown.then(|| ui.painter().add(egui::Shape::Noop));
                            let resp = self.folder_entry(ui, name.as_deref(), shade, self.folder_fill(tint, true), &ids, shown);
                            hits.push((resp.rect, Spot::Top { entry: *entry, guild: None, open }));
                            if resp.drag_started() {
                                drag = Some(Dragged::Folder(*entry));
                            }
                            if resp.clicked() {
                                toggled = Some(key);
                            }
                            let mut area = resp.rect;
                            menus.push(Menu::Folder { entry: *entry, guilds: ids, name: name.clone(), color: *color, resp });
                            if !shown {
                                continue;
                            }
                            // Hauteur des serveurs dépliés : connue d'avance (lignes de hauteur fixe).
                            let gap = ui.spacing().item_spacing.y;
                            let n = guilds.iter().filter(|(g, _)| self.store.guilds.iter().any(|x| x.id == *g)).count() as f32;
                            let full = (n * (self.folder_slot() + gap) - gap).max(0.0);
                            // L'écart sous le dossier grandit avec le reste : pas de saut au départ ni à l'arrivée.
                            ui.add_space(-gap * (1.0 - k));
                            let (region, _) = ui.allocate_exact_size(egui::vec2(if list { ui.available_width() } else { self.theme.layout.rail_button }, full * k), egui::Sense::hover());
                            // Les serveurs glissent depuis le dessous du dossier : la liste entière
                            // est calée sur le bas de la zone visible, qui la découpe.
                            let whole = Rect::from_min_size(egui::pos2(region.left(), region.bottom() - full), egui::vec2(region.width(), full));
                            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(whole).layout(*ui.layout()));
                            inner.set_clip_rect(Rect::from_min_max(egui::pos2(ui.clip_rect().left(), region.top()), egui::pos2(ui.clip_rect().right(), region.bottom())).intersect(ui.clip_rect()));
                            for (g, at) in guilds {
                                let Some((resp, drawn)) = self.guild_entry(&mut inner, *g, Some(key), k >= 1.0) else { continue };
                                // En mouvement, rien ne se dépose ni ne s'ouvre sur une ligne à moitié sortie.
                                if k < 1.0 {
                                    continue;
                                }
                                hits.push((resp.rect, Spot::Inside { entry: *entry, at: *at, guild: *g }));
                                if resp.drag_started() {
                                    drag = Some(Dragged::Guild(*g));
                                }
                                if resp.clicked() {
                                    clicked = Some(*g);
                                }
                                if drawn {
                                    menus.push(Menu::Guild(*g, resp));
                                }
                            }
                            area = area.union(region);
                            if let Some(idx) = bg {
                                // Capsule gris neutre à fine bordure, comme dans le client.
                                let t = &self.theme;
                                let fill = self.folder_fill(tint, false);
                                let capsule = area.expand2(egui::vec2(0.0, (t.spacing.rail_gap * 0.25).round()));
                                ui.painter().set(idx, egui::epaint::RectShape::new(capsule, t.folder_radius(), fill, t.folder_stroke(), egui::StrokeKind::Inside));
                            }
                        }
                    }
                }
                self.servers.cache.items = items;
                ui.add_space((self.theme.spacing.rail_gap - if list { 0.0 } else { more }).max(0.0));
                self.add_server_button(ui);
                ui.add_space((self.theme.spacing.rail_gap - if list { 0.0 } else { more }).max(0.0));
                self.discover_button(ui);

                if let Some(d) = drag {
                    self.servers.dnd.start(d);
                }
                let entries = self.servers.cache.entries;
                let theme = self.theme.clone();
                if let Some(edit) = self.servers.dnd.finish(ui, &theme, &hits, entries) {
                    self.write_folders(edit);
                }

                let mut pick = None;
                // Événements, accueil, paramètres du serveur (lot A7).
                let mut admin = None;
                let mut dm_pick = None;
                for m in menus {
                    match m {
                        Menu::Dm(resp) => {
                            crate::ui::menu::lazy_context_menu(&resp, |ui| {
                                if self.mark_all_entry(ui) {
                                    pick = Some(Pick::MarkAll);
                                }
                                crate::ui::menu::separator(ui, &self.theme);
                                self.notif_menu(ui, NotifTarget::Guild(None));
                            });
                        }
                        Menu::DmChat(c, resp) => {
                            crate::ui::menu::lazy_context_menu(&resp, |ui| {
                                if let Some(m) = self.dm_context_menu(ui, c) {
                                    dm_pick = Some(m);
                                }
                            });
                        }
                        Menu::Guild(id, resp) => {
                            crate::ui::menu::lazy_context_menu(&resp, |ui| {
                                if self.guild_menu(ui) {
                                    pick = Some(Pick::MarkRead(vec![id]));
                                }
                                if self.mark_all_entry(ui) {
                                    pick = Some(Pick::MarkAll);
                                }
                                crate::ui::menu::separator(ui, &self.theme);
                                if let Some(p) = self.server_menu(ui, id) {
                                    pick = Some(p);
                                }
                                if let Some(p) = self.admin_menu(ui, id) {
                                    admin = Some((id, p));
                                }
                                self.notif_menu(ui, NotifTarget::Guild(Some(id)));
                            });
                        }
                        Menu::Folder { entry, guilds, name, color, resp } => {
                            crate::ui::menu::lazy_context_menu(&resp, |ui| {
                                let lang = self.lang;
                                if crate::ui::menu::item(ui, &self.theme, gx::MARK_FOLDER_READ.get(lang), Some(crate::theme::icons::Icon::Check), false).clicked() {
                                    pick = Some(Pick::MarkRead(guilds.clone()));
                                    ui.close();
                                }
                                if self.mark_all_entry(ui) {
                                    pick = Some(Pick::MarkAll);
                                }
                                crate::ui::menu::separator(ui, &self.theme);
                                if crate::ui::menu::item(ui, &self.theme, gx::FOLDER_SETTINGS.get(lang), Some(crate::theme::icons::Icon::Gear), false).clicked() {
                                    pick = Some(Pick::FolderSettings(FolderEdit { entry, name: name.clone().unwrap_or_default(), color }));
                                    ui.close();
                                }
                                if crate::ui::menu::item(ui, &self.theme, gx::FOLDER_UNGROUP.get(lang), Some(crate::theme::icons::Icon::Folder), false).clicked() {
                                    pick = Some(Pick::Ungroup(entry));
                                    ui.close();
                                }
                            });
                        }
                    }
                }
                match pick {
                    Some(Pick::MarkRead(ids)) => self.store.mark_guilds_read(&ids),
            Some(Pick::MarkAll) => self.store.mark_all_read(),
                    Some(Pick::Invite(id)) => self.open_invite(id),
                    Some(Pick::Invites(id)) => self.open_invites(id),
                    Some(Pick::Leave(id)) => self.servers.leave = Some(id),
                    Some(Pick::FolderSettings(fe)) => self.servers.folder_edit = Some(fe),
                    Some(Pick::Ungroup(entry)) => self.write_folders(Edit::Ungroup { entry }),
                    Some(Pick::GuildSettings(id)) => self.open_guild_settings(id, None),
                    Some(Pick::Rules(id)) => self.show_verification(id),
                    Some(Pick::Privacy(id)) => self.open_server_privacy(id),
                    None => {}
                }
                if let Some((id, p)) = admin {
                    self.apply_events_pick(id, p);
                }
                if let Some(m) = dm_pick {
                    self.apply_dm_menu(m);
                }
                // Clic sur un MP du rail : ouvert, ou mis dans un onglet (clic molette, Ctrl+clic) comme sa ligne.
                if let Some((c, tab)) = dm_open {
                    let place = crate::state::nav::Place { guild: None, channel: Some(c) };
                    if tab {
                        self.tab_open(place);
                    } else {
                        self.go(place);
                    }
                }
                if let Some(key) = toggled
                    && !self.servers.open_folders.remove(&key)
                {
                    self.servers.open_folders.insert(key);
                }
                if let Some(id) = clicked
                    && self.store.select_guild(id)
                {
                    self.scroll_to_bottom = true;
                }
            };
            if list {
                ui.with_layout(Layout::top_down_justified(Align::Min), body);
            } else {
                ui.vertical_centered(body);
            }
        });
        super::jump_bar::show(ui, jump, rail.inner_rect, &self.theme, self.lang, true);
    }

    /// MP non lus, entre le bouton d'accueil et le filet : l'avatar de chacun (rond, 40),
    /// avec la marque de gauche, la pastille du nombre de messages et son infobulle.
    /// Rend le MP à ouvrir au clic, et `true` s'il va dans un onglet (clic molette, Ctrl+clic).
    /// La liste vient du cache `RailDms` (refait seulement quand les non-lus changent) ;
    /// une entrée qui apparaît ou part grandit ou rétrécit en fondu, puis le rail se repose.
    fn dm_entries(&mut self, ui: &mut egui::Ui, menus: &mut Vec<Menu>) -> Option<(u64, bool)> {
        use super::rail_dms::{Intro, SCALE0, SECS};
        let mut cache = std::mem::take(&mut self.servers.dms);
        let (mut opened, mut gone) = (None, Vec::new());
        let ctx = ui.ctx().clone();
        let list = self.theme.layout.rail_style == RailStyle::List;
        for e in &mut cache.entries {
            let id = egui::Id::unique(("rail-dm", e.channel));
            // Neuve : elle part de rien (animée), ou arrive d'un coup (premier affichage, sans focus).
            match std::mem::take(&mut e.intro) {
                Intro::Grow => {
                    super::motion::toward(&ctx, id, false, SECS);
                }
                Intro::Snap => {
                    super::motion::toward(&ctx, id, true, 0.001);
                }
                Intro::Done => {}
            }
            let k = super::motion::toward(&ctx, id, !e.leaving, SECS);
            if k <= 0.0 {
                if e.leaving {
                    gone.push(e.channel);
                }
                continue;
            }
            let t = &self.theme;
            let (side, row_h) = (t.layout.rail_button, t.layout.rail_list_row);
            let (open_here, leaving) = (self.store.guild.is_none() && self.store.channel == Some(e.channel), e.leaving);
            // Même écart qu'entre deux serveurs, qui grandit avec l'entrée : pas de saut.
            ui.add_space(-ui.spacing().item_spacing.y * (1.0 - k));
            let (slot, _) = ui.allocate_exact_size(egui::vec2(if list { ui.available_width() } else { side }, if list { row_h } else { side } * k), egui::Sense::hover());
            // Sortante : ni cliquable ni annoncée.
            let sense = if leaving { egui::Sense::hover() } else { egui::Sense::click() };
            let resp = ui.interact(slot, id, sense);
            let hot = !leaving && (resp.hovered() || resp.has_focus());
            let span = super::motion::Span::begin(ui);
            let tile = Rect::from_center_size(slot.center(), if list { egui::vec2(slot.width(), row_h) } else { Vec2::splat(side) });
            if list {
                self.dm_row(ui, tile, e, open_here, hot);
            } else {
                // Enfoncée, l'entrée descend d'un point (client) ; la marque, elle, ne bouge pas.
                let face = if t.calque() && !leaving && resp.is_pointer_button_down_on() { tile.translate(egui::vec2(0.0, 1.0)) } else { tile };
                paint_avatar(ui, &self.images, t, face, &e.avatar, &e.title);
                // Posée sur le rail : son anneau est de la couleur du fond peint derrière elle.
                self.mention_badge_for(ui, face, e.count, id, self.mica_fill(t.colors.bg0));
                if e.call {
                    self.rail_call_badge(ui, face);
                }
            }
            let full = super::motion::level(&ctx) == super::motion::Level::Full;
            let scale = if full && k < 1.0 { super::motion::scale_about(slot.center(), SCALE0 + (1.0 - SCALE0) * k) } else { egui::emath::TSTransform::IDENTITY };
            span.end(ui, k, scale);
            if leaving {
                continue;
            }
            // Pas de marque pendant l'apparition (client) ; le MP d'un appel sans non-lu n'en a pas.
            if !list && k >= 1.0 {
                self.rail_mark(ui, id, tile, open_here, hot, e.count > 0);
            }
            super::keys::focus_ring(ui, &self.theme, &resp);
            self.rail_tip(&resp, &e.title, None);
            let (lang, title, count) = (self.lang, &e.title, e.count);
            let call = e.call;
            resp.widget_info(|| {
                let mut label = if count == 0 { title.clone() } else { super::a11y::dm_rail_label(lang, title, count) };
                if call {
                    // Après la virgule, le texte de l'infobulle prend une minuscule : « Alice, appel en cours ».
                    let mut chars = crate::i18n::table::calls::t::IN_CALL.get(lang).chars();
                    let in_call: String = chars.next().into_iter().flat_map(char::to_lowercase).chain(chars).collect();
                    label = format!("{label}, {in_call}");
                }
                egui::WidgetInfo::selected(egui::Role::Button, true, open_here, label)
            });
            if resp.clicked() {
                opened = Some((e.channel, self.tab_gesture(ui)));
            } else if resp.middle_clicked() {
                opened = Some((e.channel, true));
            }
            menus.push(Menu::DmChat(e.channel, resp));
        }
        cache.forget(&gone);
        self.servers.dms = cache;
        opened
    }

    /// Ligne d'un MP non lu du rail en liste : avatar rond, nom, nombre de messages en fin de ligne.
    fn dm_row(&self, ui: &mut egui::Ui, rect: Rect, e: &super::rail_dms::Entry, open: bool, hot: bool) {
        let t = &self.theme;
        let fill = if open {
            t.colors.accent
        } else if hot {
            t.colors.row_hover
        } else {
            t.colors.bg0
        };
        ui.painter().rect_filled(rect, t.r_rail(true), fill);
        crate::sonde!(ui, "rail.mp", rect, survol = hot, choisi = open, non_lu = e.count > 0);
        let geo = t.rail_row();
        let badge = Rect::from_min_size(rect.left_top() + Vec2::splat(geo.pad), Vec2::splat(geo.badge));
        paint_avatar(ui, &self.images, t, badge, &e.avatar, &e.title);
        let left = badge.right() + geo.pad;
        // Le nombre de messages garde sa place : le nom se coupe avant.
        let reserve = if e.count > 0 { t.typography.small * 3.0 } else { 0.0 };
        let text_rect = Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2((rect.right() - geo.pad - reserve).max(left), rect.bottom()));
        let mut font = egui::TextStyle::Body.resolve(ui.style());
        font.family = crate::ui::fonts::demi();
        let ink = if open { t.colors.on_accent } else { t.colors.text_strong };
        let row = egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(row, |ui| super::emoji::label_job(ui, egui::text::LayoutJob::simple_singleline(e.title.clone(), font, ink), true));
        let (right, mid) = (rect.right() - geo.pad, rect.center().y);
        self.mention_pill(ui, e.count, egui::Id::unique(("rail-dm", e.channel)), fill, |w, h| Rect::from_min_size(egui::pos2(right - w, mid - h / 2.0), egui::vec2(w, h)));
    }

    /// Menu du serveur ouvert, sous l'en-tête de la colonne des salons.
    pub(super) fn guild_header_menu(&mut self, head: &egui::Response, id: u64) {
        let mut pick = None;
        let mut more = None;
        let fixed = self.theme.menu_fixed_width();
        egui::Popup::menu(head).id(super::chat_head::guild_menu_id()).show(|ui| {
            // Largeur du client : la boîte entière, marges et contour compris. Un minimum : une ligne
            // dont le texte est plus long (certains libellés français) garde la sienne, que les autres suivent.
            if let Some(w) = fixed {
                let f = ui.stack().frame();
                ui.set_min_width((w - f32::from(f.inner_margin.left) - f32::from(f.inner_margin.right) - 2.0 * f.stroke.width).max(0.0));
            }
            pick = self.server_menu(ui, id);
            // Créer un salon, une catégorie, un événement, profil de serveur (lot FF2, F15).
            more = self.server_menu_more(ui, id);
            // « Masquer les salons muets » (phase 10, lot S : `channels.rs`).
            self.hide_muted_entry(ui, id);
            if self.guild_menu(ui) {
                pick = Some(Pick::MarkRead(vec![id]));
            }
        });
        if let Some(m) = more {
            self.apply_server_more(id, m);
        }
        match pick {
            Some(Pick::MarkRead(ids)) => self.store.mark_guilds_read(&ids),
            Some(Pick::MarkAll) => self.store.mark_all_read(),
            Some(Pick::Invite(id)) => self.open_invite(id),
            Some(Pick::Invites(id)) => self.open_invites(id),
            Some(Pick::Leave(id)) => self.servers.leave = Some(id),
            Some(Pick::GuildSettings(id)) => self.open_guild_settings(id, None),
            Some(Pick::Rules(id)) => self.show_verification(id),
            Some(Pick::Privacy(id)) => self.open_server_privacy(id),
            _ => {}
        }
    }

    /// Entrées du menu d'un serveur ajoutées par le lot A1 (inviter,
    /// invitations, quitter), chacune seulement si elle est possible.
    fn server_menu(&self, ui: &mut egui::Ui, id: u64) -> Option<Pick> {
        let lang = self.lang;
        let mut pick = None;
        if !self.store.invite_channels(id).is_empty() && crate::ui::menu::item(ui, &self.theme, gx::INVITE_PEOPLE.get(lang), Some(crate::theme::icons::Icon::FriendAdd), false).clicked() {
            pick = Some(Pick::Invite(id));
        }
        if self.store.can_open_guild_settings(id) && crate::ui::menu::item(ui, &self.theme, crate::i18n::table::admin::t::MENU.get(lang), Some(crate::theme::icons::Icon::Gear), false).clicked() {
            pick = Some(Pick::GuildSettings(id));
        }
        // Confidentialité propre au serveur : toujours proposée, juste après ses paramètres.
        if crate::ui::menu::item(ui, &self.theme, crate::i18n::table::lotn::t::GUILD_PRIVACY.get(lang), Some(crate::theme::icons::Icon::ShieldLock), false).clicked() {
            pick = Some(Pick::Privacy(id));
        }
        if self.store.can_manage_guild(id) && crate::ui::menu::item(ui, &self.theme, gx::MANAGE_INVITES.get(lang), Some(crate::theme::icons::Icon::Link), false).clicked() {
            pick = Some(Pick::Invites(id));
        }
        // Signaler le serveur (lot L47) : page du serveur dans Discord, dans le navigateur ; pas le sien.
        if !self.store.owns_guild(id) && crate::ui::menu::item(ui, &self.theme, crate::i18n::table::messages::t::REPORT_SERVER.get(lang), Some(crate::theme::icons::Icon::Flag), false).clicked() {
            super::links::open_in_browser(ui.ctx(), &super::links::guild_report_url(id));
        }
        if !self.store.owns_guild(id) && crate::ui::menu::item(ui, &self.theme, gx::LEAVE_SERVER.get(lang), Some(crate::theme::icons::Icon::Logout), true).clicked() {
            pick = Some(Pick::Leave(id));
        }
        crate::ui::menu::separator(ui, &self.theme);
        // Règles et vérification des membres (lot ND), lues au clic.
        if self.verification_entry(ui) {
            pick = Some(Pick::Rules(id));
        }
        if pick.is_some() {
            ui.close();
        }
        pick
    }

    /// Un serveur du rail (dans le dossier `folder` déplié, s'il y en a un) ;
    /// on peut le saisir pour le déplacer.
    ///
    /// Renvoie aussi `false` pour une pastille loin de la vue (lot C10) : elle
    /// garde sa place, son identifiant et son nom (clavier, lecteurs d'écran,
    /// glisser-déposer), mais rien n'est calculé ni dessiné pour elle (non-lus,
    /// icône, marque, infobulle, menu) : avec cent serveurs, le rail coûtait
    /// autant que toute la liste des messages à chaque image.
    fn guild_entry(&self, ui: &mut egui::Ui, id: u64, folder: Option<u64>, scan: bool) -> Option<(egui::Response, bool)> {
        let g = self.store.guilds.iter().find(|g| g.id == id)?;
        let name = super::words::guild_name(self.lang, &g.name);
        let selected = self.store.guild == Some(g.id);
        let pills = self.theme.layout.rail_style == RailStyle::Pills;
        // Pastilles : la place d'abord, pour savoir si elle est près de la vue. Dans un
        // dossier déplié, les icônes sont un peu plus petites et se suivent de plus près.
        let side = self.theme.layout.rail_button;
        let slot = pills.then(|| ui.allocate_exact_size(egui::vec2(side, if folder.is_some() { self.folder_slot() } else { side }), egui::Sense::click()));
        // Hors de la vue (marge exclue) : retenue pour la barre « mentions » ou « non-lus » de son côté.
        // `scan` faux : dossier en mouvement, sa zone découpée ne dit rien de la vue.
        if scan
            && let Some((rect, _)) = &slot
            && let Some(side) = super::jump_bar::side(ui.clip_rect(), *rect)
        {
            let (unread, ping) = self.store.guild_has_unread(g);
            super::jump_bar::note(ui, super::jump_bar::rail_id(), side, *rect, unread, ping);
        }
        if let Some((rect, resp)) = &slot
            && !ui.is_rect_visible(rect.expand2(egui::vec2(0.0, RAIL_MARGIN * rect.height())))
            && !resp.has_focus()
            && !resp.context_menu_opened()
        {
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            return Some((resp.interact(egui::Sense::drag()), false));
        }
        let (unread, ping) = self.store.guild_has_unread(g);
        // Serveur sans icône : son acronyme, comme dans le client (rail en liste : ses initiales, la pastille y est petite).
        let label = if pills { super::util::guild_acronym(name) } else { initials(name) };
        let tile = Tile::Guild(&label, g.icon);
        let mut icon = None;
        let resp = match (slot, folder) {
            (Some((rect, resp)), _) => {
                let square = Rect::from_center_size(rect.center(), Vec2::splat(rect.height().min(rect.width())));
                icon = Some(square);
                let r = self.rail_button_in(ui, square, resp, tile, selected, unread, ping);
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                r
            }
            (None, Some(key)) => ui.indent(("dossier", key, id), |ui| self.rail_item(ui, tile, name, selected, unread, ping)).inner,
            (None, None) => self.rail_item(ui, tile, name, selected, unread, ping),
        };
        // Ce que la pastille ne fait que dessiner (trait des non-lus, pastille des
        // mentions, serveur ouvert), dit aux lecteurs d'écran avec son nom.
        let said = super::a11y::RowState { unread, mentions: if ping { self.store.guild_mentions(g.id) } else { 0 }, muted: false };
        resp.widget_info(|| super::a11y::row_info(self.lang, name, said, selected));
        if let Some(square) = icon {
            // Amis en vocal sur ce serveur : pastille en haut à droite, détail dans l'infobulle.
            let live = self.servers.voice.get(g.id);
            if let Some(live) = live {
                self.rail_live_badge(ui, square, live);
            }
            self.mention_badge(ui, square, self.store.guild_mentions(g.id));
            self.rail_tip(&resp, name, live);
        }
        Some((resp.interact(egui::Sense::drag()), true))
    }

    /// Hauteur de la place d'un serveur dans un dossier déplié.
    fn folder_slot(&self) -> f32 {
        let t = &self.theme;
        match t.layout.rail_style {
            RailStyle::Pills => (t.layout.rail_button * t.folder_tile()).round(),
            RailStyle::List => t.layout.rail_list_row,
        }
    }

    /// Un dossier : replié (mini-icônes de ses serveurs) ou déplié (icône de
    /// dossier), à la couleur du dossier ; pastilles cumulées de ses serveurs.
    fn folder_entry(&self, ui: &mut egui::Ui, name: Option<&str>, shade: Color32, fill: Color32, guilds: &[u64], open: bool) -> egui::Response {
        let s = &self.store;
        let (mut unread, mut ping, mut mentions) = (false, false, 0u32);
        for g in s.guilds.iter().filter(|g| guilds.contains(&g.id)) {
            let (u, p) = s.guild_has_unread(g);
            unread |= u;
            ping |= p;
            mentions += s.guild_mentions(g.id);
        }
        let holds_open = s.guild.is_some_and(|g| guilds.contains(&g));
        let lang = self.lang;
        let title = name.map(str::to_string).unwrap_or_else(|| {
            let names: Vec<&str> = s.guilds.iter().filter(|g| guilds.contains(&g.id)).map(|g| super::words::guild_name(lang, &g.name)).collect();
            names.join(", ")
        });
        let t = &self.theme;
        let resp = match t.layout.rail_style {
            RailStyle::Pills => {
                // Case du dossier : 48 dans une capsule de 48 dans le client, la pastille ailleurs.
                let side = t.folder_side(t.layout.rail_button);
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::click_and_drag());
                if !open && let Some(from) = super::jump_bar::side(ui.clip_rect(), rect) {
                    super::jump_bar::note(ui, super::jump_bar::rail_id(), from, rect, unread, ping);
                }
                let hot = resp.hovered() || resp.has_focus();
                crate::sonde!(ui, "rail.dossier", rect, survol = hot, ouvert = open, non_lu = unread);
                let r = t.folder_radius();
                if open {
                    // Déplié : l'icône de dossier seule, en tête de la capsule (son fond est celui de la capsule).
                    if hot {
                        ui.painter().rect_filled(rect, r, t.colors.text_strong.gamma_multiply(0.06));
                    }
                    icons::paint(Icon::Folder, ui.painter(), rect.shrink(side * 0.27), shade);
                } else {
                    // Replié : tuile arrondie à fine bordure, quatre mini-icônes.
                    let fill = if hot { super::motion::mix(fill, t.colors.selected, 0.5) } else { fill };
                    ui.painter().rect(rect, r, fill, t.folder_stroke(), egui::StrokeKind::Inside);
                    self.mini_icons(ui, rect, guilds);
                }
                // La marque garde la hauteur d'une pastille : 8, 20 et 40, quelle que soit la case.
                let mark_tile = Rect::from_center_size(rect.center(), Vec2::splat(t.layout.rail_button));
                self.rail_mark(ui, resp.id, mark_tile, holds_open && !open, hot, unread && !open);
                if !open {
                    if ping && mentions == 0 {
                        self.ping_dot(ui, rect);
                    }
                    self.mention_badge(ui, rect, mentions);
                }
                self.rail_tip(&resp, &title, None);
                resp
            }
            RailStyle::List => {
                let h = t.layout.rail_list_row;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click_and_drag());
                let fill = if resp.hovered() { t.colors.row_hover } else { t.colors.bg0 };
                ui.painter().rect(rect, t.r_rail(true), fill, self.ring(false, unread && !open, ping), egui::StrokeKind::Inside);
                let geo = t.rail_row();
                let badge = Rect::from_min_size(rect.left_top() + Vec2::splat(geo.pad), Vec2::splat(geo.badge));
                icons::paint(Icon::Folder, ui.painter(), badge.shrink(geo.badge * 0.15), shade);
                let left = badge.right() + geo.pad;
                let text_rect = Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2((rect.right() - geo.pad).max(left), rect.bottom()));
                let color = if unread { t.colors.text_strong } else { t.colors.muted };
                let mut text = RichText::new(&title).color(color);
                if unread {
                    text = text.family(crate::ui::fonts::demi()).strong();
                }
                let row = egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center));
                ui.scope_builder(row, |ui| ui.add(egui::Label::new(text).truncate().selectable(false)));
                if !open {
                    self.mention_badge(ui, badge, mentions);
                }
                resp
            }
        };
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, super::a11y::row_label(lang, &title, super::a11y::RowState { unread, mentions, muted: false })));
        super::keys::focus_ring(ui, t, &resp);
        resp
    }

    /// Fond d'un dossier (replié, ou derrière ses serveurs dépliés) : gris
    /// neutre et sombre, comme dans le client (la clarté des pastilles, sans
    /// leur teinte) ; `tint` (la couleur du dossier, s'il en a une) n'y entre
    /// que très atténuée.
    fn folder_fill(&self, tint: Option<Color32>, folded: bool) -> Color32 {
        // À mi-chemin entre le fond du rail et une pastille : les tuiles sans icône s'y détachent.
        let luma = |c: Color32| 0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b());
        let c = &self.theme.colors;
        let pill = Color32::from_gray(((luma(c.bg0) + luma(c.pill)) / 2.0).round() as u8);
        tint.map_or(pill, |c| super::motion::mix(pill, c, if folded { self.theme.folder_tint() } else { FOLDER_TINT }))
    }

    /// Quatre premiers serveurs d'un dossier replié, en grille 2 × 2.
    fn mini_icons(&self, ui: &egui::Ui, rect: Rect, guilds: &[u64]) {
        let t = &self.theme;
        let side = rect.width();
        let (pad, gap) = t.folder_minis(side);
        let mini = (side - 2.0 * pad - gap) / 2.0;
        let r = CornerRadius::same((mini * 0.32).round() as u8);
        let shown = guilds.iter().filter_map(|id| self.store.guilds.iter().find(|g| g.id == *id)).take(4);
        for (i, g) in shown.enumerate() {
            let (cx, cy) = ((i % 2) as f32, (i / 2) as f32);
            let cell = Rect::from_min_size(rect.min + egui::vec2(pad + cx * (mini + gap), pad + cy * (mini + gap)), Vec2::splat(mini));
            if !paint_image(ui, &self.images, cell, g.icon, r) {
                paint_initials(ui, t, cell, (t.colors.selected, t.colors.text_strong), super::words::guild_name(self.lang, &g.name));
            }
        }
    }

    /// Nombre de mentions non lues, en pastille au coin bas droit de `rect`.
    fn mention_badge(&self, ui: &egui::Ui, rect: Rect, n: u32) {
        self.mention_badge_for(ui, rect, n, egui::Id::unique(rect.top().to_bits()), self.theme.colors.bg0);
    }

    /// [`Self::mention_badge`] avec sa clé d'animation (le « pop » du compte qui change) et la
    /// couleur du fond peint derrière la pastille (son anneau).
    fn mention_badge_for(&self, ui: &egui::Ui, rect: Rect, n: u32, key: egui::Id, ring: Color32) {
        // À cheval sur le coin, comme dans Discord : posée dedans, elle rognait la dernière initiale.
        self.mention_pill(ui, n, key, ring, |w, h| {
            let out = (h / 4.0).round();
            Rect::from_min_size(rect.right_bottom() - egui::vec2(w - out, h - out), egui::vec2(w, h))
        });
    }

    /// Pastille du nombre `n` ; `place` donne son rectangle d'après sa largeur et sa hauteur.
    fn mention_pill(&self, ui: &egui::Ui, n: u32, key: egui::Id, ring: Color32, place: impl FnOnce(f32, f32) -> Rect) {
        if n == 0 {
            return;
        }
        let t = &self.theme;
        let text = crate::state::notify::mention_text(t.calque(), n);
        let galley = ui.painter().layout_no_wrap(text, super::fonts::demi_font(t.typography.small), t.colors.on_accent);
        // 16 de haut pour un texte de 12, large d'autant au moins.
        let h = (t.typography.small * 4.0 / 3.0).round().max(t.shapes.mention_dot * 2.0);
        let w = t.mention_width(n, galley.size().x, h);
        let pill = place(w, h);
        // Compte qui change : la pastille fait un « pop ».
        let k = super::motion::watch(ui.ctx(), egui::Id::unique(("rail-mention", key)), u64::from(n), super::motion::dur::POP);
        let span = super::motion::Span::begin(ui);
        let p = ui.painter();
        // Anneau de la couleur du rail : la pastille se détache de l'icône.
        p.rect(pill, CornerRadius::same((h / 2.0).round() as u8), t.danger_fill(), Stroke::new(self.badge_ring(), ring), egui::StrokeKind::Outside);
        p.galley(pill.center() - galley.size() / 2.0, galley, t.colors.on_accent);
        span.end(ui, 1.0, super::motion::pop_scale(ui.ctx(), pill.center(), k));
    }

    /// Bouton rond du bas du rail (« + », boussole) : fond du survol au repos, accent
    /// au survol et ouvert (`open`, ou son menu ouvert), du rond au carré arrondi en
    /// fondu comme les serveurs ; vert, plein au survol, dans les autres préréglages.
    fn rail_action(&self, ui: &mut egui::Ui, icon: Icon, tip: &str, open: bool) -> egui::Response {
        let t = &self.theme;
        let resp = match t.layout.rail_style {
            RailStyle::Pills => {
                let side = t.layout.rail_button;
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::click());
                let menu = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
                let hot = resp.hovered() || resp.has_focus() || open || menu;
                let k = super::motion::toward(ui.ctx(), resp.id, hot, t.rail_secs(super::motion::dur::HOVER));
                let radius = super::motion::mix_radius(t.r_rail(false), t.r_rail(true), k);
                let (fill, ink) = t.rail_action_colors(k);
                ui.painter().rect_filled(rect, radius, fill);
                icons::paint(icon, ui.painter(), rect.shrink(t.rail_action_inset(side)), ink);
                self.rail_tip(&resp, tip, None);
                resp
            }
            RailStyle::List => {
                let h = t.layout.rail_list_row;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
                let fill = if resp.hovered() { t.colors.row_hover } else { t.colors.bg0 };
                ui.painter().rect_filled(rect, t.r_rail(true), fill);
                let geo = t.rail_row();
                let badge = Rect::from_min_size(rect.left_top() + Vec2::splat(geo.pad), Vec2::splat(geo.badge));
                icons::paint(icon, ui.painter(), badge.shrink(geo.badge * 0.2), t.colors.text_strong);
                let pos = egui::pos2(badge.right() + geo.pad, rect.center().y);
                ui.painter().text(pos, egui::Align2::LEFT_CENTER, tip, egui::FontId::proportional(t.typography.body), t.colors.muted);
                resp
            }
        };
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
        super::keys::focus_ring(ui, t, &resp);
        resp
    }

    /// Boussole « Découvrir », sous le « + » : la page de découverte des
    /// serveurs (lot ND, `ui/discovery.rs`), en consultation.
    fn discover_button(&mut self, ui: &mut egui::Ui) {
        let tip = crate::i18n::table::nd::t::DISCOVER.get(self.lang);
        if self.rail_action(ui, Icon::Compass, tip, self.quests.open && self.quests.discover).clicked() {
            self.show_discovery();
        }
    }

    /// « + » en bas du rail : créer, rejoindre, découvrir.
    fn add_server_button(&mut self, ui: &mut egui::Ui) {
        let t = self.theme.clone();
        let lang = self.lang;
        let resp = self.rail_action(ui, Icon::Plus, gx::ADD_SERVER.get(lang), false);
        let mut page = None;
        let mut discover = false;
        egui::Popup::menu(&resp).show(|ui| {
            if crate::ui::menu::item(ui, &t, gx::CREATE_SERVER.get(lang), Some(crate::theme::icons::Icon::Plus), false).clicked() {
                page = Some(Page::Choose);
            }
            if crate::ui::menu::item(ui, &t, gx::JOIN_SERVER.get(lang), Some(crate::theme::icons::Icon::ArrowRight), false).clicked() {
                page = Some(Page::Join);
            }
            if crate::ui::menu::item(ui, &t, crate::i18n::table::nd::t::DISCOVER.get(lang), Some(crate::theme::icons::Icon::Compass), false).clicked() {
                discover = true;
            }
        });
        if discover {
            self.show_discovery();
        }
        if let Some(p) = page {
            self.open_server_dialog(p);
        }
    }

    fn rail_item(&self, ui: &mut egui::Ui, tile: Tile<'_>, name: &str, selected: bool, unread: bool, ping: bool) -> egui::Response {
        match self.theme.layout.rail_style {
            RailStyle::Pills => {
                // Le lecteur d'écran dit le nom du serveur, pas ses initiales (lot C5).
                let r = self.rail_button(ui, tile, selected, unread, ping);
                self.rail_tip(&r, name, None);
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                r
            }
            RailStyle::List => {
                let (label, icon) = match tile {
                    Tile::Home(label) => (label, None),
                    Tile::Guild(label, icon) => (label, icon),
                };
                self.rail_row(ui, label, icon, name, selected, unread, ping)
            }
        }
    }


    fn ring(&self, selected: bool, unread: bool, ping: bool) -> Stroke {
        let t = &self.theme;
        if unread && !selected { Stroke::new(t.shapes.unread_ring, if ping { t.colors.danger } else { t.colors.muted }) } else { Stroke::NONE }
    }

    /// Pastille du rail : icône du serveur, sinon ses initiales (ou la bulle
    /// des messages privés) sur un fond uni. L'état se lit sur l'indicateur
    /// au bord du rail, jamais sur un anneau autour de l'icône.
    fn rail_button(&self, ui: &mut egui::Ui, tile: Tile<'_>, selected: bool, unread: bool, ping: bool) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(self.theme.layout.rail_button), egui::Sense::click());
        self.rail_button_in(ui, rect, resp, tile, selected, unread, ping)
    }

    /// La pastille, dans la place `rect` déjà prise (réponse `resp`).
    #[allow(clippy::too_many_arguments)]
    fn rail_button_in(&self, ui: &mut egui::Ui, rect: Rect, resp: egui::Response, tile: Tile<'_>, selected: bool, unread: bool, ping: bool) -> egui::Response {
        let t = &self.theme;
        let c = &t.colors;
        // Même côté pour demander l'icône et pour la dessiner, quelle que
        // soit la taille du texte des initiales.
        let side = t.layout.rail_button;
        let hot = resp.hovered() || resp.has_focus();
        crate::sonde!(ui, "rail.serveur", rect, survol = hot, choisi = selected, non_lu = unread);
        // Enfoncée, la pastille descend d'un point (client) ; la marque, elle, ne bouge pas.
        let mark_tile = rect;
        let rect = if t.calque() && resp.is_pointer_button_down_on() { rect.translate(egui::vec2(0.0, 1.0)) } else { rect };
        // Du rond au carré arrondi, en fondu de forme et de couleur.
        let k = super::motion::toward(ui.ctx(), resp.id, selected || hot, super::motion::dur::MORPH);
        let r = super::motion::mix_radius(t.r_rail(false), t.r_rail(true), k);
        let icon = match tile {
            Tile::Guild(_, icon) => icon,
            Tile::Home(_) => None,
        };
        if ui.is_rect_visible(rect) && !paint_image(ui, &self.images, rect, icon, r) {
            let (fill, color) = (super::motion::mix(c.pill, c.accent, k), super::motion::mix(c.text_strong, c.on_accent, k));
            let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            p.rect_filled(rect, r, fill);
            match tile {
                Tile::Home(_) => icons::paint(Icon::Chat, &p, rect.shrink(side * 0.29), color),
                Tile::Guild(label, _) => {
                    // Acronyme long : le texte rétrécit pour tenir dans la tuile, comme dans le client.
                    let n = label.chars().count().max(1) as f32;
                    let size = (t.typography.rail * (3.2 / n).min(1.0) * (rect.width() / side).min(1.0)).max(t.typography.small * 0.8);
                    p.text(rect.center(), egui::Align2::CENTER_CENTER, label, super::fonts::medium_font(size), color);
                }
            }
        }
        self.rail_mark(ui, resp.id, mark_tile, selected, hot, unread);
        if ping {
            self.ping_dot(ui, rect);
        }
        super::keys::focus_ring(ui, t, &resp);
        resp
    }

    /// Indicateur au bord gauche du rail, à la hauteur de la pastille `tile` :
    /// haut et d'accent pour l'entrée ouverte, mi-haut au survol, court pour
    /// un non-lu. Le rail centre ses pastilles : son bord s'en déduit.
    fn rail_mark(&self, ui: &egui::Ui, key: egui::Id, tile: Rect, selected: bool, hot: bool, unread: bool) {
        let t = &self.theme;
        let (open, hot_share, unread_share) = t.rail_mark_shares();
        let target = if selected {
            open
        } else if hot {
            hot_share
        } else if unread {
            unread_share
        } else {
            0.0
        };
        // La marque s'allonge et se rétracte.
        let share = super::motion::value(ui.ctx(), key, target, super::motion::dur::MORPH);
        if share <= 0.01 {
            return;
        }
        let color = t.colors.text_strong;
        let edge = tile.center().x - t.rail_panel_width() / 2.0;
        // Collée au bord, 4 de large, coins droits arrondis (client) ; ailleurs arrondie de
        // tous les côtés, un peu plus large et décollée du bord.
        let (mark, r) = t.rail_mark_rect(edge, tile, share);
        crate::sonde!(ui, "rail.pilule", mark, survol = hot, choisi = selected, non_lu = unread);
        // La marge du rail est hors de la zone de défilement : le découpage y est élargi.
        let clip = ui.clip_rect();
        let clip = Rect::from_min_max(egui::pos2(clip.left().min(edge), clip.top()), clip.max);
        // Client : un rectangle deux fois plus large, coupé au bord du rail, ne garde que les coins droits arrondis.
        let shape = t.rail_mark_shape(mark, r);
        let cut = if shape.0 == mark { clip } else { Rect::from_min_max(egui::pos2(edge, clip.top()), clip.max) };
        ui.painter().with_clip_rect(cut).rect_filled(shape.0, shape.1, color);
    }

    /// Épaisseur de l'anneau d'une pastille de mention.
    fn badge_ring(&self) -> f32 {
        (self.theme.shapes.unread_ring - 1.0).max(1.0)
    }

    /// Mention sans compte connu : point `danger` au coin bas droit de la pastille.
    fn ping_dot(&self, ui: &egui::Ui, tile: Rect) {
        let t = &self.theme;
        let r = t.shapes.mention_dot + 1.0;
        let at = tile.right_bottom() - Vec2::splat(r);
        // Même rouge et même liseré que la pastille comptée (`mention_badge`).
        ui.painter().circle(at, r, t.danger_fill(), Stroke::new(self.badge_ring(), t.colors.bg0));
    }

    /// Filet court entre les messages privés et les serveurs.
    fn rail_divider(&self, ui: &mut egui::Ui) {
        let t = &self.theme;
        if t.layout.rail_style == RailStyle::List {
            ui.add_space(t.spacing.rail_gap);
            ui.separator();
            return;
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(t.layout.rail_button, t.rail_divider_room()), egui::Sense::hover());
        let y = rect.center().y;
        // 32 × 1 dans le client ; un tiers de la pastille de chaque côté ailleurs.
        let (half, width, color) = t.rail_divider(t.layout.rail_button);
        ui.painter().line_segment([egui::pos2(rect.center().x - half, y), egui::pos2(rect.center().x + half, y)], Stroke::new(width, color));
        crate::sonde!(ui, "rail.filet", Rect::from_center_size(egui::pos2(rect.center().x, y), egui::vec2(2.0 * half, width)));
    }


    /// Ligne du rail en liste : initiales en petite pastille, puis le nom.
    #[allow(clippy::too_many_arguments)]
    fn rail_row(&self, ui: &mut egui::Ui, label: &str, icon: Option<ImageRef>, name: &str, selected: bool, unread: bool, ping: bool) -> egui::Response {
        let t = &self.theme;
        let h = t.layout.rail_list_row;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
        let fill = if selected {
            t.colors.accent
        } else if resp.hovered() {
            t.colors.row_hover
        } else {
            t.colors.bg0
        };
        let p = ui.painter();
        p.rect(rect, t.r_rail(true), fill, self.ring(selected, unread, ping), egui::StrokeKind::Inside);

        let text_color = if selected { t.colors.on_accent } else if unread { t.colors.text_strong } else { t.colors.muted };
        let geo = t.rail_row();
        let pad = geo.pad;
        let badge = egui::Rect::from_min_size(rect.left_top() + Vec2::splat(pad), Vec2::splat(geo.badge));
        let badge_fill = if selected { t.colors.on_accent } else { t.colors.pill };
        let badge_text = if selected { t.colors.accent } else { t.colors.text_strong };
        if !paint_image(ui, &self.images, badge, icon, t.r_rail(true)) {
            let p = ui.painter();
            p.rect_filled(badge, t.r_rail(true), badge_fill);
            let small = egui::FontId::proportional(t.typography.small);
            p.text(badge.center(), egui::Align2::CENTER_CENTER, label, small, badge_text);
        }

        let left = badge.right() + pad;
        let text_rect = egui::Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2((rect.right() - pad).max(left), rect.bottom()));
        // Emojis du nom du serveur en image Twemoji.
        let mut font = egui::TextStyle::Body.resolve(ui.style());
        if unread || selected {
            font.family = crate::ui::fonts::demi();
        }
        let row = egui::UiBuilder::new().max_rect(text_rect).layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(row, |ui| super::emoji::label_job(ui, egui::text::LayoutJob::simple_singleline(name.to_string(), font, text_color), true));
        super::keys::focus_ring(ui, t, &resp);
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{click, find, frame, offline_boot, settle};
    use crate::state::model::{Guild, User};
    use crate::state::{Cmd, Event, Store};
    use eframe::egui;
    use std::time::Duration;

    /// Connexion factice : rien ne part, rien n'arrive.
    struct Quiet;

    impl super::super::Backend for Quiet {
        fn set_wake(&mut self, _: crate::net::Wake) {}
        fn connect(&mut self, _: crate::account::Token) {}
        fn disconnect(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn send(&mut self, _: Vec<Cmd>) {}
    }

    /// Deux serveurs rangés dans le dossier « Atelier » (réglages synchronisés fictifs).
    fn app() -> super::super::App {
        use crate::state::usersettings::proto::{wrapper, Field, Msg, Value as P};
        let ctx = egui::Context::default();
        let mut store = Store::new();
        store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![Guild::new(10, "Forge".into(), vec![]), Guild::new(11, "Phare".into(), vec![])], dms: vec![] });
        let mut folder = Msg::default();
        folder.set(1, P::Len([10u64, 11].iter().flat_map(|g| g.to_le_bytes()).collect()));
        folder.set(2, P::Len(wrapper(P::Varint(7)).encode()));
        folder.set(3, P::Len(wrapper(P::Len("Atelier".as_bytes().to_vec())).encode()));
        let mut list = Msg::default();
        list.fields.push(Field { num: 1, value: P::Len(folder.encode()) });
        let mut root = Msg::default();
        root.set(14, P::Len(list.encode()));
        store.apply(Event::Account(crate::state::usersettings::AccountEvent::Proto { bytes: Some(root.encode()), partial: false }));
        store.select_dms();
        let images = crate::images::Images::disabled(ctx.clone());
        super::super::App::with_context(ctx, offline_boot(Box::new(Quiet), store, images))
    }

    fn resting(out: &egui::FullOutput) -> bool {
        out.viewport_output.values().all(|v| v.repaint_delay == Duration::MAX)
    }

    /// Un dossier se déroule et se replie en glissant : des images sont demandées
    /// pendant le mouvement seulement, plus aucune une fois ouvert ou refermé.
    #[test]
    fn folder_unrolls_then_rests() {
        let mut app = app();
        let out = settle(&mut app);
        assert!(resting(&out), "redessin au repos, dossier replié");
        assert!(find(&out, "Atelier").is_some(), "dossier affiché : {:?}", app.servers.cache.items);
        assert!(find(&out, "Phare").is_none(), "dossier replié : ses serveurs ne sont pas là");

        // Ouverture : le clic lance le mouvement, qui demande des images puis s'arrête seul.
        click(&mut app, "Atelier");
        let mut moving = 0;
        let mut out = frame(&mut app, Vec::new());
        for _ in 0..600 {
            if resting(&out) {
                break;
            }
            moving += 1;
            out = frame(&mut app, Vec::new());
        }
        assert!(moving > 0, "l'ouverture est animée");
        let out = settle(&mut app);
        assert!(resting(&out), "redessin au repos, dossier déplié");
        let (folder, last) = (find(&out, "Atelier").expect("dossier"), find(&out, "Phare").expect("serveur déplié"));
        assert!(find(&out, "Forge").is_some_and(|first| first.top() > folder.bottom() - 1.0 && last.top() > first.bottom() - 1.0), "serveurs sous le dossier, dans l'ordre");

        // Fermeture : même mouvement à l'envers, puis plus rien.
        click(&mut app, "Atelier");
        let out = settle(&mut app);
        assert!(resting(&out), "redessin au repos, dossier refermé");
        assert!(find(&out, "Phare").is_none(), "serveurs repliés");
    }
    const ALICE: u64 = 300;
    const GROUP: u64 = 301;

    /// Moi, deux serveurs dans un dossier, et `n` MP en plus d'Alice (300) et d'un groupe (301) ; les demandes de message sont `requests`.
    fn dm_app(extra: u64, requests: &[u64]) -> super::super::App {
        use crate::state::model::Dm;
        use crate::state::relations::DmInfo;
        let ctx = egui::Context::default();
        let mut store = Store::new();
        let mut dms = vec![Dm::new(ALICE, "Alice".into(), 5000), Dm::new(GROUP, "Les amis".into(), 4999)];
        dms.extend((0..extra).map(|i| Dm::new(400 + i, format!("Ami {i}"), 4000 - i)));
        let infos = dms.iter().map(|d| DmInfo { id: d.id, group: d.id == GROUP, owner: None, recipients: vec![2, 3], request: requests.contains(&d.id), spam: false }).collect();
        store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![Guild::new(10, "Forge".into(), vec![]), Guild::new(11, "Phare".into(), vec![])], dms });
        store.apply(Event::Relations(crate::state::relations::RelationsEvent::Ready { relations: vec![], people: vec![], dms: infos, reads: Some(vec![]), heads: vec![] }));
        store.select_dms();
        let images = crate::images::Images::disabled(ctx.clone());
        super::super::App::with_context(ctx, offline_boot(Box::new(Quiet), store, images))
    }

    fn message(id: u64, channel: u64, author: u64) -> crate::state::model::Message {
        crate::state::model::Message {
            id,
            channel_id: channel,
            guild_id: None,
            author_id: author,
            author: String::new(),
            author_avatar: crate::state::model::Avatar::default_for(author),
            content: "x".into(),
            attachments: vec![],
            embeds: vec![],
            mentions: vec![],
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    fn receive(app: &mut super::super::App, channel: u64, from: u64, n: u64) {
        for i in 0..n {
            app.store.apply(Event::MessageCreate(message(from + i, channel, 2)));
        }
    }

    /// Un MP non lu du rail : trouvé par son nom lu (« Alice, 2 messages non lus »), sous le
    /// bouton d'accueil ; un clic ouvre le MP, l'entrée disparaît et le rail se repose.
    #[test]
    fn a_dm_in_the_rail_opens_it() {
        let mut app = dm_app(0, &[]);
        let out = settle(&mut app);
        assert!(find(&out, "Alice, ").is_none(), "rien de non lu : pas d'entrée");
        receive(&mut app, ALICE, 6000, 2);
        let out = settle(&mut app);
        assert!(resting(&out), "redessin au repos avec une entrée");
        let entry = find(&out, "Alice, 2 messages non lus").unwrap_or_else(|| panic!("entrée du MP introuvable"));
        let home = find(&out, "Messages privés").expect("bouton d'accueil");
        assert!(entry.top() >= home.bottom(), "sous le bouton d'accueil : {entry:?} / {home:?}");
        assert_eq!((entry.width(), entry.height()), (40.0, 40.0), "40 de côté, comme un serveur");
        click(&mut app, "Alice, 2 messages non lus");
        assert_eq!((app.store.guild, app.store.channel), (None, Some(ALICE)), "le MP est ouvert");
        let out = settle(&mut app);
        assert!(find(&out, "Alice, ").is_none(), "lu : plus d'entrée");
        // (Le MP ouvert charge son historique : la roue de chargement redessine, hors du rail.)
        assert!(app.servers.dms.entries.is_empty(), "l'entrée sortante est retirée une fois sa sortie finie");
    }

    /// Libellés : « 1 message non lu » au singulier, et le groupe est listé comme un MP à deux.
    #[test]
    fn rail_entries_are_named_with_their_count() {
        let mut app = dm_app(0, &[]);
        receive(&mut app, ALICE, 6000, 1);
        receive(&mut app, GROUP, 6100, 3);
        let out = settle(&mut app);
        let alice = find(&out, "Alice, 1 message non lu").expect("singulier");
        let group = find(&out, "Les amis, 3 messages non lus").expect("groupe");
        assert!(group.top() < alice.top(), "le plus récent est en haut");
        let unnamed: Vec<String> = super::super::a11y::tests::unnamed(&out).into_iter().filter(|c| c.starts_with("Button")).collect();
        assert_eq!(unnamed, Vec::<String>::new(), "aucun bouton sans nom");
    }

    /// Le bouton d'accueil ne garde sa marque que pour un non-lu absent du rail.
    #[test]
    fn home_is_marked_only_for_an_unlisted_unread() {
        // Listé : l'avatar le dit, l'accueil n'est pas « non lu ».
        let mut app = dm_app(0, &[]);
        receive(&mut app, ALICE, 6000, 1);
        let out = settle(&mut app);
        assert!(find(&out, "Messages privés, non lu").is_none(), "MP listé : accueil sans marque");
        assert!(find(&out, "Alice, 1 message non lu").is_some());
        // Demande de message non lue : pas dans le rail, l'accueil le dit.
        let mut app = dm_app(0, &[ALICE]);
        receive(&mut app, ALICE, 6000, 1);
        let out = settle(&mut app);
        assert!(find(&out, "Alice, ").is_none(), "demande : pas d'entrée");
        assert!(find(&out, "Messages privés, non lu").is_some(), "non-lu hors du rail : accueil marqué");
        // Au-delà de 20 : le vingt et unième est non lu hors du rail.
        let mut app = dm_app(20, &[]);
        for (i, id) in [ALICE, GROUP].into_iter().chain(400..420).enumerate() {
            receive(&mut app, id, 6000 + 10 * i as u64, 1);
        }
        let out = settle(&mut app);
        assert_eq!(app.servers.dms.entries.len(), crate::state::RAIL_DMS_MAX);
        assert!(find(&out, "Messages privés, non lu").is_some(), "MP au-delà de 20 : accueil marqué");
    }

    /// MP muet non lu : sans compte, il n'est pas dans le rail et l'accueil n'est pas marqué ;
    /// sa ligne le dit « muet ».
    #[test]
    fn a_muted_dm_unread_marks_neither_the_rail_nor_home() {
        use crate::state::usersettings::notif::{ChannelNotif, GuildNotif, Level, Mute};
        let mut app = dm_app(0, &[]);
        let mut g = GuildNotif::new(None);
        g.channels.insert(ALICE, ChannelNotif { mute: Mute { on: true, until_ms: None }, level: Level::Inherit, flags: 0 });
        app.store.account.notifs.by_guild.insert(None, g);
        receive(&mut app, ALICE, 6000, 2);
        assert!(app.store.unread().contains(&ALICE));
        assert_eq!(app.store.mention_count(ALICE), 0);
        assert!(app.store.rail_dms().is_empty());
        let out = settle(&mut app);
        assert!(find(&out, "Messages privés, non lu").is_none(), "MP muet : accueil sans marque");
        assert!(find(&out, "Alice, 2 messages non lus").is_none(), "MP muet : pas d'entrée");
        assert!(find(&out, "Alice, muet").is_some(), "la ligne du MP le dit muet");
    }

    /// Une entrée de MP ne se glisse pas et n'est pas une cible de dépôt : un dossier lâché dessus ne change rien.
    #[test]
    fn a_dm_entry_is_not_a_drop_target() {
        let mut app = app();
        app.store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: app.store.guilds.clone(), dms: vec![crate::state::model::Dm::new(ALICE, "Alice".into(), 5000)] });
        app.store.select_dms();
        receive(&mut app, ALICE, 6000, 1);
        let out = settle(&mut app);
        let (folder, entry) = (find(&out, "Atelier").expect("dossier").center(), find(&out, "Alice, 1 message non lu").expect("entrée").center());
        let before = format!("{:?}", app.servers.cache.items);
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut app, vec![egui::Event::PointerMoved(folder), button(folder, true)]);
        for step in 1..=8 {
            let at = folder + (entry - folder) * (step as f32 / 8.0);
            frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        }
        frame(&mut app, vec![button(entry, false)]);
        let out = settle(&mut app);
        assert_eq!(format!("{:?}", app.servers.cache.items), before, "dossiers inchangés");
        assert!(find(&out, "Atelier").is_some());
        assert_eq!(app.store.channel, None, "le dépôt n'a pas ouvert le MP non plus");
    }

    /// Une entrée qui arrive s'anime (images demandées) puis le rail se repose ; sans le focus, elle arrive d'un coup.
    #[test]
    fn a_dm_entry_grows_in_then_rests() {
        let mut app = dm_app(0, &[]);
        settle(&mut app);
        receive(&mut app, ALICE, 6000, 1);
        let mut moving = 0;
        let mut out = frame(&mut app, Vec::new());
        for _ in 0..600 {
            if resting(&out) {
                break;
            }
            moving += 1;
            out = frame(&mut app, Vec::new());
        }
        assert!(moving > 0, "l'apparition est animée");
        // Au premier plan, la première image la montre plus petite qu'au repos.
        let mut app2 = dm_app(0, &[]);
        settle(&mut app2);
        receive(&mut app2, ALICE, 6000, 1);
        let first = find(&frame(&mut app2, Vec::new()), "Alice, 1 message non lu");
        assert!(first.is_none_or(|r| r.height() < 40.0), "apparition : {first:?}");
        assert!(resting(&settle(&mut app)));
        // Fenêtre sans le focus : aucune animation.
        let mut app = dm_app(0, &[]);
        super::super::tests::frame_in(&mut app, Vec::new(), false);
        receive(&mut app, ALICE, 6000, 1);
        let first = super::super::tests::frame_in(&mut app, Vec::new(), false);
        let at_once = find(&first, "Alice, 1 message non lu");
        let mut out = first;
        for _ in 0..10 {
            out = super::super::tests::frame_in(&mut app, Vec::new(), false);
        }
        assert!(at_once.is_some_and(|r| r.height() == 40.0 && find(&out, "Alice, 1 message non lu") == Some(r)), "sans focus : entrée à sa place et à sa taille dès la première image");
        assert!(find(&out, "Alice, 1 message non lu").is_some());
    }

    /// Une entrée sortante n'est plus cliquable ni annoncée, et le rail se repose après sa sortie.
    #[test]
    fn a_leaving_entry_is_not_announced() {
        let mut app = dm_app(0, &[]);
        receive(&mut app, ALICE, 6000, 1);
        settle(&mut app);
        app.store.mark_read(ALICE);
        let out = frame(&mut app, Vec::new());
        assert!(find(&out, "Alice, ").is_none(), "retirée : plus annoncée, même pendant sa sortie");
        assert!(app.servers.dms.entries.iter().all(|e| e.leaving), "la sortante est gardée le temps du fondu");
        assert!(resting(&settle(&mut app)));
        assert!(app.servers.dms.entries.is_empty());
    }

    /// Rail en pastilles : 8 entre deux entrées dans un préréglage calqué (accueil, MP non lu,
    /// serveurs), l'écart d'avant ailleurs.
    #[test]
    fn rail_entries_are_8_apart_in_a_client_preset() {
        use crate::theme::Preset;
        for (preset, calque) in [(Preset::Sombre, true), (Preset::Rouille, false)] {
            let mut app = dm_app(0, &[]);
            app.look.edited = preset.tokens();
            let want = if calque { 8.0 } else { preset.tokens().spacing.item_y };
            receive(&mut app, ALICE, 6000, 1);
            let out = settle(&mut app);
            let rect = |label: &str| find(&out, label).unwrap_or_else(|| panic!("« {label} » introuvable"));
            let (home, dm, forge, phare) = (rect("Messages privés"), rect("Alice, 1 message non lu"), rect("Forge"), rect("Phare"));
            assert_eq!(dm.top() - home.bottom(), want, "accueil puis MP ({preset:?})");
            assert_eq!(phare.top() - forge.bottom(), want, "serveur puis serveur ({preset:?})");
            // Le filet garde ses écarts : entre le MP et le premier serveur, deux écarts et le trait.
            let between = forge.top() - dm.bottom();
            assert!(between >= 2.0 * want && between <= 2.0 * want + preset.tokens().spacing.rail_gap + 2.0, "MP, filet, serveur : {between}");
        }
    }

    /// Rail en liste : l'entrée d'un MP se trouve par son nom accessible et s'ouvre au clic.
    #[test]
    fn a_dm_row_in_the_list_rail_opens_it() {
        let mut app = dm_app(0, &[]);
        app.look.edited.layout.rail_style = crate::theme::RailStyle::List;
        receive(&mut app, GROUP, 6000, 3);
        let out = settle(&mut app);
        let row = find(&out, "Les amis, 3 messages non lus").unwrap_or_else(|| panic!("ligne du MP introuvable"));
        assert!(row.width() > 40.0, "une ligne, pas une pastille : {row:?}");
        let unnamed: Vec<String> = super::super::a11y::tests::unnamed(&out).into_iter().filter(|c| c.starts_with("Button")).collect();
        assert_eq!(unnamed, Vec::<String>::new(), "aucun bouton sans nom");
        click(&mut app, "Les amis, 3 messages non lus");
        assert_eq!((app.store.guild, app.store.channel), (None, Some(GROUP)));
        settle(&mut app);
        assert!(app.servers.dms.entries.is_empty(), "lu : l'entrée est partie");
    }

    /// Le MP de mon appel est en tête du rail, sans non-lu, avec sa pastille d'appel (son nom lu le dit) ;
    /// quitter l'appel le retire.
    #[test]
    fn my_call_dm_leads_the_rail() {
        use crate::state::voice::MyVoice;
        let mut app = dm_app(0, &[]);
        let out = settle(&mut app);
        assert!(find(&out, "Alice, ").is_none(), "pas d'appel : pas d'entrée");
        app.store.voice.me = Some(MyVoice { guild_id: None, channel_id: ALICE });
        let out = settle(&mut app);
        let entry = find(&out, "Alice, appel en cours").unwrap_or_else(|| panic!("entrée de l'appel introuvable"));
        let home = find(&out, "Messages privés").expect("bouton d'accueil");
        assert!(entry.top() >= home.bottom(), "sous le bouton d'accueil");
        app.store.voice.me = None;
        let out = settle(&mut app);
        assert!(find(&out, "Alice, ").is_none(), "appel fini : l'entrée part");
    }

    /// Mention sur le dernier de 60 serveurs, vue en haut : une barre en bas ; un clic amène l'entrée
    /// dans la vue, et la barre part.
    #[test]
    fn a_mention_below_the_view_has_a_bar_that_scrolls_to_it() {
        use crate::state::model::{Channel, ChannelKind};
        let ctx = egui::Context::default();
        let mut store = Store::new();
        let servers = (0..60u64).map(|i| Guild::new(100 + i, format!("Serveur {i}"), vec![Channel { id: 1000 + i, name: "général".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: None, slowmode: 0 }])).collect();
        store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: servers, dms: vec![] });
        store.select_dms();
        let images = crate::images::Images::disabled(ctx.clone());
        let mut app = super::super::App::with_context(ctx, offline_boot(Box::new(Quiet), store, images));
        let out = settle(&mut app);
        assert!(find(&out, "Mentions non lues").is_none(), "rien de non lu : pas de barre");
        let mut ping = message(7000, 1059, 2);
        (ping.guild_id, ping.mentions) = (Some(159), vec![(1, "Moi".into())]);
        app.store.apply(Event::MessageCreate(ping));
        let out = settle(&mut app);
        let bar = find(&out, "Mentions non lues").unwrap_or_else(|| panic!("barre introuvable"));
        let view_bottom = 720.0;
        assert!(bar.bottom() <= view_bottom && bar.center().y > view_bottom / 2.0, "barre en bas du rail : {bar:?}");
        assert!(find(&out, "Serveur 59").is_none_or(|r| r.top() >= view_bottom), "l'entrée est sous la vue");
        click(&mut app, "Mentions non lues");
        let out = settle(&mut app);
        let entry = find(&out, "Serveur 59").unwrap_or_else(|| panic!("entrée introuvable"));
        assert!(entry.top() >= 0.0 && entry.bottom() <= view_bottom, "entrée dans la vue : {entry:?}");
        assert!(find(&out, "Mentions non lues").is_none(), "plus de barre une fois l'entrée visible");
    }

    /// Une catégorie muette est dite « muette » aux lecteurs d'écran ; une catégorie qui ne l'est pas, non.
    #[test]
    fn a_muted_category_is_read_as_muted() {
        use crate::state::model::{Channel, ChannelKind};
        use crate::state::usersettings::notif::{ChannelNotif, GuildNotif, Level, Mute};
        let chan = |id: u64, name: &str, kind: ChannelKind, parent: Option<u64>| Channel { id, name: name.into(), kind, position: 0, parent, overwrites: None, slowmode: 0 };
        let ctx = egui::Context::default();
        let mut store = Store::new();
        let channels = vec![chan(500, "Jeux", ChannelKind::Category, None), chan(501, "Quiz", ChannelKind::Text, Some(500)), chan(502, "Cuisine", ChannelKind::Category, None), chan(503, "Recettes", ChannelKind::Text, Some(502))];
        store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![Guild::new(10, "Forge".into(), channels)], dms: vec![] });
        let mut notif = GuildNotif::new(Some(10));
        notif.channels.insert(500, ChannelNotif { mute: Mute { on: true, until_ms: None }, level: Level::Inherit, flags: 0 });
        store.account.notifs.by_guild.insert(Some(10), notif);
        store.select_guild(10);
        let images = crate::images::Images::disabled(ctx.clone());
        let mut app = super::super::App::with_context(ctx, offline_boot(Box::new(Quiet), store, images));
        let out = settle(&mut app);
        assert!(find(&out, "Jeux : Replier la catégorie, muet").is_some(), "catégorie muette");
        assert!(find(&out, "Cuisine : Replier la catégorie").is_some(), "l'autre catégorie");
        assert!(find(&out, "Cuisine : Replier la catégorie, muet").is_none(), "l'autre n'est pas muette");
    }

    /// Colonne des salons : mention sur le 60e salon, vue en haut → une barre en bas ; le clic amène la ligne.
    #[test]
    fn a_mention_below_the_channel_list_has_a_bar() {
        use crate::state::model::{Channel, ChannelKind};
        let ctx = egui::Context::default();
        let mut store = Store::new();
        let channels = (0..60u64).map(|i| Channel { id: 2000 + i, name: format!("salon{i:02}"), kind: ChannelKind::Text, position: i as i32, parent: None, overwrites: None, slowmode: 0 }).collect();
        store.apply(Event::Ready { me: User::new(1, "Moi".into()), guilds: vec![Guild::new(10, "Forge".into(), channels)], dms: vec![] });
        store.select_guild(10);
        let images = crate::images::Images::disabled(ctx.clone());
        let mut app = super::super::App::with_context(ctx, offline_boot(Box::new(Quiet), store, images));
        let out = settle(&mut app);
        assert!(find(&out, "Mentions non lues").is_none(), "rien de non lu : pas de barre");
        let mut ping = message(7000, 2059, 2);
        (ping.guild_id, ping.mentions) = (Some(10), vec![(1, "Moi".into())]);
        app.store.apply(Event::MessageCreate(ping));
        let out = settle(&mut app);
        let bar = find(&out, "Mentions non lues").unwrap_or_else(|| panic!("barre introuvable"));
        assert!(bar.center().y > 360.0, "barre en bas de la colonne : {bar:?}");
        click(&mut app, "Mentions non lues");
        let out = settle(&mut app);
        let row = find(&out, "salon59").unwrap_or_else(|| panic!("ligne introuvable"));
        assert!(row.top() >= 0.0 && row.bottom() <= 720.0, "ligne dans la vue : {row:?}");
        assert!(find(&out, "Mentions non lues").is_none(), "plus de barre une fois la ligne visible");
    }
}
