//! Une tuile de la vue d'appel (caméra ou avatar, nom, anneau de parole,
//! muet et sourdine, vignette « EN DIRECT ») et la disposition des tuiles.
//!
//! Textures : une par tuile affichée, mise à jour seulement quand
//! `VideoSink` a une image plus récente ; une tuile qui n'est plus dessinée
//! perd sa texture à la fin de l'image (`VideoUi::end_frame`), sauf quand la
//! fenêtre principale n'est pas vue ou qu'une page opaque la couvre : les
//! textures attendent alors le retour, sans que rien soit décodé.

use super::icons::{self, Glyph};
use crate::i18n::table::video::{p as vp, t as vt};
use crate::i18n::Lang;
use crate::images::Images;
use crate::state::model::Avatar;
use super::gpu::{Gpu, Lease};
use crate::state::video::{Image, Tile, TileKind, VideoSink};
use crate::theme::Tokens;
use crate::ui::util::{image_pixels, paint_avatar, rgba_image};
use crate::ui::voice::icons::{self as vicons, VIcon};
use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use std::collections::HashMap;
use std::sync::Arc;

/// Proportions d'une tuile.
pub(super) const RATIO: f32 = 16.0 / 9.0;

/// Spectateurs nommés au plus dans la bulle du badge.
pub(super) const VIEWER_NAMES: usize = 12;

/// Ce qu'une tuile montre, lu du magasin avant le dessin.
#[derive(Clone, Debug)]
pub(super) struct TileView {
    pub tile: Tile,
    pub kind: TileKind,
    pub name: String,
    /// Nom de la personne, sans « Écran de » : ses initiales quand l'avatar n'a pas d'image.
    pub who: String,
    pub avatar: Avatar,
    pub speaking: bool,
    pub muted: bool,
    pub deafened: bool,
    pub viewers: usize,
    /// Noms des spectateurs (au plus [`VIEWER_NAMES`], puis « et N autres »), montrés
    /// dans une bulle au survol du badge : tirés des données déjà reçues, sans requête.
    pub viewer_names: Vec<String>,
    pub paused: bool,
    /// Direct regardé dont la connexion n'est pas encore établie.
    pub connecting: bool,
    /// Direct abandonné faute d'image : la tuile propose de réessayer.
    pub gave_up: bool,
    /// Son d'un direct regardé (pas le mien) : sa clé dans les réglages par
    /// personne (identifiant de son auteur et bit `STREAM_AUDIO`), son volume
    /// et son muet. Réglé à part de la voix de la personne.
    pub sound: Option<(u64, crate::state::voice::UserVoice)>,
    /// Voix d'une autre personne connectée : son identifiant, son volume et
    /// son muet pour moi, réglables depuis sa tuile.
    pub voice: Option<(u64, crate::state::voice::UserVoice)>,
    /// Caméra d'une autre personne : son identifiant et « je ne reçois plus sa vidéo » (la tuile
    /// montre alors son avatar), pour le menu de la tuile.
    pub video_toggle: Option<(u64, bool)>,
    /// Réaction émoji reçue il y a moins de 3 s (émoji, âge en ms) : flotte au-dessus de la tuile.
    pub reaction: Option<(crate::state::calls::EffectEmoji, i64)>,
}

impl TileView {
    pub(super) fn has_video(&self) -> bool {
        matches!(self.kind, TileKind::Person { camera: true } | TileKind::Stream { watching: true, .. })
    }

    /// État d'un direct regardé à dire sur la tuile, avec ou sans image reçue.
    fn state_note(&self) -> Option<crate::i18n::Text> {
        match self.kind {
            TileKind::Stream { watching: true, .. } if self.paused => Some(vt::PAUSED),
            TileKind::Stream { watching: true, .. } if self.connecting => Some(vt::CONNECTING),
            TileKind::Stream { watching: false, .. } if self.gave_up => Some(vt::NO_PICTURE),
            _ => None,
        }
    }

    /// Texte du bouton du centre d'un direct pas regardé.
    fn watch_label(&self) -> crate::i18n::Text {
        if self.gave_up {
            vt::RETRY
        } else {
            vt::WATCH
        }
    }
}

/// Geste fait sur une tuile, appliqué après le dessin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TileAct {
    Focus(Tile),
    Unfocus,
    Fullscreen(Tile),
    PopOut(Tile),
    Watch(String),
    StopWatching(String),
    /// Volume d'une voix ou du son d'un direct (pour cent) ; `done` : curseur relâché.
    Volume { user: u64, volume: u16, done: bool },
    /// Voix, ou son d'un direct, coupé pour moi.
    LocalMute(u64, bool),
    /// Ne plus recevoir (vrai) ou recevoir de nouveau (faux) la vidéo d'une personne.
    VideoOff(u64, bool),
}

/// Largeur minimale du volet de volume d'une personne.
const VOICE_MENU_WIDTH: f32 = 208.0;

/// Volume et « muet pour moi » d'une personne, dans un volet ou un menu de tuile.
fn voice_pick(ui: &mut egui::Ui, t: &Tokens, lang: Lang, user: u64, p: crate::state::voice::UserVoice) -> Option<TileAct> {
    use crate::ui::voice::VoiceAct;
    match crate::ui::voice::volume_block(ui, t, lang, user, p)? {
        VoiceAct::Volume { user, volume, done } => Some(TileAct::Volume { user, volume, done }),
        VoiceAct::LocalMute(user, muted) => Some(TileAct::LocalMute(user, muted)),
        _ => None,
    }
}

/// Texture d'une tuile : celle du processeur (image RGBA téléversée) ou, pour
/// une grande tuile YUV, la case de la conversion par la carte graphique. La
/// tuile garde la dernière des deux jusqu'à la première image de l'autre chemin.
#[derive(Default)]
struct Shown {
    tex: Option<TextureHandle>,
    /// Génération de l'image téléversée.
    generation: u64,
    /// L'image téléversée, partagée avec egui jusqu'à ce qu'il l'ait passée à
    /// la carte graphique : à l'image suivante, son tampon retourne au
    /// convertisseur ([`VideoSink::give_back`]). Rien n'est alloué ni recopié
    /// par image sur le fil d'interface.
    last: Option<Arc<egui::ColorImage>>,
    /// Case de la réserve de la conversion par la carte, rendue avec la tuile
    /// et dès que la tuile repasse sur le processeur : une tuile au processeur
    /// ne garde ni case, ni cible, ni plans en mémoire de la carte.
    lease: Option<Lease>,
    /// La dernière image est celle de la carte (sinon celle du processeur).
    on_gpu: bool,
    /// Taille de l'image rendue par la carte.
    gpu_size: Vec2,
}

impl Shown {
    /// La texture à dessiner et sa taille.
    fn view(&self) -> Option<(egui::TextureId, Vec2)> {
        if self.on_gpu {
            self.lease.as_ref().map(|l| (l.id, self.gpu_size))
        } else {
            self.tex.as_ref().map(|t| (t.id(), t.size_vec2()))
        }
    }
}

/// Textures des tuiles affichées et tuiles dessinées à cette image.
#[derive(Default)]
pub(super) struct Screens {
    textures: HashMap<Tile, Shown>,
    /// Tuiles à vidéo dessinées à cette image, taille en pixels physiques.
    pub drawn: Vec<(Tile, (u32, u32))>,
    /// Pour chaque tuile de `drawn` : dessinée dans la fenêtre principale
    /// (sinon, seulement dans une fenêtre détachée). Les deux vecteurs gardent
    /// leur capacité d'une image à l'autre.
    in_root: Vec<bool>,
    /// Tuiles des fenêtres détachées à la dernière image : les seules qui
    /// restent affichées quand la fenêtre principale n'est plus vue.
    detached: Vec<(Tile, (u32, u32))>,
    /// Des tuiles ont été dessinées dans la fenêtre principale à la dernière image.
    root_shown: bool,
    /// Fenêtre principale réduite ou cachée : ses tuiles ne sont plus dessinées.
    hidden: bool,
    /// Une page opaque couvre la fenêtre principale : les tuiles n'y sont plus
    /// dessinées, leurs textures restent.
    pub keep: bool,
    /// Un voile recouvre la fenêtre principale (paramètres en fenêtre) : ses tuiles
    /// restent sur leur dernière image, sans image prise ni inscription (comme
    /// `hidden`) ; seules les fenêtres détachées jouent.
    pub frozen: bool,
    /// Conversion par la carte graphique (`None` : processeur seul).
    gpu: Option<Gpu>,
    /// Le chemin carte est ouvert à `VideoSink` (réserve inscrite).
    gpu_open: bool,
}

impl Screens {
    /// Crée la conversion par la carte (création de l'application, contexte courant).
    pub(super) fn attach_gpu(&mut self, gl: Option<&Arc<eframe::glow::Context>>) {
        if let Some(gl) = gl.filter(|_| crate::state::video::gpu_allowed(std::env::var("FERROCORD_VIDEO_GPU").ok().as_deref())) {
            self.gpu = Gpu::init(gl);
        }
    }

    /// Chaque image : inscrit la réserve dans egui, ouvre le chemin carte à
    /// `VideoSink` une fois prête, et le referme au premier échec.
    pub(super) fn gpu_frame(&mut self, frame: &mut eframe::Frame, sink: &VideoSink) {
        let Some(gpu) = self.gpu.as_mut() else { return };
        if !self.gpu_open && !gpu.broken() {
            gpu.register(frame);
            if gpu.ready() {
                sink.set_gpu(true);
                self.gpu_open = true;
            }
        } else if self.gpu_open && gpu.broken() {
            sink.set_gpu(false);
            self.gpu_open = false;
        }
    }

    /// Fermeture de l'application : la carte rend tout ce qu'elle tenait.
    pub(super) fn gpu_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.textures.clear();
        if let (Some(mut gpu), Some(gl)) = (self.gpu.take(), gl) {
            gpu.exit(gl);
        }
    }

    /// Texture de la tuile, mise à jour si une image plus récente attend.
    /// `painter` reçoit, pour une image YUV de la conversion par la carte, le
    /// rappel de peinture qui la téléverse et la convertit.
    fn texture(&mut self, ctx: &egui::Context, sink: &VideoSink, tile: &Tile, rect: Rect, painter: &egui::Painter) -> Option<(egui::TextureId, Vec2)> {
        let root = ctx.viewport_id() == egui::ViewportId::ROOT;
        if root && (self.hidden || self.frozen) {
            // Fenêtre principale non vue ou sous un voile : ni inscription, ni image prise, la dernière texture reste.
            return self.textures.get(tile).and_then(Shown::view);
        }
        let ppp = ctx.pixels_per_point();
        let px = ((rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32);
        match self.drawn.iter().position(|(t, _)| t == tile) {
            // Dessinée deux fois (grille sous le plein écran) : la plus grande taille compte.
            Some(i) => {
                let s = &mut self.drawn[i].1;
                *s = (s.0.max(px.0), s.1.max(px.1));
                self.in_root[i] |= root;
            }
            None => {
                self.drawn.push((tile.clone(), px));
                self.in_root.push(root);
            }
        }
        if let Some(shape) = self.gpu.as_ref().and_then(|g| g.sweep_shape(rect)) {
            painter.add(shape);
        }
        let seen = self.textures.get(tile).map_or(0, |e| e.generation);
        if let Some((generation, img)) = sink.take_image(tile, seen) {
            match img {
                Image::Rgba(img) => {
                    let image = Arc::new(rgba_image(img.width, img.height, img.pixels));
                    let e = self.textures.entry(tile.clone()).or_default();
                    match &mut e.tex {
                        Some(tex) => tex.set(image.clone(), TextureOptions::LINEAR),
                        None => e.tex = Some(ctx.load_texture("video", image.clone(), TextureOptions::LINEAR)),
                    }
                    (e.generation, e.on_gpu) = (generation, false);
                    // Retour au processeur : la case retourne à la réserve (la `Drop` la marque à libérer).
                    if e.lease.take().is_some() {
                        sink.allow_gpu_again();
                    }
                    // L'image d'avant est téléversée depuis au moins une image :
                    // si egui l'a lâchée, son tampon sert à la conversion suivante.
                    if let Some(old) = e.last.replace(image).and_then(|old| Arc::try_unwrap(old).ok()) {
                        sink.give_back(tile, image_pixels(old));
                    }
                }
                Image::Planes(planes) => {
                    let e = self.textures.entry(tile.clone()).or_default();
                    if e.lease.is_none() {
                        e.lease = self.gpu.as_ref().and_then(|g| g.lease());
                    }
                    match &e.lease {
                        Some(lease) => {
                            let out = planes.out;
                            painter.add(lease.pass_shape(rect, planes, sink, tile));
                            (e.generation, e.on_gpu, e.gpu_size) = (generation, true, Vec2::new(out.0 as f32, out.1 as f32));
                        }
                        // Plus de case libre : cette image est perdue, les suivantes passent par le processeur.
                        None => {
                            sink.give_back_planes(tile, planes);
                            sink.deny_gpu(tile);
                        }
                    }
                }
            }
        }
        self.textures.get(tile).and_then(Shown::view)
    }

    /// Fin d'image : seules les tuiles dessinées gardent une texture et reçoivent des images.
    pub(super) fn end_frame(&mut self, sink: &VideoSink) {
        let Self { textures, drawn, in_root, detached, keep, hidden, frozen, .. } = self;
        self.root_shown = in_root.iter().any(|r| *r);
        detached.clear();
        detached.extend(drawn.iter().zip(in_root.iter()).filter(|(_, root)| !**root).map(|(d, _)| d.clone()));
        if *keep || *hidden || *frozen {
            rewind_unshown(textures, drawn);
        } else {
            textures.retain(|t, _| drawn.iter().any(|(d, _)| d == t));
        }
        sink.show(drawn);
        drawn.clear();
        in_root.clear();
    }

    /// La fenêtre principale n'est plus vue, ou l'est de nouveau. Quand elle
    /// ne l'est plus, ses tuiles sortent d'un coup de la file d'images
    /// (décodage arrêté, définition 0 demandée) sans attendre une image qui ne
    /// viendra pas : seules restent celles des fenêtres détachées.
    pub(super) fn set_main_hidden(&mut self, hidden: bool, sink: &VideoSink) {
        if hidden == self.hidden {
            return;
        }
        self.hidden = hidden;
        if hidden {
            rewind_unshown(&mut self.textures, &self.detached);
            sink.show(&self.detached);
        }
    }

    /// Une tuile a déjà été dessinée dans la fenêtre principale à cette image
    /// (la vue d'appel est donc là), ou la fenêtre n'est pas vue, ou une page opaque ou un voile la
    /// recouvre : pas d'incrustation.
    pub(super) fn main_busy(&self) -> bool {
        self.hidden || self.keep || self.frozen || self.in_root.iter().any(|r| *r)
    }

    /// Une tuile est montrée dans une fenêtre détachée.
    pub(super) fn detached_shown(&self) -> bool {
        !self.detached.is_empty()
    }

    /// Une tuile est regardée : dans la fenêtre principale vue, ou détachée.
    pub(super) fn watching(&self) -> bool {
        (self.root_shown && !self.hidden && !self.keep && !self.frozen) || self.detached_shown()
    }

    #[cfg(test)]
    pub(super) fn textures(&self) -> usize {
        self.textures.len()
    }
}

/// Les textures des tuiles qui ne sont plus affichées sont gardées, mais
/// leur file d'images repart de zéro au retour : la génération aussi.
fn rewind_unshown(textures: &mut HashMap<Tile, Shown>, shown: &[(Tile, (u32, u32))]) {
    for (t, e) in textures {
        if !shown.iter().any(|(d, _)| d == t) {
            e.generation = 0;
        }
    }
}

/// Ce dont une tuile a besoin pour se dessiner.
pub(super) struct Cx<'a> {
    pub t: &'a Tokens,
    pub lang: Lang,
    pub images: &'a Images,
    pub sink: &'a VideoSink,
    pub screens: &'a mut Screens,
    /// Rectangles que l'appelant peint par-dessus la tuile (croix du plein écran,
    /// épingle de la fenêtre détachée) : les surimpressions des préréglages calqués les évitent.
    pub avoid: &'a [Rect],
    /// Petites tuiles de la bande des autres : marges réduites des surimpressions (calqués).
    pub compact: bool,
}

/// Texte de la bulle des spectateurs : un nom par ligne, puis « … et N autres »
/// quand `total` dépasse les noms donnés.
pub(super) fn viewers_tip(names: &[String], total: usize, lang: Lang) -> String {
    let mut text = names.join("\n");
    if total > names.len() {
        text.push('\n');
        text.push_str(&crate::i18n::table::video::f::viewers_more(lang, (total - names.len()) as u64));
    }
    text
}

/// Rectangle de proportions `size` centré dans `area`, aussi grand que possible.
fn contain(area: Rect, size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return area;
    }
    let s = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * s)
}

/// Grille de `n` tuiles 16:9 dans `area` : le nombre de colonnes qui donne
/// les plus grandes tuiles, l'ensemble centré.
pub(super) fn grid(area: Rect, n: usize, gap: f32) -> Vec<Rect> {
    if n == 0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return Vec::new();
    }
    let mut best = (0.0f32, 1usize);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = ((area.width() - gap * (cols - 1) as f32) / cols as f32).min((area.height() - gap * (rows - 1) as f32) / rows as f32 * RATIO);
        if w > best.0 {
            best = (w, cols);
        }
    }
    let (w, cols) = (best.0.max(1.0), best.1);
    let h = w / RATIO;
    let rows = n.div_ceil(cols);
    let total_h = h * rows as f32 + gap * (rows - 1) as f32;
    let top = area.top() + (area.height() - total_h) / 2.0;
    (0..n)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            // Dernière rangée incomplète : centrée elle aussi.
            let in_row = if r == rows - 1 { n - r * cols } else { cols };
            let row_w = w * in_row as f32 + gap * (in_row - 1) as f32;
            let left = area.left() + (area.width() - row_w) / 2.0;
            Rect::from_min_size(pos2(left + c as f32 * (w + gap), top + r as f32 * (h + gap)), vec2(w, h))
        })
        .collect()
}

/// Ce qu'il faut savoir pour poser les surimpressions d'une tuile.
#[derive(Clone, Copy, Default)]
pub(super) struct OverlayIn {
    /// Petite tuile de la bande : marges réduites.
    pub compact: bool,
    /// Taille de la pastille « EN DIRECT » ; `None` hors direct.
    pub live: Option<Vec2>,
    /// Largeur du compte des spectateurs ; `None` sans spectateur.
    pub viewers_w: Option<f32>,
    /// Nombre de boutons de survol (0 à 3) ; 0 hors survol.
    pub buttons: usize,
    /// Côté d'un bouton.
    pub side: f32,
    /// Taille de la barre de son d'un direct regardé ; `None` hors survol.
    pub sound: Option<Vec2>,
}

/// Rectangles des surimpressions d'une tuile.
#[derive(Clone, Copy)]
pub(super) struct OverlayPlaces {
    pub live: Option<Rect>,
    pub viewers: Option<Rect>,
    /// De droite à gauche : plein écran, détacher, arrêter de regarder.
    pub buttons: [Rect; 3],
    pub n: usize,
    pub sound: Option<Rect>,
    /// Bord gauche de l'ensemble boutons et barre de son.
    pub cluster_left: Option<f32>,
    /// Écart à garder entre ce groupe et l'étiquette du nom.
    pub gap: f32,
}

/// Pose les surimpressions d'une tuile. Préréglages calqués : « EN DIRECT » et
/// spectateurs en haut à droite, boutons en bas à droite, barre de son à leur
/// gauche ou au-dessus, le tout à l'écart de `avoid` (valeurs relevées sur le
/// client). Les autres préréglages gardent les positions d'origine.
pub(super) fn overlay_places(t: &Tokens, rect: Rect, inp: &OverlayIn, avoid: &[Rect]) -> OverlayPlaces {
    let pad = t.spacing.media_gap.max(2.0);
    let icon = t.typography.small + 2.0;
    let mut out = OverlayPlaces { live: None, viewers: None, buttons: [Rect::NOTHING; 3], n: 0, sound: None, cluster_left: None, gap: pad };
    let n = inp.buttons.min(3);
    if !t.calque() {
        out.live = inp.live.map(|s| Rect::from_min_size(rect.min + Vec2::splat(pad), s));
        if let (Some(l), Some(w)) = (out.live, inp.viewers_w) {
            out.viewers = Some(Rect::from_min_size(pos2(l.right() + pad / 2.0, l.top()), vec2(w, l.height())));
        }
        if n > 0 && rect.width() > icon * 6.0 {
            let mut right = rect.right() - pad;
            for b in out.buttons.iter_mut().take(n) {
                *b = Rect::from_min_size(pos2(right - inp.side, rect.top() + pad), Vec2::splat(inp.side));
                right -= inp.side + pad / 2.0;
            }
            out.n = n;
        }
        if let Some(s) = inp.sound
            && rect.width() > icon * 16.0
        {
            out.sound = Some(Rect::from_min_max(pos2(rect.right() - pad - s.x, rect.bottom() - pad - s.y), pos2(rect.right() - pad, rect.bottom() - pad)));
        }
        return out;
    }
    let (m, g) = if inp.compact { (4.0, 4.0) } else { (12.0, 8.0) };
    out.gap = g;
    // Haut : pastille au bord droit, spectateurs à sa gauche ; le groupe glisse à gauche d'un obstacle.
    if let Some(s) = inp.live {
        let live = Rect::from_min_size(pos2(rect.right() - 8.0 - s.x, rect.top() + 8.0), s);
        let viewers = inp.viewers_w.map(|w| Rect::from_min_size(pos2(live.left() - 8.0 - w, live.top()), vec2(w, live.height())));
        let left = viewers.map_or(live.left(), |v| v.left());
        let group = Rect::from_min_max(pos2(left, live.top()), live.max);
        let dx = avoid.iter().filter(|a| group.intersects(a.expand(8.0))).map(|a| a.left() - 8.0 - group.right()).fold(0.0f32, f32::min);
        out.live = Some(live.translate(vec2(dx, 0.0)));
        out.viewers = viewers.map(|v| v.translate(vec2(dx, 0.0)));
    }
    // Bas : boutons de droite à gauche.
    if n > 0 && rect.width() > icon * 6.0 {
        let bottom = rect.bottom() - m;
        let mut bs = [Rect::NOTHING; 3];
        let mut right = rect.right() - m;
        for b in bs.iter_mut().take(n) {
            *b = Rect::from_min_size(pos2(right - inp.side, bottom - inp.side), Vec2::splat(inp.side));
            right -= inp.side + g;
        }
        let dx = avoid.iter().filter(|a| bs[..n].iter().any(|b| b.intersects(a.expand(g)))).map(|a| a.left() - g - bs[0].right()).fold(0.0f32, f32::min);
        for b in bs.iter_mut().take(n) {
            *b = b.translate(vec2(dx, 0.0));
        }
        if bs[n - 1].left() >= rect.left() + m {
            out.buttons = bs;
            out.n = n;
        }
    }
    if out.n == 0 {
        return out;
    }
    let (first, last) = (out.buttons[0], out.buttons[out.n - 1]);
    if let Some(s) = inp.sound {
        let free = |r: Rect| !avoid.iter().any(|a| r.intersects(a.expand(g)));
        let beside = Rect::from_min_size(pos2(last.left() - g - s.x, rect.bottom() - m - s.y), s);
        let above = Rect::from_min_size(pos2(first.right() - s.x, first.top() - g - s.y), s);
        let top_limit = out.live.map_or(rect.top() + m, |l| l.bottom() + 8.0);
        out.sound = if beside.left() >= rect.left() + m + icon * 4.0 && free(beside) {
            Some(beside)
        } else if above.left() >= rect.left() + m && above.top() >= top_limit && free(above) {
            Some(above)
        } else {
            None
        };
    }
    out.cluster_left = Some(out.sound.map_or(last.left(), |b| b.left().min(last.left())));
    out
}

/// Coins d'un rectangle réduit de `by` de chaque côté : le rayon diminue d'autant.
fn shrink_radius(r: egui::CornerRadius, by: f32) -> egui::CornerRadius {
    let f = |v: u8| (f32::from(v) - by).max(0.0).round() as u8;
    egui::CornerRadius { nw: f(r.nw), ne: f(r.ne), sw: f(r.sw), se: f(r.se) }
}

/// Petit bouton-icône posé sur une tuile.
fn overlay_button(ui: &mut egui::Ui, t: &Tokens, rect: Rect, id: egui::Id, tip: &str, paint: impl FnOnce(&egui::Painter, Rect, Color32)) -> bool {
    let r = ui.interact(rect, id, Sense::click());
    let fill = if r.hovered() { t.media_veil().to_opaque() } else { t.media_veil() };
    ui.painter().rect_filled(rect, t.r_row(), fill);
    paint(ui.painter(), rect.shrink(rect.width() * 0.2), t.on_media());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    r.on_hover_text(tip).clicked()
}

/// Geste fait sur la tuile incrustée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PipAct {
    /// Clic sur la tuile : retour à l'appel.
    Back,
    /// Croix : arrêter de regarder le direct, ou fermer la caméra incrustée.
    Close,
}

/// Dessine la tuile incrustée dans `rect` : l'image (ou l'avatar en attendant),
/// le nom en bas à gauche, la croix en haut à droite. La taille de `rect` est
/// celle que `VideoSink` retient : une petite tuile demande une basse définition.
pub(super) fn pip_ui(ui: &mut egui::Ui, rect: Rect, v: &TileView, cx: &mut Cx<'_>) -> Option<PipAct> {
    let t = cx.t;
    let lang = cx.lang;
    let id = ui.scope_id().with(("incrustee", &v.tile));
    let resp = ui.interact(rect, id, Sense::click());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, t.r_media(), t.call_tile_fill());
    let small = FontId::proportional(t.typography.small);
    let pad = t.spacing.media_gap.max(2.0);
    match cx.screens.texture(ui.ctx(), cx.sink, &v.tile, rect, &painter) {
        Some((tid, size)) => {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.add(egui::epaint::RectShape::filled(contain(rect, size), t.r_media(), Color32::WHITE).with_texture(tid, uv));
            if let Some(n) = v.state_note() {
                painter.rect_filled(rect, t.r_media(), t.media_veil());
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, n.get(lang), small.clone(), t.on_media());
            }
        }
        None => {
            let side = (rect.height() * 0.38).min(rect.width() * 0.3);
            let a = Rect::from_center_size(rect.center() - vec2(0.0, side * 0.15), Vec2::splat(side));
            paint_avatar(ui, cx.images, t, a, &v.avatar, &v.who);
            let note = v.state_note().unwrap_or(vt::WAITING);
            painter.text(pos2(rect.center().x, a.bottom() + pad), egui::Align2::CENTER_TOP, note.get(lang), small.clone(), if t.calque() { t.on_media_dim() } else { t.colors.muted });
        }
    }
    // Nom, en bas à gauche, qui s'arrête avant le bord.
    let cross_side = t.typography.body + pad;
    let mut job = egui::text::LayoutJob::simple_singleline(v.name.clone(), small, t.on_media());
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - pad * 4.0).max(0.0));
    let name = painter.layout_job(job);
    let pill = Rect::from_min_size(pos2(rect.left() + pad, rect.bottom() - pad - name.size().y - pad), name.size() + vec2(pad * 2.0, pad));
    painter.rect_filled(pill, t.r_row(), t.media_veil());
    painter.galley(pill.min + vec2(pad, pad / 2.0), name, t.on_media());
    // Croix : pour un direct, arrêter de le regarder.
    let stream = matches!(v.tile, Tile::Stream(_));
    let tip = if stream { vt::STOP_WATCHING } else { vt::PIP_CLOSE }.get(lang);
    let cross = Rect::from_min_size(pos2(rect.right() - cross_side - pad, rect.top() + pad), Vec2::splat(cross_side));
    let closed = overlay_button(ui, t, cross, id.with("fermer"), tip, |p, r, c| crate::theme::icons::paint(crate::theme::icons::Icon::Close, p, r, c));
    let back = vt::SHOW_CALL.get(lang);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, back));
    let back_clicked = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(back).clicked();
    if closed {
        Some(PipAct::Close)
    } else if back_clicked {
        Some(PipAct::Back)
    } else {
        None
    }
}

/// Dessine une tuile dans `rect` ; rend le geste fait dessus.
pub(super) fn tile_ui(ui: &mut egui::Ui, rect: Rect, v: &TileView, focused: bool, cx: &mut Cx<'_>) -> Option<TileAct> {
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let t = cx.t;
    let lang = cx.lang;
    let id = ui.scope_id().with(("tuile", &v.tile));
    let resp = ui.interact(rect, id, Sense::click());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, t.r_media(), t.call_tile_fill());
    let tex = if v.has_video() { cx.screens.texture(ui.ctx(), cx.sink, &v.tile, rect, &painter) } else { None };
    let small = FontId::proportional(t.typography.small);
    // Où cliquer pour régler la voix de la personne : son avatar, ou son nom
    // quand sa caméra occupe la tuile.
    let mut voice_spot = None;
    match tex {
        Some((tid, size)) => {
            // L'image épouse les coins de la tuile au lieu de les recouvrir.
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.add(egui::epaint::RectShape::filled(contain(rect, size), t.r_media(), Color32::WHITE).with_texture(tid, uv));
            // « En pause » et « Connexion… » se voient aussi par-dessus la dernière image.
            if let Some(n) = v.state_note() {
                painter.rect_filled(rect, t.r_media(), t.media_veil());
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, n.get(lang), small.clone(), t.on_media());
            }
        }
        None => {
            let side = (rect.height() * 0.38).min(rect.width() * 0.3);
            let a = Rect::from_center_size(rect.center() - vec2(0.0, side * 0.15), Vec2::splat(side));
            paint_avatar(ui, cx.images, t, a, &v.avatar, &v.who);
            voice_spot = Some(a);
            let note = v.state_note().or(match v.kind {
                TileKind::Stream { watching: true, .. } | TileKind::Person { camera: true } => Some(vt::WAITING),
                _ => None,
            });
            if let Some(n) = note {
                painter.text(pos2(rect.center().x, a.bottom() + t.spacing.media_gap), egui::Align2::CENTER_TOP, n.get(lang), small.clone(), if t.calque() { t.on_media_dim() } else { t.colors.muted });
            }
        }
    }
    let pad = t.spacing.media_gap.max(2.0);
    // Anneau de parole.
    if v.speaking && matches!(v.kind, TileKind::Person { .. }) {
        if let Some((green, black)) = t.speaking_tile_ring() {
            // Calqués : 2 de vert, puis 1 de noir au dedans.
            painter.rect_stroke(rect, t.r_media(), green, egui::StrokeKind::Inside);
            painter.rect_stroke(rect.shrink(green.width), shrink_radius(t.r_media(), green.width), black, egui::StrokeKind::Inside);
        } else {
            let w = (t.shapes.unread_ring * 1.5).max(2.0);
            painter.rect_stroke(rect, t.r_media(), Stroke::new(w, t.colors.online), egui::StrokeKind::Inside);
        }
    } else if focused {
        painter.rect_stroke(rect, t.r_media(), Stroke::new(t.shapes.focus.max(1.0), t.colors.accent), egui::StrokeKind::Inside);
    }
    // « Regarder » au centre d'un direct pas encore regardé : placé avant le nom, qui s'arrête à son bord.
    let watch = matches!(v.kind, TileKind::Stream { watching: false, .. }).then(|| {
        // Disposition mobile : tuiles étroites, le bouton prend plus de place pour que « Regarder » tienne sur une ligne.
        let share = if crate::ui::mobile::is_active(ui.ctx()) { 0.8 } else { 0.4 };
        // Jamais plus étroit que son libellé : il passait sur deux lignes dans une tuile moyenne.
        // Mesuré avec la police du bouton commun, qui le dessine : l'ancienne mesure
        // (autre graisse) le laissait se casser en « Regarde / r » dans une tuile étroite.
        let label = ui.painter().layout_no_wrap(v.watch_label().get(lang).to_owned(), crate::ui::fonts::medium_font(t.typography.button), t.colors.on_accent).size().x + 2.0 * t.spacing.control_x;
        let size = vec2((rect.width() * share).max(label).min((rect.width() - 2.0 * pad).max(label)), crate::ui::widgets::button_height(t).min(rect.height() * 0.8));
        // Sous l'avatar, jamais dessus : une tuile basse rapproche les deux.
        let mut avatar_bottom = rect.center().y + (rect.height() * 0.38).min(rect.width() * 0.3) * 0.35;
        // « Aucune image n'est arrivée. » prend la place sous l'avatar : le bouton descend d'une ligne.
        if v.gave_up {
            avatar_bottom += ui.fonts_mut(|f| f.row_height(&small)) + t.spacing.media_gap;
        }
        let y = (rect.bottom() - pad * 3.0 - size.y * 1.5).max(avatar_bottom + pad + size.y / 2.0).min(rect.bottom() - pad - size.y / 2.0);
        Rect::from_center_size(pos2(rect.center().x, y), size)
    });
    // Nom, muet et sourdine en bas à gauche.
    let icon = t.typography.small + 2.0;
    // Surimpressions : placées avant l'étiquette du nom, qui s'arrête au groupe du bas à droite.
    let hovered = ui.rect_contains_pointer(rect);
    let (live_galley, viewers_galley) = if let TileKind::Stream { .. } = v.kind {
        let live = painter.layout_no_wrap(vt::LIVE.get(lang).to_string(), FontId::proportional(t.typography.small), t.colors.on_accent);
        let viewers = (v.viewers > 0).then(|| painter.layout_no_wrap(vp::viewers(lang, v.viewers as u64), small.clone(), t.on_media()));
        (Some(live), viewers)
    } else {
        (None, None)
    };
    let side = (t.typography.body + pad).min(rect.height() / 3.0);
    let stopping = matches!((v.kind, &v.tile), (TileKind::Stream { watching: true, mine: false }, Tile::Stream(_)));
    let buttons = if hovered { usize::from(v.has_video()) * 2 + usize::from(stopping) } else { 0 };
    let inp = OverlayIn {
        compact: cx.compact,
        live: live_galley.as_ref().map(|l| l.size() + vec2(pad * 2.0, pad / 2.0)),
        viewers_w: viewers_galley.as_ref().map(|g| g.size().x + icon + pad * 2.0),
        buttons,
        side,
        sound: (hovered && v.sound.is_some()).then(|| vec2(icon * 9.0, (t.typography.body + pad * 2.0).min(rect.height() / 3.0))),
    };
    let places = overlay_places(t, rect, &inp, cx.avoid);
    let icons_n = usize::from(v.muted) + usize::from(v.deafened);
    // Étiquette du nom : marge au bord, remplissage, rayon, voile et encre. Calqués : valeurs du
    // client, icônes d'état en encre de média (jamais en rouge sur ce voile) ; ailleurs, d'avant.
    let look = t.tile_label_look(cx.compact);
    let (margin, pad_x, pad_y, radius, veil, ink) = match look {
        Some(l) => (l.margin, l.pad.x, l.pad.y, egui::CornerRadius::same(l.radius), l.veil, l.ink),
        None => (pad, pad, pad / 2.0, t.r_row(), t.media_veil(), t.on_media()),
    };
    // Tuile avec vidéo (calqués) : les icônes d'état sont dans un disque à part, à côté du nom ;
    // sans vidéo, elles sont dans l'étiquette.
    let disc = look.filter(|_| v.has_video()).map(|l| (l.disc, l.disc_gap));
    let in_pill = if disc.is_some() { 0 } else { icons_n };
    let side_room = disc.map_or(0.0, |(d, g)| icons_n as f32 * (d + g));
    let extras = pad_x * 2.0 + in_pill as f32 * (icon + pad / 2.0);
    let name_h = ui.fonts_mut(|f| f.row_height(&small));
    // Le nom s'arrête avant le bouton quand ils partagent la même hauteur, avec des points de suspension.
    let room = match watch {
        Some(b) if b.bottom() > rect.bottom() - pad * 2.0 - name_h => b.left() - pad - (rect.left() + margin),
        _ => rect.width() - margin * 2.0,
    };
    // Au survol, les boutons du bas à droite et la barre de son prennent la place du nom.
    let room = match places.cluster_left {
        Some(l) if t.calque() => room.min(l - places.gap - (rect.left() + margin)),
        _ => room,
    };
    let room = (room - side_room).max(0.0);
    let mut job = egui::text::LayoutJob::simple_singleline(v.name.clone(), small.clone(), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width((room - extras).max(0.0));
    let name = painter.layout_job(job);
    let pill_w = (name.size().x + extras).min(room);
    let pill_h = name.size().y + 2.0 * pad_y;
    let pill = Rect::from_min_size(pos2(rect.left() + margin, rect.bottom() - margin - pill_h), vec2(pill_w.max(0.0), pill_h));
    painter.rect_filled(pill, radius, veil);
    let mut x = pill.left() + pad_x;
    let state_icons = [(v.muted, VIcon::MicOff), (v.deafened, VIcon::HeadphonesOff)];
    let icon_ink = if look.is_some() { ink } else { t.on_media_danger() };
    match disc {
        None => {
            for (on, ic) in state_icons {
                if on {
                    vicons::paint(ic, &painter, Rect::from_center_size(pos2(x + icon / 2.0, pill.center().y), Vec2::splat(icon)), icon_ink);
                    x += icon + pad / 2.0;
                }
            }
        }
        Some((d, g)) => {
            let mut left = pill.right() + g;
            for (on, ic) in state_icons {
                if on {
                    let c = pos2(left + d / 2.0, pill.center().y);
                    painter.circle_filled(c, d / 2.0, veil);
                    vicons::paint(ic, &painter, Rect::from_center_size(c, Vec2::splat(icon)), icon_ink);
                    left += d + g;
                }
            }
        }
    }
    painter.with_clip_rect(pill.intersect(rect)).galley(pos2(x, pill.center().y - name.size().y / 2.0), name, ink);
    let voice_spot = voice_spot.unwrap_or(pill);
    // Direct : vignette « EN DIRECT » et spectateurs (en haut à droite dans les préréglages calqués).
    if let Some(r) = places.live
        && let Some(live) = live_galley
    {
        painter.rect_filled(r, t.r_row(), t.danger_fill());
        painter.galley(r.min + vec2(pad, pad / 4.0), live, t.colors.on_accent);
    }
    if let Some(r) = places.viewers
        && let Some(text) = viewers_galley
    {
        painter.rect_filled(r, t.r_row(), t.media_veil());
        icons::paint(Glyph::Eye, &painter, Rect::from_center_size(pos2(r.left() + pad / 2.0 + icon / 2.0, r.center().y), Vec2::splat(icon)), t.on_media());
        painter.galley(pos2(r.left() + pad + icon, r.center().y - text.size().y / 2.0), text, t.on_media());
        // Bulle des spectateurs au survol du badge.
        if !v.viewer_names.is_empty() {
            let tip = ui.interact(r, id.with("spectateurs"), Sense::hover());
            tip.on_hover_text(viewers_tip(&v.viewer_names, v.viewers, lang));
        }
    }
    let mut act = None;
    if let Some(b) = watch
        && let Tile::Stream(key) = &v.tile
    {
        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let r = crate::ui::widgets::button_wide(&mut over, t, crate::ui::widgets::Kind::Primary, v.watch_label().get(lang), b.width());
        if r.clicked() {
            act = Some(TileAct::Watch(key.clone()));
        }
    }
    // Boutons au survol (en bas à droite dans les préréglages calqués, en haut sinon).
    if places.n > 0 {
        let mut next = 0;
        let mut slot = || {
            next += 1;
            places.buttons[next - 1]
        };
        if v.has_video() && overlay_button(ui, t, slot(), id.with("plein"), vt::FULLSCREEN.get(lang), |p, r, c| icons::paint(Glyph::Fullscreen, p, r, c)) {
            act = Some(TileAct::Fullscreen(v.tile.clone()));
        }
        if v.has_video() && overlay_button(ui, t, slot(), id.with("detacher"), vt::POP_OUT.get(lang), |p, r, c| icons::paint(Glyph::PopOut, p, r, c)) {
            act = Some(TileAct::PopOut(v.tile.clone()));
        }
        if let (TileKind::Stream { watching: true, mine: false }, Tile::Stream(key)) = (v.kind, &v.tile)
            && overlay_button(ui, t, slot(), id.with("arreter"), vt::STOP_WATCHING.get(lang), |p, r, c| icons::paint(Glyph::ScreenOff, p, r, c))
        {
            act = Some(TileAct::StopWatching(key.clone()));
        }
    }
    // Son du direct, au survol : haut-parleur (couper) et curseur.
    if let Some((user, p)) = v.sound
        && let Some(bar) = places.sound
    {
        let h = bar.height();
        ui.painter().rect_filled(bar, t.r_row(), t.media_veil());
        let speaker = Rect::from_min_size(bar.min, Vec2::splat(h));
        let tip = if p.muted { vt::STREAM_UNMUTE } else { vt::STREAM_MUTE }.get(lang);
        let r = ui.interact(speaker, id.with("son"), Sense::click()).on_hover_text(tip);
        vicons::paint(VIcon::Speaker, ui.painter(), speaker.shrink(h * 0.2), if p.muted { t.on_media_danger() } else { t.on_media() });
        if r.clicked() {
            act = Some(TileAct::LocalMute(user, !p.muted));
        }
        let mut over = ui.new_child(egui::UiBuilder::new().id_salt(id.with("volume")).max_rect(Rect::from_min_max(pos2(speaker.right() + pad / 2.0, bar.top()), bar.max - vec2(pad, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        over.spacing_mut().slider_width = over.available_width();
        let mut volume = p.volume;
        let r = over.add(egui::Slider::new(&mut volume, 0..=200).show_value(false)).on_hover_text(format!("{} : {volume} %", vt::STREAM_VOLUME.get(lang)));
        if r.changed() || r.drag_stopped() {
            act = Some(TileAct::Volume { user, volume, done: !r.dragged() });
        }
    }
    // Voix d'une personne : volume et « muet pour moi », au clic sur son
    // avatar (demande de l'utilisateur, 0.1.51).
    if let Some((user, p)) = v.voice {
        let spot = ui.interact(voice_spot.intersect(rect), id.with("voix"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let label = format!("{} : {}", crate::i18n::table::voice::t::USER_VOLUME.get(lang), v.who);
        spot.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        let mut picked = None;
        egui::Popup::menu(&spot).id(id.with("voix-volet")).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(VOICE_MENU_WIDTH);
            ui.label(egui::RichText::new(&v.who).family(crate::ui::fonts::demi()).color(t.colors.text_strong));
            crate::ui::menu::separator(ui, t);
            picked = voice_pick(ui, t, lang, user, p);
        });
        act = picked.or(act);
    }
    // Clic droit : les mêmes gestes, nommés.
    if v.has_video() || v.sound.is_some() || v.voice.is_some() || v.video_toggle.is_some() {
        let mut picked = None;
        resp.context_menu(|ui| {
            if let Some((user, p)) = v.voice {
                ui.set_min_width(VOICE_MENU_WIDTH);
                picked = voice_pick(ui, t, lang, user, p);
                if v.has_video() {
                    crate::ui::menu::separator(ui, t);
                }
            }
            if let Some((user, p)) = v.sound {
                ui.label(egui::RichText::new(vt::STREAM_VOLUME.get(lang)).small().color(t.colors.muted));
                let mut volume = p.volume;
                let r = ui.add(egui::Slider::new(&mut volume, 0..=200).custom_formatter(|v, _| format!("{v:.0} %")));
                if r.changed() || r.drag_stopped() {
                    picked = Some(TileAct::Volume { user, volume, done: !r.dragged() });
                }
                let mut muted = p.muted;
                if crate::ui::menu::check(ui, t, vt::STREAM_MUTE.get(lang), &mut muted) {
                    picked = Some(TileAct::LocalMute(user, muted));
                }
                crate::ui::menu::separator(ui, t);
            }
            if v.has_video() {
                if crate::ui::menu::item(ui, t, vt::FULLSCREEN.get(lang), Some(crate::theme::icons::Icon::Fullscreen), false).clicked() {
                    picked = Some(TileAct::Fullscreen(v.tile.clone()));
                    ui.close();
                }
                if crate::ui::menu::item(ui, t, vt::POP_OUT.get(lang), None, false).clicked() {
                    picked = Some(TileAct::PopOut(v.tile.clone()));
                    ui.close();
                }
            }
            if let (TileKind::Stream { watching: true, mine: false }, Tile::Stream(key)) = (v.kind, &v.tile)
                && crate::ui::menu::item(ui, t, vt::STOP_WATCHING.get(lang), Some(crate::theme::icons::Icon::ScreenOff), true).clicked()
            {
                picked = Some(TileAct::StopWatching(key.clone()));
                ui.close();
            }
            // Caméra d'une autre personne : ne plus en recevoir la vidéo (aucune image n'est demandée), ou la reprendre.
            if let Some((user, off)) = v.video_toggle {
                if v.has_video() || v.sound.is_some() || v.voice.is_some() {
                    crate::ui::menu::separator(ui, t);
                }
                let (text, icon) = if off { (vt::RECEIVE_VIDEO, crate::theme::icons::Icon::Camera) } else { (vt::STOP_VIDEO, crate::theme::icons::Icon::CameraOff) };
                if crate::ui::menu::item(ui, t, text.get(lang), Some(icon), false).clicked() {
                    picked = Some(TileAct::VideoOff(user, !off));
                    ui.close();
                }
            }
        });
        act = picked.or(act);
    }
    if act.is_none() {
        if resp.double_clicked() && v.has_video() {
            act = Some(TileAct::Fullscreen(v.tile.clone()));
        } else if resp.clicked() {
            act = Some(if focused { TileAct::Unfocus } else { TileAct::Focus(v.tile.clone()) });
        }
    }
    if let Some((emoji, age)) = &v.reaction {
        let side = (rect.height() * 0.2).clamp(24.0, 56.0);
        crate::ui::voice::reactions::float(ui, pos2(rect.center().x, rect.top() + rect.height() * 0.35), side, emoji, *age);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &v.name));
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Page opaque ou voile sur la fenêtre principale : l'incrustation est refusée.
    #[test]
    fn a_page_or_a_veil_blocks_the_floating_tile() {
        assert!(!Screens::default().main_busy());
        assert!(Screens { keep: true, ..Default::default() }.main_busy());
        assert!(Screens { frozen: true, ..Default::default() }.main_busy());
    }

    /// Fenêtre principale réduite avec une fenêtre détachée ouverte : la tuile
    /// détachée garde sa définition, celle de la fenêtre principale passe à (0, 0).
    #[test]
    fn hiding_the_main_window_keeps_only_detached_tiles() {
        let (root, popped) = (Tile::Camera(7), Tile::Camera(8));
        let sink = VideoSink::default();
        sink.show(&[(root.clone(), (640, 360)), (popped.clone(), (320, 180))]);
        let mut screens = Screens { detached: vec![(popped.clone(), (320, 180))], ..Default::default() };
        screens.set_main_hidden(true, &sink);
        assert_eq!(sink.wanted_quality(&root), (0, 0));
        assert!(!sink.is_visible(&root));
        assert!(sink.is_visible(&popped));
        assert_eq!(sink.wanted_quality(&popped), (320, 180));
        // Une seconde demande ne change rien, et le retour n'invente aucune tuile.
        screens.set_main_hidden(true, &sink);
        screens.set_main_hidden(false, &sink);
        assert!(!sink.is_visible(&root));
        assert!(sink.is_visible(&popped));
    }

    fn view(paused: bool, connecting: bool, kind: TileKind) -> TileView {
        TileView {
            tile: Tile::Stream("call:1:2".into()),
            kind,
            name: String::new(),
            who: String::new(),
            avatar: Avatar::default_for(2),
            speaking: false,
            muted: false,
            deafened: false,
            viewers: 0,
            viewer_names: Vec::new(),
            paused,
            connecting,
            gave_up: false,
            sound: None,
            voice: None,
            video_toggle: None,
            reaction: None,
        }
    }

    #[test]
    fn state_note_covers_pause_and_connection_for_watched_streams_only() {
        let watched = TileKind::Stream { watching: true, mine: false };
        assert_eq!(view(true, false, watched).state_note().map(|n| n.get(Lang::Fr)), Some(vt::PAUSED.get(Lang::Fr)));
        assert_eq!(view(false, true, watched).state_note().map(|n| n.get(Lang::Fr)), Some(vt::CONNECTING.get(Lang::Fr)));
        assert!(view(false, false, watched).state_note().is_none(), "direct qui tourne : rien à dire");
        assert!(view(true, true, TileKind::Stream { watching: false, mine: false }).state_note().is_none());
        assert!(view(true, true, TileKind::Person { camera: true }).state_note().is_none());
    }

    #[test]
    fn a_stream_given_up_offers_to_try_again() {
        let idle = TileKind::Stream { watching: false, mine: false };
        let mut v = view(false, false, idle);
        assert!(v.state_note().is_none());
        assert_eq!(v.watch_label().get(Lang::Fr), vt::WATCH.get(Lang::Fr));
        v.gave_up = true;
        assert_eq!(v.state_note().map(|n| n.get(Lang::Fr)), Some(vt::NO_PICTURE.get(Lang::Fr)));
        assert_eq!(v.watch_label().get(Lang::Fr), "Réessayer");
        assert_eq!(v.watch_label().get(Lang::En), "Try again");
        // Un direct regardé ne propose jamais de réessayer.
        let mut w = view(false, false, TileKind::Stream { watching: true, mine: false });
        w.gave_up = true;
        assert!(w.state_note().is_none());
    }

    #[test]
    fn grid_picks_the_biggest_tiles_and_centers_them() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0));
        assert!(grid(area, 0, 8.0).is_empty());
        let one = grid(area, 1, 8.0);
        assert_eq!(one.len(), 1);
        // 1000 × 600 : la largeur limite (1000 × 562,5), centrée en hauteur.
        assert!((one[0].width() - 1000.0).abs() < 0.01 && (one[0].center().y - 300.0).abs() < 0.01, "{one:?}");
        let four = grid(area, 4, 8.0);
        assert_eq!(four.len(), 4);
        assert!((four[0].top() - four[1].top()).abs() < 0.01 && four[2].top() > four[0].bottom(), "2 × 2");
        for r in &four {
            assert!(area.contains_rect(*r), "{r:?}");
            assert!((r.width() / r.height() - RATIO).abs() < 0.01);
        }
        // Trois tuiles sur une bande large : une rangée.
        let wide = grid(Rect::from_min_size(pos2(0.0, 0.0), vec2(2000.0, 300.0)), 3, 8.0);
        assert!(wide.iter().all(|r| (r.top() - wide[0].top()).abs() < 0.01));
        // Cinq tuiles en 3 + 2 : la dernière rangée est centrée.
        let five = grid(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 500.0)), 5, 8.0);
        let mid = (five[3].left() + five[4].right()) / 2.0;
        assert!((mid - 600.0).abs() < 0.5, "{five:?}");
        assert_eq!(contain(Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 200.0)), vec2(16.0, 9.0)).width(), 200.0);
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;
    use crate::theme::Preset;

    fn inp(buttons: usize, sound: bool) -> OverlayIn {
        OverlayIn { compact: false, live: Some(vec2(60.0, 17.0)), viewers_w: Some(40.0), buttons, side: 20.0, sound: sound.then(|| vec2(126.0, 24.0)) }
    }

    fn tile(w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))
    }

    #[test]
    fn overlay_places_follow_the_client_in_traced_presets() {
        let t = Preset::Sombre.tokens();
        let o = overlay_places(&t, tile(640.0, 360.0), &inp(3, true), &[]);
        let (live, viewers) = (o.live.unwrap(), o.viewers.unwrap());
        assert_eq!((live.right(), live.top()), (632.0, 8.0));
        assert_eq!((viewers.right(), viewers.top(), viewers.height()), (live.left() - 8.0, live.top(), live.height()));
        assert_eq!(o.n, 3);
        for (b, right) in o.buttons.iter().zip([628.0, 600.0, 572.0]) {
            assert_eq!((b.right(), b.bottom()), (right, 348.0));
        }
        let bar = o.sound.unwrap();
        assert_eq!((bar.right(), bar.bottom()), (544.0, 348.0));
        assert!(o.buttons.iter().all(|b| !b.intersects(bar)));
        assert_eq!(o.cluster_left, Some(418.0));
        // Petite tuile de la bande : marges réduites.
        let c = overlay_places(&t, tile(640.0, 360.0), &OverlayIn { compact: true, ..inp(3, true) }, &[]);
        assert_eq!((c.buttons[0].right(), c.buttons[0].bottom(), c.buttons[1].right()), (636.0, 356.0, 612.0));
        assert_eq!((c.live.unwrap().right(), c.live.unwrap().top()), (632.0, 8.0));
        // Tuile moyenne : la barre passe au-dessus des boutons.
        let o = overlay_places(&t, tile(240.0, 135.0), &inp(3, true), &[]);
        let bar = o.sound.unwrap();
        assert_eq!((bar.right(), bar.bottom()), (228.0, 95.0));
        assert!(o.buttons.iter().all(|b| !b.intersects(bar)) && !bar.intersects(o.live.unwrap()));
        assert_eq!(o.cluster_left, Some(102.0));
        // Très petite tuile : boutons seuls, plus de barre.
        let o = overlay_places(&t, tile(140.0, 79.0), &inp(3, true), &[]);
        assert!(o.n == 3 && o.sound.is_none());
        assert_eq!(o.cluster_left, Some(52.0));
        // Au repos : la pastille seule.
        let o = overlay_places(&t, tile(640.0, 360.0), &inp(0, false), &[]);
        assert!(o.n == 0 && o.sound.is_none() && o.cluster_left.is_none());
        assert_eq!((o.live.unwrap().right(), o.live.unwrap().top()), (632.0, 8.0));
    }

    #[test]
    fn overlay_places_avoid_what_the_caller_paints() {
        let t = Preset::Sombre.tokens();
        // Plein écran : la pastille reste à gauche de la croix.
        let screen = tile(1100.0, 720.0);
        let cross = super::super::exit_rect(&t, screen);
        let o = overlay_places(&t, screen, &inp(3, true), &[cross]);
        let (live, viewers) = (o.live.unwrap(), o.viewers.unwrap());
        assert!(!live.intersects(cross) && !viewers.intersects(cross));
        assert!(live.right() <= cross.left() - 8.0);
        // Fenêtre détachée : ni les boutons ni la barre ne touchent l'épingle.
        let win = tile(480.0, 270.0);
        let pin = super::super::pin_rect(&t, win);
        let o = overlay_places(&t, win, &inp(3, true), &[pin]);
        assert!(o.n > 0);
        assert!(o.buttons.iter().take(o.n).all(|b| !b.intersects(pin)));
        assert!(o.sound.is_none_or(|b| !b.intersects(pin)));
    }

    #[test]
    fn overlay_places_keep_the_old_layout_in_other_presets() {
        let t = Preset::Rouille.tokens();
        let pad = t.spacing.media_gap.max(2.0);
        let r = tile(640.0, 360.0);
        let o = overlay_places(&t, r, &inp(3, true), &[]);
        assert_eq!(o.live.unwrap().min, pos2(pad, pad));
        assert_eq!(o.buttons[0].right(), 640.0 - pad);
        assert_eq!(o.buttons[1].right(), 640.0 - pad - 20.0 - pad / 2.0);
        assert!(o.buttons.iter().all(|b| b.top() == pad));
        let bar = o.sound.unwrap();
        assert_eq!((bar.right(), bar.bottom()), (640.0 - pad, 360.0 - pad));
        assert!(o.cluster_left.is_none());
        let avoid = [Rect::from_min_size(pos2(560.0, 0.0), vec2(80.0, 80.0))];
        let b = overlay_places(&t, r, &inp(3, true), &avoid);
        assert_eq!((b.live, b.viewers, b.buttons, b.sound), (o.live, o.viewers, o.buttons, o.sound));
    }
}

#[cfg(test)]
mod paint_tests {
    use super::*;
    use crate::theme::Preset;

    fn view(speaking: bool, muted: bool, camera: bool) -> TileView {
        TileView {
            tile: Tile::Camera(7),
            kind: TileKind::Person { camera },
            name: "Alice".into(),
            who: "Alice".into(),
            avatar: Avatar::default_for(7),
            speaking,
            muted,
            deafened: false,
            viewers: 0,
            viewer_names: Vec::new(),
            paused: false,
            connecting: false,
            gave_up: false,
            sound: None,
            voice: None,
            video_toggle: None,
            reaction: None,
        }
    }

    /// Une tuile peinte dans `area` : toutes les formes rectangulaires.
    fn paint(preset: Preset, v: &TileView, compact: bool, area: Rect) -> Vec<egui::epaint::RectShape> {
        fn rects(s: &egui::Shape, into: &mut Vec<egui::epaint::RectShape>) {
            match s {
                egui::Shape::Rect(r) => into.push(r.clone()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| rects(s, into)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let images = crate::images::Images::disabled(ctx.clone());
        let sink = VideoSink::default();
        let mut screens = Screens::default();
        let t = preset.tokens();
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            let mut cx = Cx { t: &t, lang: Lang::Fr, images: &images, sink: &sink, screens: &mut screens, avoid: &[], compact };
            tile_ui(ui, area, v, false, &mut cx);
        });
        out.textures_delta.clear();
        let mut all = Vec::new();
        out.shapes.iter().for_each(|c| rects(&c.shape, &mut all));
        all
    }

    fn area() -> Rect {
        Rect::from_min_size(pos2(100.0, 100.0), vec2(640.0, 360.0))
    }

    /// Anneau de parole : 2 de vert puis 1 de noir dans les calqués ; l'épaisseur d'avant ailleurs.
    #[test]
    fn the_speaking_ring_is_two_green_then_one_black_in_traced_presets() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            let shapes = paint(preset, &view(true, false, false), false, area());
            let strokes: Vec<egui::Stroke> = shapes.iter().map(|r| r.stroke).filter(|s| s.width > 0.0).collect();
            match t.speaking_tile_ring() {
                Some((green, black)) => {
                    assert!(strokes.contains(&green) && strokes.contains(&black), "{} : {strokes:?}", preset.key());
                    let at = |s: egui::Stroke| strokes.iter().position(|x| *x == s);
                    assert!(at(green) < at(black), "{} : le vert d'abord, le noir au dedans", preset.key());
                }
                None => {
                    let w = (t.shapes.unread_ring * 1.5).max(2.0);
                    assert!(strokes.contains(&egui::Stroke::new(w, t.colors.online)), "{} : l'anneau d'avant", preset.key());
                }
            }
        }
    }

    /// Étiquette du nom : à 12 du bord, rayon 8, voile à 56 % dans les calqués (4 sur une petite tuile) ; d'avant ailleurs.
    #[test]
    fn the_name_label_follows_the_client_in_traced_presets() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            let a = area();
            for compact in [false, true] {
                let shapes = paint(preset, &view(false, false, false), compact, a);
                match t.tile_label_look(compact) {
                    Some(look) => {
                        let pill = shapes.iter().find(|r| r.fill == look.veil && r.corner_radius.nw == look.radius).unwrap_or_else(|| panic!("{} : étiquette", preset.key()));
                        assert!((pill.rect.left() - (a.left() + look.margin)).abs() < 0.5 && (a.bottom() - look.margin - pill.rect.bottom()).abs() < 0.5, "{} : marge {}", preset.key(), look.margin);
                        assert!(pill.rect.height() >= 2.0 * look.pad.y, "{} : remplissage vertical", preset.key());
                    }
                    None => {
                        let pad = t.spacing.media_gap.max(2.0);
                        let pill = shapes.iter().find(|r| r.fill == t.media_veil() && r.rect.height() < 60.0).unwrap_or_else(|| panic!("{} : étiquette", preset.key()));
                        assert!((pill.rect.left() - (a.left() + pad)).abs() < 0.5, "{} : marge d'avant", preset.key());
                    }
                }
            }
        }
    }

    /// Tuile sans vidéo : fond `#1e1f22` dans les calqués, `bg3` ailleurs.
    #[test]
    fn the_tile_fill_follows_the_preset() {
        for preset in Preset::ALL {
            let t = preset.tokens();
            let shapes = paint(preset, &view(false, false, false), false, area());
            assert!(shapes.iter().any(|r| r.fill == t.call_tile_fill() && r.rect == area()), "{}", preset.key());
        }
    }

    /// Icônes d'état d'une tuile avec vidéo (calqués) : dans un disque de 32 à 8 du nom ; sans vidéo, dans l'étiquette.
    #[test]
    fn state_icons_sit_in_a_disc_only_on_video_tiles() {
        let t = Preset::Sombre.tokens();
        let look = t.tile_label_look(false).expect("calque");
        let width = |muted: bool, camera: bool| {
            let shapes = paint(Preset::Sombre, &view(false, muted, camera), false, area());
            shapes.iter().find(|r| r.fill == look.veil && r.corner_radius.nw == look.radius).expect("étiquette").rect.width()
        };
        assert!(width(true, false) > width(false, false), "sans vidéo : l'icône est dans l'étiquette");
        assert_eq!(width(true, true), width(false, true), "avec vidéo : l'icône est dans un disque à part");
    }
}
