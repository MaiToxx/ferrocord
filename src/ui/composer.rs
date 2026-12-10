//! Zone de saisie, sous la liste de messages : « X écrit… », messages non
//! envoyés, mode lent et compteur de caractères, champ de texte (Entrée
//! envoie, Maj+Entrée va à la ligne ; hauteur bornée, au-delà il défile) et
//! autocomplétion (`@`, `#`, `:`) dans une liste flottante au-dessus.
//!
//! Le texte en cours est gardé par salon (brouillons en mémoire, bornés).
//! La logique sans egui (mots à compléter, propositions, syntaxe envoyée,
//! brouillons) est dans `complete.rs`.
//!
//! Pour étendre la zone (réponse, modification d'un message…), ajouter une
//! bande au-dessus du champ dans [`App::composer_ui`], comme `info_row`.

use super::complete::{self, Draft, Drafts, Kind, Query, Suggestion, COUNTER_FROM, MESSAGE_MAX};
use super::{util::inline_icon, App};
use crate::i18n::{self, f, p, t as tx, Lang};
use crate::i18n::table::restes::t as ct;
use crate::state::{Cmd, SendBlock};
use crate::theme::{icons::Icon, Tokens, TypingSignal};
use eframe::egui::{self, Id, Key, RichText};
use std::time::{Duration, Instant};

/// Écart minimal entre deux « en train d'écrire » envoyés (Discord en
/// garde un 10 s : on le renouvelle un peu avant).
const TYPING_EVERY: Duration = Duration::from_secs(8);

/// Temps laissé à une conversation qu'on vient de choisir pour s'afficher et
/// prendre le clavier (un MP à créer n'arrive qu'après une requête). Passé
/// ce délai, la demande est oubliée : le clavier ne bouge plus tout seul.
const TYPE_SOON: Duration = Duration::from_secs(5);

/// Conversation qui doit prendre le clavier ([`App::type_here`]).
#[derive(Clone, Copy)]
struct TypeSoon {
    /// Au plus tard à cet instant ; après, la demande est oubliée.
    until: Instant,
    /// MP attendu, par son correspondant. Il n'existe peut-être pas encore :
    /// tant qu'il n'est pas affiché, la saisie visible est celle d'une autre
    /// conversation et ne doit rien prendre. `None` : la conversation affichée.
    dm_with: Option<u64>,
}

/// Propositions calculées pour un mot : refaites seulement quand il change.
struct Cached {
    channel: u64,
    query: Query,
    items: Vec<Suggestion>,
    /// Texte réellement inséré pour chaque proposition (voir `complete::inserts`).
    inserts: Vec<String>,
}

#[derive(Default)]
pub(super) struct Composer {
    /// Salon dont le brouillon est dans `draft`.
    channel: Option<u64>,
    /// Compte à qui sont les brouillons (oubliés au changement de compte).
    owner: Option<u64>,
    draft: Draft,
    drafts: Drafts,
    cache: Option<Cached>,
    /// Dernière mise en page du champ (lot L98).
    layout: super::composer_emoji::Kept,
    /// La liste de propositions était ouverte à l'image précédente : Entrée
    /// lui revient au lieu d'envoyer.
    popup_open: bool,
    /// Caractères du message tel qu'il serait envoyé (recalculé à chaque modification).
    length: usize,
    /// Dernier « en train d'écrire » envoyé (salon, instant).
    typing_sent: Option<(u64, Instant)>,
    /// Avance à chaque changement du texte ou du salon : les brouillons
    /// persistants (lot E3) savent ainsi qu'il y a quelque chose à écrire.
    rev: u64,
    /// Une conversation vient d'être choisie pour y écrire : son champ prend
    /// le clavier dès qu'il est affiché.
    type_soon: Option<TypeSoon>,
    /// Correcteur orthographique : dictionnaire, vague, mot visé (lot L120).
    pub(super) spell: super::composer_ortho::Spell,
}

impl Composer {
    /// Session fermée : texte en cours et brouillons oubliés.
    pub(super) fn clear(&mut self) {
        *self = Composer::default();
    }

    /// Brouillon gardé pour un autre salon que celui affiché.
    pub(super) fn has_draft(&self, channel: u64) -> bool {
        self.drafts.has(channel)
    }

    /// Autocomplétion ouverte à l'image précédente (Échap et Entrée lui reviennent).
    pub(super) fn popup_open(&self) -> bool {
        self.popup_open
    }

    /// Compteur des changements (brouillons persistants, lot E3).
    pub(super) fn rev(&self) -> u64 {
        self.rev
    }

    /// Compte à qui sont les brouillons en mémoire.
    pub(super) fn owner(&self) -> Option<u64> {
        self.owner
    }

    /// Tous les brouillons non vides : celui du salon affiché et ceux des autres.
    pub(super) fn all_drafts(&self) -> Vec<(u64, &Draft)> {
        let mut out: Vec<(u64, &Draft)> = self.drafts.iter().collect();
        if let Some(c) = self.channel
            && !self.draft.is_empty()
        {
            out.push((c, &self.draft));
        }
        out
    }

    /// Brouillons relus du disque pour le compte `me` : ils ne remplacent
    /// jamais un texte déjà tapé depuis le lancement.
    pub(super) fn restore(&mut self, me: Option<u64>, items: Vec<(u64, Draft)>) {
        if self.owner != me {
            self.drafts.clear();
            self.draft.clear();
            self.channel = None;
            self.owner = me;
            self.typing_sent = None;
        }
        for (c, d) in items {
            if self.channel == Some(c) {
                if self.draft.is_empty() {
                    self.draft = d;
                    self.cache = None;
                    self.recount();
                }
            } else if !self.drafts.has(c) {
                self.drafts.put(c, d);
            }
        }
    }

    /// Range le brouillon du salon quitté et reprend celui de `channel`.
    fn sync(&mut self, me: Option<u64>, channel: u64) {
        if self.owner != me {
            self.drafts.clear();
            self.draft.clear();
            self.channel = None;
            self.owner = me;
            self.typing_sent = None;
        }
        if self.channel == Some(channel) {
            return;
        }
        if let Some(old) = self.channel {
            self.drafts.put(old, std::mem::take(&mut self.draft));
        }
        self.draft = self.drafts.take(channel);
        self.channel = Some(channel);
        self.cache = None;
        // La mise en page du brouillon quitté ne sert plus : on ne la garde pas.
        self.layout = Default::default();
        self.popup_open = false;
        self.recount();
    }

    fn recount(&mut self) {
        self.length = self.draft.encoded().trim().chars().count();
        self.rev = self.rev.wrapping_add(1);
    }
}

/// Retire les appuis sur `key` sans aucune touche de modification (Maj+Entrée
/// reste au champ de texte, qui en fait une nouvelle ligne).
fn take_plain_key(i: &mut egui::InputState, key: Key) -> bool {
    let before = i.events.len();
    i.events.retain(|e| !matches!(e, egui::Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none()));
    i.events.len() != before
}

/// Durée lisible : « 7 s », « 1 min 5 s », « 2 h 30 min ».
fn duration(lang: Lang, ms: i64) -> String {
    let secs = u64::try_from(ms.max(0)).unwrap_or(0).div_ceil(1000);
    match secs {
        0..60 => f::secs(lang, secs),
        60..3600 => f::mins_secs(lang, secs / 60, secs % 60),
        _ => f::hours_mins(lang, secs / 3600, secs / 60 % 60),
    }
}

/// « X écrit… », « X et Y écrivent… », etc.
/// Hauteur de la ligne « X écrit… », réservée sous le champ.
fn typing_row_height(t: &Tokens) -> f32 {
    t.typing_look().0
}

fn typing_text(lang: Lang, names: &[&str]) -> String {
    match names {
        [a] => f::typing_one(lang, a),
        [a, b] => f::typing_two(lang, a, b),
        [a, b, c] => f::typing_three(lang, a, b, c),
        _ => tx::SEVERAL_TYPING.get(lang).to_string(),
    }
}

/// Ce que la liste montre pour une proposition, et son détail à droite.
fn shown(lang: Lang, s: &Suggestion) -> (String, Option<&'static str>) {
    match s.kind {
        Kind::Member => (format!("@{}", s.label), None),
        Kind::Role => (format!("@{}", s.label), Some(tx::ROLE_DETAIL.get(lang))),
        Kind::Everyone => (s.label.clone(), Some(tx::EVERYONE_DETAIL.get(lang))),
        Kind::Here => (s.label.clone(), Some(tx::HERE_DETAIL.get(lang))),
        Kind::Channel => (format!("#{}", s.label), None),
        Kind::CustomEmoji => (s.label.clone(), None),
        Kind::Emoji => (s.label.clone(), None),
    }
}

/// Invite de la zone de saisie sur une seule ligne, coupée par « … » si
/// elle dépasse : sur deux lignes, elle grandissait la zone dans une fenêtre étroite.
fn fit_hint(ui: &egui::Ui, hint: &str, width: f32) -> String {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let wide = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::PLACEHOLDER).size().x;
    if wide(hint) <= width {
        return hint.to_owned();
    }
    let mut cut: Vec<char> = hint.chars().collect();
    while cut.len() > 1 {
        cut.pop();
        let short = format!("{}…", cut.iter().collect::<String>().trim_end());
        if wide(&short) <= width {
            return short;
        }
    }
    String::new()
}

impl App {
    /// Texte du champ de saisie du salon affiché (tests et aperçu).
    pub fn composer_text(&self) -> &str {
        &self.input.draft.text
    }

    /// Ouvre la liste des commandes « / » dans une saisie vide ; un brouillon
    /// déjà commencé est gardé tel quel.
    pub(super) fn open_command_list(&mut self) {
        if self.input.draft.text.trim().is_empty() {
            self.set_composer_text("/");
        }
        self.ctx.memory_mut(|m| m.request_focus(composer_id()));
    }

    /// L'utilisateur vient de choisir la conversation affichée pour y écrire
    /// (clic sur sa ligne, salon du sélecteur rapide) : sa saisie prend le
    /// clavier dès qu'elle est affichée, sans clic de plus. Rien en
    /// disposition tactile, où le clavier à l'écran couvrirait la
    /// conversation qu'on vient d'ouvrir.
    pub(super) fn type_here(&mut self) {
        self.type_soon(None);
    }

    /// Comme [`App::type_here`], pour le MP avec `user_id` (« Envoyer un
    /// message », « Message » d'un ami). Ce MP est peut-être encore à créer,
    /// et n'arrive alors qu'après une requête : en attendant, la saisie de la
    /// conversation restée à l'écran ne prend pas le clavier à sa place
    /// (audit 0.1.53 : on se retrouvait à écrire dans le salon d'avant).
    pub(super) fn type_to(&mut self, user_id: u64) {
        self.type_soon(Some(user_id));
    }

    fn type_soon(&mut self, dm_with: Option<u64>) {
        if super::mobile::is_active(&self.ctx) {
            return;
        }
        self.input.type_soon = Some(TypeSoon { until: Instant::now() + TYPE_SOON, dm_with });
        self.ctx.request_repaint();
    }

    /// Une conversation attend de prendre le clavier (tests).
    #[cfg(test)]
    pub(super) fn keyboard_awaited(&self) -> bool {
        self.input.type_soon.is_some()
    }

    /// Donne le clavier au champ de la conversation `cid` si elle vient
    /// d'être choisie ([`App::type_here`], [`App::type_to`]). `open` : le
    /// champ est là (sans lui, il n'y a rien à prendre). Jamais à l'image
    /// d'un clic : egui retire le focus à un champ qui n'est pas sous le
    /// pointeur quand un clic se termine, et la ligne cliquée est ailleurs.
    /// On attend l'image suivante.
    fn take_keyboard(&mut self, ui: &egui::Ui, id: Id, cid: u64, open: bool) {
        let Some(TypeSoon { until, dm_with }) = self.input.type_soon else { return };
        if Instant::now() >= until {
            self.input.type_soon = None;
        } else if dm_with.is_some_and(|u| !self.store.is_dm_with(cid, u)) {
            // Le MP demandé n'est pas encore là : cette saisie n'est pas la sienne.
        } else if !open {
            self.input.type_soon = None;
        } else if ui.input(|i| i.pointer.any_click() || i.pointer.any_down()) {
            ui.ctx().request_repaint();
        } else {
            self.input.type_soon = None;
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    /// Remplace le texte du champ et y met le curseur, à la fin (tests et
    /// aperçu : comme si l'utilisateur l'avait tapé).
    pub fn set_composer_text(&mut self, text: &str) {
        if let Some(c) = self.store.channel {
            self.input.sync(self.store.me.as_ref().map(|u| u.id), c);
        }
        self.input.draft.text = text.to_string();
        self.input.recount();
        let id = composer_id();
        let mut st = egui::text_edit::TextEditState::load(&self.ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))));
        st.store(&self.ctx, id);
        self.ctx.memory_mut(|m| m.request_focus(id));
        self.ctx.request_repaint();
    }

    /// « Mentionner » (menu d'un utilisateur) : `@nom` ajouté à la fin du
    /// brouillon du salon affiché, lié à `<@id>` comme une proposition
    /// choisie (syntaxe brute si le nom lisible désigne déjà quelqu'un d'autre).
    pub(super) fn insert_mention(&mut self, user_id: u64, name: &str) {
        let Some(c) = self.store.channel else { return };
        self.input.sync(self.store.me.as_ref().map(|u| u.id), c);
        let s = complete::Suggestion { kind: Kind::Member, label: name.to_string(), insert: format!("@{name}"), syntax: Some(format!("<@{user_id}>")), mark: complete::Mark::Member(user_id) };
        let ins = complete::inserts(&self.input.draft.links, std::slice::from_ref(&s)).pop().unwrap_or_else(|| s.insert.clone());
        let text = &mut self.input.draft.text;
        if !text.is_empty() && !text.ends_with(char::is_whitespace) {
            text.push(' ');
        }
        text.push_str(&ins);
        text.push(' ');
        self.input.draft.accept(&s, &ins);
        let all = self.input.draft.text.clone();
        self.set_composer_text(&all);
    }

    /// Bas de la zone de discussion (dans le panneau du bas de `chat`).
    pub(super) fn composer_ui(&mut self, ui: &mut egui::Ui, cid: u64, hint: String) {
        let t = self.theme.clone();
        let lang = self.lang;
        let id = composer_id();
        self.input.sync(self.store.me.as_ref().map(|u| u.id), cid);
        // Envoi refusé de façon certaine : saisie fermée, la raison à la place de l'invite.
        let block = self.store.send_block(cid);
        // Conversation choisie pour y écrire : le champ prend le clavier.
        self.take_keyboard(ui, id, cid, block.is_none());
        // Flèche haut dans une saisie vide : modifier son dernier message (lot T6).
        self.composer_keys(ui, cid, id);
        let focused = ui.memory(|m| m.has_focus(id));
        // Liste des commandes « / » (lot T11) : flèches, Tab et Entrée lui reviennent.
        let slash = block.is_none() && self.slash_keys(ui, cid, focused);
        let enter = block.is_none() && focused && !self.input.popup_open && !slash && ui.input_mut(|i| take_plain_key(i, Key::Enter));

        self.request_banner(ui, cid);
        if block.is_none() {
            self.info_row(ui, &t);
        }
        // Commandes des applications (lot T11) : suivi des envois, formulaire
        // d'une commande à la place du champ, liste « / » au-dessus du champ.
        self.interaction_rows(ui, cid);
        if block.is_none() && self.command_form_ui(ui, cid) {
            return;
        }
        if block.is_none() {
            self.slash_popup(ui, cid);
        }
        // Pièces jointes : dépôt, collage, plateau (lot T8).
        if block.is_none() {
            let target = self.store.channel_name(cid).map(|n| format!("#{n}")).unwrap_or_else(|| self.store.dms.iter().find(|d| d.id == cid).map(|d| d.name.clone()).unwrap_or_default());
            self.upload_input(ui, cid, id, &target);
            // Message vocal en cours d'enregistrement (phase 6).
            self.voice_note_row(ui, cid);
        }
        // « X écrit… » au-dessus de la carte (hauteur réservée) : la carte finit au ras
        // de sa marge du bas, alignée sur le panneau utilisateur comme dans le client.
        self.typing_row(ui, cid, &t);
        // Barre « Réponse à … » (lot T6), collée à la carte : ses coins du bas et
        // ceux du haut de la carte sont droits.
        let replying = self.reply_bar(ui, cid, id);
        let mut corners = t.r_composer();
        if replying {
            (corners.nw, corners.ne) = (0, 0);
        }
        // La rangée des fichiers à envoyer est dans la carte, au-dessus du champ, séparée de lui par un filet.
        let mut send_clicked = false;
        egui::Frame::new().fill(t.colors.bg3).stroke(t.border()).corner_radius(corners).inner_margin(egui::Margin::ZERO).show(ui, |ui| {
            // Pas d'écart d'éléments sous la rangée : ses 10 de marge basse sont les seuls.
            let spacing = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            let tray = block.is_none() && self.attachment_tray(ui, cid);
            ui.spacing_mut().item_spacing.y = spacing;
            if tray {
                let r = ui.max_rect();
                let y = ui.min_rect().max.y;
                ui.painter().hline(r.x_range(), y, egui::Stroke::new(1.0, t.colors.panel_border));
                ui.add_space(1.0);
            }
            // Calqués : « + » à 12 du bord de la carte, dernier bouton à 12 du bord intérieur.
            egui::Frame::new().inner_margin(t.composer_pad()).show(ui, |ui| match block {
            // Bouton du sélecteur d'emojis à droite du champ (lot T4).
            None => {
                let anchor = ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        // Client calqué : boutons de 32, à 8 les uns des autres ; le dernier est à 12 du
                        // bord intérieur de la carte (la marge de la carte, `composer_pad`).
                        if t.composer_buttons_inset().is_some() {
                            ui.spacing_mut().item_spacing.x = 8.0;
                        }
                        // « + » (joindre) à gauche du champ, le reste à droite.
                        // De gauche à droite, comme le client : GIF, autocollants, emojis, applications.
                        // Bouton d'envoi (réglage local), tout à droite.
                        if self.local.prefs.send_button {
                            let ready = !self.input.draft.text.trim().is_empty() || self.has_attachments(cid);
                            send_clicked = self.send_button(ui, &t, ready);
                        }
                        self.apps_button(ui, &t);
                        let b = self.emoji_button(ui, &t);
                        // Autocollants et GIF à gauche de l'emoji, comme Discord (lot G).
                        self.sticker_button(ui, &t);
                        self.gif_button(ui, &t);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                            // Client : le texte est à 64 du bord de la carte, 20 après la cible du « + ».
                            let gap = ui.spacing().item_spacing.x;
                            if let Some(plus) = t.composer_plus() {
                                ui.spacing_mut().item_spacing.x = plus.gap;
                            }
                            // « + » : fichier, fil, sondage, applications, message vocal (V1).
                            self.plus_button(ui, cid);
                            ui.spacing_mut().item_spacing.x = gap;
                            // La première ligne du texte sur l'axe des boutons-icônes, plus hauts qu'elle.
                            let row = super::emoji::row_height(ui, &egui::TextStyle::Body.resolve(ui.style()));
                            let side = t.composer_button(Tokens::icon_button_side(t.typography.button, ui.spacing().button_padding.y));
                            let above = ((side - row) / 2.0).max(0.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                // Le champ ne prend que sa ligne : la hauteur minimale des contrôles
                                // (32 dans les préréglages calqués) grandissait la zone de 56 à 68.
                                ui.spacing_mut().interact_size.y = row;
                                ui.add_space(above);
                                self.text_field(ui, cid, id, hint, &t);
                                ui.add_space(above);
                            });
                        });
                        b
                    });
                // La rangée : le « + », le champ et les boutons de droite.
                crate::sonde!(ui, "saisie.rangee", anchor.response.rect);
                let anchor = anchor.inner;
                self.composer_picker(ui, cid, anchor);
            }
            Some(b) => {
                let (icon, reason) = match b {
                    SendBlock::Timeout { until_ms } => (Icon::Hourglass, f::timed_out_composer(lang, i18n::time::until(lang, until_ms, self.h24()))),
                    SendBlock::NoPermission => (Icon::Lock, tx::NO_PERMISSION_TO_SEND.get(lang).to_string()),
                    // MP officiel : la discussion y montre son bandeau à la place de cette saisie.
                    SendBlock::Official => (Icon::ShieldLock, crate::i18n::table::messages::t::OFFICIAL_ONLY.get(lang).to_string()),
                };
                // Pas de champ de saisie : la raison est une étiquette
                // dessinée dans la vraie couleur `muted` (une invite de
                // champ inactif serait atténuée par egui). Le brouillon
                // éventuel est gardé pour plus tard.
                // Même largeur que le champ de saisie qu'elle remplace.
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    inline_icon(ui, icon, t.typography.body, t.colors.muted);
                    ui.add(egui::Label::new(RichText::new(reason).color(t.colors.muted)).wrap());
                });
            }
            });
            crate::sonde!(ui, "saisie.carte", crate::ui::releve::sonde::cadre(ui));
        });
        if enter || send_clicked {
            self.submit();
            ui.memory_mut(|m| m.request_focus(id));
        }
    }

    /// Champ de texte et autocomplétion.
    fn text_field(&mut self, ui: &mut egui::Ui, cid: u64, id: Id, hint: String, t: &Tokens) {
        let lang = self.lang;
        let max_height = t.layout.composer_rows.max(1.0) * ui.text_style_height(&egui::TextStyle::Body);
        // Réponse en préparation : Échap garde le focus (egui le retire sinon
        // avant que la barre de réponse ne voie la touche) pour l'annuler.
        let replying = self.actions.reply.as_ref().is_some_and(|r| r.channel_id == cid);
        let store = &self.store;
        let images = &self.images;
        // Correcteur : réglages et mots du compte, dictionnaire démarré à la première saisie,
        // réponses lues sans attendre (lot L120).
        {
            let me = store.me.as_ref().map(|u| u.id);
            let prefs = &self.local.prefs.spelling;
            let spell = &mut self.input.spell;
            spell.checker.enabled = prefs.on;
            spell.checker.set_lang(super::composer_ortho::lang_tag(lang));
            if spell.checker.owner() != me {
                spell.checker.load(me, me.and_then(|m| prefs.words.get(&m)).map_or(&[][..], Vec::as_slice));
            }
            if !cfg!(test) && prefs.on && !spell.checker.started() {
                let ctx = ui.ctx().clone();
                spell.checker.attach(crate::platform::orthographe::start(move || ctx.request_repaint()));
            }
            spell.checker.receive();
        }
        let Composer { draft, cache, layout: kept, spell, .. } = &mut self.input;
        let Draft { text, links } = draft;
        let links: &[(String, String)] = links;
        // Invite sur une ligne (champ vide seulement : sinon elle n'est pas dessinée).
        let shown_hint = if text.is_empty() { fit_hint(ui, &hint, ui.available_width()) } else { String::new() };
        // Emojis du champ en image (lot T4) : places notées à la mise en page.
        let spots = std::cell::RefCell::new(Vec::new());
        let kept = std::cell::RefCell::new(kept);
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let (galley, s) = super::composer_emoji::input_layout(ui, &mut kept.borrow_mut(), buf.as_str(), links, &font, wrap, Some(t));
            *spots.borrow_mut() = s;
            galley
        };
        let edit = egui::TextEdit::multiline(text).frame(egui::Frame::NONE).desired_rows(1).desired_width(f32::INFINITY).hint_text(RichText::new(&shown_hint).color(t.composer_hint_ink())).layouter(&mut layouter);
        let filter = edit.get_event_filter();
        let edit = edit.event_filter(egui::EventFilter { escape: filter.escape || replying, ..filter });
        let out = egui::ScrollArea::vertical()
            .id_salt("composer_scroll")
            .max_height(max_height)
            .min_scrolled_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let out = super::complete_popup::show(ui, id, t, images, edit, |q| {
                    let Some(query) = complete::query_at(q.text, q.word_range.end).filter(|x| x.start == q.word_range.start) else {
                        *cache = None;
                        return Vec::new();
                    };
                    let fresh = cache.as_ref().is_some_and(|c| c.channel == cid && c.query == query);
                    if !fresh {
                        let items = complete::suggest(store, cid, &query);
                        let inserts = complete::inserts(links, &items);
                        *cache = Some(Cached { channel: cid, query, items, inserts });
                    }
                    let Some(c) = cache.as_ref() else { return Vec::new() };
                    c.items
                        .iter()
                        .zip(&c.inserts)
                        .map(|(s, ins)| {
                            let (label, detail) = shown(lang, s);
                            super::complete_popup::Row { label, detail, mark: s.mark, insert: format!("{ins} ") }
                        })
                        .collect()
                });
                super::markdown::paint_rules(ui, out.text_edit.galley_pos, &out.text_edit.galley, kept.borrow().rules());
                super::emoji::paint_spots(ui, out.text_edit.galley_pos, &out.text_edit.galley, &spots.borrow());
                // Vague sous les mots que le dictionnaire ne connaît pas (lot L120).
                let caret = out.text_edit.response.has_focus().then_some(out.text_edit.cursor_range).flatten().map(|r| {
                    let text = out.text_edit.galley.text();
                    text.char_indices().nth(r.primary.index.0).map_or(text.len(), |(i, _)| i)
                });
                spell.paint(ui, out.text_edit.galley_pos, &out.text_edit.galley, caret, links, t.colors.danger);
                out
            })
            .inner;
        // Lignes qui mêlent droite à gauche et latin (lot L104) : le clic et le glissé posent le
        // curseur par le test de position de `bidi`, pas par celui d'egui (abscisses croissantes).
        super::bidi::follow_pointer(ui, &out.text_edit.response.response, &out.text_edit.galley, out.text_edit.galley_pos);
        // Repère de l'invite, quand elle est affichée : le texte posé au départ du champ vide.
        if !shown_hint.is_empty() {
            crate::sonde!(ui, "saisie.invite", egui::Rect::from_min_size(out.text_edit.galley_pos, ui.painter().layout_no_wrap(shown_hint.clone(), egui::TextStyle::Body.resolve(ui.style()), egui::Color32::PLACEHOLDER).size()));
        }
        // Nom lu par les lecteurs d'écran : l'invite du champ (lot C5).
        super::a11y::name(ui.ctx(), out.text_edit.response.id, &hint);
        // Clic droit sur un mot souligné : il devient la cible du menu (lot L120).
        if out.text_edit.response.hovered()
            && let Some(at) = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary).then(|| i.pointer.interact_pos()).flatten())
        {
            self.input.spell.aim(&out.text_edit.galley, out.text_edit.galley_pos, at);
        }
        // Clic droit : couper, copier, coller (F7).
        self.composer_context_menu(ui, id, &out.text_edit.response.response);
        // Barre de mise en forme au-dessus du texte sélectionné (F32).
        self.format_bar(ui, id, &out.text_edit.galley, out.text_edit.galley_pos, out.text_edit.cursor_range, t);
        // Autocollants proposés pour le mot écrit (F17) ; la liste de
        // l'autocomplétion, ouverte, garde la place.
        let word = if out.is_open { None } else { super::sticker_hints::word(&self.input.draft.text).map(str::to_owned) };
        self.sticker_hints(ui, id, out.text_edit.response.response.rect, cid, word, t);
        if let Some(i) = out.accepted
            && let Some(c) = &self.input.cache
            && let Some(s) = c.items.get(i)
            && c.inserts.get(i).is_some()
        {
            let (s, ins) = (s.clone(), c.inserts[i].clone());
            self.input.draft.accept(&s, &ins);
        }
        self.input.popup_open = out.is_open;
        if out.text_edit.response.changed() || out.accepted.is_some() {
            self.input.recount();
            if out.text_edit.response.changed() {
                self.signal_typing(cid);
            }
        }
    }

    /// « En train d'écrire » envoyé pendant la frappe, au plus toutes les 8 s
    /// (sauf si le réglage ou le mode discret le coupe).
    fn signal_typing(&mut self, cid: u64) {
        if self.theme.layout.typing != TypingSignal::Sent || self.stealth_no_typing() || self.input.draft.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.input.typing_sent.is_some_and(|(c, at)| c == cid && now.duration_since(at) < TYPING_EVERY) {
            return;
        }
        self.input.typing_sent = Some((cid, now));
        self.store.push_command(Cmd::Typing { channel_id: cid });
    }

    /// « X écrit… » sous la liste, tant que quelqu'un écrit. Un seul réveil
    /// est demandé, à la prochaine échéance, et seulement s'il est affiché.
    fn typing_row(&self, ui: &mut egui::Ui, cid: u64, t: &Tokens) {
        let lang = self.lang;
        let now = self.store.now();
        let someone = tx::SOMEONE.get(lang);
        let names: Vec<&str> = self.store.typing.active(cid, now).map(|x| x.name.as_deref().unwrap_or(someone)).collect();
        // Hauteur réservée : la ligne apparaît et disparaît sans déplacer le champ.
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), typing_row_height(t)), egui::Sense::hover());
        // Mode lent : sous la carte, à droite (comme dans le client).
        let rect = self.slowmode_note(ui, cid, t, rect);
        let key = Id::unique(("ligne-écriture", cid));
        let k = super::motion::hover(ui.ctx(), key, !names.is_empty());
        if k <= 0.0 {
            return;
        }
        // Pendant le fondu de sortie, le dernier texte reste.
        let text = if names.is_empty() {
            ui.data(|d| d.get_temp::<String>(key)).unwrap_or_default()
        } else {
            let text = typing_text(lang, &names);
            ui.data_mut(|d| d.insert_temp(key, text.clone()));
            text
        };
        let dots = egui::Rect::from_min_size(rect.min, egui::vec2((rect.height() * 1.5).round(), rect.height()));
        if !names.is_empty() {
            super::motion::dots(ui, dots, t.colors.text.gamma_multiply(k));
        }
        let room = egui::Rect::from_min_max(egui::pos2(dots.right() + t.spacing.item_y, rect.top()), rect.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.add(egui::Label::new(RichText::new(text).small().family(super::fonts::weighted(t.typing_look().1)).color(t.colors.muted.gamma_multiply(k))).truncate());
        });
        if let Some(end) = self.store.typing.next_end(cid, now) {
            ui.ctx().request_repaint_after(Duration::from_millis(u64::try_from(end - now).unwrap_or(0)));
        }
    }

    /// Compteur de caractères, au-dessus du champ, à l'approche de la limite.
    fn info_row(&self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let len = self.input.length;
        if len < COUNTER_FROM {
            return;
        }
        let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if len >= COUNTER_FROM {
                let (text, color) = match MESSAGE_MAX.checked_sub(len) {
                    Some(n) => (i18n::number(lang, n as u64), t.colors.muted),
                    None => (p::too_long_by(lang, (len - MESSAGE_MAX) as u64), t.colors.danger),
                };
                ui.label(RichText::new(text).small().color(color));
            }
        });
    }

    /// « Mode lent » et son sablier, à droite de la ligne réservée sous la
    /// carte ; rend ce qui reste de la ligne à gauche. Pendant un compte à
    /// rebours, réveil à chaque seconde (et seulement alors).
    fn slowmode_note(&self, ui: &egui::Ui, cid: u64, t: &Tokens, row: egui::Rect) -> egui::Rect {
        let lang = self.lang;
        let slow = self.store.slowmode(cid);
        if slow == 0 || self.store.send_block(cid).is_some() {
            return row;
        }
        let left = self.store.slowmode_left(cid, self.store.now());
        let text = match left {
            Some(ms) => f::slowmode_left(lang, duration(lang, ms)),
            None => f::slowmode_on(lang, duration(lang, i64::from(slow) * 1000)),
        };
        let p = ui.painter();
        let galley = p.layout_no_wrap(text, super::fonts::medium_font(t.typography.small), t.colors.muted);
        let side = Tokens::icon_side(t.typography.small);
        let icon = egui::Rect::from_center_size(egui::pos2(row.right() - side / 2.0, row.center().y), egui::Vec2::splat(side));
        let at = egui::pos2(icon.left() - t.spacing.item_y - galley.size().x, row.center().y - galley.size().y / 2.0);
        // Fenêtre très étroite : la ligne « … écrit » garde la place.
        if at.x < row.left() + row.width() / 2.0 {
            return row;
        }
        crate::theme::icons::paint(Icon::Hourglass, p, icon, t.colors.muted);
        p.galley(at, galley, t.colors.muted);
        if let Some(ms) = left {
            ui.ctx().request_repaint_after(Duration::from_millis(u64::try_from((ms - 1) % 1000 + 1).unwrap_or(1000)));
        }
        egui::Rect::from_min_max(row.min, egui::pos2(at.x - t.spacing.item_x, row.bottom()))
    }

    /// Le texte avec ses émoticônes converties si le réglage « Convertir les
    /// émoticônes » est lu et actif. Réglages pas encore reçus ou illisibles :
    /// aucune conversion (on ne réécrit pas le texte sans savoir si c'est voulu).
    pub(super) fn convert_emoticons(&self, text: String) -> String {
        if self.store.account.bool(crate::state::usersettings::schema::Key::ConvertEmoticons) == Some(true) {
            crate::state::emoticons::convert(&text)
        } else {
            text
        }
    }

    /// Envoie le message en cours, ou explique pourquoi il ne part pas (le
    /// texte reste alors dans le champ).
    pub(super) fn submit(&mut self) {
        let Some(channel_id) = self.store.channel else { return };
        let mut text = self.input.draft.encoded().trim().to_string();
        let files = self.has_attachments(channel_id);
        if text.is_empty() && !files {
            return;
        }
        // Commandes intégrées (F10) : `/shrug`, `/me`… réécrivent le texte, `/nick` agit.
        match crate::state::builtin::apply(&text) {
            Some(crate::state::builtin::Builtin::Text(t)) => text = t,
            Some(crate::state::builtin::Builtin::Nick(nick)) => return self.builtin_nick(nick),
            None => {}
        }
        // `@silent` seul : rien à envoyer.
        if crate::state::builtin::send_opts(&text).text.is_empty() && !files {
            return;
        }
        // Émoticônes converties (réglage synchronisé) : seulement ce qui part, avant
        // la limite de longueur qui porte sur le texte envoyé.
        let text = self.convert_emoticons(text);
        if text.chars().count() > MESSAGE_MAX {
            self.notify(tx::MESSAGE_TOO_LONG);
            return;
        }
        if let Some(ms) = self.store.slowmode_left(channel_id, self.store.now()) {
            self.notify(f::slowmode_refused(self.lang, duration(self.lang, ms)));
            return;
        }
        // Avec pièces jointes (lot T8) : la raison d'un refus est déjà affichée.
        if files {
            if !self.send_with_files(channel_id, text) {
                return;
            }
        // Réponse en préparation : envoyée comme réponse (lot T6).
        } else if !self.send_text(channel_id, text) {
            self.notify(tx::CANNOT_SEND);
            return;
        }
        self.input.draft.clear();
        self.input.cache = None;
        self.input.recount();
        // Le message envoyé met fin à l'indicateur chez les autres.
        self.input.typing_sent = None;
        self.scroll_to_bottom = true;
    }
}

impl App {
    /// `/nick` : change mon pseudo sur le serveur affiché (Modify Current
    /// Member, documenté ; même chemin que la page « Profils »).
    fn builtin_nick(&mut self, nick: Option<String>) {
        let Some(guild) = self.store.guild else {
            return self.notify(crate::i18n::table::ff::t::NICK_ONLY_SERVER);
        };
        match self.store.account.set_nick(guild, nick) {
            Ok(()) => {
                self.input.draft.clear();
                self.input.cache = None;
                self.input.recount();
                self.flush_commands();
                self.notify(crate::i18n::table::ff::t::NICK_SENT);
            }
            Err(r) => self.refused(r),
        }
    }

    /// Insère `text` au curseur du champ (à la fin s'il n'y en a pas), et y
    /// remet le curseur juste après (sélecteur d'emojis).
    pub(super) fn insert_in_composer(&mut self, text: &str) {
        let id = composer_id();
        let mut st = egui::text_edit::TextEditState::load(&self.ctx, id).unwrap_or_default();
        let draft = &mut self.input.draft.text;
        let len = draft.chars().count();
        let at = st.cursor.char_range().map_or(len, |r| r.primary.index.0.min(len));
        let byte = draft.char_indices().nth(at).map_or(draft.len(), |(b, _)| b);
        draft.insert_str(byte, text);
        let end = at + text.chars().count();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
        st.store(&self.ctx, id);
        self.ctx.memory_mut(|m| m.request_focus(id));
        self.input.cache = None;
        self.input.recount();
    }

    /// Texte en cours tel qu'il serait envoyé (messages programmés, lot E3).
    pub(super) fn composer_encoded(&self) -> String {
        self.input.draft.encoded().trim().to_string()
    }

    /// Vide le champ : son texte a été rangé ailleurs (messages programmés, lot E3).
    pub(super) fn clear_composer(&mut self) {
        self.input.draft.clear();
        self.input.cache = None;
        self.input.recount();
        self.input.typing_sent = None;
    }

    /// Nombre de caractères du texte en cours.
    pub(super) fn input_chars(&self) -> usize {
        self.input.draft.text.chars().count()
    }

    /// Caractères encore libres avant la limite d'un message.
    pub(super) fn composer_room(&self) -> usize {
        MESSAGE_MAX.saturating_sub(self.input.length)
    }

    /// Retire `a..b` (caractères) du texte en cours et le rend (« Couper »).
    pub(super) fn cut_composer(&mut self, a: usize, b: usize) -> String {
        let cut = super::composer_menu::cut_range(&mut self.input.draft.text, a, b);
        self.input.cache = None;
        self.input.recount();
        cut
    }

    /// Remplace `a..b` (caractères) du texte en cours par `new` (suggestion du correcteur) ;
    /// `false` si le message dépasserait la limite.
    pub(super) fn replace_composer(&mut self, a: usize, b: usize, new: &str) -> bool {
        if self.composer_room() + (b - a) < new.chars().count() {
            return false;
        }
        let text = &mut self.input.draft.text;
        let at = |text: &str, n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
        let (x, y) = (at(text, a), at(text, b));
        text.replace_range(x..y, new);
        self.input.cache = None;
        self.input.recount();
        true
    }

    /// Lie un texte lisible (`:blob:`) à sa syntaxe (`<:blob:id>`) pour l'envoi.
    pub(super) fn input_link(&mut self, shown: String, syntax: String) -> bool {
        self.input.draft.link(shown, syntax)
    }
}

/// Entoure (ou libère, si elle l'est déjà) la sélection `start..end`
/// (en caractères) de `mark`. Renvoie le texte et la sélection qui suit le
/// même passage. `None` : sélection vide ou hors du texte.
pub(super) fn wrap_selection(text: &str, start: usize, end: usize, mark: &str) -> Option<(String, usize, usize)> {
    let (start, end) = (start.min(end), start.max(end));
    let byte = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    if start == end || end > text.chars().count() {
        return None;
    }
    let (a, b) = (byte(start), byte(end));
    let (before, sel, after) = (&text[..a], &text[a..b], &text[b..]);
    let n = mark.chars().count();
    // « * » collé à « ** » : c'est du gras, pas de l'italique à retirer.
    let lone = |around: &str, end: bool| mark != "*" || !(if end { around.ends_with("**") } else { around.starts_with("**") });
    // Marques dans la sélection, ou juste autour : on les retire.
    if sel.len() > 2 * mark.len() && sel.starts_with(mark) && sel.ends_with(mark) {
        let inner = &sel[mark.len()..sel.len() - mark.len()];
        return Some((format!("{before}{inner}{after}"), start, end - 2 * n));
    }
    if before.ends_with(mark) && after.starts_with(mark) && lone(before, true) && lone(after, false) {
        return Some((format!("{}{sel}{}", &before[..before.len() - mark.len()], &after[mark.len()..]), start - n, end - n));
    }
    Some((format!("{before}{mark}{sel}{mark}{after}"), start + n, end + n))
}

impl App {
    /// Ctrl+B, Ctrl+I, Ctrl+U sur le texte sélectionné de la saisie : gras,
    /// italique, souligné (comme Discord). Sans sélection, les touches
    /// gardent leur rôle général (boîte de réception, liste des membres).
    pub(super) fn format_keys(&mut self, ui: &egui::Ui) {
        let id = composer_id();
        if !ui.memory(|m| m.has_focus(id)) {
            return;
        }
        let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) else { return };
        let Some(range) = state.cursor.char_range().filter(|r| r.primary.index != r.secondary.index) else { return };
        let mark = ui.input_mut(|i| [(Key::B, "**"), (Key::I, "*"), (Key::U, "__")].into_iter().find(|(k, _)| i.consume_key(egui::Modifiers::COMMAND, *k)).map(|(_, m)| m));
        let Some(mark) = mark else { return };
        let Some((text, a, b)) = wrap_selection(&self.input.draft.text, range.primary.index.0, range.secondary.index.0, mark) else { return };
        self.input.draft.text = text;
        self.input.cache = None;
        self.input.recount();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
        egui::TextEdit::store_state(ui.ctx(), id, state);
    }
}

/// Barre de mise en forme affichée : passage visé (en caractères), point
/// d'ancrage (haut du début de la sélection) et place de la barre.
#[derive(Clone, Copy)]
struct FormatBar {
    range: (usize, usize),
    anchor: egui::Pos2,
    rect: egui::Rect,
}

fn format_bar_id() -> Id {
    Id::unique("ferrocord.saisie.mise-en-forme")
}

/// Boutons de la barre : marque, texte du bouton, nom lu et affiché au survol.
const FORMATS: [(&str, &str, crate::i18n::Text); 5] = [("**", "B", ct::FMT_BOLD), ("*", "I", ct::FMT_ITALIC), ("~~", "S", ct::FMT_STRIKE), ("`", "<>", ct::FMT_CODE), ("||", "||", ct::FMT_SPOILER)];

impl App {
    /// Barre de mise en forme au-dessus du texte sélectionné dans la saisie :
    /// gras, italique, barré, code, spoiler. Un bouton entoure la sélection
    /// de sa marque, ou la retire si elle y est déjà (`wrap_selection`).
    fn format_bar(&mut self, ui: &egui::Ui, id: Id, galley: &egui::Galley, galley_pos: egui::Pos2, cursor: Option<egui::text::CCursorRange>, t: &Tokens) {
        let ctx = ui.ctx().clone();
        let kept: Option<FormatBar> = ctx.data(|d| d.get_temp(format_bar_id()));
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        let over = kept.is_some_and(|k| pointer.is_some_and(|p| k.rect.expand(4.0).contains(p)));
        let selected = cursor.filter(|r| r.primary.index != r.secondary.index && ui.memory(|m| m.has_focus(id)));
        let bar = match selected {
            // Pendant que la sélection se fait à la souris, la barre attend.
            Some(_) if !over && ctx.input(|i| i.pointer.primary_down()) => None,
            Some(r) => {
                let first = if r.primary.index <= r.secondary.index { r.primary } else { r.secondary };
                let at = galley.pos_from_cursor(first).translate(galley_pos.to_vec2());
                Some(FormatBar { range: (r.primary.index.0, r.secondary.index.0), anchor: at.left_top(), rect: kept.map_or(egui::Rect::NOTHING, |k| k.rect) })
            }
            // Le clic sur la barre retire le clavier au champ : elle reste tant que le pointeur est dessus.
            None => kept.filter(|_| over),
        };
        let Some(mut bar) = bar else {
            if kept.is_some() {
                ctx.data_mut(|d| d.remove::<FormatBar>(format_bar_id()));
            }
            return;
        };
        let lang = self.lang;
        let mut picked = None;
        let height = super::widgets::button_height(t);
        let pos = egui::pos2(bar.anchor.x, bar.anchor.y - height - 2.0 * t.spacing.item_y - 4.0);
        let area = egui::Area::new(format_bar_id()).order(egui::Order::Foreground).fixed_pos(pos).constrain_to(ctx.content_rect()).show(&ctx, |ui| {
            egui::Frame::new().fill(t.colors.bg3).corner_radius(t.r_control()).stroke(egui::Stroke::new(t.shapes.border.max(1.0), t.colors.border)).inner_margin(egui::Margin::same(t.spacing.item_y as i8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = t.spacing.item_y;
                    for (mark, glyph, name) in FORMATS {
                        let text = match mark {
                            "**" => RichText::new(glyph).strong(),
                            "*" => RichText::new(glyph).italics(),
                            "~~" => RichText::new(glyph).strikethrough(),
                            _ => RichText::new(glyph).monospace(),
                        };
                        let b = ui.add(egui::Button::new(text.color(t.colors.text_strong)).frame(false).min_size(egui::Vec2::splat(height)));
                        super::a11y::name(ui.ctx(), b.id, name.get(lang));
                        if b.on_hover_text(name.get(lang)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            picked = Some(mark);
                        }
                    }
                });
            });
        });
        bar.rect = area.response.rect;
        if let Some(mark) = picked
            && let Some((text, a, b)) = wrap_selection(&self.input.draft.text, bar.range.0, bar.range.1, mark)
        {
            self.input.draft.text = text;
            self.input.cache = None;
            self.input.recount();
            bar.range = (a, b);
            let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
            egui::TextEdit::store_state(&ctx, id, state);
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(format_bar_id(), bar));
    }
}

fn composer_id() -> Id {
    Id::unique("composer")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_wrapped_and_unwrapped() {
        assert_eq!(wrap_selection("un deux", 3, 7, "**"), Some(("un **deux**".into(), 5, 9)));
        assert_eq!(wrap_selection("un **deux**", 9, 5, "**"), Some(("un deux".into(), 3, 7)), "marques autour, sélection à l'envers");
        assert_eq!(wrap_selection("**été**", 0, 7, "**"), Some(("été".into(), 0, 3)), "marques dans la sélection");
        assert_eq!(wrap_selection("**a**", 2, 3, "*"), Some(("***a***".into(), 3, 4)), "italique sur du gras : rien n'est retiré");
        assert_eq!(wrap_selection("été", 1, 2, "__"), Some(("é__t__é".into(), 3, 4)));
        assert_eq!(wrap_selection("abc", 1, 1, "*"), None);
        assert_eq!(wrap_selection("abc", 1, 9, "*"), None);
    }

    #[test]
    fn durations() {
        assert_eq!(duration(Lang::Fr, 6_200), "7\u{a0}s");
        assert_eq!(duration(Lang::En, 65_000), "1 min 5 s");
        assert_eq!(duration(Lang::Fr, 9_000_000), "2\u{a0}h 30\u{a0}min");
        assert_eq!(duration(Lang::En, -5), "0 s");
    }

    #[test]
    fn typing_wording() {
        assert_eq!(typing_text(Lang::Fr, &["Alice"]), "Alice écrit…");
        assert_eq!(typing_text(Lang::En, &["Alice", "Bob"]), "Alice and Bob are typing…");
        assert_eq!(typing_text(Lang::Fr, &["A", "B", "C"]), "A, B et C écrivent…");
        assert_eq!(typing_text(Lang::En, &["A", "B", "C", "D"]), "Several people are typing…");
    }

    use crate::state::model::{Channel, ChannelKind, Guild, User};
    use crate::state::{Event, Store};

    const GUILD: u64 = 9;
    const CHAN: u64 = 100;
    const ME: u64 = 1;

    struct Offline;

    impl super::super::Backend for Offline {
        fn set_wake(&mut self, _: super::super::Wake) {}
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

    /// Application sans fenêtre sur `CHAN` ; les commandes restent dans le magasin.
    struct Harness {
        app: App,
        time: f64,
        /// Modificateurs tenus pendant les images (Ctrl pour les gestes de collage).
        mods: egui::Modifiers,
    }

    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            let mut store = Store::new();
            let chan = |id: u64| Channel { id, name: format!("s{id}"), kind: ChannelKind::Text, position: id as i32, parent: None, overwrites: Some(Vec::new()), slowmode: 0 };
            let guild = Guild::new(GUILD, "G".into(), vec![chan(CHAN), chan(CHAN + 1)]);
            store.apply(Event::Ready { me: User::new(ME, "Moi".into()), guilds: vec![guild], dms: Vec::new() });
            store.select_guild(GUILD);
            store.take_commands();
            let images = crate::images::Images::disabled(ctx.clone());
            let mut app = App::with_context(ctx, super::super::tests::offline_boot(Box::new(Offline), store, images));
            app.theme = Tokens::default();
            Harness { app, time: 0.0, mods: egui::Modifiers::NONE }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let ctx = self.app.ctx.clone();
            let mut events = events;
            if self.mods != egui::Modifiers::NONE {
                events.insert(0, egui::Event::ModifiersChanged(self.mods));
            }
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            self.time += 1.0 / 60.0;
            let mut out = ctx.run_ui(input, |ui| self.app.main_ui(ui));
            out.textures_delta.clear();
            out
        }

        fn key(&mut self, key: Key, shift: bool) {
            let ev = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { shift, ..Default::default() } };
            self.frame(vec![ev]);
        }

        fn sent(&mut self) -> Vec<Cmd> {
            self.app.store.take_commands().into_iter().filter(|c| matches!(c, Cmd::Send { .. } | Cmd::Typing { .. })).collect()
        }
    }

    fn content(c: &Cmd) -> Option<&str> {
        match c {
            Cmd::Send { content, .. } => Some(content),
            _ => None,
        }
    }

    #[test]
    fn enter_sends_and_shift_enter_adds_a_line() {
        let mut h = Harness::new();
        h.app.set_composer_text("bonjour");
        h.frame(Vec::new());
        h.key(Key::Enter, true);
        assert_eq!(h.app.composer_text(), "bonjour\n");
        h.frame(vec![egui::Event::Text("à tous".into())]);
        h.sent();
        h.key(Key::Enter, false);
        let sent = h.sent();
        assert_eq!(sent.iter().filter_map(content).collect::<Vec<_>>(), vec!["bonjour\nà tous"]);
        assert_eq!(h.app.composer_text(), "");
    }

    /// Bouton d'envoi : absent par défaut ; une fois le réglage local posé, un clic envoie le
    /// message comme la touche Entrée et vide la saisie.
    #[test]
    fn the_send_button_is_absent_by_default_and_sends_on_click() {
        use crate::ui::tests::find;
        let label = crate::i18n::table::s::t::SEND_MESSAGE.get(Lang::Fr);
        let mut h = Harness::new();
        h.app.ctx.enable_accesskit();
        h.app.set_composer_text("bonjour");
        h.frame(Vec::new());
        let out = h.frame(Vec::new());
        assert!(find(&out, label).is_none(), "pas de bouton d'envoi par défaut");
        h.app.local.prefs.send_button = true;
        h.frame(Vec::new());
        let out = h.frame(Vec::new());
        let at = find(&out, label).expect("bouton d'envoi").center();
        h.sent();
        h.frame(vec![egui::Event::PointerMoved(at), press(at, true)]);
        h.frame(vec![press(at, false)]);
        h.frame(Vec::new());
        let sent = h.sent();
        assert_eq!(sent.iter().filter_map(content).collect::<Vec<_>>(), vec!["bonjour"], "{sent:?}");
        assert_eq!(h.app.composer_text(), "");
    }

    #[test]
    fn typing_is_signalled_at_most_every_eight_seconds_unless_disabled() {
        let mut h = Harness::new();
        h.app.set_composer_text("");
        h.frame(Vec::new());
        h.frame(vec![egui::Event::Text("a".into())]);
        h.frame(vec![egui::Event::Text("b".into())]);
        assert_eq!(h.sent(), vec![Cmd::Typing { channel_id: CHAN }]);
        // Envoyé : le prochain caractère repart.
        h.key(Key::Enter, false);
        h.sent();
        h.frame(vec![egui::Event::Text("c".into())]);
        assert_eq!(h.sent(), vec![Cmd::Typing { channel_id: CHAN }]);
        // Réglage coupé : rien.
        h.app.input.clear();
        h.app.theme.layout.typing = TypingSignal::Never;
        h.app.set_composer_text("");
        h.frame(Vec::new());
        h.frame(vec![egui::Event::Text("d".into())]);
        assert!(h.sent().is_empty());
    }

    /// Suggestions d'autocollants (F17) : un mot seul qui commence le nom
    /// d'un autocollant du serveur le propose ; un clic l'envoie et vide la
    /// saisie ; la croix l'écarte pour ce mot ; le réglage coupe tout.
    #[test]
    fn sticker_is_suggested_for_the_typed_word_and_sent_on_click() {
        use crate::state::emoji::{GuildSticker, StickerEvent, StickerFormat};
        let mut h = Harness::new();
        let stickers = vec![GuildSticker { id: 77, name: "Coucou".into(), format: StickerFormat::Png, available: true, tags: "wave".into() }];
        h.app.store.apply(Event::Stickers(StickerEvent::Guild { guild_id: GUILD, stickers }));
        let shown = |h: &Harness| super::super::sticker_hints::shown(&h.app.ctx);
        let click = |h: &mut Harness, at: egui::Pos2| {
            h.frame(vec![egui::Event::PointerMoved(at)]);
            h.frame(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
            h.frame(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
            h.frame(Vec::new());
        };
        h.app.set_composer_text("bonjour cou");
        h.frame(Vec::new());
        h.frame(Vec::new());
        assert!(shown(&h).is_none(), "deux mots : rien");
        h.app.set_composer_text("wav");
        h.frame(Vec::new());
        h.frame(Vec::new());
        assert!(shown(&h).is_some(), "étiquette");
        // La croix (à droite) écarte la suggestion pour ce mot.
        let r = shown(&h).unwrap();
        click(&mut h, egui::pos2(r.right() - 18.0, r.center().y));
        assert!(shown(&h).is_none());
        assert_eq!(h.app.composer_text(), "wav");
        // Réglage coupé : rien ; remis : la suggestion revient pour un autre mot.
        h.app.local.prefs.sticker_hints = false;
        h.app.set_composer_text("cou");
        h.frame(Vec::new());
        h.frame(Vec::new());
        assert!(shown(&h).is_none());
        h.app.local.prefs.sticker_hints = true;
        h.frame(Vec::new());
        h.frame(Vec::new());
        let r = shown(&h).expect("suggestion pour « cou »");
        h.app.store.take_commands();
        click(&mut h, egui::pos2(r.left() + 30.0, r.center().y));
        let sent = h.app.store.take_commands();
        assert!(sent.iter().any(|c| matches!(c, Cmd::Social(crate::state::social::SocialCmd::Send { kind: crate::state::social::SendKind::Sticker { sticker_id: 77 }, .. }))), "{sent:?}");
        assert_eq!(h.app.composer_text(), "");
        assert!(shown(&h).is_none());
    }

    fn focused(app: &App) -> bool {
        app.ctx.memory(|m| m.has_focus(composer_id()))
    }

    /// Nœud du bouton dont le nom contient `label` (la ligne d'un salon ou
    /// d'un MP) : son identifiant et son centre.
    fn row(app: &mut App, label: &str) -> (egui::accesskit::NodeId, egui::Pos2) {
        use crate::ui::tests::frame;
        let mut out = frame(app, Vec::new());
        for _ in 0..3 {
            out = frame(app, Vec::new());
        }
        let update = out.platform_output.accesskit_update.as_ref().expect("arbre d'accessibilité");
        let (id, node) = update.nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.contains(label))).unwrap_or_else(|| panic!("ligne « {label} » introuvable"));
        let b = node.bounds().expect("bornes");
        (*id, egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
    }

    fn click_row(app: &mut App, label: &str) {
        use crate::ui::tests::frame;
        let (_, at) = row(app, label);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(app, vec![egui::Event::PointerMoved(at), button(true)]);
        frame(app, vec![button(false)]);
        // L'image du clic ne donne pas le clavier ; la suivante, si.
        frame(app, Vec::new());
        frame(app, Vec::new());
    }

    /// Clic sur une conversation (salon ou MP) : la saisie a le clavier sans
    /// clic de plus, et ce qu'on tape y arrive. Vaut aussi pour la
    /// conversation déjà affichée.
    #[test]
    fn a_clicked_conversation_takes_the_keyboard() {
        use crate::ui::tests::frame;
        let mut app = crate::ui::keys::tests::app();
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert!(!focused(&app), "rien n'a le clavier à l'ouverture");
        click_row(&mut app, "hors-sujet");
        assert_eq!(app.store.channel, Some(11));
        assert!(focused(&app), "salon choisi au clic");
        assert!(!app.keyboard_awaited());
        frame(&mut app, vec![egui::Event::Text("salut".into())]);
        assert_eq!(app.composer_text(), "salut");

        // Un MP, depuis la liste des messages privés.
        app.store.select_dms();
        click_row(&mut app, "Alice");
        assert_eq!(app.store.channel, Some(50));
        assert!(focused(&app), "MP choisi au clic");
        frame(&mut app, vec![egui::Event::Text("coucou".into())]);
        assert_eq!(app.composer_text(), "coucou");

        // Le même MP, le clavier parti ailleurs : un clic sur sa ligne le ramène.
        app.ctx.memory_mut(|m| m.surrender_focus(composer_id()));
        frame(&mut app, Vec::new());
        assert!(!focused(&app));
        click_row(&mut app, "Alice");
        assert!(focused(&app), "conversation déjà affichée");
    }

    /// Ligne activée au clavier ou par un lecteur d'écran : la conversation
    /// s'ouvre, le clavier reste dans la liste pour continuer à la parcourir.
    #[test]
    fn a_conversation_opened_without_the_mouse_leaves_the_keyboard_alone() {
        use crate::ui::tests::frame;
        use egui::accesskit::{Action, ActionRequest, TreeId};
        let mut app = crate::ui::keys::tests::app();
        let (id, _) = row(&mut app, "hors-sujet");
        frame(&mut app, vec![egui::Event::AccessKitActionRequest(ActionRequest { action: Action::Click, target_tree: TreeId::ROOT, target_node: id, data: None })]);
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert_eq!(app.store.channel, Some(11));
        assert!(!focused(&app) && !app.keyboard_awaited());
    }

    /// MP à créer, demandé depuis un salon : la saisie du salon resté à
    /// l'écran ne prend pas le clavier (on y écrivait par erreur, audit
    /// 0.1.53) ; celle du MP le prend à son arrivée.
    #[test]
    fn a_dm_still_to_create_leaves_the_shown_channel_alone() {
        use crate::state::{DmKnown, Event};
        use crate::ui::tests::frame;
        let mut app = crate::ui::keys::tests::app();
        frame(&mut app, Vec::new());
        // « Envoyer un message » à quelqu'un sans MP, depuis le salon 10 : la
        // création part, le salon reste à l'écran en attendant.
        app.store.message_user(7);
        app.type_to(7);
        for _ in 0..3 {
            frame(&mut app, Vec::new());
        }
        assert_eq!(app.store.channel, Some(10));
        assert!(!focused(&app), "la saisie du salon n'est pas celle qu'on a demandée");
        assert!(app.keyboard_awaited());
        // Un autre MP affiché entre-temps ne la prend pas non plus.
        app.open_channel(50);
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert!(!focused(&app) && app.keyboard_awaited(), "autre correspondant");

        // Le MP arrive : il s'affiche, et sa saisie a le clavier.
        app.store.people.lock().note_dm(7, 51);
        app.store.apply(Event::DmUpsert { dm: crate::state::model::Dm::new(51, "Bob".into(), 51), known: DmKnown::ALL });
        app.store.apply(Event::DmOpened { channel_id: 51 });
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert_eq!(app.store.channel, Some(51));
        assert!(focused(&app) && !app.keyboard_awaited());

        // MP déjà connu : ouvert tout de suite, le clavier suit.
        app.open(Some(9), 10);
        app.ctx.memory_mut(|m| m.surrender_focus(composer_id()));
        frame(&mut app, Vec::new());
        assert!(!focused(&app));
        app.store.message_user(7);
        app.type_to(7);
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert_eq!(app.store.channel, Some(51));
        assert!(focused(&app) && !app.keyboard_awaited());
    }

    /// Trois façons de connaître le correspondant d'un MP, selon le chemin
    /// par lequel il est arrivé : chacune suffit.
    #[test]
    fn a_dm_is_known_by_its_peer() {
        use crate::state::model::Dm;
        let mut app = crate::ui::keys::tests::app();
        assert!(!app.store.is_dm_with(50, 7));
        app.store.people.lock().note_dm(7, 50);
        assert!(app.store.is_dm_with(50, 7) && !app.store.is_dm_with(50, 8) && !app.store.is_dm_with(10, 7));
        app.store.dms.push(Dm { recipients: vec![(8, "Bob".into())], ..Dm::new(52, "Bob".into(), 52) });
        assert!(app.store.is_dm_with(52, 8) && !app.store.is_dm_with(52, 7));
        app.store.dms.push(Dm { recipients: vec![(8, "Bob".into()), (7, "Zoé".into())], ..Dm::new(53, "groupe".into(), 53) });
        assert!(!app.store.is_dm_with(53, 8), "un groupe n'est le MP de personne");
    }

    /// Conversation pas encore affichée (page Amis) : la demande attend que
    /// sa saisie apparaisse, puis s'efface. Trop tard, elle est oubliée.
    #[test]
    fn the_keyboard_waits_for_the_conversation_to_show() {
        use crate::ui::tests::frame;
        let mut app = crate::ui::keys::tests::app();
        app.store.select_dms();
        frame(&mut app, Vec::new());
        app.type_here();
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert!(app.keyboard_awaited() && !focused(&app), "pas de saisie à l'écran");
        app.open_channel(50);
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert!(focused(&app) && !app.keyboard_awaited());

        // Délai passé : la saisie ne prend plus le clavier toute seule.
        app.ctx.memory_mut(|m| m.surrender_focus(composer_id()));
        app.input.type_soon = Some(TypeSoon { until: Instant::now(), dm_with: None });
        frame(&mut app, Vec::new());
        frame(&mut app, Vec::new());
        assert!(!focused(&app) && !app.keyboard_awaited());
    }

    #[test]
    fn drafts_follow_the_channel() {
        let mut h = Harness::new();
        h.app.set_composer_text("à finir");
        h.frame(Vec::new());
        h.app.store.select_channel(CHAN + 1);
        h.frame(Vec::new());
        assert_eq!(h.app.composer_text(), "");
        assert!(h.app.input.has_draft(CHAN) && !h.app.input.has_draft(CHAN + 1));
        h.app.store.select_channel(CHAN);
        h.frame(Vec::new());
        assert_eq!(h.app.composer_text(), "à finir");
        assert!(!h.app.input.has_draft(CHAN));
    }

    #[test]
    fn suggestion_is_inserted_readable_and_sent_as_syntax() {
        let mut h = Harness::new();
        h.app.set_composer_text("salut @Mo");
        h.frame(Vec::new());
        h.frame(Vec::new());
        assert!(h.app.input.popup_open);
        h.key(Key::Enter, false);
        assert_eq!(h.app.composer_text(), "salut @Moi ");
        assert!(h.sent().iter().all(|c| content(c).is_none()), "Entrée choisit, n'envoie pas");
        h.frame(Vec::new());
        h.key(Key::Enter, false);
        assert_eq!(h.sent().iter().filter_map(content).collect::<Vec<_>>(), vec!["salut <@1>"]);
        // Échap ferme la liste sans rien insérer.
        h.app.set_composer_text("@Mo");
        h.frame(Vec::new());
        h.frame(Vec::new());
        h.key(Key::Escape, false);
        h.frame(Vec::new());
        assert!(!h.app.input.popup_open);
        assert_eq!(h.app.composer_text(), "@Mo");
    }

    /// Réponse en préparation et autocomplétion ouverte : le premier Échap
    /// ferme la liste, le second annule la réponse.
    #[test]
    fn escape_closes_the_popup_before_the_reply() {
        let mut h = Harness::new();
        h.app.set_composer_text("@Mo");
        h.frame(Vec::new());
        // Après la première image (qui oublie les actions d'un autre compte).
        h.app.actions.reply = Some(super::super::msg_actions::ReplyDraft { channel_id: CHAN, message_id: 1, author: "Moi".into(), mention: true });
        h.frame(Vec::new());
        assert!(h.app.input.popup_open);
        h.key(Key::Escape, false);
        h.frame(Vec::new());
        assert!(!h.app.input.popup_open);
        assert!(h.app.actions.reply.is_some(), "la réponse reste");
        assert!(h.app.ctx.memory(|m| m.has_focus(composer_id())), "la saisie garde le focus");
        h.key(Key::Escape, false);
        h.frame(Vec::new());
        assert!(h.app.actions.reply.is_none());
        assert_eq!(h.app.composer_text(), "@Mo");
    }

    #[test]
    fn too_long_or_slowmode_is_refused_and_explained() {
        let mut h = Harness::new();
        h.app.set_composer_text(&"é".repeat(MESSAGE_MAX + 1));
        h.frame(Vec::new());
        h.key(Key::Enter, false);
        assert!(h.sent().iter().all(|c| content(c).is_none()));
        assert_eq!(h.app.composer_text().chars().count(), MESSAGE_MAX + 1);
        assert!(h.app.notice().is_some());
        // Mode lent : le premier part, le second attend.
        if let Some(c) = h.app.store.guilds[0].channels.iter_mut().find(|c| c.id == CHAN) {
            c.slowmode = 60;
        }
        h.app.toast = None;
        h.app.set_composer_text("un");
        h.frame(Vec::new());
        h.key(Key::Enter, false);
        h.app.set_composer_text("deux");
        h.frame(Vec::new());
        h.key(Key::Enter, false);
        assert_eq!(h.sent().iter().filter_map(content).collect::<Vec<_>>(), vec!["un"]);
        assert_eq!(h.app.composer_text(), "deux");
        assert!(h.app.notice().is_some_and(|n| n.contains("Mode lent") || n.contains("Slowmode")), "{:?}", h.app.notice());
    }

    /// Pièces jointes (lot T8) : préparées hors du fil d'interface, envoyées
    /// avec le texte par Entrée ; un fichier trop gros reste dans la saisie.
    #[test]
    fn attachments_are_sent_with_the_text_or_kept_when_refused() {
        use crate::state::upload::{UploadCmd, DEFAULT_LIMIT};
        let mut h = Harness::new();
        h.app.set_composer_text("");
        h.frame(Vec::new());
        h.app.attach_bytes("a.txt", b"bonjour".to_vec());
        let start = Instant::now();
        while h.app.attachment_names().is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
            h.frame(Vec::new());
        }
        assert_eq!(h.app.attachment_names(), vec!["a.txt"]);
        // Fichiers seuls : Entrée envoie quand même.
        h.key(Key::Enter, false);
        let cmds = h.app.store.take_commands();
        let sent: Vec<_> = cmds.iter().filter_map(|c| if let Cmd::Upload(UploadCmd::Send { content, files, .. }) = c { Some((content.clone(), files.len())) } else { None }).collect();
        assert_eq!(sent, vec![(String::new(), 1)]);
        assert!(h.app.attachment_names().is_empty());
        // Trop gros pour le compte (profil connu, sans Nitro) : rien ne part.
        h.app.store.apply(Event::Account(crate::state::usersettings::AccountEvent::Profile(Ok(Default::default()))));
        h.app.attach_bytes("gros.bin", vec![0; DEFAULT_LIMIT as usize + 1]);
        let start = Instant::now();
        while h.app.attachment_names().is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
            h.frame(Vec::new());
        }
        h.app.set_composer_text("avec texte");
        h.frame(Vec::new());
        h.key(Key::Enter, false);
        assert!(h.app.store.take_commands().iter().all(|c| !matches!(c, Cmd::Upload(_))));
        assert_eq!(h.app.attachment_names(), vec!["gros.bin"]);
        assert_eq!(h.app.composer_text(), "avec texte");
        assert!(h.app.notice().is_some_and(|n| n.contains("gros.bin")), "{:?}", h.app.notice());
    }

    #[test]
    fn plain_enter_only() {
        let key = |shift| egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { shift, ..Default::default() } };
        let mut i = egui::InputState::default();
        i.events = vec![key(true)];
        assert!(!take_plain_key(&mut i, Key::Enter));
        assert_eq!(i.events.len(), 1);
        i.events = vec![key(false)];
        assert!(take_plain_key(&mut i, Key::Enter));
        assert!(i.events.is_empty());
    }

    // ------------------------------------------------------------ lot L116 : saisie

    /// Réglages synchronisés lus (`Some`, avec « Convertir les émoticônes » à `on`) ou pas encore reçus (`None`).
    fn convert_setting(h: &mut Harness, on: Option<bool>) {
        use crate::state::usersettings::schema::{Key as SKey, SValue};
        use crate::state::usersettings::AccountEvent;
        let Some(on) = on else { return };
        h.app.store.apply(Event::Account(AccountEvent::Proto { bytes: Some(Vec::new()), partial: false }));
        if !on {
            h.app.store.account.write(SKey::ConvertEmoticons, SValue::Bool(false)).expect("écriture du réglage");
        }
    }

    /// Ce qui part quand on envoie `draft` avec ce réglage.
    fn sent_text(setting: Option<bool>, draft: &str) -> String {
        let mut h = Harness::new();
        convert_setting(&mut h, setting);
        h.app.set_composer_text(draft);
        h.frame(Vec::new());
        h.key(Key::Enter, false);
        h.sent().iter().filter_map(content).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn emoticons_are_converted_on_send_when_the_setting_is_on() {
        assert_eq!(sent_text(Some(true), "bonjour :)"), "bonjour \u{1f642}");
        assert_eq!(sent_text(Some(true), "à demain ;) <3"), "à demain \u{1f609} \u{2764}\u{fe0f}");
    }

    #[test]
    fn emoticons_stay_as_typed_when_off_unread_or_in_code() {
        assert_eq!(sent_text(Some(false), "bonjour :)"), "bonjour :)");
        assert_eq!(sent_text(None, "bonjour :)"), "bonjour :)", "réglages pas encore reçus : on ne réécrit rien");
        assert_eq!(sent_text(Some(true), "`:)`"), "`:)`");
        assert_eq!(sent_text(Some(true), "```\n:)\n```"), "```\n:)\n```");
    }

    #[test]
    fn conversion_keeps_the_builtin_command_text() {
        assert_eq!(sent_text(Some(true), "/shrug :)"), "\u{1f642} ¯\\\\_(\u{30c4})\\_/¯");
    }

    /// Un message à moi dans `CHAN` : `content` est son texte.
    fn own_message(h: &mut Harness, content: &str) {
        use crate::state::model::Message;
        let m = Message {
            id: 5,
            channel_id: CHAN,
            guild_id: Some(GUILD),
            author_id: ME,
            author: "Moi".into(),
            author_avatar: crate::state::model::Avatar::default_for(ME),
            content: content.into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        };
        h.app.store.apply(Event::History { channel_id: CHAN, before: None, messages: vec![m] });
        h.app.store.take_commands();
    }

    fn edit_with(setting: Option<bool>, original: &str, edited: &str) -> Vec<Cmd> {
        use super::super::msg_actions::{Action, EditDraft};
        let mut h = Harness::new();
        convert_setting(&mut h, setting);
        own_message(&mut h, original);
        h.app.actions.edit = Some(EditDraft { channel_id: CHAN, message_id: 5, text: edited.into(), focus: false });
        h.app.apply_action(CHAN, Action::SaveEdit);
        h.app.store.take_commands()
    }

    #[test]
    fn edited_text_is_converted_and_an_unchanged_one_sends_nothing() {
        use crate::state::social::SocialCmd;
        let sent = edit_with(Some(true), "a :)", "b :)");
        assert!(matches!(&sent[..], [Cmd::Social(SocialCmd::Edit { content, .. })] if content == "b \u{1f642}"), "{sent:?}");
        assert!(edit_with(Some(true), "a :)", "a :)").is_empty(), "texte resté identique : rien ne part");
        let sent = edit_with(Some(false), "a :)", "b :)");
        assert!(matches!(&sent[..], [Cmd::Social(SocialCmd::Edit { content, .. })] if content == "b :)"), "{sent:?}");
    }

    fn press(at: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    /// Un clic sur « + » ouvre le menu ; un double-clic demande le choix de fichiers, une fois,
    /// et laisse le menu fermé. Les temps sont donnés : le délai du double-clic ne dépend pas de la machine.
    #[cfg(windows)]
    #[test]
    fn double_click_on_plus_chooses_files_and_leaves_the_menu_closed() {
        use crate::ui::tests::frame_with;
        let mut app = crate::ui::keys::tests::app();
        let (_, at) = row(&mut app, crate::i18n::table::ff::t::PLUS_TIP.get(Lang::Fr));
        let open = |app: &App| egui::Popup::is_id_open(&app.ctx, super::super::composer_plus::menu_id());
        let mut time = 1000.0;
        let mut step = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.02;
            frame_with(app, |raw| {
                raw.time = Some(time);
                raw.events = events;
            });
        };
        step(&mut app, vec![egui::Event::PointerMoved(at)]);
        step(&mut app, vec![press(at, true)]);
        step(&mut app, vec![press(at, false)]);
        step(&mut app, Vec::new());
        assert!(open(&app), "un clic ouvre le menu");
        assert_eq!(app.uploads.picks, 0);
        step(&mut app, vec![press(at, true)]);
        step(&mut app, vec![press(at, false)]);
        step(&mut app, Vec::new());
        assert_eq!(app.uploads.picks, 1, "le double-clic demande le choix de fichiers");
        assert!(!open(&app), "le menu ne reste pas ouvert derrière");
    }

    /// Dans un MP, le bouton des autocollants et l'onglet du sélecteur sont là.
    #[test]
    fn sticker_button_and_tab_exist_in_a_direct_message() {
        use crate::ui::tests::{find, frame};
        let mut app = crate::ui::keys::tests::app();
        app.store.select_dms();
        click_row(&mut app, "Alice");
        assert_eq!(app.store.channel, Some(50));
        let out = frame(&mut app, Vec::new());
        let button = find(&out, crate::i18n::table::gifs::t::OPEN_STICKERS.get(Lang::Fr)).expect("bouton des autocollants dans un MP");
        let at = button.center();
        frame(&mut app, vec![egui::Event::PointerMoved(at), press(at, true)]);
        frame(&mut app, vec![press(at, false)]);
        frame(&mut app, Vec::new());
        let out = frame(&mut app, Vec::new());
        assert!(find(&out, crate::i18n::table::emoji::t::TAB_STICKERS.get(Lang::Fr)).is_some(), "l'onglet des autocollants existe, même sans aucun autocollant");
    }

    /// Sans Nitro, la case d'un autocollant d'un autre serveur est grisée et ne produit aucun envoi ;
    /// celle d'un autocollant du salon part.
    #[test]
    fn a_locked_sticker_cannot_be_picked() {
        use crate::state::emoji::{GuildSticker, StickerEvent, StickerFormat};
        use crate::state::social::{SendKind, SocialCmd};
        use crate::state::usersettings::{AccountEvent, Profile};
        let mut h = Harness::new();
        h.app.ctx.enable_accesskit();
        let st = |id: u64, name: &str| GuildSticker { id, name: name.into(), format: StickerFormat::Png, available: true, tags: String::new() };
        h.app.store.guilds.push(Guild::new(8, "Beta".into(), Vec::new()));
        h.app.store.apply(Event::Stickers(StickerEvent::Guild { guild_id: GUILD, stickers: vec![st(71, "Libre")] }));
        h.app.store.apply(Event::Stickers(StickerEvent::Guild { guild_id: 8, stickers: vec![st(70, "Verrou")] }));
        h.app.store.apply(Event::Account(AccountEvent::Profile(Ok(Profile { premium: 0, ..Default::default() }))));
        h.app.open_sticker_picker();
        for _ in 0..3 {
            h.frame(Vec::new());
        }
        let out = h.frame(Vec::new());
        let center = |label: &str| crate::ui::tests::find(&out, label).unwrap_or_else(|| panic!("« {label} » absent")).center();
        let (locked, free) = (center("Verrou"), center("Libre"));
        h.app.store.take_commands();
        h.frame(vec![egui::Event::PointerMoved(locked), press(locked, true)]);
        h.frame(vec![press(locked, false)]);
        h.frame(Vec::new());
        let sent = h.app.store.take_commands();
        assert!(!sent.iter().any(|c| matches!(c, Cmd::Social(SocialCmd::Send { kind: SendKind::Sticker { .. }, .. }))), "{sent:?}");
        h.frame(vec![egui::Event::PointerMoved(free), press(free, true)]);
        h.frame(vec![press(free, false)]);
        h.frame(Vec::new());
        let sent = h.app.store.take_commands();
        assert!(sent.iter().any(|c| matches!(c, Cmd::Social(SocialCmd::Send { kind: SendKind::Sticker { sticker_id: 71 }, .. }))), "{sent:?}");
    }

    // ---- Fichiers copiés dans l'Explorateur (Ctrl+V)

    fn ctrl_v_up() -> egui::Event {
        egui::Event::Key { key: Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::COMMAND }
    }

    /// Deux petits fichiers dans un dossier temporaire à part (un par essai).
    fn two_files(tag: &str) -> Vec<std::path::PathBuf> {
        let dir = std::env::temp_dir().join(format!("ferrocord-l116-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dossier temporaire");
        ["a.txt", "b.txt"]
            .iter()
            .map(|n| {
                let p = dir.join(n);
                std::fs::write(&p, n.as_bytes()).expect("fichier temporaire");
                p
            })
            .collect()
    }

    /// Un Harness dont le presse-papiers « contient » `copied`, Ctrl tenu.
    fn clipboard_harness(copied: Option<crate::platform::clipboard_files::Copied>) -> Harness {
        let mut h = Harness::new();
        h.app.uploads.fake_clipboard = copied;
        h.mods = egui::Modifiers::COMMAND;
        h.app.set_composer_text("");
        h.frame(Vec::new());
        h.frame(Vec::new());
        h
    }

    fn wait_for_files(h: &mut Harness, count: usize) -> Vec<String> {
        let t = Instant::now();
        while h.app.attachment_names().len() < count && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
            h.frame(Vec::new());
        }
        h.app.attachment_names()
    }

    fn toast_text(h: &Harness) -> Option<String> {
        h.app.toast.as_ref().map(|t| t.text.to_string())
    }

    /// Fichiers copiés dans l'Explorateur : aucun événement de collage, seul le relâchement de V se voit.
    #[test]
    fn ctrl_v_release_without_a_paste_event_joins_the_copied_files() {
        let copied = crate::platform::clipboard_files::Copied { paths: two_files("relache"), ..Default::default() };
        let mut h = clipboard_harness(Some(copied));
        h.frame(vec![ctrl_v_up()]);
        assert_eq!(h.app.uploads.clip_reads, 1, "une seule lecture du presse-papiers");
        let mut names = wait_for_files(&mut h, 2);
        names.sort();
        assert_eq!(names, ["a.txt", "b.txt"]);
        // Un relâchement de V sans Ctrl : pas un collage.
        h.mods = egui::Modifiers::NONE;
        h.frame(vec![egui::Event::Key { key: Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert_eq!(h.app.uploads.clip_reads, 1);
    }

    /// Le geste complet : le collage de l'enfoncement lit une fois, le relâchement ne relit pas,
    /// et le chemin offert en texte n'entre pas dans le champ.
    #[test]
    fn one_gesture_reads_the_clipboard_once_and_the_path_text_is_not_pasted() {
        let copied = crate::platform::clipboard_files::Copied { paths: two_files("geste"), ..Default::default() };
        let mut h = clipboard_harness(Some(copied));
        h.frame(vec![egui::Event::Paste("C:\\dossier\\a.txt".into())]);
        h.frame(vec![ctrl_v_up()]);
        h.frame(Vec::new());
        assert_eq!(h.app.uploads.clip_reads, 1);
        assert_eq!(wait_for_files(&mut h, 2).len(), 2);
        assert_eq!(h.app.composer_text(), "", "le chemin n'est pas collé");
        // Le geste suivant lit de nouveau.
        h.frame(vec![ctrl_v_up()]);
        assert_eq!(h.app.uploads.clip_reads, 2);
    }

    /// Pas de fichier copié : le texte collé suit son chemin.
    #[test]
    fn a_paste_without_files_inserts_the_text() {
        let mut h = clipboard_harness(None);
        h.frame(vec![egui::Event::Paste("bonjour".into())]);
        h.frame(Vec::new());
        assert_eq!(h.app.uploads.clip_reads, 1);
        assert_eq!(h.app.composer_text(), "bonjour");
        assert!(h.app.attachment_names().is_empty());
    }

    /// Plus de dix fichiers : rien n'est joint, le message du plateau plein est montré.
    #[test]
    fn more_than_ten_copied_files_join_nothing() {
        let copied = crate::platform::clipboard_files::Copied { too_many: true, ..Default::default() };
        let mut h = clipboard_harness(Some(copied));
        h.frame(vec![ctrl_v_up()]);
        std::thread::sleep(Duration::from_millis(100));
        h.frame(Vec::new());
        assert!(h.app.attachment_names().is_empty());
        assert_eq!(toast_text(&h).as_deref(), Some(crate::i18n::table::upload::t::TOO_MANY.get(h.app.lang)));
    }

    /// Un dossier copié est ignoré avec une note ; le fichier voisin est joint.
    #[test]
    fn a_copied_folder_is_skipped_with_a_note() {
        let paths = two_files("dossier");
        let copied = crate::platform::clipboard_files::Copied { paths: paths[..1].to_vec(), folders: true, ..Default::default() };
        let mut h = clipboard_harness(Some(copied));
        h.frame(vec![ctrl_v_up()]);
        assert_eq!(toast_text(&h).as_deref(), Some(crate::i18n::table::upload::t::FOLDERS_SKIPPED.get(h.app.lang)));
        assert_eq!(wait_for_files(&mut h, 1), ["a.txt"]);
    }

    /// « Coller » du menu : les fichiers trouvés sont joints (et signalés à l'appelant pour qu'il ne demande pas le texte).
    #[test]
    fn the_menu_paste_joins_files_before_asking_for_text() {
        let copied = crate::platform::clipboard_files::Copied { paths: two_files("menu"), ..Default::default() };
        let mut h = clipboard_harness(Some(copied));
        assert!(h.app.paste_clipboard_files(CHAN));
        assert_eq!(wait_for_files(&mut h, 2).len(), 2);
        h.app.uploads.fake_clipboard = None;
        assert!(!h.app.paste_clipboard_files(CHAN), "rien de copié : le texte suit");
    }

    // ---- Correcteur orthographique (lot L120) ----

    use crate::state::orthographe::tests::{checker, Fake};
    use std::sync::{Arc, Mutex};

    /// Harnais dont le correcteur factice trouve faux `wrong`.
    fn spell_harness(wrong: &[&'static str], text: &str) -> (Harness, Arc<Mutex<Fake>>) {
        let mut h = Harness::new();
        let (c, fake) = checker(wrong);
        let mut c = c;
        c.set_lang(super::super::composer_ortho::lang_tag(h.app.lang));
        h.app.input.spell.checker = c;
        h.app.set_composer_text(text);
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        (h, fake)
    }

    /// Textes et lignes brisées (vagues) peints dans une image.
    fn shapes_of(out: &egui::FullOutput) -> (Vec<(String, egui::Pos2)>, Vec<Vec<egui::Pos2>>) {
        fn walk(s: &egui::epaint::Shape, texts: &mut Vec<(String, egui::Pos2)>, lines: &mut Vec<Vec<egui::Pos2>>, danger: egui::Color32) {
            match s {
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, texts, lines, danger)),
                egui::epaint::Shape::Text(t) => texts.push((t.galley.text().to_string(), t.pos)),
                egui::epaint::Shape::LineSegment { .. } => {}
                egui::epaint::Shape::Path(p) if p.stroke.color == egui::epaint::ColorMode::Solid(danger) => lines.push(p.points.clone()),
                _ => {}
            }
        }
        let danger = crate::theme::Tokens::default().colors.danger;
        let (mut texts, mut lines) = (Vec::new(), Vec::new());
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts, &mut lines, danger));
        (texts, lines)
    }

    #[test]
    fn a_wavy_line_goes_under_the_wrong_word_only() {
        let text = "un wordd `codde` <@123> https://exampel.com \u{1f600} fin ok";
        let (mut h, fake) = spell_harness(&["wordd", "codde", "exampel", "fin"], text);
        let asked: Vec<String> = fake.lock().unwrap().asks.iter().flat_map(|a| if let crate::state::orthographe::Ask::Check { words, .. } = a { words.clone() } else { Vec::new() }).collect();
        assert!(asked.contains(&"wordd".to_string()) && !asked.contains(&"codde".to_string()) && !asked.contains(&"exampel".to_string()), "{asked:?}");
        let sp = &h.app.input.spell;
        let wanted: Vec<std::ops::Range<usize>> = ["wordd", "fin"].iter().map(|w| { let b = text.find(w).unwrap(); let c = text[..b].chars().count(); c..c + w.chars().count() }).collect();
        assert_eq!(sp.chars, wanted, "seuls « wordd » et « fin » sont soulignés");
        assert_eq!(sp.segs.len(), 2, "{:?}", sp.segs);
        let out = h.frame(Vec::new());
        assert_eq!(shapes_of(&out).1.len(), 2, "une ligne brisée par mot faux");
    }

    #[test]
    fn nothing_is_recomputed_while_the_text_stays_the_same() {
        let (mut h, fake) = spell_harness(&["wordd"], "un wordd ici");
        let (rebuilt, splits, asks) = (h.app.input.spell.rebuilt, h.app.input.spell.checker.splits, fake.lock().unwrap().asks.len());
        for _ in 0..5 {
            h.frame(Vec::new());
        }
        let sp = &h.app.input.spell;
        assert_eq!((sp.rebuilt, sp.checker.splits, fake.lock().unwrap().asks.len()), (rebuilt, splits, asks));
    }

    #[test]
    fn turned_off_there_is_no_wave_and_nothing_is_asked() {
        let mut h = Harness::new();
        let (c, fake) = checker(&["wordd"]);
        h.app.input.spell.checker = c;
        h.app.local.prefs.spelling.on = false;
        h.app.set_composer_text("un wordd ici");
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        assert!(fake.lock().unwrap().asks.is_empty());
        assert!(h.app.input.spell.segs.is_empty());
        // Remis : la vague revient.
        h.app.set_spell_enabled(true);
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        assert_eq!(h.app.input.spell.segs.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn the_menu_box_stays_when_spelling_was_off_at_launch() {
        let mut h = Harness::new();
        h.app.local.prefs.spelling.on = false;
        h.frame(Vec::new());
        assert!(!h.app.input.spell.checker.started(), "le fil n'a jamais démarré");
        let view = h.app.spell_menu_view().expect("la case reste dans le menu");
        assert!(!view.on);
        h.app.set_spell_enabled(!view.on);
        assert!(h.app.local.prefs.spelling.on);
        assert!(h.app.spell_menu_view().is_some_and(|v| v.on), "cocher remet la vérification");
    }

    #[test]
    fn an_added_word_is_not_underlined_and_is_kept_for_the_account() {
        let (mut h, _) = spell_harness(&["wordd"], "un wordd ici");
        assert_eq!(h.app.input.spell.segs.len(), 1);
        h.app.spell_add("wordd");
        for _ in 0..3 {
            h.frame(Vec::new());
        }
        assert!(h.app.input.spell.segs.is_empty());
        assert_eq!(h.app.local.prefs.spelling.words.get(&ME), Some(&vec!["wordd".to_string()]));
        // Autre compte : le mot ne le suit pas.
        h.app.input.spell.checker.load(Some(ME + 1), &[]);
        assert!(h.app.input.spell.checker.added().is_empty());
    }

    #[test]
    fn right_click_on_the_word_offers_the_fix_and_applies_it() {
        let text = "éé à wordd fin";
        let (mut h, _) = spell_harness(&["wordd"], text);
        let sp = &h.app.input.spell;
        let s = sp.segs[0];
        let at = sp.origin + egui::vec2((s.x0 + s.x1) / 2.0, s.base - 4.0);
        let click = |h: &mut Harness, button: egui::PointerButton, pressed: bool| h.frame(vec![egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() }]);
        h.frame(vec![egui::Event::PointerMoved(at)]);
        click(&mut h, egui::PointerButton::Secondary, true);
        click(&mut h, egui::PointerButton::Secondary, false);
        let mut out = h.frame(Vec::new());
        for _ in 0..3 {
            out = h.frame(Vec::new());
        }
        let (texts, _) = shapes_of(&out);
        let lang = h.app.lang;
        use crate::i18n::table::ff::t::{CUT, SPELL_ADD, SPELL_CHECK};
        let pos = |label: &str| texts.iter().position(|(t, _)| t == label).unwrap_or_else(|| panic!("{label:?} absent de {texts:?}"));
        let (fix, add, check, cut) = (pos("word"), pos(SPELL_ADD.get(lang)), pos(SPELL_CHECK.get(lang)), pos(CUT.get(lang)));
        assert!(fix < add && add < check && check < cut, "ordre du menu : {texts:?}");
        // Choisir la suggestion.
        let row = texts[fix].1 + egui::vec2(4.0, 4.0);
        h.frame(vec![egui::Event::PointerMoved(row)]);
        h.frame(vec![egui::Event::PointerButton { pos: row, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        h.frame(vec![egui::Event::PointerButton { pos: row, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
        h.frame(Vec::new());
        assert_eq!(h.app.composer_text(), "éé à word fin");
    }

    #[test]
    fn a_fix_that_would_pass_the_limit_is_refused() {
        let mut h = Harness::new();
        h.app.set_composer_text(&format!("{} wordd", "a".repeat(MESSAGE_MAX - 6)));
        assert!(h.app.replace_composer(MESSAGE_MAX - 5, MESSAGE_MAX, "word"));
        assert!(!h.app.replace_composer(MESSAGE_MAX - 5, MESSAGE_MAX - 1, &"x".repeat(10)));
        assert!(h.app.composer_text().ends_with(" word"));
    }
}
