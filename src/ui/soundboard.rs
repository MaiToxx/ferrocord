//! Tableau de sons (lot V6) : fenêtre ouverte depuis un salon vocal où l'on
//! est connecté ; sons du serveur puis sons par défaut, un clic joue le son
//! pour tout le salon (`POST /channels/{id}/send-soundboard-sound`). La
//! lecture locale des sons (les siens et ceux des autres) est faite par le
//! moteur audio (V7), à partir de `Store::take_sound_plays`.

use super::App;
use crate::i18n::table::calls::t as tx;
use crate::state::admin::expressions::{Sound, SoundEmoji};
use crate::state::calls::{CallAction, Loadable};
use crate::theme::Tokens;
use super::emoji::Img;
use eframe::egui::{self, FontId, Id, Rect, RichText, Sense, Vec2};

/// Ce qu'un clic demande : (son, serveur du son ; `None` pour un son par défaut).
pub(super) type Pick = (u64, Option<u64>);

/// Un son à afficher : son serveur d'origine et s'il peut être joué ici.
pub(super) struct Item<'a> {
    pub sound: &'a Sound,
    pub guild: Option<u64>,
    pub enabled: bool,
    /// Son d'un autre serveur que celui du salon (jouable avec le droit « sons externes »).
    pub external: bool,
}

/// Geste fait sur une tuile.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SoundAct {
    /// Jouer pour tout le salon.
    Play(Pick),
    /// « Écouter pour moi » : jouer ici seulement (son, volume de l'émetteur de 0 à 1).
    Listen(u64, f32),
    /// Ajouter (vrai) ou retirer (faux) des favoris.
    Favorite(u64, bool),
}

/// Le son répond-il à la recherche ? Sans accent ni majuscule ; une recherche
/// vide laisse tout passer.
pub(super) fn sound_matches(s: &Sound, query: &str) -> bool {
    let q = query.trim();
    q.is_empty() || fold(&s.name).contains(&fold(q))
}

/// Minuscules sans les accents les plus courants (français, espagnol, ligatures « œ » et « æ ») :
/// « Éclair » se trouve par « eclair ». Les autres écritures restent telles quelles.
fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'í' | 'î' | 'ï' => out.push('i'),
            'ó' | 'ô' | 'õ' | 'ö' => out.push('o'),
            'ú' | 'ù' | 'û' | 'ü' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ñ' => out.push('n'),
            'ç' => out.push('c'),
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            c => out.push(c),
        }
    }
    out
}

/// Une tuile par son : emoji (image), nom ; grisée quand on ne peut pas jouer.
/// Sans recherche ni favoris (sélecteur d'emojis).
pub(super) fn sound_grid(ui: &mut egui::Ui, t: &Tokens, list: &[Sound], guild: Option<u64>, enabled: bool, pick: &mut Option<Pick>) {
    let items: Vec<Item> = list.iter().filter(|s| s.available).map(|sound| Item { sound, guild, enabled, external: false }).collect();
    let mut act = None;
    sound_tiles(ui, t, crate::i18n::Lang::Fr, &items, None, &mut act);
    if let Some(SoundAct::Play(p)) = act {
        *pick = Some(p);
    }
}

/// Ce que le menu d'une tuile sait : favoris actuels et explication d'une tuile grisée faute du droit.
pub(super) struct Menu<'a> {
    pub favorites: &'a [u64],
    pub denied: &'a str,
}

/// Tuiles du tableau de sons. Clic : jouer ; clic droit (ou touche menu) :
/// « Écouter pour moi » et favoris (si `menu`). `denied` : explication au survol d'une tuile grisée.
pub(super) fn sound_tiles(ui: &mut egui::Ui, t: &Tokens, lang: crate::i18n::Lang, items: &[Item], menu: Option<&Menu>, act: &mut Option<SoundAct>) {
    let font = FontId::proportional(t.typography.body);
    let side = t.typography.body * 1.4;
    let pad = t.spacing.item_x;
    ui.horizontal_wrapped(|ui| {
        for it in items {
            let (s, guild, enabled) = (it.sound, it.guild, it.enabled);
            let img = match &s.emoji {
                Some(SoundEmoji::Unicode(u)) => crate::state::emoji::find(u).map(Img::Unicode),
                Some(SoundEmoji::Custom(id)) => Some(Img::Custom(*id)),
                None => None,
            };
            let color = if enabled { t.colors.text } else { t.colors.faint };
            let galley = ui.painter().layout_no_wrap(s.name.clone(), font.clone(), color);
            let icon_w = if img.is_some() { side + pad } else { 0.0 };
            let size = egui::vec2(icon_w + galley.size().x + 2.0 * pad, t.spacing.channel_row.max(side));
            // Toujours cliquable : le menu (écoute pour soi, favoris) marche aussi sans le droit de jouer.
            let (rect, resp) = ui.allocate_exact_size(size, if enabled || menu.is_some() { Sense::click() } else { Sense::hover() });
            let fill = if enabled && resp.hovered() { t.colors.row_hover } else { t.colors.bg3 };
            ui.painter().rect_filled(rect, t.r_row(), fill);
            if let Some(img) = img {
                let at = Rect::from_center_size(egui::pos2(rect.left() + pad + side / 2.0, rect.center().y), Vec2::splat(side));
                super::emoji::paint(ui, at, img);
            }
            let text_at = egui::pos2(rect.left() + pad + icon_w, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(text_at, galley, color);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &s.name));
            if !enabled && it.external && let Some(m) = menu {
                resp.clone().on_hover_text(m.denied);
            }
            if resp.clicked() && enabled {
                *act = Some(SoundAct::Play((s.id, guild)));
            }
            if let Some(m) = menu {
                let fav = m.favorites.contains(&s.id);
                resp.context_menu(|ui| {
                    if crate::ui::menu::item(ui, t, tx::LISTEN_ME.get(lang), None, false).clicked() {
                        *act = Some(SoundAct::Listen(s.id, f32::from(s.volume) / 100.0));
                    }
                    let label = if fav { tx::REMOVE_FAVORITE } else { tx::ADD_FAVORITE };
                    if crate::ui::menu::item(ui, t, label.get(lang), None, false).clicked() {
                        *act = Some(SoundAct::Favorite(s.id, !fav));
                    }
                });
            }
        }
    });
}

/// Tuile d'un son de `g` dans un salon du serveur `room` : un son d'un autre
/// serveur demande le droit « sons externes » (`can_external`), les autres `can`.
fn item_of(sound: &Sound, g: Option<u64>, room: Option<u64>, can: bool, can_external: bool) -> Item<'_> {
    let external = g.is_some() && g != room;
    Item { sound, guild: g, enabled: if external { can_external } else { can }, external }
}

impl App {
    /// Ouvre le tableau de sons du salon (et demande les listes manquantes).
    pub(super) fn open_soundboard(&mut self, channel: u64) {
        let guild = self.store.voice_room(channel).map(|r| r.guild_id);
        self.store.load_soundboard(guild);
        self.calls_ui.soundboard = Some(channel);
        self.calls_ui.sound_query.clear();
        self.flush_commands();
    }

    /// Ouvre le tableau de sons (aperçu, tests).
    pub fn show_soundboard(&mut self, channel: u64) {
        self.open_soundboard(channel);
    }

    pub(super) fn soundboard_ui(&mut self, ui: &mut egui::Ui) {
        let Some(cid) = self.calls_ui.soundboard else { return };
        let t = self.theme.clone();
        let lang = self.lang;
        // Ouvert depuis le panneau vocal aussi : le salon n'est pas forcément celui qui est affiché.
        let guild = self.store.voice_room(cid).map(|r| r.guild_id);
        let can = self.store.can_play_sounds(cid) && !self.store.calls.is_busy(CallAction::SendSound, cid);
        let mut open = true;
        let mut act: Option<SoundAct> = None;
        let mut other_request = false;
        let frame = t.window_frame().inner_margin(t.toast_margin());
        let screen = ui.ctx().content_rect();
        let area = self.chat_rect.unwrap_or(screen);
        egui::Window::new(tx::SOUNDBOARD.get(lang))
            .id(Id::unique("tableau_de_sons"))
            .collapsible(false)
            .resizable(false)
            // Barre de titre dessinée ici : celle d'egui prend un gris plus clair que toute
            // l'interface dans les thèmes Cendre et Clair.
            .title_bar(false)
            .frame(frame)
            // Dans le coin de la discussion, pas de la fenêtre : il se posait à cheval sur la liste des membres.
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(egui::pos2(area.right() - t.spacing.card_pad, (area.top() + t.spacing.card_pad).max(screen.top() + t.spacing.card_pad * 4.0)))
            .max_height(screen.height() * 0.7)
            .show(ui.ctx(), |ui| {
                ui.set_max_width(crate::ui::mobile::card_width(ui.ctx(), &t, 1.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tx::SOUNDBOARD.get(lang)).family(crate::ui::fonts::demi()).size(t.typography.title).color(t.colors.text_strong));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::ui::widgets::close_button(ui, &t, crate::i18n::t::CLOSE_TIP.get(lang)).clicked() {
                            open = false;
                        }
                    });
                });
                if !self.store.can_play_sounds(cid) {
                    ui.label(RichText::new(tx::SOUNDS_NEED_VOICE.get(lang)).small().color(t.colors.muted));
                }
                crate::ui::widgets::field(ui, &t, &mut self.calls_ui.sound_query, tx::SOUND_SEARCH.get(lang));
                ui.add_space(t.spacing.item_y);
                let query = self.calls_ui.sound_query.clone();
                let favorites = self.local.prefs.voice.favorite_sounds.clone();
                let store = &self.store;
                let defaults: &[Sound] = match store.calls.default_sounds() {
                    Loadable::Ready(list) => list,
                    _ => &[],
                };
                let own: &[Sound] = guild.and_then(|g| store.expressions.sounds(g)).unwrap_or(&[]);
                let others: Vec<(u64, &str, &[Sound])> = store
                    .guilds
                    .iter()
                    .filter(|g| Some(g.id) != guild)
                    .filter_map(|g| Some((g.id, g.name.as_str(), store.expressions.sounds(g.id).filter(|l| !l.is_empty())?)))
                    .collect();
                let can_external = store.can_play_external_sounds(cid) && !store.calls.is_busy(CallAction::SendSound, cid);
                let item = |sound, g| item_of(sound, g, guild, can, can_external);
                let shown = |s: &&Sound| s.available && sound_matches(s, &query);
                let menu = Menu { favorites: &favorites, denied: tx::NEED_EXTERNAL.get(lang) };
                let mut any = false;
                let mut load_others = false;
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    let label = |ui: &mut egui::Ui, text: &str| {
                        ui.label(RichText::new(text).small().family(crate::ui::fonts::demi()).strong().color(t.colors.muted));
                    };
                    // Favoris : les sons déjà chargés (serveur, autres serveurs, par défaut) retenus par leur identifiant.
                    let mut favs: Vec<Item> = Vec::new();
                    for id in &favorites {
                        let found = own.iter().map(|s| (s, guild)).chain(others.iter().flat_map(|(g, _, l)| l.iter().map(|s| (s, Some(*g))))).chain(defaults.iter().map(|s| (s, None))).find(|(s, _)| s.id == *id);
                        if let Some((s, g)) = found.filter(|(s, _)| shown(s)) {
                            favs.push(item(s, g));
                        }
                    }
                    if !favs.is_empty() {
                        any = true;
                        label(ui, tx::FAVORITE_SOUNDS.get(lang));
                        sound_tiles(ui, &t, lang, &favs, Some(&menu), &mut act);
                        ui.add_space(t.spacing.item_y);
                    }
                    if let Some(g) = guild {
                        label(ui, tx::SERVER_SOUNDS.get(lang));
                        match store.expressions.sounds(g) {
                            Some([]) => {
                                ui.label(RichText::new(tx::NO_SOUNDS.get(lang)).small().color(t.colors.faint));
                            }
                            Some(list) => {
                                let items: Vec<Item> = list.iter().filter(shown).map(|s| item(s, Some(g))).collect();
                                any |= !items.is_empty();
                                sound_tiles(ui, &t, lang, &items, Some(&menu), &mut act);
                            }
                            None if store.calls.is_busy(CallAction::GuildSounds, g) => {
                                ui.label(RichText::new(tx::LOADING.get(lang)).small().color(t.colors.faint));
                            }
                            None => {
                                ui.label(RichText::new(tx::LOAD_FAILED.get(lang)).small().color(t.colors.danger));
                            }
                        }
                        ui.add_space(t.spacing.item_y);
                    }
                    for (g, name, list) in &others {
                        let items: Vec<Item> = list.iter().filter(shown).map(|s| item(s, Some(*g))).collect();
                        if items.is_empty() {
                            continue;
                        }
                        any = true;
                        label(ui, &format!("{} · {name}", tx::OTHER_SOUNDS.get(lang)));
                        sound_tiles(ui, &t, lang, &items, Some(&menu), &mut act);
                        ui.add_space(t.spacing.item_y);
                    }
                    if store.other_sounds_pending() {
                        load_others = ui.add(crate::ui::form::link(&t, tx::LOAD_OTHER_SOUNDS.get(lang))).clicked();
                        ui.add_space(t.spacing.item_y);
                    } else if store.calls.is_busy_any(CallAction::GuildSounds) {
                        ui.label(RichText::new(tx::LOADING.get(lang)).small().color(t.colors.faint));
                    }
                    label(ui, tx::DEFAULT_SOUNDS.get(lang));
                    match store.calls.default_sounds() {
                        Loadable::Ready(list) => {
                            let items: Vec<Item> = list.iter().filter(shown).map(|s| item(s, None)).collect();
                            any |= !items.is_empty();
                            sound_tiles(ui, &t, lang, &items, Some(&menu), &mut act);
                        }
                        Loadable::Failed => {
                            ui.label(RichText::new(tx::LOAD_FAILED.get(lang)).small().color(t.colors.danger));
                        }
                        Loadable::Absent | Loadable::Loading => {
                            ui.label(RichText::new(tx::LOADING.get(lang)).small().color(t.colors.faint));
                        }
                    }
                    if !any && !query.trim().is_empty() {
                        ui.label(RichText::new(tx::NO_MATCH.get(lang)).small().color(t.colors.faint));
                    }
                });
                if load_others {
                    other_request = true;
                }
            });
        match act {
            Some(SoundAct::Play((sound, from))) => {
                self.store.play_sound(cid, sound, from);
                self.flush_commands();
            }
            Some(SoundAct::Listen(sound, volume)) => self.sound_listen(sound, volume),
            Some(SoundAct::Favorite(sound, on)) => {
                let mut p = self.local.prefs.clone();
                p.voice.set_favorite_sound(sound, on);
                self.set_local_prefs(p);
            }
            None => {}
        }
        if other_request {
            self.store.load_other_sounds();
            self.flush_commands();
        }
        // Salon quitté ou fenêtre fermée (Échap compris, lot C5).
        let connected = self.store.voice.me.is_some_and(|m| m.channel_id == cid);
        if !open || (self.store.channel != Some(cid) && !connected) || super::a11y::escape(ui.ctx()) {
            self.calls_ui.soundboard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(name: &str) -> Sound {
        Sound { id: 1, name: name.into(), volume: 100, emoji: None, available: true, author: None }
    }

    /// La recherche ignore la casse et les accents courants, et une recherche vide garde tout.
    #[test]
    fn search_ignores_case_and_accents() {
        let s = sound("Éclair de Génie");
        assert!(sound_matches(&s, ""));
        assert!(sound_matches(&s, "   "));
        assert!(sound_matches(&s, "eclair"));
        assert!(sound_matches(&s, "GÉNIE"));
        assert!(sound_matches(&s, " de gen"));
        assert!(!sound_matches(&s, "tonnerre"));
        assert!(sound_matches(&sound("Cœur piñata"), "coeur pinata"));
    }

    /// Le filtre ne garde que les sons qui répondent, dans l'ordre d'origine.
    #[test]
    fn search_filters_a_list() {
        let list = [sound("Bruit de pas"), sound("Applaudissements"), sound("Pas de côté")];
        let kept: Vec<&str> = list.iter().filter(|s| sound_matches(s, "pas")).map(|s| s.name.as_str()).collect();
        assert_eq!(kept, ["Bruit de pas", "Pas de côté"]);
    }

    /// Un son d'un autre serveur demande le droit « sons externes » ; les siens non.
    #[test]
    fn another_servers_sound_needs_the_external_right() {
        let s = sound("x");
        let own = item_of(&s, Some(5), Some(5), true, false);
        let other = item_of(&s, Some(6), Some(5), true, false);
        let default = item_of(&s, None, Some(5), true, false);
        assert!(own.enabled && !own.external);
        assert!(!other.enabled && other.external);
        assert!(default.enabled && !default.external);
        assert!(item_of(&s, Some(6), Some(5), true, true).enabled);
    }
}
