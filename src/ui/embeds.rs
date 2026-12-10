//! Embeds d'un message : barre de couleur, fournisseur, auteur, titre
//! cliquable, description, champs (en ligne par trois au plus), image,
//! vignette, pied et horodatage ; aperçus réduits à leur média (image, GIF,
//! vidéo d'un lien collé). Une vidéo dont Discord sert une copie (lien
//! direct vers un fichier, GIF de Tenor en MP4) se lit sur place, par le
//! lecteur du fil ; celle que seul son site sait jouer (YouTube, Twitch)
//! garde sa vignette et un bouton de lecture qui ouvre le navigateur.
//!
//! Comme pour les pièces jointes, chaque image a sa place avant d'être
//! chargée (dimensions reçues, ou boîte fixe), et seules les copies servies
//! par le proxy de Discord sont téléchargées : jamais le site d'origine.

use super::attachments::{fit_box, lead_gap, tile_ui, tile_ui_round, Action, Hot, Tile};
use super::player::{Clip, Hit};
use super::viewer::ViewSrc;
use crate::images::Images;
use crate::i18n::{time, Lang};
use super::markdown::Zones;
use crate::state::markdown::Doc;
use crate::state::model::{Embed, EmbedKind, EmbedMedia, EmbedSlot, Message};
use crate::theme::{Clock, Tokens};
use eframe::egui::{self, Align, Color32, Layout, Rect, RichText, Sense, UiBuilder, Vec2};

/// Où trouver le texte mis en forme d'un embed : document du message
/// (`Doc::embeds`, analysé avec lui) et ses zones cliquables.
pub(super) struct EmbedText<'d> {
    pub doc: &'d Doc,
    pub zones: &'d mut Zones,
}

/// Texte d'embed (description : `slot` 0, valeur du champ n : 1 + n), mis en
/// forme comme un message ; texte simple si le document n'a pas ce passage. `fit` : mesure de la
/// largeur naturelle de la carte ([`natural`]), rien n'est gardé.
#[allow(clippy::too_many_arguments)]
fn embed_text(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, index: usize, slot: usize, text: &str, et: &mut EmbedText, fit: bool) {
    match et.doc.embeds.iter().find(|(i, s, _)| *i == index && *s == slot) {
        Some((_, _, d)) => super::markdown::doc_ui_look(ui, t, lang, msg, d, &[], false, false, super::markdown::Look { embed: t.embed_text(), fit, ..Default::default() }, et.zones),
        None => {
            ui.add(egui::Label::new(RichText::new(text).color(t.colors.text)).wrap());
        }
    }
}

/// Embeds du message `m` ; `images` absent : mesure seule.
#[allow(clippy::too_many_arguments)]
pub(super) fn embeds_ui<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, m: &'a Message, doc: &Doc, zones: &mut Zones, hot: &mut Hot<'a>) {
    embeds_list(ui, t, lang, images, m.id, &m.embeds, !m.attachments.is_empty(), doc, zones, hot);
}

/// Images d'un embed (la sienne et celles des embeds de même adresse qui ne portent qu'une image),
/// à montrer ensemble en mosaïque, comme le client. Quatre au plus : un tableau fixe, rien n'est alloué.
#[derive(Clone, Copy)]
struct Gallery<'a> {
    /// Pour chaque image : l'index de son embed dans le message, l'embed et le média. L'index et
    /// l'embed servent aux clés d'image et aux clics, comme si chaque image avait sa carte.
    cells: [Option<(usize, &'a Embed, &'a EmbedMedia)>; MAX_GALLERY],
    /// Nombre d'images rangées dans `cells`.
    n: usize,
    /// Embeds suivants absorbés par la carte (leurs images sont dans `cells`).
    absorbed: usize,
}

/// Images d'une galerie d'embeds, au plus (comme le client).
const MAX_GALLERY: usize = 4;

impl<'a> Gallery<'a> {
    const NONE: Gallery<'a> = Gallery { cells: [None; MAX_GALLERY], n: 0, absorbed: 0 };

    /// Galerie de l'embed `list[i]` : rien (`n` à 0, aucun embed absorbé) sans embed suivant de même
    /// adresse réduit à une image. Le regroupement ne dépend que du message : la mesure et le dessin
    /// le recalculent à l'identique.
    fn of(list: &'a [Embed], i: usize) -> Gallery<'a> {
        let head = &list[i];
        let Some(url) = head.url.as_deref().filter(|_| head.video.is_none() && !head.is_bare_media() && head.safety_notice().is_none()) else { return Gallery::NONE };
        let mut g = Gallery::NONE;
        if let Some(img) = &head.image {
            g.cells[0] = Some((i, head, img));
            g.n = 1;
        }
        for (j, e) in list.iter().enumerate().skip(i + 1) {
            let Some(img) = e.image.as_ref().filter(|m| m.proxy_url.is_some()) else { break };
            let alone = e.url.as_deref() == Some(url) && e.title.is_none() && e.description.is_none() && e.author.is_none() && e.provider.is_none() && e.fields.is_empty() && e.thumbnail.is_none() && e.video.is_none() && e.footer.is_none() && e.timestamp.is_none();
            if g.n == MAX_GALLERY || !alone {
                break;
            }
            g.cells[g.n] = Some((j, e, img));
            g.n += 1;
            g.absorbed += 1;
        }
        if g.absorbed == 0 { Gallery::NONE } else { g }
    }
}

/// Embeds `list` du message `msg` : les siens, ou ceux de l'instantané d'un
/// message transféré (`doc` est alors le document de l'instantané). La clé
/// d'une image porte l'empreinte de son adresse : les deux listes ne se
/// confondent pas.
#[allow(clippy::too_many_arguments)]
pub(super) fn embeds_list<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, msg: u64, list: &'a [Embed], above: bool, doc: &Doc, zones: &mut Zones, hot: &mut Hot<'a>) {
    // Réglages « Texte et images » : aperçus des liens, puis images et vidéos des liens.
    let shown = super::attachments::shown(ui.ctx());
    if !shown.embeds {
        return;
    }
    let mut et = EmbedText { doc, zones };
    // `first` : rien n'est encore posé sous le texte (ni pièce jointe, ni embed précédent).
    let mut first = !above;
    let mut i = 0;
    while i < list.len() {
        let e = &list[i];
        i += 1;
        if e.is_bare_media() && !shown.link_media {
            continue;
        }
        if let Some(n) = e.safety_notice() {
            // Notification du compte système de Discord : sa carte, sans les champs techniques.
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
            super::safety_card::card(ui, t, lang, images.is_some(), &n, now_ms, hot);
        } else if e.is_bare_media() {
            bare_media(ui, t, lang, images, msg, i - 1, e, first, hot);
        } else {
            // Embeds de même adresse réduits à une image : une seule carte, les images en mosaïque.
            let gallery = if shown.link_media { Gallery::of(list, i - 1) } else { Gallery::NONE };
            card(ui, t, lang, images, msg, i - 1, e, gallery, first, &mut et, hot);
            i += gallery.absorbed;
        }
        first = false;
    }
}

/// Vidéo de l'embed que le lecteur intégré sait jouer : Discord en sert une
/// copie (`video.proxy_url` sur un de ses hôtes). Un GIF en vidéo est lu en
/// boucle et sans son.
pub(super) fn clip<'a>(msg: u64, index: usize, e: &'a Embed) -> Option<Clip<'a>> {
    if !matches!(e.kind, EmbedKind::Video | EmbedKind::Gifv) {
        return None;
    }
    let url = e.video.as_ref()?.proxy_url.as_deref()?;
    crate::net::cdn::served_by_discord(url).then(|| Clip::embed(msg, index, url, e.kind == EmbedKind::Gifv))
}

/// MP4 d'un GIF de Tenor (`gifv`) que Discord sert, à jouer de lui-même
/// dans la vignette ; `None` pour tout autre embed.
fn gifv_clip(e: &Embed) -> Option<&str> {
    if e.kind != EmbedKind::Gifv {
        return None;
    }
    e.video.as_ref()?.proxy_url.as_deref().filter(|u| crate::net::cdn::served_by_discord(u))
}

/// Clic sur l'image d'un aperçu : visionneuse pour une image ; pour une
/// vidéo ou un GIF, lecture sur place si Discord en sert le fichier, sinon
/// navigateur (lecture hors de l'application).
fn media_click<'a>(e: &'a Embed, msg: u64, index: usize, media: &'a EmbedMedia, image: crate::state::model::ImageRef) -> Option<Action<'a>> {
    match e.kind {
        EmbedKind::Video | EmbedKind::Gifv => match clip(msg, index, e) {
            Some(c) => Some(Action::Media(Hit::Start(c))),
            None => e.url.as_deref().or(e.video.as_ref().map(|v| v.url.as_str())).map(Action::OpenDirect),
        },
        _ => media.proxy_url.as_deref().map(|fetch| {
            Action::View(ViewSrc { image, fetch, original: &media.url, width: media.width, height: media.height, alt: None, name: e.title.as_deref().unwrap_or(&media.url), animated: media.animated })
        }),
    }
}

fn tile<'a>(e: &'a Embed, msg: u64, index: usize, slot: EmbedSlot, media: &'a EmbedMedia, clickable: bool) -> Tile<'a> {
    let image = Embed::image_ref(msg, index, slot, media);
    let video = matches!(e.kind, EmbedKind::Video) && slot != EmbedSlot::Author && slot != EmbedSlot::Footer;
    Tile {
        image,
        fetch: media.proxy_url.as_deref(),
        width: media.width,
        height: media.height,
        spoiler: false,
        sensitive: false,
        gif: e.kind == EmbedKind::Gifv || media.animated,
        // Le grand média et la vignette jouent le MP4 ; jamais l'auteur ni le pied.
        clip: gifv_clip(e).filter(|_| slot != EmbedSlot::Author && slot != EmbedSlot::Footer),
        play: video,
        click: if clickable { media_click(e, msg, index, media, image) } else { None },
        alt: None,
        placeholder: media.placeholder.as_deref(),
    }
}

/// Grand média d'un embed dans `rect` : la vidéo en cours si le lecteur la
/// tient, sinon la vignette. `still` : faux quand `media` est la vidéo
/// elle-même (aucune vignette reçue) : rien n'est alors demandé comme image.
#[allow(clippy::too_many_arguments)]
fn media_tile<'a>(ui: &egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, rect: Rect, msg: u64, index: usize, slot: EmbedSlot, e: &'a Embed, media: &'a EmbedMedia, still: bool, hot: &mut Hot<'a>) {
    if images.is_some()
        && ui.is_rect_visible(rect)
        && let Some(c) = clip(msg, index, e)
        && super::player::live_tile(ui, t, lang, rect, c, hot)
    {
        return;
    }
    let mut tile = tile(e, msg, index, slot, media, true);
    if matches!(tile.click, Some(Action::OpenDirect(_))) {
        tile.alt = Some(crate::i18n::table::messages::t::WATCH_IN_BROWSER.get(lang));
    }
    if !still {
        tile.fetch = None;
        tile.play = true;
        tile.gif = false;
    }
    tile_ui(ui, t, lang, images, rect, false, tile, hot);
}

/// Aperçu fait d'un seul média : l'image, sans cadre.
#[allow(clippy::too_many_arguments)]
fn bare_media<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, msg: u64, index: usize, e: &'a Embed, first: bool, hot: &mut Hot<'a>) {
    let playable = clip(msg, index, e).is_some();
    let (slot, media, still) = match (&e.thumbnail, &e.image, &e.video) {
        (Some(m), _, _) => (EmbedSlot::Thumbnail, m, true),
        (None, Some(m), _) => (EmbedSlot::Image, m, true),
        // Vidéo lisible ici sans vignette : une case sombre et son bouton de lecture.
        (None, None, Some(v)) if playable => (EmbedSlot::Image, v, false),
        _ => return,
    };
    // Sans copie du proxy, rien à montrer : le lien est déjà dans le texte.
    if media.proxy_url.is_none() && !playable {
        return;
    }
    ui.add_space(lead_gap(ui, t, first));
    let max = Vec2::new(ui.available_width().min(t.layout.media_width), t.layout.media_height);
    let size = fit_box(media.width, media.height, max, Tokens::icon_side(t.typography.body) * 2.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    media_tile(ui, t, lang, images, rect, msg, index, slot, e, media, still, hot);
}

/// Petite icône (auteur, pied) : carrée, du côté d'une ligne de texte.
fn small_icon<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, tile: Tile<'a>, footer: bool, hot: &mut Hot<'a>) {
    let (author, foot) = t.embed_icons();
    let side = if footer { foot } else { author };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    tile_ui(ui, t, lang, images, rect, true, tile, hot);
}

/// Texte cliquable s'il a une adresse.
fn link_label<'a>(ui: &mut egui::Ui, text: RichText, url: Option<&'a str>, live: bool, hot: &mut Hot<'a>) {
    let resp = ui.add(egui::Label::new(text).wrap());
    if let (Some(url), true) = (url, live) {
        hot.add(resp.rect, Action::Open(url), Some(url));
    }
}

/// Couleur de la barre : celle de l'embed (donnée du message), sinon la bordure du thème.
fn bar_color(t: &Tokens, e: &Embed) -> Color32 {
    match e.color {
        Some(c) if c != 0 => Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8),
        _ => t.colors.border,
    }
}

#[allow(clippy::too_many_arguments)]
fn card<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, msg: u64, index: usize, e: &'a Embed, gallery: Gallery<'a>, first: bool, et: &mut EmbedText, hot: &mut Hot<'a>) {
    ui.add_space(lead_gap(ui, t, first));
    let foot = footer_text(t, lang, e);
    // Vignette à droite (articles, liens, embeds riches) ; une vidéo la montre en grand.
    let side_thumb = e.thumbnail.as_ref().filter(|_| e.kind != EmbedKind::Video);
    let big = match (e.kind, &e.image, &e.thumbnail, &e.video) {
        _ if gallery.n >= 2 => None,
        // Une seule image à montrer, celle d'un embed absorbé : sous sa propre clé.
        _ if gallery.n == 1 => gallery.cells[0].map(|(k, owner, img)| (k, owner, EmbedSlot::Image, img, true)),
        (_, Some(img), _, _) => Some((index, e, EmbedSlot::Image, img, true)),
        (EmbedKind::Video, None, Some(th), _) => Some((index, e, EmbedSlot::Thumbnail, th, true)),
        (EmbedKind::Video, None, None, Some(v)) if clip(msg, index, e).is_some() => Some((index, e, EmbedSlot::Image, v, false)),
        _ => None,
    };
    let has_media = big.is_some() || gallery.n >= 2;
    let bar = t.shapes.embed_bar;
    let mut margin = t.embed_card_margin();
    margin.left = margin.left.saturating_add(bar.round().clamp(0.0, f32::from(i8::MAX)) as i8);
    let gap = t.embed_thumb_gap();
    // Boîte au plus aussi large que l'embed à image ; sans grand média (préréglages calqués), la
    // carte épouse son contenu jusqu'à `embed_fit_max`.
    let fit_max = t.embed_fit_max(has_media);
    let bound = ui.available_width().min(fit_max.unwrap_or(t.layout.embed_width));
    let bound_inner = t.embed_inner_width(bound, margin);
    // Vignette : bornée à la moitié de la largeur disponible, jamais à celle de la carte ajustée.
    let thumb = t.layout.embed_thumb.min(bound_inner / 2.0).floor();
    let width = if fit_max.is_some() {
        // Mesure gardée dans le document : la mesure et le dessin d'un message la lisent de même.
        let key = layout_key(ui, t, foot.as_deref());
        let [column, foot_w] = match key.and_then(|k| et.doc.embed_widths.get(index, k)) {
            Some(w) => w,
            None => {
                let w = natural(ui, t, lang, msg, index, e, et.doc, foot.as_deref());
                if let Some(k) = key {
                    et.doc.embed_widths.put(index, k, w);
                }
                w
            }
        };
        let side = if side_thumb.is_some() { thumb + gap } else { 0.0 };
        let natural = ((column + side).max(foot_w) + 0.5).ceil().min(bound_inner);
        t.embed_outer_width(natural, margin)
    } else {
        bound
    };
    let inner_w = t.embed_inner_width(width, margin);
    let frame = egui::Frame::new().fill(t.embed_fill()).stroke(t.border()).corner_radius(t.embed_card_radius()).inner_margin(margin);
    let resp = frame.show(ui, |ui| {
        ui.set_width(inner_w);
        let text_w = if side_thumb.is_some() { (inner_w - thumb - gap).max(1.0) } else { inner_w };
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(text_w);
                head(ui, t, lang, images, msg, index, e, et, false, hot);
                fields(ui, t, lang, msg, index, e, et);
            });
            if let Some(th) = side_thumb {
                let size = fit_box(th.width, th.height, Vec2::splat(thumb), 1.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                tile_ui(ui, t, lang, images, rect, false, tile(e, msg, index, EmbedSlot::Thumbnail, th, true), hot);
            }
        });
        if let Some((k, owner, slot, media, still)) = big {
            let max = Vec2::new(inner_w, t.layout.media_height);
            let size = fit_box(media.width, media.height, max, Tokens::icon_side(t.typography.body) * 2.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            media_tile(ui, t, lang, images, rect, msg, k, slot, owner, media, still, hot);
        } else if gallery.n >= 2 {
            // Mosaïque du client, sur la largeur de la carte : les cases suivent le même gabarit que les pièces jointes.
            let (size, cells) = super::mosaic::layout(gallery.n, inner_w, t.spacing.media_gap, t.r_media().nw);
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
            for (entry, cell) in gallery.cells.iter().flatten().zip(&cells) {
                let (k, owner, media) = *entry;
                let rect = Rect::from_min_size(area.min + cell.rect.min.to_vec2(), cell.rect.size());
                tile_ui_round(ui, t, lang, images, rect, true, cell.radius, tile(owner, msg, k, EmbedSlot::Image, media, true), hot);
            }
        }
        if let Some(text) = &foot {
            footer(ui, t, lang, images, msg, index, e, hot, text);
        }
    });
    // Barre de couleur à gauche, dans les coins arrondis du cadre.
    let r = t.embed_card_radius();
    let rect = resp.response.rect;
    crate::sonde!(ui, "msg.embed", rect);
    let bar_rect = Rect::from_min_size(rect.min, Vec2::new(bar.min(rect.width()), rect.height()));
    // La carte entière, découpée à la largeur de la barre : la barre épouse l'arrondi.
    ui.painter().with_clip_rect(bar_rect.intersect(ui.clip_rect())).rect_filled(rect, r, bar_color(t, e));
}

/// Tête de la carte : fournisseur, auteur (icône comprise), titre et description. Commune au dessin
/// et à la mesure ([`natural`]) ; `fit` : mesure, rien n'est gardé.
#[allow(clippy::too_many_arguments)]
fn head<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, msg: u64, index: usize, e: &'a Embed, et: &mut EmbedText, fit: bool, hot: &mut Hot<'a>) {
    let live = images.is_some();
    if let Some(p) = &e.provider {
        link_label(ui, RichText::new(&p.name).small().color(t.colors.muted), p.url.as_deref(), live, hot);
    }
    if let Some(a) = &e.author {
        ui.horizontal(|ui| {
            if let Some(icon) = &a.icon {
                small_icon(ui, t, lang, images, tile(e, msg, index, EmbedSlot::Author, icon, false), false, hot);
            }
            link_label(ui, RichText::new(&a.name).size(t.typography.button).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong), a.url.as_deref(), live, hot);
        });
    }
    if let Some(title) = &e.title {
        let color = if e.url.is_some() { t.colors.link } else { t.colors.text_strong };
        link_label(ui, RichText::new(title).family(crate::ui::fonts::demi()).strong().color(color), e.url.as_deref(), live, hot);
    }
    if let Some(d) = &e.description {
        embed_text(ui, t, lang, msg, index, 0, d, et, fit);
    }
}

/// Champs « en ligne » par rangée, au plus : trois, deux quand une vignette occupe la colonne de
/// droite (préréglages calqués, comme le client) ; trois ailleurs.
fn fields_per_row(t: &Tokens, e: &Embed) -> usize {
    if t.calque() && e.thumbnail.is_some() && e.kind != EmbedKind::Video { 2 } else { 3 }
}

/// Écart vertical total entre les rangées de champs et au-dessus du bloc : 8 dans les calqués ;
/// sous le nom d'un champ : 2 (valeurs relevées sur le client).
const FIELD_GAP: f32 = 8.0;
const FIELD_NAME_GAP: f32 = 2.0;

/// Rangées de champs : ceux « en ligne » côte à côte (`per_row` au plus par rangée), les autres seuls.
fn field_rows(e: &Embed, per_row: usize) -> Vec<std::ops::Range<usize>> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < e.fields.len() {
        let run = if e.fields[i].inline { e.fields[i..].iter().take(per_row).take_while(|f| f.inline).count() } else { 1 };
        rows.push(i..i + run);
        i += run;
    }
    rows
}

/// Un champ : son nom, puis sa valeur (emplacement 1 + `n` du document).
#[allow(clippy::too_many_arguments)]
fn field_cell(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, index: usize, n: usize, e: &Embed, et: &mut EmbedText, fit: bool) {
    let f = &e.fields[n];
    // Calqué : 2 sous le nom (l'écart d'egui s'applique après l'élément posé).
    let gap = ui.spacing().item_spacing.y;
    if t.calque() {
        ui.spacing_mut().item_spacing.y = FIELD_NAME_GAP;
    }
    ui.add(egui::Label::new(RichText::new(&f.name).size(t.typography.button).family(crate::ui::fonts::demi()).strong().color(t.colors.text_strong)).wrap());
    ui.spacing_mut().item_spacing.y = gap;
    embed_text(ui, t, lang, msg, index, n + 1, &f.value, et, fit);
}

/// Champs : ceux « en ligne » côte à côte (trois au plus par rangée, deux avec une vignette dans
/// les calqués), les autres sur toute la largeur.
#[allow(clippy::too_many_arguments)]
fn fields(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, index: usize, e: &Embed, et: &mut EmbedText) {
    for row in field_rows(e, fields_per_row(t, e)) {
        // Calqué : 8 au-dessus du bloc et entre les rangées.
        if t.calque() {
            ui.add_space(FIELD_GAP - ui.spacing().item_spacing.y);
        }
        ui.columns(row.len(), |cols| {
            for (col, n) in cols.iter_mut().zip(row.clone()) {
                // Colonnes d'egui en mise en page justifiée : le texte y serait étiré.
                col.vertical(|ui| field_cell(ui, t, lang, msg, index, n, e, et, false));
            }
        });
    }
}

/// Texte du pied : le texte du pied et l'heure, ensemble ou seuls ; rien sans l'un ni l'autre.
fn footer_text(t: &Tokens, lang: Lang, e: &Embed) -> Option<String> {
    let when = e.timestamp.map(|ms| time::clock(lang, ms, true, t.layout.clock == Clock::H24));
    match (&e.footer, when) {
        (Some(f), Some(w)) => Some(format!("{} · {w}", f.text)),
        (Some(f), None) => Some(f.text.clone()),
        (None, Some(w)) => Some(w),
        (None, None) => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn footer<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, msg: u64, index: usize, e: &'a Embed, hot: &mut Hot<'a>, text: &str) {
    ui.horizontal(|ui| {
        if let Some(icon) = e.footer.as_ref().and_then(|f| f.icon.as_ref()) {
            small_icon(ui, t, lang, images, tile(e, msg, index, EmbedSlot::Footer, icon, false), true, hot);
        }
        let (weight, color) = t.embed_footer();
        let size = if t.calque() { 12.0 } else { ui.style().text_styles[&egui::TextStyle::Small].size };
        ui.add(egui::Label::new(RichText::new(text).size(size).family(crate::ui::fonts::weighted(weight)).color(color)).wrap());
    });
}

/// Largeur de ce que `f` pose, seul dans un enfant invisible aussi large qu'il le faut : rien n'est
/// peint ni enregistré, le parent n'avance pas.
fn probe(ui: &mut egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, f: impl FnOnce(&mut egui::Ui)) -> f32 {
    let rect = Rect::from_min_size(ui.cursor().min, Vec2::new(1e5, f32::INFINITY));
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)).id_salt(salt).invisible());
    f(&mut child);
    child.min_rect().width()
}

/// Largeurs naturelles `[colonne de texte, pied]` d'un embed, sans limite de largeur : la plus large
/// de la tête et des rangées de champs (n colonnes égales d'egui : n fois la plus large cellule et
/// l'écart entre colonnes), puis le pied. Passe par les mêmes fonctions que le dessin
/// ([`head`], [`field_cell`], [`field_rows`], [`footer`]), en mode `fit` : citations et blocs de
/// code épousent leur texte. Aucune zone, image ni requête n'est enregistrée.
#[allow(clippy::too_many_arguments)]
fn natural(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, index: usize, e: &Embed, doc: &Doc, foot: Option<&str>) -> [f32; 2] {
    let mut zones = Zones::new();
    let mut et = EmbedText { doc, zones: &mut zones };
    let mut hot = Hot::default();
    let id = ("ferrocord.embed.largeur", msg, index, std::ptr::from_ref(doc) as usize);
    let mut n = 0u32;
    let mut next = || {
        n += 1;
        (id, n)
    };
    let mut column = probe(ui, next(), |ui| head(ui, t, lang, None, msg, index, e, &mut et, true, &mut hot));
    let spacing = ui.spacing().item_spacing.x;
    for row in field_rows(e, fields_per_row(t, e)) {
        let cells = row.len();
        let widest = row.fold(0.0_f32, |w, k| w.max(probe(ui, next(), |ui| field_cell(ui, t, lang, msg, index, k, e, &mut et, true))));
        column = column.max(cells as f32 * widest + (cells - 1) as f32 * spacing);
    }
    let foot_w = foot.map_or(0.0, |text| probe(ui, next(), |ui| footer(ui, t, lang, None, msg, index, e, &mut hot, text)));
    [column, foot_w]
}

/// Clé des largeurs gardées : polices stables (`None` tant qu'egui n'a pas appliqué des polices
/// changées : rien n'est gardé à ce passage), échelle, styles de texte, espacement, corps des
/// titres de champ et texte du pied. Ni l'embed ni le message ne sont hachés : le document est
/// refait quand le message change.
fn layout_key(ui: &egui::Ui, t: &Tokens, foot: Option<&str>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let fonts = super::text_cache::settled_fonts(ui)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    fonts.hash(&mut h);
    ui.pixels_per_point().to_bits().hash(&mut h);
    for (style, font) in &ui.style().text_styles {
        style.hash(&mut h);
        font.size.to_bits().hash(&mut h);
        font.family.hash(&mut h);
    }
    let s = ui.spacing().item_spacing;
    (s.x.to_bits(), s.y.to_bits(), t.typography.button.to_bits(), t.typography.body.to_bits()).hash(&mut h);
    foot.hash(&mut h);
    Some(h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(url: &str, proxy: Option<&str>) -> EmbedMedia {
        EmbedMedia::new(url.into(), proxy.map(Into::into), 320, 180, 0)
    }

    /// Lecture sur place seulement quand Discord sert le fichier ; sinon le navigateur, sans confirmation.
    #[test]
    fn videos_des_embeds_lues_ici_ou_dans_le_navigateur() {
        let proxied = "https://images-ext-1.discordapp.net/external/sig/https/gif.exemple.invalid/chat.mp4";
        let gif = Embed { kind: EmbedKind::Gifv, url: Some("https://gif.exemple.invalid/vue".into()), thumbnail: Some(media("https://gif.exemple.invalid/chat.png", Some("https://images-ext-1.discordapp.net/external/sig/https/gif.exemple.invalid/chat.png"))), video: Some(media("https://gif.exemple.invalid/chat.mp4", Some(proxied))), ..Embed::default() };
        let c = clip(7, 0, &gif).unwrap_or_else(|| panic!("GIF en vidéo"));
        assert!(c.gif && c.video && c.url == proxied && c.mime == Some("video/mp4"));
        assert_ne!(c.id, clip(7, 1, &gif).map_or(0, |c| c.id), "une clé par embed");
        let image = Embed::image_ref(7, 0, EmbedSlot::Thumbnail, gif.thumbnail.as_ref().unwrap_or_else(|| panic!("vignette")));
        assert!(matches!(media_click(&gif, 7, 0, gif.thumbnail.as_ref().unwrap_or_else(|| panic!("vignette")), image), Some(Action::Media(Hit::Start(_)))));
        // Lien direct vers un fichier : mêmes règles, avec les commandes (pas un GIF) ; WebM reconnu.
        let direct = Embed { kind: EmbedKind::Video, video: Some(media("https://f.exemple.invalid/a.webm", Some("https://media.discordapp.net/external/sig/https/f.exemple.invalid/a.webm?x=1"))), ..Embed::default() };
        assert!(clip(7, 0, &direct).is_some_and(|c| !c.gif && c.mime == Some("video/webm")));
        // Site de vidéos : pas de copie chez Discord, ou copie annoncée sur un autre hôte.
        let site = Embed { kind: EmbedKind::Video, url: Some("https://video.exemple.invalid/regarder".into()), thumbnail: gif.thumbnail.clone(), video: Some(media("https://video.exemple.invalid/embed/1", None)), ..Embed::default() };
        assert!(clip(7, 0, &site).is_none());
        assert!(matches!(media_click(&site, 7, 0, site.thumbnail.as_ref().unwrap_or_else(|| panic!("vignette")), image), Some(Action::OpenDirect("https://video.exemple.invalid/regarder"))));
        let foreign = Embed { video: Some(media("https://x.invalid/a.mp4", Some("https://media.tenor.com/a.mp4"))), ..gif.clone() };
        assert!(clip(7, 0, &foreign).is_none(), "seuls les hôtes de Discord");
        let insecure = Embed { video: Some(media("https://x.invalid/a.mp4", Some("http://cdn.discordapp.com/a.mp4"))), ..gif.clone() };
        assert!(clip(7, 0, &insecure).is_none());
        // Une image n'est jamais une vidéo, même avec un champ `video`.
        let picture = Embed { kind: EmbedKind::Image, ..gif.clone() };
        assert!(clip(7, 0, &picture).is_none());
    }

    /// Un GIF de Tenor joue le MP4 de Discord dans sa vignette ; rien d'autre ne le fait.
    #[test]
    fn gifv_tile_carries_the_clip_only_when_discord_serves_it() {
        let proxied = "https://images-ext-1.discordapp.net/external/sig/https/gif.exemple.invalid/chat.mp4";
        let gif = Embed { kind: EmbedKind::Gifv, thumbnail: Some(media("https://gif.exemple.invalid/chat.png", Some("https://images-ext-1.discordapp.net/external/sig/https/gif.exemple.invalid/chat.png"))), video: Some(media("https://gif.exemple.invalid/chat.mp4", Some(proxied))), ..Embed::default() };
        let th = gif.thumbnail.as_ref().unwrap_or_else(|| panic!("vignette"));
        assert_eq!(tile(&gif, 7, 0, EmbedSlot::Thumbnail, th, true).clip, Some(proxied));
        assert_eq!(tile(&gif, 7, 0, EmbedSlot::Image, th, true).clip, Some(proxied));
        assert_eq!(tile(&gif, 7, 0, EmbedSlot::Author, th, false).clip, None, "ni l'auteur ni le pied");
        // Copie hors de Discord, ou pas de copie : la vignette reste fixe, le clic ouvre le navigateur.
        let foreign = Embed { video: Some(media("https://x.invalid/a.mp4", Some("https://media.tenor.com/a.mp4"))), ..gif.clone() };
        assert_eq!(tile(&foreign, 7, 0, EmbedSlot::Thumbnail, th, true).clip, None);
        let bare = Embed { video: Some(media("https://x.invalid/a.mp4", None)), ..gif.clone() };
        assert_eq!(tile(&bare, 7, 0, EmbedSlot::Thumbnail, th, true).clip, None);
        // Une vidéo ordinaire n'est pas un GIF : pas d'animation d'elle-même.
        let video = Embed { kind: EmbedKind::Video, ..gif.clone() };
        assert_eq!(tile(&video, 7, 0, EmbedSlot::Thumbnail, th, true).clip, None);
    }

    // --- Largeur des embeds sans grand média (L58) ---

    use crate::state::markdown::{parse, Resolve, TimeStyle};
    use crate::state::model::EmbedField;
    use crate::theme::Preset;

    struct Fake;
    impl Resolve for Fake {
        fn user(&self, _: u64) -> String {
            "Alice".into()
        }
        fn role(&self, _: u64) -> (String, u32) {
            ("Modo".into(), 0)
        }
        fn channel(&self, _: u64) -> String {
            "général".into()
        }
        fn time(&self, secs: i64, _: TimeStyle) -> Option<String> {
            Some(secs.to_string())
        }
    }

    const DISCORD: &str = "https://cdn.discordapp.com/attachments/1/2/a.png";

    fn served(w: u32, h: u32) -> EmbedMedia {
        EmbedMedia::new(DISCORD.into(), Some(DISCORD.into()), w, h, 0)
    }

    /// Passages sans fenêtre (écran de 1 200 × 4 000) d'une carte de largeur disponible `avail` :
    /// rectangle de la carte et zones déclarées au dernier passage.
    fn laid(preset: Preset, avail: f32, e: &Embed, doc: &Doc, images: Option<&Images>) -> (Rect, Vec<Rect>) {
        laid_many(preset, avail, std::slice::from_ref(e), doc, images)
    }

    /// Comme [`laid`], pour plusieurs embeds d'un même message.
    fn laid_many(preset: Preset, avail: f32, list: &[Embed], doc: &Doc, images: Option<&Images>) -> (Rect, Vec<Rect>) {
        let t = preset.tokens();
        let ctx = egui::Context::default();
        let mut out = (Rect::NOTHING, Vec::new());
        for _ in 0..4 {
            if let Some(i) = images {
                i.begin_frame();
            }
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 4000.0))), ..Default::default() };
            let mut run = ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(ui.cursor().min, Vec2::new(avail, 4000.0));
                let mut hot = Hot::default();
                let r = ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                    embeds_list(ui, &t, Lang::Fr, images, 7, list, false, doc, &mut Zones::new(), &mut hot);
                });
                out = (r.response.rect, hot.rects());
            });
            run.textures_delta.clear();
            if let Some(i) = images {
                i.end_frame();
            }
        }
        out
    }

    fn width(preset: Preset, avail: f32, e: &Embed) -> f32 {
        laid(preset, avail, e, &Doc::default(), None).0.width()
    }

    fn long_text() -> Embed {
        Embed::text(None, Some(&"mot ".repeat(150)))
    }

    /// Sans grand média, la carte épouse son contenu (au plus 521) ; les autres cas gardent leur largeur.
    #[test]
    fn text_only_embeds_fit_their_content() {
        assert!(width(Preset::Onyx, 800.0, &Embed::text(None, Some("Terminé"))) < 150.0, "texte court");
        assert_eq!(width(Preset::Onyx, 800.0, &long_text()), 521.0, "texte long : plafond");
        assert_eq!(width(Preset::Onyx, 300.0, &long_text()), 300.0, "largeur disponible");
        let image = Embed { image: Some(served(400, 120)), ..Embed::text(Some("Titre"), None) };
        assert_eq!(width(Preset::Onyx, 800.0, &image), 432.0, "grand média : inchangé");
        assert_eq!(width(Preset::Rouille, 800.0, &Embed::text(None, Some("Terminé"))), width(Preset::Rouille, 800.0, &long_text()), "hors calque : largeur fixe, texte court ou long");
    }

    /// Trois champs courts en ligne : carte étroite, sans champ replié (même hauteur qu'une rangée d'un champ).
    #[test]
    fn inline_fields_fit_in_one_row() {
        let field = |n: &str| EmbedField { name: n.into(), value: "1".into(), inline: true };
        let one = Embed { fields: vec![field("A")], ..Embed::default() };
        let three = Embed { fields: vec![field("A"), field("B"), field("C")], ..Embed::default() };
        let (a, b) = (laid(Preset::Onyx, 800.0, &one, &Doc::default(), None).0, laid(Preset::Onyx, 800.0, &three, &Doc::default(), None).0);
        assert!(b.width() < 300.0, "{}", b.width());
        assert_eq!(a.height(), b.height(), "une seule rangée");
    }

    /// Un bloc de code court : la carte l'épouse au lieu de se tendre ; un long prend toute la largeur de la carte.
    #[test]
    fn code_block_fits_the_card() {
        let e = Embed::text(None, Some("```\nx = 1\n```"));
        let doc = Doc { embeds: vec![(0, 0, parse("```\nx = 1\n```", &Fake))], ..Doc::default() };
        let w = laid(Preset::Onyx, 800.0, &e, &doc, None).0.width();
        assert!(w < 300.0, "{w}");
        let src = format!("```\n{}\n```", "x".repeat(200));
        let long = Embed::text(None, Some(&src));
        let doc = Doc { embeds: vec![(0, 0, parse(&src, &Fake))], ..Doc::default() };
        assert_eq!(laid(Preset::Onyx, 800.0, &long, &doc, None).0.width(), 521.0);
    }

    /// Vignette latérale : réservée en plus du texte court, à sa taille (80), jamais rétrécie avec la carte.
    #[test]
    fn side_thumbnail_keeps_its_size() {
        let e = Embed { thumbnail: Some(served(80, 80)), ..Embed::text(Some("Titre"), Some("Court")) };
        let images = Images::disabled(egui::Context::default());
        let (rect, zones) = laid(Preset::Onyx, 800.0, &e, &Doc::default(), Some(&images));
        assert!(rect.width() < 300.0, "{}", rect.width());
        assert!(zones.iter().any(|z| z.width() == 80.0 && z.height() == 80.0), "{zones:?}");
    }

    /// Embeds de même adresse (un riche et trois images seules) : une seule carte, les quatre images en
    /// mosaïque 2 × 2 plafonnée à 350, chacune gardant sa clé ; la hauteur mesurée est celle du dessin.
    #[test]
    fn same_url_embeds_become_one_gallery() {
        let url = "https://exemple.invalid/article";
        let one = |n: u32| Embed { url: Some(url.into()), image: Some(served(400 + n, 300)), ..Embed::default() };
        let head = Embed { title: Some("Titre".into()), ..one(0) };
        let list = vec![head.clone(), one(1), one(2), one(3)];
        let images = Images::disabled(egui::Context::default());
        let (card, zones) = laid_many(Preset::Onyx, 800.0, &list, &Doc::default(), Some(&images));
        let cells: Vec<&Rect> = zones.iter().filter(|z| z.height() > 100.0).collect();
        assert_eq!(cells.len(), 4, "quatre cases : {zones:?}");
        let mut rows: Vec<f32> = cells.iter().map(|c| c.min.y).collect();
        rows.dedup();
        assert_eq!(rows.len(), 2, "en 2 × 2 : {cells:?}");
        assert!(cells.iter().all(|c| c.height() == 173.0), "rangées de 173 : {cells:?}");
        let mosaic_h = cells.iter().map(|c| c.max.y).fold(0.0, f32::max) - cells.iter().map(|c| c.min.y).fold(f32::MAX, f32::min);
        assert_eq!(mosaic_h, 350.0, "plafond de 350");
        assert!(cells.iter().all(|c| card.contains_rect(**c)), "toutes dans la même carte");
        // Une seule carte : bien moins haute que quatre cartes séparées.
        let (alone, _) = laid_many(Preset::Onyx, 800.0, std::slice::from_ref(&head), &Doc::default(), Some(&images));
        assert!(card.height() > alone.height() && card.height() < alone.height() + 3.0 * 173.0, "{} / {}", card.height(), alone.height());
        // Mesure (sans images) = dessin.
        let (measured, no_zone) = laid_many(Preset::Onyx, 800.0, &list, &Doc::default(), None);
        assert_eq!(measured.height(), card.height());
        assert!(no_zone.is_empty());
        // Chaque case garde la clé d'image de son embed.
        let keys: Vec<_> = (0..4).map(|k| Embed::image_ref(7, k, EmbedSlot::Image, list[k].image.as_ref().unwrap_or_else(|| panic!("image")))).collect();
        assert!(keys.windows(2).all(|w| w[0] != w[1]));
        // Une adresse différente, ou un embed qui porte du texte : pas de regroupement.
        let other = Embed { url: Some("https://exemple.invalid/autre".into()), ..one(1) };
        assert_eq!(Gallery::of(&[head.clone(), other], 0).absorbed, 0);
        let texty = Embed { description: Some("autre".into()), ..one(1) };
        assert_eq!(Gallery::of(&[head.clone(), texty], 0).absorbed, 0);
        assert_eq!(Gallery::of(&list, 0).absorbed, 3);
        // Cinq images : la cinquième reste seule, comme avant.
        let five = [list.clone(), vec![one(4)]].concat();
        assert_eq!(Gallery::of(&five, 0).absorbed, 3);
    }

    /// Deux champs en ligne par rangée avec une vignette (trois sinon) dans les calqués ; trois partout ailleurs.
    #[test]
    fn inline_fields_leave_room_for_the_thumbnail() {
        let field = |n: &str| EmbedField { name: n.into(), value: "1".into(), inline: true };
        let fields: Vec<EmbedField> = ["A", "B", "C", "D", "E", "F"].into_iter().map(field).collect();
        let plain = Embed { fields: fields.clone(), ..Embed::default() };
        let with_thumb = Embed { fields, thumbnail: Some(served(80, 80)), ..Embed::default() };
        let (onyx, rouille) = (Preset::Onyx.tokens(), Preset::Rouille.tokens());
        assert_eq!(field_rows(&plain, fields_per_row(&onyx, &plain)).len(), 2);
        assert_eq!(field_rows(&with_thumb, fields_per_row(&onyx, &with_thumb)).len(), 3);
        assert_eq!(field_rows(&with_thumb, fields_per_row(&rouille, &with_thumb)).len(), 2, "hors calque : inchangé");
        let video = Embed { kind: EmbedKind::Video, ..with_thumb };
        assert_eq!(fields_per_row(&onyx, &video), 3, "une vidéo montre sa vignette en grand");
    }

    /// Calqués : 8 entre deux rangées de champs ; ailleurs, l'écart d'egui (4).
    #[test]
    fn field_rows_are_8_apart_in_the_client_presets() {
        let one = |name: &str| EmbedField { name: name.into(), value: "v".into(), inline: false };
        let (e1, e2) = (Embed { fields: vec![one("A")], ..Embed::default() }, Embed { fields: vec![one("A"), one("B")], ..Embed::default() });
        let cell = |p: Preset| {
            let (t, ctx) = (p.tokens(), egui::Context::default());
            let mut row = 0.0;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 4000.0))), ..Default::default() };
            let mut run = ctx.run_ui(input, |ui| {
                let mut et = EmbedText { doc: &Doc::default(), zones: &mut Zones::new() };
                row = ui.scope(|ui| field_cell(ui, &t, Lang::Fr, 7, 0, 0, &e2, &mut et, false)).response.rect.height();
            });
            run.textures_delta.clear();
            row
        };
        let h = |p: Preset, e: &Embed| laid(p, 800.0, e, &Doc::default(), None).0.height();
        // Le contexte de l'essai garde le style d'egui : 3 entre deux éléments, que les calqués portent à 8 au total.
        let spacing = egui::Style::default().spacing.item_spacing.y;
        for (p, gap) in [(Preset::Onyx, 8.0), (Preset::Rouille, spacing)] {
            assert_eq!(h(p, &e2) - h(p, &e1), cell(p) + gap, "{} : écart entre rangées", p.key());
        }
    }

    /// Mesure et dessin d'un même message : même hauteur, avec la largeur sondée gardée dans le document.
    #[test]
    fn measured_height_matches_drawn_height() {
        use super::super::message::{measure_ui, message_ui};
        let path = format!("{}/tests/fixtures/message_create_media.json", env!("CARGO_MANIFEST_DIR"));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{e}"))).unwrap_or_else(|e| panic!("{e}"));
        let mut m = crate::net::decode_dispatch("MESSAGE_CREATE", &v["d"].to_string())
            .into_iter()
            .find_map(|e| match e {
                crate::state::Event::MessageCreate(m) => Some(m),
                _ => None,
            })
            .unwrap_or_else(|| panic!("message"));
        m.content.clear();
        m.attachments.clear();
        m.embeds = vec![Embed::text(Some("Titre"), Some("Terminé"))];
        let doc = Doc::default();
        let t = Preset::Onyx.tokens();
        let ctx = egui::Context::default();
        let images = Images::disabled(ctx.clone());
        let mut heights = (0.0, 0.0);
        for _ in 0..6 {
            images.begin_frame();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(700.0, 4000.0))), ..Default::default() };
            let mut run = ctx.run_ui(input, |ui| {
                heights.0 = ui.scope(|ui| message_ui(ui, &t, Lang::Fr, &images, &m, &doc, false, 0)).response.rect.height();
                heights.1 = ui.scope(|ui| measure_ui(ui, &t, Lang::Fr, &m, &doc, false, 0)).response.rect.height();
            });
            run.textures_delta.clear();
            images.end_frame();
        }
        assert_eq!(heights.0, heights.1);
        assert!(doc.embed_widths.peek(0).is_some(), "largeur gardée dans le document");
    }
}
