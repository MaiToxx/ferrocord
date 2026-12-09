//! Envoi de fichiers dans la zone de saisie (lot T8) : bouton « Joindre »,
//! fichiers déposés sur la fenêtre, image collée (Ctrl+V), plateau des
//! pièces jointes au-dessus du champ (vignette, nom, taille, spoiler, texte
//! alternatif, retrait) et lignes des envois (progression, annulation,
//! échec avec « Réessayer »).
//!
//! Ni disque ni décodage ici : tout passe par `crate::attach` (fil à part)
//! et le magasin (`state::upload`). Le plateau est gardé par salon, comme les
//! brouillons, pour au plus [`MAX_TRAYS`] salons (le moins récemment touché
//! est oublié au-delà).

use super::{attachments::file_size, words, App};
use crate::attach::{Attach, Staged};
use crate::i18n::table::upload::{f, t as tx};
use crate::i18n::Lang;
use crate::state::upload::{Failure, OutFile, Refusal, DESCRIPTION_MAX, MAX_FILES};
use crate::theme::{icons::Icon, Tokens};
use eframe::egui::{self, Id, RichText, Sense, TextureHandle, Vec2};
use std::{collections::HashMap, sync::Arc};

/// Salons dont le plateau est gardé, au plus.
pub const MAX_TRAYS: usize = 20;

struct Item {
    file: OutFile,
    thumb: Option<TextureHandle>,
}

#[derive(Default)]
struct Tray {
    items: Vec<Item>,
    /// Ordre du dernier usage (éviction).
    touched: u64,
}

#[derive(Default)]
pub(super) struct UploadUi {
    attach: Option<Attach>,
    trays: HashMap<u64, Tray>,
    clock: u64,
    /// Pièce jointe dont la fenêtre « Modifier » est ouverte : (salon, rang).
    editing: Option<(u64, usize)>,
    /// Fenêtre à ouvrir dès que la pièce existe (aperçu : les ajouts arrivent plus tard).
    wanted: Option<(u64, usize)>,
    /// Compte à qui sont les plateaux (oubliés au changement de compte).
    owner: Option<u64>,
    /// Ligne de la liste des salons sous des fichiers tirés (cette image).
    row_target: Option<u64>,
    /// Dépôts avec Maj sur une ligne : fichiers encore en préparation, par
    /// salon ; le dernier prêt, le plateau du salon part.
    direct: HashMap<u64, usize>,
    /// Ctrl+V : un collage a déjà été traité à l'enfoncement, le relâchement de V
    /// ne relit pas le presse-papiers (remis à zéro au relâchement ou Ctrl levé).
    paste_handled: bool,
    /// Essais : fichiers que « lit » le presse-papiers (jamais le vrai).
    #[cfg(test)]
    pub(super) fake_clipboard: Option<crate::platform::clipboard_files::Copied>,
    /// Essais : lectures du presse-papiers demandées.
    #[cfg(test)]
    pub(super) clip_reads: usize,
    /// Essais : boîtes « Ouvrir » demandées (aucune n'est ouverte).
    #[cfg(test)]
    pub(super) picks: usize,
}

impl UploadUi {
    pub(super) fn clear(&mut self) {
        self.trays.clear();
        self.editing = None;
        self.direct.clear();
    }

    fn tray(&mut self, channel: u64) -> &mut Tray {
        self.clock += 1;
        if !self.trays.contains_key(&channel)
            && self.trays.len() >= MAX_TRAYS
            && let Some(old) = self.trays.iter().min_by_key(|(_, t)| t.touched).map(|(c, _)| *c)
        {
            self.trays.remove(&old);
            if self.editing.is_some_and(|(c, _)| c == old) {
                self.editing = None;
            }
        }
        let clock = self.clock;
        let t = self.trays.entry(channel).or_default();
        t.touched = clock;
        t
    }
}

// ---------------------------------------------------------------- géométrie des cartes (valeurs relevées sur le client)

/// Côté d'une carte de fichier à envoyer.
pub(super) const CARD: f32 = 200.0;
/// Marge intérieure d'une carte.
pub(super) const CARD_PAD: f32 = 8.0;
/// Écart entre deux cartes.
pub(super) const CARD_GAP: f32 = 24.0;
/// Marges de la rangée : en haut, sur les côtés, en bas.
pub(super) const ROW_TOP: f32 = 20.0;
pub(super) const ROW_SIDE: f32 = 10.0;
pub(super) const ROW_BOTTOM: f32 = 10.0;
/// Côté des boutons de la barre d'actions d'une carte, au moins.
pub(super) const BAR_BUTTON: f32 = 28.0;
/// Hauteur de la ligne du nom (14) et de celle de la taille, sous l'aperçu.
const NAME_H: f32 = 18.0;
/// Épaisseur de la barre de défilement de la rangée (elle tient dans la marge basse de 10).
const BAR_WIDTH: f32 = 6.0;
const INFO_H: f32 = 14.0;
const TEXT_GAP: f32 = 4.0;

/// Les parties d'une carte.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Parts {
    pub preview: egui::Rect,
    pub name: egui::Rect,
    pub info: egui::Rect,
    /// Barre d'actions, en haut à droite (sur l'aperçu).
    pub bar: egui::Rect,
}

/// Parties de la carte `card`, qui porte `buttons` actions.
pub(super) fn parts(card: egui::Rect, buttons: usize) -> Parts {
    let inner = card.shrink(CARD_PAD);
    let text = NAME_H + INFO_H;
    let preview = egui::Rect::from_min_max(inner.min, egui::pos2(inner.max.x, inner.max.y - text - TEXT_GAP));
    let name = egui::Rect::from_min_size(egui::pos2(inner.min.x, preview.max.y + TEXT_GAP), Vec2::new(inner.width(), NAME_H));
    let info = egui::Rect::from_min_size(name.left_bottom(), Vec2::new(inner.width(), INFO_H));
    let bar = egui::Rect::from_min_size(egui::pos2(preview.max.x - buttons as f32 * BAR_BUTTON, preview.min.y), Vec2::new(buttons as f32 * BAR_BUTTON, BAR_BUTTON));
    Parts { preview, name, info, bar }
}

/// Taille du contenu d'une rangée de `n` cartes, marges comprises.
pub(super) fn row_size(n: usize) -> Vec2 {
    let n = n as f32;
    Vec2::new(2.0 * ROW_SIDE + n * CARD + (n - 1.0).max(0.0) * CARD_GAP, ROW_TOP + CARD + ROW_BOTTOM)
}

/// Carte `i` d'une rangée dont le contenu commence en `origin`.
pub(super) fn card_rect(origin: egui::Pos2, i: usize) -> egui::Rect {
    egui::Rect::from_min_size(origin + Vec2::new(ROW_SIDE + i as f32 * (CARD + CARD_GAP), ROW_TOP), Vec2::splat(CARD))
}

/// Identifiant du bouton `k` de la barre de la carte `i` du plateau de `cid`.
pub(super) fn action_id(cid: u64, i: usize, k: usize) -> Id {
    Id::unique(("upload-carte-action", cid, i, k))
}

/// La barre d'actions est montrée : carte survolée, ou clavier sur l'un de ses boutons.
pub(super) fn bar_visible(hovered: bool, focus_within: bool) -> bool {
    hovered || focus_within
}

/// Raison d'un échec, en mots.
pub(super) fn failure_text(lang: Lang, f: &Failure, h24: bool) -> String {
    match f {
        Failure::Problem(p) => f::not_sent(lang, words::problem(lang, p, h24)),
        Failure::Unknown(_) => tx::MAYBE_SENT.get(lang).to_string(),
        Failure::Unreadable(n) => f::not_sent(lang, f::unreadable(lang, n)),
        Failure::Changed(n) => f::not_sent(lang, f::changed(lang, n)),
        Failure::TooLarge => f::not_sent(lang, tx::SERVER_TOO_LARGE.get(lang)),
    }
}

pub(super) fn refusal_text(lang: Lang, r: &Refusal) -> String {
    match r {
        Refusal::TooMany => tx::TOO_MANY.get(lang).to_string(),
        Refusal::TooLarge { name, limit } => f::too_large(lang, name, file_size(lang, *limit)),
        Refusal::CheckingLimit => tx::CHECKING_LIMIT.get(lang).to_string(),
        Refusal::Busy => tx::BUSY.get(lang).to_string(),
        Refusal::Blocked => tx::BLOCKED.get(lang).to_string(),
    }
}

impl App {
    fn attach(&mut self) -> &Attach {
        let ctx = self.ctx.clone();
        self.uploads.attach.get_or_insert_with(|| Attach::new(Arc::new(move || ctx.request_repaint())))
    }

    /// Le salon a des pièces jointes en attente d'envoi.
    pub(super) fn has_attachments(&self, channel: u64) -> bool {
        self.uploads.trays.get(&channel).is_some_and(|t| !t.items.is_empty())
    }

    /// Noms des pièces jointes du salon affiché (tests et aperçu).
    pub fn attachment_names(&self) -> Vec<String> {
        let Some(c) = self.store.channel else { return Vec::new() };
        self.uploads.trays.get(&c).map(|t| t.items.iter().map(|i| i.file.sent_name()).collect()).unwrap_or_default()
    }

    /// Joint des octets au salon affiché, comme une image collée (tests et
    /// aperçu) ; la pièce apparaît quand le fil des ajouts l'a préparée.
    pub fn attach_bytes(&mut self, name: &str, bytes: Vec<u8>) {
        if let Some(c) = self.store.channel {
            let name = name.to_string();
            self.attach().add_bytes(c, name, bytes);
        }
    }

    /// Joint des fichiers du disque au salon affiché (comme un dépôt).
    pub fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>) {
        if let Some(c) = self.store.channel {
            self.attach().add_paths(c, paths);
        }
    }

    /// Reprend les ajouts terminés.
    fn take_staged(&mut self) {
        let Some(a) = &self.uploads.attach else { return };
        let mut ready = Vec::new();
        for s in a.poll() {
            // Dépôt avec Maj : un fichier de moins à attendre, lisible ou non.
            let (Staged::File { channel, .. } | Staged::Unreadable { channel, .. }) = &s;
            if let Some(left) = self.uploads.direct.get_mut(channel) {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    self.uploads.direct.remove(channel);
                    ready.push(*channel);
                }
            }
            match s {
                Staged::File { channel, file, thumb } => {
                    if self.uploads.trays.get(&channel).is_some_and(|t| t.items.len() >= MAX_FILES) {
                        self.notify(tx::TOO_MANY.get(self.lang).to_string());
                        continue;
                    }
                    if file.size > self.store.upload_limit_in(channel) {
                        self.store.learn_upload_limit();
                    }
                    let thumb = thumb.map(|img| self.ctx.load_texture("piece-jointe", img, egui::TextureOptions::LINEAR));
                    self.uploads.tray(channel).items.push(Item { file, thumb });
                }
                Staged::Unreadable { name, .. } => {
                    self.notify(f::unreadable(self.lang, &name));
                }
            }
        }
        for channel in ready {
            if self.has_attachments(channel) {
                self.send_with_files(channel, String::new());
            }
        }
        // Aperçu : la fenêtre demandée s'ouvre dès que sa pièce est dans le plateau.
        if let Some((c, i)) = self.uploads.wanted
            && self.uploads.trays.get(&c).is_some_and(|t| i < t.items.len())
        {
            self.uploads.editing = self.uploads.wanted.take();
        }
    }

    /// Point de la fenêtre sous des fichiers tirés ou tout juste déposés ;
    /// `None` hors d'un tel geste. Demandé au système : pendant le geste,
    /// l'interface ne reçoit pas les mouvements du pointeur.
    pub(super) fn file_drag_pos(&self, ctx: &egui::Context) -> Option<egui::Pos2> {
        if !ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty()) {
            return None;
        }
        match crate::platform::drop_point::pointer() {
            Some((x, y, _)) => Some(egui::pos2(x, y) / ctx.pixels_per_point()),
            None => ctx.input(|i| i.pointer.latest_pos()),
        }
    }

    /// Fichiers tirés au-dessus d'une ligne de la liste des salons, ou
    /// déposés dessus (F21). Déposés : ils rejoignent le plateau de ce salon,
    /// qui s'ouvre (valeur rendue) ; avec Maj, ils partent dès qu'ils sont
    /// prêts, sans changer de salon.
    pub(super) fn file_row_drop(&mut self, ctx: &egui::Context, row: Option<(u64, egui::Rect)>) -> Option<u64> {
        self.uploads.row_target = row.map(|(id, _)| id);
        if !self.uploads.direct.is_empty() {
            self.take_staged();
        }
        let (cid, rect) = row?;
        let t = &self.theme;
        ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("upload_drop_row"))).rect_stroke(rect, t.r_card(), egui::Stroke::new(t.shapes.border.max(1.0) * 2.0, t.colors.accent), egui::StrokeKind::Inside);
        let paths: Vec<std::path::PathBuf> = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)).iter().map(|f| f.path().to_path_buf()).collect();
        if paths.is_empty() {
            return None;
        }
        let shift = crate::platform::drop_point::pointer().map_or_else(|| ctx.input(|i| i.modifiers.shift), |(_, _, shift)| shift);
        if shift {
            *self.uploads.direct.entry(cid).or_default() += paths.len();
        }
        self.attach().add_paths(cid, paths);
        (!shift).then_some(cid)
    }

    /// Fichiers déposés, image collée, ajouts terminés ; et le voile « Déposez
    /// les fichiers » pendant qu'un fichier est tiré au-dessus de la fenêtre.
    pub(super) fn upload_input(&mut self, ui: &mut egui::Ui, cid: u64, composer: Id, target: &str) {
        let me = self.store.me.as_ref().map(|u| u.id);
        if self.uploads.owner != me {
            self.uploads.clear();
            self.uploads.owner = me;
        }
        self.take_staged();
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.attach().add_paths(cid, dropped);
        }
        // Collée dans la saisie, ou nulle part ailleurs (pas dans un autre champ).
        let free = ui.memory(|m| m.focused().is_none_or(|f| f == composer));
        // Fichiers copiés dans l'Explorateur : ni texte ni image, donc aucun événement
        // de collage de leur part ; Ctrl+V est vu aussi à son relâchement. Limite
        // connue : Ctrl relâché avant V ne déclenche rien, refaire Ctrl+V.
        let plan = ui.input(|i| super::composer_menu::paste_plan(&i.events, free, self.uploads.paste_handled, i.modifiers.command));
        self.uploads.paste_handled = plan.handled;
        if plan.read && self.paste_clipboard_files(cid) {
            // Le chemin que le presse-papiers offre aussi en texte ne s'insère pas.
            ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))));
        }
        let pasted: Vec<Arc<egui::ColorImage>> = if free {
            ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::PasteImage(img) = e { Some(img.clone()) } else { None }).collect())
        } else {
            Vec::new()
        };
        for img in pasted {
            self.attach().add_image(cid, img);
        }
        // Texte collé qui ferait dépasser la limite : il devient `message.txt` (F6).
        if ui.memory(|m| m.has_focus(composer)) {
            let room = self.composer_room();
            for text in ui.input_mut(|i| super::composer_menu::take_long_pastes(&mut i.events, room)) {
                self.attach().add_bytes(cid, super::composer_menu::PASTE_FILE.to_string(), text.into_bytes());
            }
        }
        // Au-dessus d'une ligne de la liste : c'est elle la cible, sans voile.
        if self.uploads.row_target.is_none() && ui.input(|i| !i.raw.hovered_files.is_empty()) {
            let t = &self.theme;
            let screen = ui.ctx().content_rect();
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("upload_drop")));
            painter.rect_filled(screen, 0.0, t.colors.scrim);
            let galley = painter.layout(f::drop_here(self.lang, target), egui::FontId::proportional(t.typography.title), t.colors.text_strong, screen.width() * 0.8);
            let card = egui::Rect::from_center_size(screen.center(), galley.size() + Vec2::splat(2.0 * t.spacing.card_pad));
            painter.rect(card, t.r_card(), t.colors.bg2, egui::Stroke::new(t.shapes.border.max(1.0), t.colors.accent), egui::StrokeKind::Inside);
            painter.galley(card.center() - galley.size() / 2.0, galley, t.colors.text_strong);
        }
    }

    /// Bouton « Joindre des fichiers » à gauche du champ (boîte de dialogue
    /// de Windows, ouverte hors du fil d'interface).
    /// Ctrl+Maj+U : la même fenêtre de choix que le bouton « + » (lot N).
    pub(super) fn pick_attachment(&mut self, cid: u64) {
        if !Attach::CAN_PICK || self.uploads.attach.as_ref().is_some_and(Attach::picking) {
            return;
        }
        // Essais : on compte la demande, la vraie boîte ne s'ouvre jamais.
        #[cfg(test)]
        {
            self.uploads.picks += 1;
            let _ = cid;
        }
        #[cfg(all(windows, not(test)))]
        {
            let tip = tx::ATTACH.get(self.lang);
            self.attach().pick(cid, tip);
        }
        #[cfg(all(not(windows), not(test)))]
        let _ = cid;
    }


    /// Fichiers actuellement copiés dans l'Explorateur (liste vide : aucun).
    /// Essais : la liste fausse de `fake_clipboard`, le vrai presse-papiers n'est jamais lu.
    #[cfg(test)]
    fn clipboard_files(&mut self) -> crate::platform::clipboard_files::Copied {
        self.uploads.clip_reads += 1;
        self.uploads.fake_clipboard.clone().unwrap_or_default()
    }

    #[cfg(not(test))]
    fn clipboard_files(&mut self) -> crate::platform::clipboard_files::Copied {
        crate::platform::clipboard_files::files_on_clipboard()
    }

    /// Lit le presse-papiers et joint les fichiers qu'il offre (Ctrl+V, « Coller »).
    /// `true` s'il en offrait : le texte ou l'image du même presse-papiers n'est
    /// alors pas collé. Plus de dix fichiers : rien n'est joint, le plateau plein
    /// est annoncé ; les dossiers et les chemins refusés sont signalés.
    pub(super) fn paste_clipboard_files(&mut self, cid: u64) -> bool {
        let copied = self.clipboard_files();
        if !copied.any() {
            return false;
        }
        if copied.too_many {
            self.notify(tx::TOO_MANY.get(self.lang).to_string());
            return true;
        }
        // Dossiers et chemins refusés : les deux notes, l'une après l'autre.
        if copied.folders {
            self.notify(tx::FOLDERS_SKIPPED.get(self.lang).to_string());
        }
        if copied.refused {
            self.notify(tx::PATHS_REFUSED.get(self.lang).to_string());
        }
        self.attach().add_paths(cid, copied.paths);
        true
    }

    /// Rangée des pièces jointes du salon, dans la carte de saisie, au-dessus du
    /// champ. `true` si elle est dessinée (l'appelant trace alors le filet dessous).
    pub(super) fn attachment_tray(&mut self, ui: &mut egui::Ui, cid: u64) -> bool {
        if !self.has_attachments(cid) {
            return false;
        }
        let t = self.theme.clone();
        let lang = self.lang;
        let limit = self.store.upload_limit_in(cid);
        let (mut remove, mut edit) = (None, None);
        let tray = self.uploads.tray(cid);
        let n = tray.items.len();
        // Barre flottante, fine, qui tient dans les 10 de marge basse : elle ne recouvre pas les cartes
        // et ne prend aucune place (la carte de saisie ne change pas de hauteur quand la rangée défile).
        ui.scope(|ui| {
            let s = &mut ui.spacing_mut().scroll;
            *s = egui::style::ScrollStyle::floating();
            s.floating_width = BAR_WIDTH;
            s.bar_width = BAR_WIDTH;
            s.bar_inner_margin = 1.0;
            s.bar_outer_margin = 1.0;
            s.floating_allocated_width = 0.0;
            egui::ScrollArea::horizontal().id_salt("upload_tray").auto_shrink([false, true]).show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(row_size(n), Sense::hover());
            for (i, item) in tray.items.iter_mut().enumerate() {
                    ui.push_id(i, |ui| tile(ui, &t, lang, item, card_rect(area.min, i), limit, &mut remove, &mut edit, (cid, i)));
                }
            });
        });
        if let Some(i) = edit {
            self.uploads.editing = Some((cid, i));
        }
        if let Some(i) = remove {
            let tray = self.uploads.tray(cid);
            if i < tray.items.len() {
                tray.items.remove(i);
            }
            self.uploads.editing = None;
        }
        self.attachment_editor(ui.ctx(), cid);
        true
    }

    /// Met un fichier fictif dans le plateau de `channel` (essais).
    #[cfg(test)]
    pub(super) fn stage_for_test(&mut self, channel: u64, name: &str, size: u64, spoiler: bool) {
        let file = OutFile { source: crate::state::upload::Source::Memory(Arc::from(vec![0u8; 1])), name: name.into(), size, description: String::new(), spoiler };
        self.uploads.tray(channel).items.push(Item { file, thumb: None });
    }

    /// Ouvre la fenêtre des détails de la pièce `index` du plateau de `channel` (aperçu).
    pub fn show_attachment_details(&mut self, channel: u64, index: usize) {
        self.uploads.wanted = Some((channel, index));
    }

    /// Fenêtre « Pièce jointe » : nom et texte alternatif.
    fn attachment_editor(&mut self, ctx: &egui::Context, cid: u64) {
        let Some((c, i)) = self.uploads.editing else { return };
        let lang = self.lang;
        let Some(item) = self.uploads.trays.get_mut(&c).and_then(|t| t.items.get_mut(i)).filter(|_| c == cid) else {
            self.uploads.editing = None;
            return;
        };
        let t = self.theme.clone();
        let mut close = false;
        // Gabarit commun des fenêtres : titre et croix, champs, pied à droite.
        // Les champs écrivent directement dans la pièce jointe : rien à annuler.
        let width = crate::ui::mobile::card_width(ctx, &t, 1.0);
        let modal = crate::ui::widgets::modal(
            ctx,
            &t,
            Id::unique("upload_edit"),
            width,
            tx::EDIT_TITLE.get(lang),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                crate::ui::settings::shell::page_style(ui, &t);
                crate::ui::widgets::field_label(ui, &t, tx::FILE_NAME.get(lang));
                crate::ui::widgets::field(ui, &t, &mut item.file.name, "");
                ui.add_space(t.spacing.item_y);
                crate::ui::widgets::field_label(ui, &t, tx::ALT_TEXT.get(lang));
                ui.add(egui::TextEdit::multiline(&mut item.file.description).hint_text(tx::ALT_HINT.get(lang)).char_limit(DESCRIPTION_MAX).desired_rows(3).desired_width(f32::INFINITY));
                ui.add_space(t.spacing.item_y);
                crate::ui::choice::check_box(ui, &t, &mut item.file.spoiler, tx::SPOILER.get(lang));
            },
            |ui| close = crate::ui::widgets::button(ui, &t, crate::ui::widgets::Kind::Primary, tx::CLOSE.get(lang)).clicked(),
        );
        if close || modal.closed {
            self.uploads.editing = None;
        }
    }

    /// Envoie le texte et les pièces jointes du salon (réponse en cours
    /// comprise). `false` si rien ne part : la raison est affichée, tout
    /// reste dans la saisie.
    pub(super) fn send_with_files(&mut self, channel_id: u64, text: String) -> bool {
        let files: Vec<OutFile> = self.uploads.trays.get(&channel_id).map(|t| t.items.iter().map(|i| i.file.clone()).collect()).unwrap_or_default();
        let reply = self.actions.reply.as_ref().filter(|r| r.channel_id == channel_id).map(|r| (r.message_id, r.mention));
        match self.store.send_files(channel_id, text, files, reply) {
            Ok(()) => {
                self.uploads.trays.remove(&channel_id);
                self.uploads.editing = None;
                if reply.is_some() {
                    self.actions.reply = None;
                }
                true
            }
            Err(r) => {
                self.notify(refusal_text(self.lang, &r));
                false
            }
        }
    }
}

/// Une carte de la rangée : aperçu (ou icône), nom, taille ou erreur, et en
/// haut à droite la barre d'actions (spoiler, modifier, retirer), montrée au
/// survol et quand le clavier est sur l'un de ses boutons.
#[allow(clippy::too_many_arguments)]
fn tile(ui: &mut egui::Ui, t: &Tokens, lang: Lang, item: &mut Item, card: egui::Rect, limit: u64, remove: &mut Option<usize>, edit: &mut Option<usize>, (cid, i): (u64, usize)) {
    let (card_r, preview_r) = (t.upload_card_radius(), t.upload_preview_radius());
    let parts = parts(card, 3);
    let p = ui.painter().clone();
    p.rect_filled(card, card_r, t.colors.bg2);
    p.rect_stroke(card, card_r, egui::Stroke::new(t.shapes.border.max(1.0), t.colors.border), egui::StrokeKind::Inside);
    // Aperçu, cadré sans déformation, ou icône du fichier.
    match &item.thumb {
        Some(tex) => {
            let [w, h] = tex.size();
            let uv = super::attachments::cover_uv(parts.preview.size(), w as u32, h as u32);
            p.add(egui::Shape::Rect(egui::epaint::RectShape::filled(parts.preview, preview_r, egui::Color32::WHITE).with_texture(tex.id(), uv)));
        }
        None => {
            p.rect_filled(parts.preview, preview_r, t.colors.bg3);
            crate::theme::icons::paint(Icon::File, &p, egui::Rect::from_center_size(parts.preview.center(), Vec2::splat(48.0)), t.colors.muted);
        }
    }
    // Spoiler lisible sans survol : l'aperçu voilé, avec le mot.
    if item.file.spoiler {
        p.rect_filled(parts.preview, preview_r, t.media_veil());
        let font = egui::TextStyle::Small.resolve(ui.style());
        p.text(parts.preview.center(), egui::Align2::CENTER_CENTER, tx::SPOILER.get(lang), font, t.on_media());
    }
    // Nom sur une ligne en 14, tronqué.
    let name = item.file.sent_name();
    let size = t.upload_name_size();
    ui.scope_builder(egui::UiBuilder::new().max_rect(parts.name), |ui| {
        ui.add(egui::Label::new(RichText::new(&name).size(size).color(t.colors.text)).truncate()).on_hover_text(&name);
    });
    // Taille, ou raison du refus (« Plus de 10,0 Mo »), en `danger`, restée sur la carte.
    ui.scope_builder(egui::UiBuilder::new().max_rect(parts.info), |ui| {
        if item.file.size > limit {
            let over = f::over_limit(lang, file_size(lang, limit));
            ui.add(egui::Label::new(RichText::new(over).small().color(t.colors.danger)).truncate()).on_hover_text(f::too_large(lang, &name, file_size(lang, limit)));
        } else {
            ui.add(egui::Label::new(RichText::new(file_size(lang, item.file.size)).small().color(t.colors.muted)).truncate());
        }
    });
    // Barre d'actions : toujours dans l'arbre (le clavier y entre), peinte quand elle est montrée.
    let ids = [action_id(cid, i, 0), action_id(cid, i, 1), action_id(cid, i, 2)];
    let hovered = ui.rect_contains_pointer(card);
    let focus_within = ids.iter().any(|id| ui.memory(|m| m.has_focus(*id)));
    let shown = bar_visible(hovered, focus_within);
    if shown {
        p.rect_filled(parts.bar, t.r_row(), t.colors.bg3);
        p.rect_stroke(parts.bar, t.r_row(), t.border(), egui::StrokeKind::Inside);
    }
    let actions = [(Icon::Eye, tx::SPOILER.get(lang)), (Icon::Pencil, tx::EDIT.get(lang)), (Icon::Close, tx::REMOVE.get(lang))];
    for (k, (icon, label)) in actions.into_iter().enumerate() {
        let rect = egui::Rect::from_min_size(parts.bar.min + Vec2::new(k as f32 * BAR_BUTTON, 0.0), Vec2::splat(BAR_BUTTON));
        let resp = ui.interact(rect, ids[k], Sense::click());
        let on = k == 0 && item.file.spoiler;
        if k == 0 {
            // Case à cocher dans l'arbre d'accessibilité, comme avant.
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, label));
        } else {
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        }
        if shown {
            let hot = resp.hovered() || resp.has_focus();
            if hot {
                p.rect_filled(rect.shrink(2.0), t.r_row(), t.colors.row_hover);
            }
            let color = if on { t.colors.accent } else if hot { t.colors.text_strong } else { t.colors.muted };
            crate::theme::icons::paint(icon, &p, egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0)), color);
        }
        let clicked = resp.clicked();
        crate::ui::widgets::tip(resp, t, label);
        if clicked {
            match k {
                0 => item.file.spoiler = !item.file.spoiler,
                1 => *edit = Some(i),
                _ => *remove = Some(i),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Rect};

    #[test]
    fn row_of_cards_follows_the_client() {
        let origin = pos2(100.0, 50.0);
        for n in 1..=10 {
            let size = row_size(n);
            assert_eq!(size, Vec2::new(2.0 * 10.0 + n as f32 * 200.0 + (n as f32 - 1.0) * 24.0, 20.0 + 200.0 + 10.0), "{n} cartes");
            let cards: Vec<Rect> = (0..n).map(|i| card_rect(origin, i)).collect();
            assert!(cards.iter().all(|c| c.size() == Vec2::splat(200.0)), "cartes de 200 × 200");
            assert_eq!(cards[0].min, origin + Vec2::new(10.0, 20.0), "10 sur le côté, 20 en haut");
            for w in cards.windows(2) {
                assert_eq!(w[1].min.x - w[0].max.x, 24.0, "24 entre les cartes");
                assert_eq!(w[1].min.y, w[0].min.y);
            }
            let last = cards[n - 1];
            assert_eq!(origin.x + size.x - last.max.x, 10.0, "10 sur le côté droit");
            assert_eq!(origin.y + size.y - last.max.y, 10.0, "10 en bas");
        }
    }

    #[test]
    fn card_parts_fit_inside_the_card() {
        let card = card_rect(pos2(0.0, 0.0), 0);
        for buttons in 1..=3 {
            let p = parts(card, buttons);
            let inner = card.shrink(8.0);
            assert!(inner.contains_rect(p.preview) && inner.contains_rect(p.name) && inner.contains_rect(p.info), "tout dans la marge de 8 : {p:?}");
            assert_eq!(p.preview.min, inner.min, "aperçu en haut à gauche");
            assert_eq!(p.preview.width(), inner.width());
            assert!(p.preview.height() > 100.0, "l'aperçu garde l'essentiel : {p:?}");
            assert!(p.name.min.y >= p.preview.max.y && p.info.min.y >= p.name.max.y, "nom puis taille sous l'aperçu");
            assert_eq!(p.name.height(), 18.0);
            // Barre d'actions : en haut à droite, sur l'aperçu, boutons de 28 au moins.
            assert!(p.preview.contains_rect(p.bar), "{p:?}");
            assert_eq!(p.bar.max.x, p.preview.max.x, "contre le bord droit de l'aperçu");
            assert_eq!(p.bar.min.y, p.preview.min.y, "contre le haut de l'aperçu");
            assert!(p.bar.height() >= 28.0 && p.bar.width() >= 28.0 * buttons as f32);
        }
    }

    #[test]
    fn actions_show_on_hover_and_with_the_keyboard() {
        assert!(!bar_visible(false, false));
        assert!(bar_visible(true, false));
        assert!(bar_visible(false, true), "le clavier sur un bouton de la carte suffit");
        assert!(bar_visible(true, true));
    }
}
