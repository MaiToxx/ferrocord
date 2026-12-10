//! Aperçu des fichiers texte et de code joints (lot L39) : sous la carte du
//! fichier, ses premières lignes dans un bloc de code (même rendu et même
//! coloration que les blocs des messages), puis « Déplier » et « Voir le
//! fichier entier ».
//!
//! Le fichier n'est téléchargé que lorsque sa carte est dessinée (donc
//! visible), par le cache des images (mémoire puis disque) et hors du fil
//! d'interface ; seules les premières lignes sont gardées, déjà mises en forme.
//! Tant que le texte n'est pas là, ou s'il est illisible, la carte reste seule,
//! comme avant. L'état est rangé dans la mémoire d'egui, borné ; sa version
//! ([`rev`]) change à chaque arrivée ou dépliage, pour que la liste des
//! messages remesure les hauteurs.

use super::attachments::{Action, Hot};
use crate::i18n::{t as tx, Lang};
use crate::images::Images;
use crate::state::markdown::{syntax, Block, BlockKind, Doc};
use crate::state::model::Attachment;
use crate::theme::Tokens;
use eframe::egui::{self, Id, RichText, Sense};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Lignes montrées d'abord.
pub(super) const COLLAPSED_LINES: usize = 6;
/// Lignes montrées une fois déplié ; le reste est à lire dans le fichier entier.
pub(super) const EXPANDED_LINES: usize = 40;
/// Longueur d'une ligne au-delà de laquelle elle est coupée (le bloc ne s'allonge pas sans fin).
const MAX_LINE_CHARS: usize = 240;
/// Aperçus gardés au plus (les moins récemment vus sont oubliés).
const MAX_ENTRIES: usize = 96;

/// Premières lignes d'un fichier, mises en forme.
pub(super) struct Loaded {
    /// Nombre de lignes du fichier.
    pub lines: usize,
    short: Arc<Doc>,
    long: Arc<Doc>,
}

impl Loaded {
    /// Y a-t-il de quoi déplier ?
    pub(super) fn foldable(&self) -> bool {
        self.lines > COLLAPSED_LINES
    }
}

/// Mise en forme des premières lignes de `bytes` (texte UTF-8, BOM et fins de ligne Windows
/// acceptés) ; `None` si le contenu n'est pas du texte (octet nul) ou est vide.
pub(super) fn build(bytes: &[u8], lang: Option<&str>) -> Option<Loaded> {
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut lines = 0;
    let mut kept: Vec<String> = Vec::with_capacity(EXPANDED_LINES);
    for line in text.lines() {
        lines += 1;
        if kept.len() < EXPANDED_LINES {
            kept.push(if line.chars().count() > MAX_LINE_CHARS { line.chars().take(MAX_LINE_CHARS).chain(std::iter::once('…')).collect() } else { line.to_string() });
        }
    }
    if lines == 0 || kept.iter().all(|l| l.trim().is_empty()) {
        return None;
    }
    let doc = |n: usize| {
        let code = kept[..n.min(kept.len())].join("\n");
        let block = Block { kind: BlockKind::Code { lang: lang.map(str::to_string), spoiler: None }, quote: false, spans: syntax::highlight(lang, &code) };
        Arc::new(Doc { blocks: vec![block], ..Doc::default() })
    };
    Some(Loaded { lines, short: doc(COLLAPSED_LINES), long: doc(EXPANDED_LINES) })
}

/// Un échec réseau est retenté au plus tôt après ce délai (la carte est redessinée).
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// Pièces jointes dont l'aperçu a changé gardées au plus, avant la remesure de tout.
const MAX_CHANGED: usize = 256;

enum Slot {
    Loading,
    Failed(Instant),
    Ready(Arc<Loaded>),
}

struct Entry {
    /// Version de l'adresse de la pièce jointe : une adresse rafraîchie repart de zéro.
    rev: u32,
    slot: Slot,
    expanded: bool,
    /// Dernier affichage (ordre d'oubli).
    seen: u64,
}

#[derive(Default)]
struct Previews {
    map: HashMap<u64, Entry>,
    clock: u64,
    /// Change à chaque arrivée de texte, échec ou dépliage.
    rev: u64,
    /// Pièces jointes touchées depuis la dernière lecture par la liste des messages.
    changed: Vec<u64>,
    /// Trop de pièces touchées d'un coup : la liste remesure tout.
    overflow: bool,
}

impl Previews {
    /// Note le changement de l'aperçu de la pièce jointe `id`.
    fn touch(&mut self, id: u64) {
        self.rev += 1;
        if self.changed.len() >= MAX_CHANGED {
            self.overflow = true;
        } else if !self.changed.contains(&id) {
            self.changed.push(id);
        }
    }
}

type Shared = Arc<Mutex<Previews>>;

fn shared(ctx: &egui::Context) -> Shared {
    let id = Id::unique("ferrocord.apercu-texte");
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Shared>(id, Shared::default).clone())
}

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, Previews> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

/// Version de l'état des aperçus : la liste des messages refait ses hauteurs quand elle change.
pub(super) fn rev(ctx: &egui::Context) -> u64 {
    lock(&shared(ctx)).rev
}

/// Pièces jointes dont l'aperçu a changé depuis le dernier appel, et `true` si trop ont changé
/// pour être comptées (tout est à remesurer).
pub(super) fn take_changed(ctx: &egui::Context) -> (Vec<u64>, bool) {
    let s = shared(ctx);
    let mut p = lock(&s);
    (std::mem::take(&mut p.changed), std::mem::take(&mut p.overflow))
}

/// Bascule « Déplier » / « Replier » de la pièce jointe `id`.
pub(super) fn toggle(ctx: &egui::Context, id: u64) {
    let s = shared(ctx);
    let mut p = lock(&s);
    if let Some(e) = p.map.get_mut(&id) {
        e.expanded = !e.expanded;
        p.touch(id);
    }
    drop(p);
    ctx.request_repaint();
}

/// Aperçu de `a` sous sa carte. Sans `images` (la mesure), le fichier n'est jamais demandé.
pub(super) fn show<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, a: &'a Attachment, hot: &mut Hot<'a>) {
    let Some(kind) = a.text_preview() else { return };
    let s = shared(ui.ctx());
    let (loaded, expanded) = {
        let mut p = lock(&s);
        p.clock += 1;
        let clock = p.clock;
        // Adresse rafraîchie, ou échec assez ancien pour être retenté (réseau revenu).
        if p.map.get(&a.id).is_some_and(|e| e.rev != a.rev || matches!(e.slot, Slot::Failed(at) if images.is_some() && at.elapsed() >= RETRY_AFTER)) {
            p.map.remove(&a.id);
        }
        let fresh = !p.map.contains_key(&a.id);
        if fresh {
            // Demande seulement quand la carte est dessinée pour de bon.
            let Some(images) = images else { return };
            if p.map.len() >= MAX_ENTRIES
                && let Some(old) = p.map.iter().min_by_key(|(_, e)| e.seen).map(|(k, _)| *k)
            {
                p.map.remove(&old);
            }
            p.map.insert(a.id, Entry { rev: a.rev, slot: Slot::Loading, expanded: false, seen: clock });
            let (key, ext, ctx, shared_s) = (a.id, kind.to_string(), ui.ctx().clone(), s.clone());
            drop(p);
            let started = images.fetch_cached(a.url.clone(), move |res| {
                let slot = match res.ok().and_then(|bytes| build(&bytes, Some(&ext))) {
                    Some(l) => Slot::Ready(Arc::new(l)),
                    None => Slot::Failed(Instant::now()),
                };
                let mut p = lock(&shared_s);
                if let Some(e) = p.map.get_mut(&key) {
                    e.slot = slot;
                    p.touch(key);
                }
                drop(p);
                ctx.request_repaint();
            });
            if !started {
                let mut p = lock(&s);
                if let Some(e) = p.map.get_mut(&a.id) {
                    e.slot = Slot::Failed(Instant::now());
                }
            }
            return;
        }
        let Some(e) = p.map.get_mut(&a.id) else { return };
        e.seen = clock;
        match &e.slot {
            Slot::Ready(l) => (l.clone(), e.expanded),
            Slot::Loading | Slot::Failed(_) => return,
        }
    };
    ui.add_space(t.spacing.media_gap);
    let doc = if expanded { &loaded.long } else { &loaded.short };
    let mut zones = Vec::new();
    super::markdown::doc_ui(ui, t, lang, a.id, doc, &[], false, &mut zones);
    super::markdown::zones_ui(ui, t, a.id, super::profile::Seen::Here, zones);
    if !loaded.foldable() {
        return;
    }
    ui.add_space(t.spacing.item_y);
    ui.horizontal(|ui| {
        let link = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).color(t.colors.link)).sense(Sense::hover())).rect;
        let fold = if expanded { tx::PREVIEW_COLLAPSE } else { tx::PREVIEW_EXPAND }.get(lang);
        let rect = link(ui, fold);
        hot.add(rect, Action::Preview(a.id), None);
        ui.add_space(t.spacing.item_x);
        let rect = link(ui, tx::PREVIEW_OPEN_FULL.get(lang));
        hot.add(rect, Action::Open(&a.url), None);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(n: usize) -> Vec<u8> {
        (1..=n).map(|i| format!("ligne {i}")).collect::<Vec<_>>().join("\r\n").into_bytes()
    }

    fn plain(d: &Doc) -> String {
        d.plain()
    }

    #[test]
    fn six_lines_then_forty_and_the_total() {
        let l = build(&text(100), Some("txt")).expect("texte");
        assert_eq!(l.lines, 100);
        assert_eq!(plain(&l.short).lines().count(), COLLAPSED_LINES);
        assert!(plain(&l.short).ends_with("ligne 6"));
        assert_eq!(plain(&l.long).lines().count(), EXPANDED_LINES);
        assert!(l.foldable());
        let small = build(&text(3), None).expect("texte");
        assert!(!small.foldable());
        assert_eq!(plain(&small.short), "ligne 1\nligne 2\nligne 3");
    }

    #[test]
    fn code_is_highlighted_and_binary_or_empty_is_refused() {
        let l = build(b"fn main() {\n    let x = 1;\n}\n", Some("rs")).expect("code");
        assert!(l.short.blocks[0].spans.len() > 1, "coloré par morceaux");
        assert!(matches!(&l.short.blocks[0].kind, BlockKind::Code { lang: Some(l), .. } if l == "rs"));
        assert!(build(b"MZ\0\0binaire", None).is_none());
        assert!(build(b"", None).is_none());
        assert!(build(b"  \n\n", None).is_none());
        assert_eq!(plain(&build(b"\xef\xbb\xbfa\nb", None).unwrap().short), "a\nb", "BOM retiré");
    }

    #[test]
    fn long_lines_are_cut() {
        let l = build("x".repeat(1000).as_bytes(), None).expect("texte");
        assert_eq!(plain(&l.short).chars().count(), MAX_LINE_CHARS + 1);
    }

    /// Aperçu en mémoire : six lignes sous la carte, plus haut une fois déplié, et la version bouge.
    #[test]
    fn preview_is_drawn_from_the_cache_and_unfolds() {
        let ctx = egui::Context::default();
        let t = crate::theme::Preset::Sombre.tokens();
        let a = Attachment { id: 77, name: "notes.txt".into(), url: "https://cdn.discordapp.com/attachments/1/2/notes.txt".into(), size: 900, content_type: Some("text/plain".into()), ..Attachment::default() };
        {
            let s = shared(&ctx);
            lock(&s).map.insert(77, Entry { rev: a.rev, slot: Slot::Ready(Arc::new(build(&text(30), Some("txt")).unwrap())), expanded: false, seen: 0 });
        }
        let height = |ctx: &egui::Context| {
            let mut h = 0.0;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 900.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut hot = Hot::default();
                show(ui, &t, Lang::Fr, None, &a, &mut hot);
                assert_eq!(hot.rects().len(), 2, "Déplier et Voir le fichier entier");
                h = ui.min_rect().height();
            });
            out.textures_delta.clear();
            h
        };
        let before = (height(&ctx), rev(&ctx));
        assert!(before.0 > 20.0, "le bloc est dessiné");
        toggle(&ctx, 77);
        let after = (height(&ctx), rev(&ctx));
        assert!(after.0 > before.0, "déplié : plus haut");
        assert_ne!(after.1, before.1, "la liste doit remesurer");
        assert_eq!(take_changed(&ctx), (vec![77], false), "seule cette pièce jointe est à remesurer");
        assert_eq!(take_changed(&ctx), (Vec::new(), false), "lue une fois");
    }
}
