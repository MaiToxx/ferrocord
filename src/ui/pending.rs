//! Envois en attente dans le fil : un message en cours d'envoi, non confirmé
//! ou en échec (texte seul ou avec fichiers) est dessiné à la suite du dernier
//! message du salon, comme un vrai message de l'utilisateur.
//!
//! La liste virtualisée (`chat.rs`) ne connaît que les messages reçus : les
//! envois en attente forment une « queue » à part, mesurée une fois (clé de
//! hauteur distincte de celle des messages reçus : le nonce), dont la hauteur
//! s'ajoute au pied de la géométrie. Quand le vrai message arrive, le magasin
//! retire l'envoi dans le même événement : la même image montre le message reçu
//! à la place de l'envoi, sans doublon ni trou.
//!
//! Ce module dit d'abord, en fonctions pures, ce que le fil montre : l'ordre
//! (celui des envois), le regroupement avec le message précédent, l'opacité et
//! les commandes de chaque état ; puis il dessine.

use super::attachments::file_size;
use super::chat::{day_label, item_builder, local_day, measure, separator, Say, GROUP_WINDOW_MS};
use super::message::pending_message;
use super::msg_actions::Acts;
use crate::i18n::table::upload::{f as uf, p as up, t as ux};
use crate::i18n::{f, t as tx, Lang};
use crate::images::Images;
use crate::state::markdown::Doc;
use crate::state::model::{snowflake_ms, Attachment, Message};
use crate::state::upload::{Failure, OutFile, Phase};
use crate::state::{Problem, Store, UnsentState};
use crate::theme::{icons::Icon, MessageMode, Tokens};
use eframe::egui::{self, RichText};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// État d'un envoi en attente, tel que le fil le montre.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Look {
    /// Parti, pas encore confirmé : 50 % d'opacité, aucune action.
    Sending,
    /// Annulation d'un envoi de fichiers demandée.
    Cancelling,
    /// Nouvel essai en cours (texte).
    Retrying,
    /// Pas parti : texte en `danger`, « Non envoyé (raison) », « Réessayer » / « Supprimer ».
    Failed,
    /// Peut-être parti : texte ordinaire, « Envoi non confirmé », « Réessayer » / « Supprimer ».
    Unconfirmed,
    /// Envoi de fichiers annulé : « Réessayer » / « Supprimer ».
    Cancelled,
}

/// Commandes de la ligne d'état sous un envoi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Controls {
    None,
    /// « Annuler » (envoi de fichiers en cours).
    Cancel,
    /// « Supprimer » seul (nouvel essai en cours).
    Discard,
    /// « Réessayer » et « Supprimer ».
    RetryDiscard,
}

/// Apparence d'un état.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Style {
    /// Opacité du message (la ligne d'état dessous reste pleine).
    pub opacity: f32,
    /// Texte du message en couleur `danger`.
    pub danger: bool,
    pub controls: Controls,
    /// Une ligne d'état sous le message.
    pub line: bool,
}

/// Ce que montre un envoi dans l'état `look` ; `files` : il porte des fichiers
/// (la barre d'avancement et « Annuler » restent visibles, à pleine opacité).
pub(super) fn style(look: Look, files: bool) -> Style {
    // Estompés : ce qui est parti et attend la réponse du serveur.
    let faded = matches!(look, Look::Sending | Look::Cancelling | Look::Retrying);
    let controls = match look {
        Look::Sending if files => Controls::Cancel,
        Look::Sending | Look::Cancelling => Controls::None,
        Look::Retrying => Controls::Discard,
        Look::Failed | Look::Unconfirmed | Look::Cancelled => Controls::RetryDiscard,
    };
    Style { opacity: if faded { crate::ui::motion::SENDING } else { 1.0 }, danger: look == Look::Failed, controls, line: files || !matches!(look, Look::Sending) }
}

/// Dernier message reçu du salon : ce à quoi se rattache le premier envoi en attente.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Prev {
    pub author: u64,
    pub ms: i64,
    pub system: bool,
}

/// Place d'un envoi dans le fil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// Regroupé avec le message précédent (pas d'avatar ni de nom).
    pub grouped: bool,
    /// Séparateur de date au-dessus.
    pub day_sep: bool,
}

/// Place de chaque envoi (`stamps` : instants d'envoi en ms, dans l'ordre du
/// fil), après `prev` : mêmes règles que les messages reçus (même auteur, moins
/// de sept minutes, pas de changement de jour), le premier se rattachant au
/// dernier message reçu et chacun au précédent envoi.
pub(super) fn places(prev: Option<Prev>, me: u64, stamps: &[i64]) -> Vec<Place> {
    let mut last = prev.map(|p| (p.author == me && !p.system, p.ms));
    let mut out = Vec::with_capacity(stamps.len());
    for &ms in stamps {
        let day_sep = last.is_none_or(|(_, before)| local_day(before) != local_day(ms));
        let grouped = !day_sep && last.is_some_and(|(mine, before)| mine && ms - before < GROUP_WINDOW_MS);
        out.push(Place { grouped, day_sep });
        last = Some((true, ms));
    }
    out
}


/// D'où vient un envoi : texte seul (`Store::sending` et `unsent`) ou fichiers (`Store::uploads`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Text,
    Files,
}

/// Geste demandé sur la ligne d'état d'un envoi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Retry,
    Discard,
    Cancel,
}

/// Pourquoi un envoi n'est pas parti (pour le dire en mots).
#[derive(Clone, Copy)]
enum Reason<'a> {
    None,
    Problem(&'a Problem),
    Failure(&'a Failure),
}

/// Un envoi en attente, lu dans le magasin (rien n'est copié).
struct Src<'a> {
    nonce: u64,
    content: &'a str,
    look: Look,
    kind: Kind,
    files: &'a [OutFile],
    reason: Reason<'a>,
}

/// Envois du salon `cid`, dans l'ordre où ils ont été faits (le nonce croît
/// à chaque envoi) : en cours, non envoyés, non confirmés, fichiers.
fn collect(store: &Store, cid: u64) -> Vec<Src<'_>> {
    let mut v = Vec::new();
    for (_, nonce, text) in store.sending.iter().filter(|s| s.0 == cid) {
        v.push(Src { nonce: *nonce, content: text, look: Look::Sending, kind: Kind::Text, files: &[], reason: Reason::None });
    }
    for u in store.unsent.get(&cid).into_iter().flatten() {
        let (look, reason) = match &u.state {
            UnsentState::Failed(p) => (Look::Failed, Reason::Problem(p)),
            UnsentState::Unconfirmed => (Look::Unconfirmed, Reason::None),
            UnsentState::Retrying => (Look::Retrying, Reason::None),
        };
        v.push(Src { nonce: u.nonce, content: &u.content, look, kind: Kind::Text, files: &[], reason });
    }
    for u in store.uploads.of_channel(cid) {
        let (look, reason) = match &u.phase {
            Phase::Sending => (Look::Sending, Reason::None),
            Phase::Cancelling => (Look::Cancelling, Reason::None),
            // Issue inconnue : peut-être parti, comme un message non confirmé.
            Phase::Failed(f @ Failure::Unknown(_)) => (Look::Unconfirmed, Reason::Failure(f)),
            Phase::Failed(f) => (Look::Failed, Reason::Failure(f)),
            Phase::Cancelled => (Look::Cancelled, Reason::None),
        };
        v.push(Src { nonce: u.nonce, content: &u.content, look, kind: Kind::Files, files: &u.files, reason });
    }
    v.sort_by_key(|s| s.nonce);
    v
}

/// Texte de la ligne d'état (hors avancement d'un envoi en cours, qui change à chaque image).
fn line_text(lang: Lang, h24: bool, s: &Src) -> String {
    match (s.kind, s.look, s.reason) {
        (Kind::Text, Look::Failed, Reason::Problem(p)) => f::not_sent_row(lang, super::words::problem(lang, p, h24)),
        (Kind::Text, Look::Unconfirmed, _) => tx::UNCONFIRMED_ROW.get(lang).to_string(),
        (Kind::Text, Look::Retrying, _) => tx::RETRYING_ROW.get(lang).to_string(),
        (Kind::Files, Look::Failed | Look::Unconfirmed, Reason::Failure(failure)) => super::upload::failure_text(lang, failure, h24),
        (Kind::Files, Look::Cancelling, _) => ux::CANCELLING.get(lang).to_string(),
        (Kind::Files, Look::Cancelled, _) => ux::CANCELLED.get(lang).to_string(),
        _ => String::new(),
    }
}

/// Le message que le fil dessine pour cet envoi : le mien, identifié par son
/// nonce (clé distincte de tout message reçu), ses fichiers représentés par
/// leur nom et leur taille.
fn message_of(store: &Store, cid: u64, s: &Src, me: &crate::state::model::User) -> Message {
    Message {
        id: s.nonce,
        channel_id: cid,
        guild_id: store.interaction_guild(cid),
        author_id: me.id,
        author: me.name.clone(),
        author_avatar: me.avatar,
        content: s.content.to_string(),
        attachments: s.files.iter().enumerate().map(|(i, file)| Attachment { id: s.nonce.wrapping_add(1 + i as u64), size: file.size, ..Attachment::file(file.sent_name(), "") }).collect(),
        embeds: Vec::new(),
        // Noms des mentions : ceux que le message reçu aura (la queue n'est refaite qu'à un changement).
        mentions: store.pending_mentions(cid, s.content),
        mention_everyone: false,
        edited: false,
        system: None,
        meta: Default::default(),
    }
}

/// Couleurs de texte d'un message qui n'est pas parti : tout le texte (liens
/// et code compris) en `danger`.
pub(super) fn failed_tokens(t: &Tokens) -> Tokens {
    let mut f = t.clone();
    let d = t.colors.danger;
    f.colors.text = d;
    f.colors.text_strong = d;
    f.colors.link = d;
    f.markdown.keyword = d;
    f.markdown.string = d;
    f.markdown.number = d;
    f.markdown.comment = d;
    f.markdown.mention_text = d;
    f
}

/// Un envoi prêt à être mesuré et dessiné.
struct Item {
    nonce: u64,
    kind: Kind,
    look: Look,
    files: bool,
    place: Place,
    msg: Message,
    doc: Option<Arc<Doc>>,
    line: String,
    /// Ce qui détermine la hauteur : la mesure d'un envoi inchangé est gardée d'une refonte à l'autre.
    key: u64,
    /// Hauteur mesurée (message et ligne d'état), valable pour la largeur et le thème courants.
    h: Option<f32>,
}

/// Envois en attente d'un salon, à la suite de ses messages. Refaite quand
/// ce qu'elle montre change ; l'avancement d'un envoi n'en fait pas partie.
#[derive(Default)]
pub(super) struct Tail {
    sig: Option<(u64, Lang, bool)>,
    items: Vec<Item>,
    /// Couleurs du texte en échec, faites quand il y en a un et gardées jusqu'au changement de thème.
    failed: Option<Tokens>,
    /// Nombre de fois où `failed` a été refait (essais).
    #[cfg(test)]
    pub(super) failed_builds: u32,
}

impl Tail {
    /// Hauteur de la queue (points) : à ajouter au pied de la géométrie.
    pub(super) fn height(&self) -> f32 {
        self.items.iter().map(|i| i.h.unwrap_or(0.0)).sum()
    }

    /// Largeur, thème ou zoom changés : les hauteurs sont à refaire.
    pub(super) fn forget_heights(&mut self) {
        self.items.iter_mut().for_each(|i| i.h = None);
        self.failed = None;
    }

    /// Langue, horloge ou thème changés : les textes sont à refaire.
    pub(super) fn forget_docs(&mut self) {
        self.items.iter_mut().for_each(|i| i.doc = None);
        self.failed = None;
        self.sig = None;
    }

    /// Met la queue à jour d'après le magasin. `last` : dernier message reçu du
    /// salon ; `shown` : faux quand la fenêtre a quitté le présent (les envois
    /// reparaissent avec lui).
    pub(super) fn sync(&mut self, store: &Store, cid: u64, last: Option<&Message>, say: Say, shown: bool) {
        let srcs = match &store.me {
            Some(_) if shown => collect(store, cid),
            _ => Vec::new(),
        };
        let Some(me) = store.me.as_ref().filter(|_| !srcs.is_empty()) else {
            self.items.clear();
            self.sig = None;
            return;
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (me.id, last.map(|m| m.id)).hash(&mut h);
        for s in &srcs {
            (s.nonce, s.look, s.content, s.kind == Kind::Files).hash(&mut h);
            for file in s.files {
                (&file.name, file.size).hash(&mut h);
            }
        }
        let sig = (h.finish(), say.lang, say.h24);
        if self.sig == Some(sig) {
            return;
        }
        self.sig = Some(sig);
        let prev = last.map(|m| Prev { author: m.author_id, ms: snowflake_ms(m.id), system: m.system.is_some() });
        let stamps: Vec<i64> = srcs.iter().map(|s| snowflake_ms(s.nonce)).collect();
        let old = std::mem::take(&mut self.items);
        self.items = srcs
            .iter()
            .zip(places(prev, me.id, &stamps))
            .map(|(s, place)| {
                let line = line_text(say.lang, say.h24, s);
                let mut k = std::collections::hash_map::DefaultHasher::new();
                (s.nonce, s.look, s.content, &line, place.grouped, place.day_sep).hash(&mut k);
                for file in s.files {
                    (&file.name, file.size).hash(&mut k);
                }
                let key = k.finish();
                Item {
                nonce: s.nonce,
                kind: s.kind,
                look: s.look,
                files: s.kind == Kind::Files,
                place,
                msg: message_of(store, cid, s, me),
                doc: None,
                line,
                // Rien de ce qui change la hauteur n'a bougé pour cet envoi : sa mesure reste.
                h: old.iter().find(|o| o.key == key).and_then(|o| o.h),
                key,
                }
            })
            .collect();
    }

    /// Mesure les envois dont la hauteur est inconnue, sans rien dessiner.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn measure(&mut self, ui: &mut egui::Ui, t: &Tokens, say: Say, origin: egui::Pos2, width: f32, snap: &dyn Fn(f32) -> f32, store: &Store, can_send: bool, acts: &mut Acts, parse: &dyn Fn(&Message) -> Doc) {
        for it in &mut self.items {
            if it.h.is_some() {
                continue;
            }
            let doc = it.doc.get_or_insert_with(|| Arc::new(parse(&it.msg))).clone();
            let h = measure(ui, origin, width, ("envoi-mesure", it.nonce), |ui| {
                item_ui(ui, t, t, say, None, it, &doc, store, can_send, acts);
            });
            it.h = Some(snap(h));
        }
    }

    /// Dessine les envois qui coupent la vue `view` (ordonnées de la liste ;
    /// `end` : haut de la queue). Renvoie les gestes demandés, et `true` si une
    /// hauteur mesurée était fausse (corrigée, image suivante).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, t: &Tokens, say: Say, images: &Images, store: &Store, can_send: bool, acts: &mut Acts, view: (f32, f32), end: f32, at: &dyn Fn(f32, f32) -> egui::Rect, snap: &dyn Fn(f32) -> f32) -> (Vec<(u64, Kind, Act)>, bool) {
        if self.failed.is_none() && self.items.iter().any(|i| style(i.look, i.files).danger) {
            self.failed = Some(failed_tokens(t));
            #[cfg(test)]
            {
                self.failed_builds += 1;
            }
        }
        let failed = self.failed.as_ref();
        let (mut out, mut corrected) = (Vec::new(), false);
        let mut y = end;
        for it in &mut self.items {
            let h = it.h.unwrap_or(0.0);
            if h > 0.0 && y + h > view.0 && y < view.1 {
                let mut child = ui.new_child(item_builder(at(snap(y), h), ("envoi", it.nonce)));
                let text_t = if style(it.look, it.files).danger { failed.unwrap_or(t) } else { t };
                if let Some(doc) = it.doc.clone()
                    && let Some(act) = item_ui(&mut child, t, text_t, say, Some(images), it, &doc, store, can_send, acts)
                {
                    out.push((it.nonce, it.kind, act));
                }
                let real = snap(child.min_rect().height());
                if (real - h).abs() > 0.5 {
                    it.h = Some(real);
                    corrected = true;
                }
            }
            y += h;
        }
        (out, corrected)
    }
}

/// Un envoi : séparateur de date éventuel, message (estompé, inerte), ligne
/// d'état. `images` absent : mesure. `t` : mise en page ; `text_t` : couleurs du texte.
#[allow(clippy::too_many_arguments)]
fn item_ui(ui: &mut egui::Ui, t: &Tokens, text_t: &Tokens, say: Say, images: Option<&Images>, it: &Item, doc: &Doc, store: &Store, can_send: bool, acts: &mut Acts) -> Option<Act> {
    let ts = snowflake_ms(it.nonce);
    if it.place.day_sep {
        let today = local_day(crate::state::store::now_ms());
        separator(ui, t, Some(&day_label(say.lang, local_day(ts), today)), None);
    }
    let st = style(it.look, it.files);
    pending_message(ui, text_t, say.lang, images, &it.msg, doc, it.place.grouped, ts, acts, st.opacity);
    if !st.line {
        return None;
    }
    let mut act = None;
    egui::Frame::new().inner_margin(line_margin(t)).show(ui, |ui| {
        act = status_ui(ui, t, say, images.is_some(), it, st, store, can_send);
    });
    act
}

/// Marges de la ligne d'état : alignée sur le texte du message.
fn line_margin(t: &Tokens) -> egui::Margin {
    let m = t.message_margin(true);
    let indent = if t.layout.messages == MessageMode::Compact {
        f32::from(t.compact_indent().left)
    } else if t.message_avatars() {
        t.message_indent()
    } else {
        0.0
    };
    egui::Margin { left: (f32::from(m.left) + indent).round().clamp(0.0, 127.0) as i8, right: m.right, top: 0, bottom: m.bottom }
}

/// Ligne d'état d'un envoi, à pleine opacité : état en petit texte, puis ses commandes.
#[allow(clippy::too_many_arguments)]
fn status_ui(ui: &mut egui::Ui, t: &Tokens, say: Say, live: bool, it: &Item, st: Style, store: &Store, can_send: bool) -> Option<Act> {
    let lang = say.lang;
    let mut act = None;
    ui.horizontal(|ui| {
        if it.files && it.look == Look::Sending {
            // Envoi de fichiers en cours : nombre, barre d'avancement, tailles, « Annuler ».
            let up = store.uploads.get(it.nonce);
            super::util::inline_icon(ui, Icon::Paperclip, t.typography.small, t.colors.muted);
            ui.label(RichText::new(up::files(lang, up.map_or(it.msg.attachments.len() as u64, |u| u.files.len() as u64))).small().color(t.colors.muted));
            if let Some(u) = up.filter(|u| u.total > 0) {
                let frac = (u.sent as f32 / u.total as f32).clamp(0.0, 1.0);
                let width = (ui.available_width() / 4.0).max(ui.spacing().interact_size.x);
                ui.add(egui::ProgressBar::new(frac).desired_width(width).desired_height(t.typography.small).fill(t.colors.accent).corner_radius(t.r_row()));
            }
            let status = match up {
                Some(u) if u.sent > 0 => uf::progress(lang, file_size(lang, u.sent), file_size(lang, u.total)),
                _ => ux::WAITING.get(lang).to_string(),
            };
            ui.add(egui::Label::new(RichText::new(status).small().color(t.colors.muted)).truncate());
        } else {
            let color = if it.look == Look::Failed { t.colors.danger } else { t.colors.muted };
            // Le texte cède la place aux commandes plutôt que de passer dessous.
            let (retry, discard) = if it.files { (ux::RETRY.get(lang), ux::DELETE.get(lang)) } else { (tx::RETRY.get(lang), tx::DELETE.get(lang)) };
            let reserve = buttons_width(ui, &[retry, discard], st.controls != Controls::RetryDiscard || !can_send);
            let text_w = (ui.available_width() - reserve).max(1.0);
            ui.scope(|ui| {
                ui.set_max_width(text_w);
                ui.add(egui::Label::new(RichText::new(&it.line).small().color(color)).truncate());
            });
        }
        let cancel = if st.controls == Controls::Cancel { Some(ux::CANCEL.get(lang)) } else { None };
        if let Some(label) = cancel
            && crate::ui::widgets::compact(ui, label).clicked()
            && live
        {
            act = Some(Act::Cancel);
        }
        if st.controls == Controls::RetryDiscard
            && can_send
            && crate::ui::widgets::compact(ui, if it.files { ux::RETRY.get(lang) } else { tx::RETRY.get(lang) }).clicked()
            && live
        {
            act = Some(Act::Retry);
        }
        if matches!(st.controls, Controls::RetryDiscard | Controls::Discard) && crate::ui::widgets::compact(ui, if it.files { ux::DELETE.get(lang) } else { tx::DELETE.get(lang) }).clicked() && live {
            act = Some(Act::Discard);
        }
    });
    act
}

/// Largeur que prennent les boutons `labels` (le premier absent si `skip_first`).
fn buttons_width(ui: &egui::Ui, labels: &[&str], skip_first: bool) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let pad = ui.spacing().button_padding.x.min(10.0);
    labels
        .iter()
        .enumerate()
        .filter(|(i, _)| !(skip_first && *i == 0))
        .map(|(_, l)| ui.painter().layout_no_wrap((*l).to_string(), font.clone(), egui::Color32::WHITE).size().x + 2.0 * pad + ui.spacing().item_spacing.x)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    /// Midi local : de la marge avant et après dans le même jour, quel que soit le fuseau.
    fn noon() -> i64 {
        use chrono::TimeZone;
        chrono::Local.with_ymd_and_hms(2023, 11, 14, 12, 0, 0).single().map_or(1_699_959_600_000, |d| d.timestamp_millis())
    }

    #[test]
    fn states_follow_the_client() {
        // En cours : 50 %, aucune action, pas de ligne pour du texte seul.
        let s = style(Look::Sending, false);
        assert_eq!((s.opacity, s.danger, s.controls, s.line), (0.5, false, Controls::None, false));
        // Avec fichiers : le message est à 50 %, la ligne (avancement, « Annuler ») reste.
        let s = style(Look::Sending, true);
        assert_eq!((s.opacity, s.controls, s.line), (0.5, Controls::Cancel, true));
        assert_eq!(style(Look::Cancelling, true).controls, Controls::None);
        // Échec : pleine opacité, texte en danger, deux actions.
        let s = style(Look::Failed, false);
        assert_eq!((s.opacity, s.danger, s.controls, s.line), (1.0, true, Controls::RetryDiscard, true));
        // Non confirmé : peut-être parti, donc pas en danger.
        let s = style(Look::Unconfirmed, false);
        assert_eq!((s.opacity, s.danger, s.controls, s.line), (1.0, false, Controls::RetryDiscard, true));
        assert_eq!(style(Look::Retrying, false).controls, Controls::Discard);
        assert_eq!(style(Look::Retrying, false).opacity, 0.5);
        let s = style(Look::Cancelled, true);
        assert_eq!((s.opacity, s.danger, s.controls), (1.0, false, Controls::RetryDiscard));
        // Aucune action sur le message lui-même ne dépend de l'état : seul « Sending » et « Retrying » sont estompés.
        for look in [Look::Failed, Look::Unconfirmed, Look::Cancelled] {
            assert_eq!(style(look, false).opacity, 1.0);
        }
    }

    /// La ligne d'état n'introduit plus un texte qui suit : aucun deux-points final, dans les deux langues.
    #[test]
    fn status_lines_end_without_a_colon() {
        let problem = Problem::Api("connection reset".into());
        let failures = [Failure::TooLarge, Failure::Unknown(Problem::Api("x".into())), Failure::Problem(Problem::Api("r".into())), Failure::Unreadable("a".into()), Failure::Changed("a".into())];
        for lang in [Lang::Fr, Lang::En] {
            let mut lines = Vec::new();
            for (look, kind) in [(Look::Failed, Kind::Text), (Look::Unconfirmed, Kind::Text), (Look::Retrying, Kind::Text), (Look::Cancelling, Kind::Files), (Look::Cancelled, Kind::Files)] {
                let s = Src { nonce: 1, content: "x", look, kind, files: &[], reason: Reason::Problem(&problem) };
                lines.push(line_text(lang, true, &s));
            }
            for f in &failures {
                for look in [Look::Failed, Look::Unconfirmed] {
                    lines.push(line_text(lang, true, &Src { nonce: 1, content: "x", look, kind: Kind::Files, files: &[], reason: Reason::Failure(f) }));
                }
            }
            for l in lines {
                assert!(!l.is_empty(), "{lang:?}");
                assert!(!l.trim_end().ends_with(':'), "{lang:?} : « {l} » finit par un deux-points");
            }
        }
        let fr = line_text(Lang::Fr, true, &Src { nonce: 1, content: "x", look: Look::Failed, kind: Kind::Text, files: &[], reason: Reason::Problem(&problem) });
        assert!(fr.starts_with("Non envoyé (") && fr.ends_with(')'), "{fr}");
        let en = line_text(Lang::En, true, &Src { nonce: 1, content: "x", look: Look::Unconfirmed, kind: Kind::Text, files: &[], reason: Reason::None });
        assert_eq!(en, "Not confirmed");
    }

    #[test]
    fn first_pending_joins_my_last_message_within_seven_minutes() {
        let mine = Some(Prev { author: 7, ms: noon(), system: false });
        let p = places(mine, 7, &[noon() + MIN, noon() + 2 * MIN]);
        assert_eq!(p, [Place { grouped: true, day_sep: false }, Place { grouped: true, day_sep: false }]);
        // Trop tard : une nouvelle tête de groupe, et la suivante s'y rattache.
        let p = places(mine, 7, &[noon() + 8 * MIN, noon() + 9 * MIN]);
        assert_eq!(p.iter().map(|p| p.grouped).collect::<Vec<_>>(), [false, true]);
        // Dernier message d'un autre, ou système : jamais regroupé avec lui.
        assert!(!places(Some(Prev { author: 8, ms: noon(), system: false }), 7, &[noon() + MIN])[0].grouped);
        assert!(!places(Some(Prev { author: 7, ms: noon(), system: true }), 7, &[noon() + MIN])[0].grouped);
        // Salon vide : tête de groupe, avec son séparateur de date.
        assert_eq!(places(None, 7, &[noon()]), [Place { grouped: false, day_sep: true }]);
    }

    #[test]
    fn a_new_day_breaks_the_group_and_gets_its_separator() {
        let mine = Some(Prev { author: 7, ms: noon(), system: false });
        let p = places(mine, 7, &[noon() + 30 * 3_600_000, noon() + 30 * 3_600_000 + MIN]);
        assert_eq!(p, [Place { grouped: false, day_sep: true }, Place { grouped: true, day_sep: false }]);
    }

    /// Le message système du type d'un message reçu ne sert pas de prototype (vérifié plus haut) ;
    /// ici, la fonction ne dépend que de ce qu'on lui donne.
    #[test]
    fn places_is_pure_and_total() {
        assert!(places(None, 1, &[]).is_empty());
    }
}
