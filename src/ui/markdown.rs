//! Rendu du texte mis en forme d'un message ([`Doc`], analysé une fois par
//! `state::markdown`). Ici, seulement des couleurs et des polices du thème :
//! chaque bloc devient une mise en page egui, texte sélectionnable.
//!
//! Les liens et les spoilers masqués sont des passages dont on retrouve les
//! rectangles après la mise en page ([`Zones`]) : le message les rend
//! cliquables après avoir posé sa propre zone de clic (ils passent devant).

use crate::i18n::{t as tx, Lang};
use crate::state::markdown::{Block, BlockKind, ChannelMark, Doc, Marker, Mention, Span, SpanKind};
use crate::theme::Tokens;
use eframe::egui::{self, text::LayoutJob, Color32, FontFamily, FontId, Id};
use std::ops::Range;

/// Ce qu'un clic sur un passage déclenche.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Hot {
    /// Ouvrir l'adresse.
    Link(String),
    /// Révéler le spoiler (son numéro dans le message).
    Spoiler(u32),
    /// Mention d'un utilisateur (ou auteur en mode compact) : carte de profil
    /// au clic, menu de l'utilisateur au clic droit. `name` : nom vu.
    User { id: u64, name: String },
    /// « (modifié) » d'un message dont le journal garde des versions (lot E1) :
    /// un clic les déplie sous le message.
    Versions,
    /// Mention de salon : aller au salon (F3).
    Channel(u64),
    /// Adresse de salon ou de message en pastille (lot L117) : l'ouvrir ici au clic, jamais dans
    /// le navigateur ; `link` : l'adresse d'origine (copie, infobulle).
    ChatLink { link: String, target: crate::state::chat_link::ChatLink },
    /// Mention de rôle : liste de ses membres (F3). `name` : nom vu.
    Role { id: u64, name: String },
    /// Bouton « copier » d'un bloc de code (V9) : son texte.
    Copy(String),
    /// Emoji du fil : sa carte s'ouvre au clic. `id` : emoji personnalisé, sinon standard.
    Emoji { id: Option<u64>, unicode: Option<crate::state::emoji::Unicode>, animated: bool, name: String },
}

/// Marge autour de l'icône du bouton « copier » d'un bloc de code.
const COPY_PAD: f32 = 3.0;

/// Morceau posé en début de première ligne, cliquable s'il porte un `Hot`.
pub(super) type Lead = (String, Color32, Option<Hot>);

/// Rectangles cliquables d'un message, à l'écran.
pub(super) type Zones = Vec<(egui::Rect, Hot)>;

/// Spoilers déjà révélés d'un message (état d'interface, gardé par egui).
#[derive(Clone, Default)]
struct Revealed(Vec<u32>, bool);

fn revealed_id(msg: u64) -> Id {
    Id::unique(("spoilers-révélés", msg))
}

/// Spoilers révélés du message ; `all` (réglage « Afficher le contenu masqué ») : tous le sont d'emblée.
fn revealed(ctx: &egui::Context, msg: u64) -> Revealed {
    let mut r = ctx.data(|d| d.get_temp::<Revealed>(revealed_id(msg))).unwrap_or_default();
    r.1 = super::settings::local::spoilers_open(ctx);
    r
}

fn reveal(ctx: &egui::Context, msg: u64, n: u32) {
    ctx.data_mut(|d| {
        let r = d.get_temp_mut_or_default::<Revealed>(revealed_id(msg));
        if !r.0.contains(&n) {
            r.0.push(n);
        }
    });
}

/// Texte mis en forme d'un message, bloc par bloc. `lead` : morceaux posés
/// au début de la première ligne (mode compact : heure et auteur) ;
/// `edited` : « (modifié) » à la fin. Les rectangles cliquables sont
/// ajoutés à `zones`.
#[allow(clippy::too_many_arguments)]
pub(super) fn doc_ui(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, doc: &Doc, lead: &[(String, Color32)], edited: bool, zones: &mut Zones) {
    let lead: Vec<Lead> = lead.iter().map(|(s, c)| (s.clone(), *c, None)).collect();
    doc_ui_lead(ui, t, lang, msg, doc, &lead, edited, zones);
}

/// Comme [`doc_ui`], avec un début de ligne dont des morceaux sont cliquables.
#[allow(clippy::too_many_arguments)]
pub(super) fn doc_ui_lead(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, doc: &Doc, lead: &[Lead], edited: bool, zones: &mut Zones) {
    doc_ui_versions(ui, t, lang, msg, doc, lead, edited, false, zones);
}

/// Comme [`doc_ui_lead`] ; `versions` : « (modifié) » est cliquable et déplie
/// les versions précédentes gardées par le journal (lot E1).
#[allow(clippy::too_many_arguments)]
pub(super) fn doc_ui_versions(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, doc: &Doc, lead: &[Lead], edited: bool, versions: bool, zones: &mut Zones) {
    doc_ui_look(ui, t, lang, msg, doc, lead, edited, versions, Look::default(), zones);
}

/// Variante du rendu d'un texte : dans un embed (corps et émojis plus petits) ou en mode compact
/// (pas d'émojis en grand, début de ligne suspendu), dans les préréglages calqués.
#[derive(Clone, Copy, Default)]
pub(super) struct Look<'a> {
    pub embed: Option<crate::theme::EmbedText>,
    pub compact: bool,
    pub hang: Option<&'a Hang>,
    /// Mesure de la largeur naturelle d'un embed : cadres de citation et de code épousant leur
    /// texte, mises en page faites hors du cache (rien n'est gardé ni peint).
    pub fit: bool,
}

/// Début de ligne suspendu du mode compact : l'heure dans une boîte de largeur fixe alignée à droite,
/// puis le nom de l'auteur, peints dans la marge à gauche du texte ; la première ligne du texte
/// reprend après eux, les suivantes au retrait `off`.
pub(super) struct Hang {
    pub stamp: String,
    pub stamp_color: Color32,
    pub stamp_size: f32,
    pub name: String,
    pub name_font: FontId,
    pub name_color: Color32,
    /// Cliquable : carte de profil au clic, menu au clic droit.
    pub name_hot: Option<Hot>,
    /// Largeur de la boîte de l'heure et marge qui la suit.
    pub box_w: f32,
    pub gap: f32,
    /// Retrait du texte depuis le début de la ligne suspendue.
    pub off: f32,
}

/// Comme [`doc_ui_versions`], avec la variante `look`.
#[allow(clippy::too_many_arguments)]
pub(super) fn doc_ui_look(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, doc: &Doc, lead: &[Lead], edited: bool, versions: bool, look: Look<'_>, zones: &mut Zones) {
    let open = if doc.spoilers > 0 { revealed(ui.ctx(), msg) } else { Revealed::default() };
    let real = super::fonts::real(ui.ctx());
    let mut body = egui::TextStyle::Body.resolve(ui.style());
    if let Some(e) = look.embed {
        body.size = e.size;
    }
    let jumbo = jumbo(doc) && t.jumbo_allowed(look.compact) && look.embed.is_none();
    let mut r = Render { t, lang, doc, open: &open, zones, body, small: egui::TextStyle::Small.resolve(ui.style()), real, jumbo, versions, embed: look.embed, fit: look.fit, pills: true, heading: false, subtext: false, first: false, base: ui.scope_id(), msg, seq: std::cell::Cell::new(0) };
    let blocks = &doc.blocks;
    // Le début de ligne va dans le premier bloc s'il est du texte hors citation ; sinon, sur sa propre ligne.
    let lead_inline = blocks.first().is_some_and(|b| !b.quote && matches!(b.kind, BlockKind::Paragraph | BlockKind::Heading(_) | BlockKind::Subtext));
    let edited_inline = blocks.last().is_some_and(|b| !matches!(b.kind, BlockKind::Code { .. }));
    let hang = look.hang;
    if (!lead.is_empty() || hang.is_some()) && !lead_inline {
        let mut line = Line { fit: r.fit, ..Line::default() };
        r.lead(&mut line, lead);
        if let Some(h) = hang {
            r.hang_start(ui, &mut line, h);
            // Une ligne de texte vide porte le début suspendu.
            line.append(" ", r.plain(r.body.clone(), t.colors.text), None);
        }
        if blocks.is_empty() && edited {
            r.edited(&mut line);
        }
        line.show(ui, t, r.zones);
    } else if blocks.is_empty() && edited {
        let mut line = Line { fit: r.fit, ..Line::default() };
        r.edited(&mut line);
        line.show(ui, t, r.zones);
    }
    let last = blocks.len().saturating_sub(1);
    let mut i = 0;
    while i < blocks.len() {
        if blocks[i].quote {
            let end = blocks[i..].iter().position(|b| !b.quote).map_or(blocks.len(), |k| i + k);
            // Au plus 90 % de la largeur du message dans le client, toute la largeur dans un embed.
            let width = if r.embed.is_some() { ui.available_width() } else { t.quote_block_width(ui.available_width()) };
            let inner = ui.scope(|ui| {
                ui.set_max_width(width);
                egui::Frame::new().inner_margin(t.quote_indent()).show(ui, |ui| {
                    if !r.fit {
                        ui.set_width(ui.available_width());
                    }
                    for (k, b) in blocks.iter().enumerate().take(end).skip(i) {
                        r.first = k == 0;
                        r.block(ui, b, &[], None, edited && edited_inline && k == last);
                    }
                })
            });
            let rect = inner.inner.response.rect;
            let bar = egui::Rect::from_min_size(rect.min, egui::vec2(t.markdown.quote_width, rect.height()));
            ui.painter().rect_filled(bar, t.markdown.quote_width / 2.0, t.markdown.quote_bar);
            i = end;
        } else {
            let (lead, hang) = if i == 0 && lead_inline { (lead, hang) } else { (&[][..], None) };
            r.first = i == 0 && lead.is_empty() && hang.is_none();
            r.block(ui, &blocks[i], lead, hang, edited && edited_inline && i == last);
            i += 1;
        }
    }
    if edited && !blocks.is_empty() && !edited_inline {
        let mut line = Line { fit: r.fit, ..Line::default() };
        r.edited(&mut line);
        line.show(ui, t, r.zones);
    }
}

/// Texte mis en forme sur une seule ligne coupée par « … » (extrait d'une
/// réponse) : blocs mis bout à bout, spoilers masqués, rien de cliquable.
#[allow(clippy::too_many_arguments)]
pub(super) fn line_ui(ui: &mut egui::Ui, t: &Tokens, lang: Lang, msg: u64, doc: &Doc, size: f32, color: Color32) -> egui::Response {
    let open = if doc.spoilers > 0 { revealed(ui.ctx(), msg) } else { Revealed::default() };
    let mut zones = Zones::new();
    let font = FontId::new(size, FontFamily::Proportional);
    let r = Render { t, lang, doc, open: &open, zones: &mut zones, body: font.clone(), small: font.clone(), real: super::fonts::real(ui.ctx()), jumbo: false, versions: false, embed: None, fit: false, pills: false, heading: false, subtext: false, first: false, base: ui.scope_id(), msg, seq: std::cell::Cell::new(0) };
    let mut line = Line::default();
    for (i, b) in doc.blocks.iter().enumerate() {
        if i > 0 {
            line.append(" ", r.plain(font.clone(), color), None);
        }
        for s in &b.spans {
            if s.text.contains('\n') {
                let flat = Span { text: s.text.replace('\n', " "), ..s.clone() };
                r.span(ui, &mut line, &flat, &font, color);
            } else {
                r.span(ui, &mut line, s, &font, color);
            }
        }
    }
    // Emojis en image (lot T4) : places réservées dans le texte, peintes ensuite.
    super::fonts::route_marks(ui, &mut line.job);
    let (pos, galley, resp) = egui::Label::new(line.job).truncate().selectable(false).layout_in_ui(ui);
    if ui.is_rect_visible(resp.rect) {
        ui.painter().galley(pos, galley.clone(), color);
        // Après le texte : le fond d'une section recouvrirait le trait.
        paint_rules(ui, pos, &galley, &line.rules);
        super::emoji::paint_spots(ui, pos, &galley, &line.spots);
    }
    resp
}

/// Rend cliquables les rectangles de `zones` : liens (adresse au survol,
/// ouverture au clic) et spoilers masqués (révélés au clic).
///
/// `seen` : où ce texte est affiché, pour la carte et le menu d'une mention.
pub(super) fn zones_ui(ui: &mut egui::Ui, t: &Tokens, msg: u64, seen: super::profile::Seen, zones: Zones) {
    // Le défilement au clic du milieu ne démarre jamais sur un passage cliquable.
    super::scroll::note_zones(ui.ctx(), zones.iter().map(|(r, _)| *r));
    for (i, (rect, hot)) in zones.into_iter().enumerate() {
        let resp = ui.interact(rect, Id::unique(("zone", msg, i)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        match hot {
            Hot::Link(url) => {
                if resp.hovered() {
                    ui.painter().hline(rect.x_range(), rect.bottom() - t.shapes.border, egui::Stroke::new(t.shapes.border, t.colors.link));
                }
                // Lien vers un message : ouvert ici (lot T12), pas dans le navigateur.
                if resp.clicked() && !super::search::follow_link(ui.ctx(), &url) {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(&url));
                }
                // Clic droit : ouvrir, copier le lien (F7).
                resp.context_menu(|ui| super::composer_menu::link_menu(ui, t, &url));
                // L'adresse réelle, visible avant de cliquer (un lien masqué peut mentir).
                resp.on_hover_text(url);
            }
            Hot::Spoiler(n) => {
                // Dans le client, le survol est le fondu de la pastille (peint avec le texte).
                if resp.hovered() && !t.calque() {
                    ui.painter().rect_filled(rect, egui::CornerRadius::ZERO, t.colors.hover);
                }
                if resp.clicked() {
                    reveal(ui.ctx(), msg, n);
                    ui.ctx().request_repaint();
                }
            }
            Hot::Versions => {
                if resp.hovered() {
                    ui.painter().hline(rect.x_range(), rect.bottom() - t.shapes.border, egui::Stroke::new(t.shapes.border, t.colors.muted));
                }
                if resp.clicked() {
                    super::journal::ask_versions(ui.ctx(), msg);
                }
                resp.on_hover_text(crate::i18n::table::journal::t::VERSIONS_TIP.get(crate::i18n::language()));
            }
            Hot::User { id, name } => {
                if resp.clicked() {
                    super::profile::open_seen(ui.ctx(), id, seen, &name, rect);
                }
                if resp.secondary_clicked() {
                    super::profile::open_menu(ui.ctx(), id, seen, &name, rect);
                }
            }
            Hot::Channel(id) => {
                if resp.hovered() && !t.calque() {
                    ui.painter().rect_filled(rect, egui::CornerRadius::same(3), t.markdown.mention_bg);
                }
                if resp.clicked() {
                    super::mentions::go_channel(ui.ctx(), id);
                }
            }
            Hot::ChatLink { link, target } => {
                if resp.hovered() && !t.calque() {
                    ui.painter().rect_filled(rect, egui::CornerRadius::same(3), t.markdown.mention_bg);
                }
                if resp.clicked() {
                    super::search::open_chat_link(ui.ctx(), &target);
                }
                resp.context_menu(|ui| super::composer_menu::link_menu(ui, t, &link));
                // L'adresse réelle, visible avant de cliquer.
                resp.on_hover_text(link);
            }
            Hot::Role { id, name } => {
                if resp.clicked() {
                    super::mentions::open_role(ui.ctx(), id, &name, rect);
                }
            }
            Hot::Emoji { id, unicode, animated, name } => {
                if resp.clicked() {
                    super::emoji_card::open(ui.ctx(), super::emoji_card::Info { id, unicode, animated, name }, rect);
                }
            }
            Hot::Copy(text) => {
                if resp.hovered() {
                    crate::theme::icons::paint(crate::theme::icons::Icon::Copy, ui.painter(), rect.shrink(COPY_PAD), t.colors.text_strong);
                }
                if resp.clicked() {
                    ui.ctx().copy_text(text);
                }
                resp.on_hover_text(crate::i18n::table::ff::t::COPY_CODE.get(crate::i18n::language()));
            }
        }
    }
}

struct Render<'a> {
    t: &'a Tokens,
    lang: Lang,
    doc: &'a Doc,
    open: &'a Revealed,
    zones: &'a mut Zones,
    body: FontId,
    small: FontId,
    /// Vraies polices grasse et italique installées.
    real: super::fonts::Real,
    /// Message fait seulement d'emojis (au plus [MAX_JUMBO]) : affichés en grand.
    jumbo: bool,
    /// « (modifié) » déplie les versions gardées par le journal (lot E1).
    versions: bool,
    /// Texte d'un embed : corps, interligne et émojis du client (préréglages calqués).
    embed: Option<crate::theme::EmbedText>,
    /// Mesure de largeur d'un embed ([`Look::fit`]).
    fit: bool,
    /// Fonds arrondis peints sous les passages (code en ligne, mention, divulgâcheur, heure) :
    /// faux pour un extrait d'une ligne, qui garde les fonds de la police.
    pills: bool,
    /// Bloc en cours : un titre (son interligne vient du thème).
    heading: bool,
    /// Bloc en cours : un sous-texte `-#` (corps et interligne du thème calqué, texte courant seulement).
    subtext: bool,
    /// Premier bloc du message, sans début de ligne devant lui.
    first: bool,
    /// Identifiant de l'`Ui` et du message : clé des fondus de survol des pastilles.
    base: Id,
    msg: u64,
    seq: std::cell::Cell<u32>,
}

/// Emojis au plus dans un message pour qu'ils soient affichés en grand (comme Discord).
const MAX_JUMBO: usize = 30;

/// Un seul paragraphe, rien que des emojis et des blancs.
fn jumbo(doc: &Doc) -> bool {
    let [b] = doc.blocks.as_slice() else { return false };
    let mut n = 0;
    let only = b.kind == BlockKind::Paragraph
        && !b.quote
        && b.spans.iter().all(|s| match s.kind {
            SpanKind::Unicode(_) | SpanKind::Emoji { .. } => {
                n += 1;
                true
            }
            SpanKind::Text => s.text.trim().is_empty(),
            _ => false,
        });
    only && (1..=MAX_JUMBO).contains(&n)
}

impl Render<'_> {
    fn hidden(&self, spoiler: Option<u32>) -> Option<u32> {
        spoiler.filter(|n| !self.open.1 && !self.open.0.contains(n))
    }

    fn lead(&self, line: &mut Line, lead: &[Lead]) {
        for (text, color, hot) in lead {
            line.append(text, self.plain(self.body.clone(), *color), hot.clone());
        }
    }

    /// Début de ligne suspendu (mode compact) : mesure l'heure et le nom, et réserve leur place dans
    /// la première ligne du texte, qui reprend après eux (au retrait au moins).
    fn hang_start(&self, ui: &egui::Ui, line: &mut Line, h: &Hang) {
        let lay = |text: &str, font: FontId, color: Color32| {
            let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
            super::fonts::route_marks(ui, &mut job);
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let stamp = lay(&h.stamp, FontId::new(h.stamp_size, super::fonts::weighted(self.t.stamp_weight())), h.stamp_color);
        let name = lay(&h.name, h.name_font.clone(), h.name_color);
        let lead = h.box_w.max(stamp.size().x) + h.gap + name.size().x + h.gap;
        line.pending = (lead - h.off).max(0.0);
        line.hang = Some(Hanging { stamp, name, hot: h.name_hot.clone(), box_w: h.box_w, gap: h.gap, off: h.off });
    }

    fn edited(&self, line: &mut Line) {
        line.append(" ", self.plain(self.body.clone(), self.t.colors.text), None);
        // Versions gardées par le journal : le mot devient un lien discret.
        let (color, hot) = if self.versions { (self.t.colors.muted, Some(Hot::Versions)) } else { (self.t.colors.faint, None) };
        // Corps de 10 dans le client.
        let font = FontId { size: self.t.edited_size(), ..self.small.clone() };
        line.append(tx::EDITED.get(self.lang), self.plain(font, color), hot);
    }

    /// Interligne du thème pour le texte courant (petits textes et extraits
    /// gardent celui de leur police ; dans le client, un titre a 1,375 fois son corps et
    /// le texte d'un embed 18).
    fn leading(&self, size: f32) -> Option<f32> {
        if self.heading
            && let Some(h) = self.t.heading_leading(size)
        {
            return Some(h);
        }
        if let Some(e) = self.embed.filter(|e| e.size == size) {
            return Some(e.line);
        }
        if self.subtext
            && let Some((_, line)) = self.t.subtext_text().filter(|(s, _)| *s == size)
        {
            return Some(line);
        }
        if size != self.t.typography.body {
            return None;
        }
        // Sans interligne du thème, celui de gg sans (si l'utilisateur l'a installée).
        super::fonts::body_leading(self.t.line_height(), size)
    }

    /// Fonds arrondis sous les passages : préréglages calqués, texte courant (pas un extrait).
    fn pill_mode(&self) -> bool {
        self.pills && self.t.calque()
    }

    /// Clé du fondu de survol de la pastille suivante du message.
    fn mark_id(&self) -> Id {
        let n = self.seq.get();
        self.seq.set(n + 1);
        self.base.with(("pastille", self.msg, n))
    }

    fn plain(&self, font_id: FontId, color: Color32) -> egui::TextFormat {
        let line_height = self.leading(font_id.size);
        egui::TextFormat { font_id, color, line_height, ..Default::default() }
    }

    fn block(&mut self, ui: &mut egui::Ui, b: &Block, lead: &[Lead], hang: Option<&Hang>, edited: bool) {
        let t = self.t;
        self.heading = matches!(b.kind, BlockKind::Heading(_));
        self.subtext = matches!(b.kind, BlockKind::Subtext) && self.embed.is_none() && self.t.subtext_text().is_some();
        // Titre dans le client : 16 avant (8 s'il ouvre le message) et 8 après. Les blocs sont déjà
        // séparés de l'écart ordinaire, qu'on en retranche.
        let gaps = if self.heading { t.heading_gaps(self.first) } else { None };
        let step = ui.spacing().item_spacing.y;
        if let Some((before, _)) = gaps {
            ui.add_space(if self.first { before } else { (before - step).max(0.0) });
        }
        let (font, color) = match b.kind {
            BlockKind::Heading(level) => {
                let size = match level {
                    1 => t.markdown.h1,
                    2 => t.markdown.h2,
                    _ => t.markdown.h3,
                };
                let face = super::fonts::Face { bold: self.real.bold, italic: false };
                (super::fonts::font(size, face), t.colors.text_strong)
            }
            // Sous-texte : 14 sur 19 dans le client, le petit corps ailleurs.
            BlockKind::Subtext => (if self.subtext { FontId { size: t.subtext_text().map_or(self.small.size, |(s, _)| s), ..self.small.clone() } } else { self.small.clone() }, t.colors.muted),
            _ if b.quote => (self.body.clone(), t.quote_ink()),
            _ => (self.body.clone(), t.colors.text),
        };
        let mut line = Line { fit: self.fit, ..Line::default() };
        self.lead(&mut line, lead);
        if let Some(h) = hang {
            self.hang_start(ui, &mut line, h);
        }
        for s in &b.spans {
            self.span(ui, &mut line, s, &font, color);
        }
        if edited {
            self.edited(&mut line);
        }
        match b.kind {
            BlockKind::Code { spoiler, .. } => {
                let frame = egui::Frame::new().fill(t.markdown.code_bg).stroke(t.border()).corner_radius(t.r_code()).inner_margin(t.code_margin());
                let zones = &mut *self.zones;
                // Au plus 90 % de la largeur du message dans le client, toute la largeur dans un embed.
                let width = if self.embed.is_some() { ui.available_width() } else { t.code_block_width(ui.available_width()) };
                let fit = self.fit;
                let resp = ui
                    .scope(|ui| {
                        ui.set_max_width(width);
                        frame.show(ui, |ui| {
                            if !fit {
                                ui.set_width(ui.available_width());
                            }
                            line.show(ui, t, zones);
                        })
                    })
                    .inner;
                if let Some(n) = self.hidden(spoiler) {
                    let rect = resp.response.rect;
                    ui.painter().rect_filled(rect, t.r_code(), t.markdown.spoiler);
                    self.zones.push((rect, Hot::Spoiler(n)));
                } else if ui.rect_contains_pointer(resp.response.rect) {
                    // Bouton « copier » en haut à droite, tant que le bloc est survolé (V9).
                    let rect = resp.response.rect;
                    let side = Tokens::icon_side(t.typography.body) + 2.0 * COPY_PAD;
                    let gap = t.spacing.item_y;
                    let btn = egui::Rect::from_min_size(egui::pos2(rect.right() - side - gap, rect.top() + gap), egui::Vec2::splat(side));
                    ui.painter().rect_filled(btn, t.r_row(), t.colors.bg3);
                    crate::theme::icons::paint(crate::theme::icons::Icon::Copy, ui.painter(), btn.shrink(COPY_PAD), t.colors.muted);
                    self.zones.push((btn, Hot::Copy(b.spans.iter().map(|s| s.text.as_str()).collect())));
                }
            }
            BlockKind::Item { depth, marker } => {
                let indent = t.markdown.list_indent;
                let zones = &mut *self.zones;
                let body = self.body.clone();
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(indent * f32::from(depth));
                    let text = match marker {
                        Marker::Bullet => t.list_bullet(depth).to_string(),
                        Marker::Number(n) => format!("{n}."),
                    };
                    // Puce de la couleur du texte dans le client, atténuée ailleurs.
                    let ink = t.list_bullet_ink();
                    let galley = ui.painter().layout_no_wrap(text, body, ink);
                    let width = indent.max(galley.size().x + t.spacing.item_x);
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, galley.size().y), egui::Sense::hover());
                    ui.painter().galley(rect.min, galley, ink);
                    ui.vertical(|ui| {
                        line.show(ui, t, zones);
                    });
                });
            }
            _ => {
                line.show(ui, t, self.zones);
            }
        }
        self.heading = false;
        // Titre : 8 après, moins l'écart ordinaire qui suit.
        if let Some((_, after)) = gaps {
            ui.add_space((after - step).max(0.0));
        }
    }

    fn span(&self, ui: &egui::Ui, line: &mut Line, s: &Span, font: &FontId, base: Color32) {
        let t = self.t;
        let st = s.style;
        let pills = self.pill_mode();
        let mono = || FontId::new(font.size, FontFamily::Monospace);
        // Vraie graisse et vraie italique si les polices sont là ; sinon le gras
        // se voit à sa couleur et l'italique est penché par egui.
        let face = super::fonts::Face { bold: st.bold && self.real.bold, italic: st.italic && self.real.italic };
        let font_id = if font.family == FontFamily::Proportional { super::fonts::font(font.size, face) } else { font.clone() };
        let strong = st.bold && !self.real.bold;
        let mut f = egui::TextFormat { font_id, color: if strong { t.colors.text_strong } else { base }, italics: st.italic && !face.italic, line_height: self.leading(font.size), ..Default::default() };
        let img = match &s.kind {
            SpanKind::Unicode(u) => Some(super::emoji::Img::Unicode(*u)),
            SpanKind::Emoji { id, animated, .. } => Some(super::emoji::Img::custom(*id, *animated)),
            _ => None,
        };
        if let Some(img) = img {
            let side = if self.jumbo {
                t.markdown.jumbo
            } else if let Some(e) = self.embed {
                e.emoji
            } else {
                t.markdown.emoji
            };
            let row = super::emoji::row_height(ui, font).max(if self.jumbo { side } else { 0.0 }).max(self.leading(font.size).unwrap_or(0.0));
            let hidden = self.hidden(st.spoiler);
            let spot = super::emoji::append(ui, &mut line.job, line.chars, &s.text, font, side, row, img);
            line.chars = spot.chars.end;
            line.pending = 0.0;
            match hidden {
                Some(n) => {
                    if pills {
                        line.marks.push(Mark { chars: spot.chars.clone(), ink: Ink::Spoiler, id: Some(self.mark_id()) });
                    } else if let Some(sec) = line.job.sections.last_mut() {
                        sec.format.background = t.markdown.spoiler;
                    }
                    line.hot.push((spot.chars.clone(), Hot::Spoiler(n)));
                }
                None => {
                    let hot = match &s.kind {
                        SpanKind::Emoji { id, name, animated } => Hot::Emoji { id: Some(*id), unicode: None, animated: *animated, name: name.clone() },
                        SpanKind::Unicode(u) => Hot::Emoji { id: None, unicode: Some(*u), animated: false, name: u.name() },
                        _ => unreachable!("seuls les emojis ont une image ici"),
                    };
                    line.hot.push((spot.chars.clone(), hot));
                    line.spots.push(spot);
                }
            }
            return;
        }
        let mut hot = None;
        // Fond arrondi du passage (préréglages calqués) : sa nature, et la clé de son fondu de survol.
        let mut mark: Option<(Ink, Option<Id>)> = None;
        // Où en était le fondu de survol d'une pastille à l'image précédente, pour la couleur du texte :
        // deux états seulement (bascule à mi-fondu), pour que les deux mises en page du texte soient
        // gardées d'un survol à l'autre au lieu d'en refaire une à chaque pas du fondu. La pastille,
        // peinte à part, garde son fondu continu.
        let seen = |id: Id| ink_step(ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0));
        let medium = |f: &mut egui::TextFormat| {
            if !st.bold && !st.italic && font.family == FontFamily::Proportional {
                f.font_id = FontId::new(font.size, super::fonts::weighted(t.mention_weight()));
            }
        };
        match &s.kind {
            SpanKind::Text => {}
            SpanKind::Link(i) => {
                f.color = t.colors.link;
                let url = self.doc.links.get(*i as usize);
                let shown = super::settings::local::display(ui.ctx());
                if shown.hide_invites && url.is_some_and(|u| crate::state::local::is_invite(u)) {
                    // Mode streamer : masqué comme un spoiler (mise en page inchangée), sans clic.
                    f.color = t.markdown.spoiler;
                    f.background = t.markdown.spoiler;
                    line.append(&s.text, f, None);
                    return;
                }
                if shown.underline_links {
                    f.underline = egui::Stroke::new(t.shapes.border, f.color);
                }
                hot = url.map(|u| Hot::Link(u.clone()));
            }
            SpanKind::Mention(Mention::Role { color, id }) if *color != 0 && !super::settings::local::display(ui.ctx()).role_colors_off => {
                let c = Color32::from_rgb((color >> 16) as u8, (color >> 8) as u8, *color as u8);
                f.color = c;
                if pills {
                    let key = self.mark_id();
                    f.color = t.mention_ink(c, seen(key));
                    medium(&mut f);
                    mark = Some((Ink::Mention { fill: t.role_mention_bg(c), hover: true }, Some(key)));
                } else {
                    f.background = t.role_mention_bg(c);
                }
                hot = Some(Hot::Role { id: *id, name: s.text.clone() });
            }
            SpanKind::Mention(m) => {
                f.color = t.markdown.mention_text;
                match m {
                    Mention::User(id) => hot = Some(Hot::User { id: *id, name: s.text.trim_start_matches('@').to_string() }),
                    Mention::Channel(id) | Mention::Typed { id, .. } => hot = Some(Hot::Channel(*id)),
                    Mention::ChatLink { target, link } => hot = self.doc.links.get(*link as usize).map(|u| Hot::ChatLink { link: u.clone(), target: *target }),
                    Mention::Role { id, .. } => hot = Some(Hot::Role { id: *id, name: s.text.clone() }),
                    _ => {}
                }
                if pills {
                    // Pastille arrondie, graisse 500 ; fond d'accent et texte `on_accent` au survol d'une mention cliquable.
                    let key = self.mark_id();
                    f.color = t.mention_ink(t.markdown.mention_text, if hot.is_some() { seen(key) } else { 0.0 });
                    medium(&mut f);
                    mark = Some((Ink::Mention { fill: t.markdown.mention_bg, hover: hot.is_some() }, Some(key)));
                } else {
                    f.background = t.markdown.mention_bg;
                }
            }
            SpanKind::Time(_) => match t.time_pill().filter(|_| pills) {
                Some(p) => mark = Some((Ink::Plain(p), None)),
                None => f.background = t.markdown.code_bg,
            },
            // Traités plus haut (image).
            SpanKind::Emoji { .. } | SpanKind::Unicode(_) => {}
            SpanKind::Code(class) => {
                f.font_id = mono();
                // Bloc de code : 14 sur 18 dans le client.
                if let Some((size, leading)) = t.code_block_text() {
                    f.font_id = FontId::new(size, FontFamily::Monospace);
                    f.line_height = Some(leading);
                }
                f.color = t.code_color(*class);
            }
        }
        if st.code {
            match t.inline_code_pill().filter(|_| pills) {
                // Client : 85 % du corps, fond arrondi à contour ; l'interligne du texte reste celui du paragraphe.
                Some(p) => {
                    f.font_id = FontId::new(t.inline_code_size(font.size), FontFamily::Monospace);
                    mark = mark.or(Some((Ink::Plain(p), None)));
                }
                None => {
                    f.font_id = mono();
                    f.background = t.markdown.code_bg;
                }
            }
        }
        // Mot cherché (lot T12) : le fond des mentions, comme Discord.
        if st.mark {
            f.background = t.markdown.mention_bg;
        }
        let stroke = egui::Stroke::new(t.shapes.border, f.color);
        if st.underline {
            f.underline = stroke;
        }
        if st.strike {
            f.strikethrough = stroke;
        }
        if let Some(n) = self.hidden(st.spoiler) {
            // Masqué : mise en page inchangée une fois révélé. Dans le client, le texte disparaît sous un
            // aplat arrondi, un cran plus clair au survol ; sinon texte et fond de la même couleur.
            if pills {
                let clear = Color32::TRANSPARENT;
                (f.color, f.background, f.underline.color, f.strikethrough.color) = (clear, clear, clear, clear);
                mark = Some((Ink::Spoiler, Some(self.mark_id())));
            } else {
                f.color = t.markdown.spoiler;
                f.background = t.markdown.spoiler;
                f.underline.color = t.markdown.spoiler;
                f.strikethrough.color = t.markdown.spoiler;
            }
            hot = Some(Hot::Spoiler(n));
        } else if pills && st.spoiler.is_some() && mark.is_none() {
            // Révélé : un fond léger reste.
            mark = t.spoiler_pill(true, 0.0).map(|p| (Ink::Plain(p), None));
        }
        // Salon qui n'est pas textuel : l'icône de son type prend la place du « # » (une espace de la
        // largeur du corps, réservée dans la ligne ; l'icône est peinte dessus après la mise en page).
        if let SpanKind::Mention(Mention::Typed { mark: kind, .. }) = &s.kind
            && self.hidden(st.spoiler).is_none()
        {
            let text = format!("{ICON_SLOT}{}", s.text.strip_prefix('#').unwrap_or(&s.text));
            let at = line.chars;
            let ink = f.color;
            line.append_marked(&text, f, hot, mark);
            line.icons.push((at..at + 1, channel_icon(*kind), ink));
            return;
        }
        line.append_marked(&s.text, f, hot, mark);
    }
}

/// Caractère réservé à l'icône d'une pastille de salon : une espace de la largeur du corps.
const ICON_SLOT: char = '\u{2003}';

/// Icône d'un salon cité selon son type.
fn channel_icon(mark: ChannelMark) -> crate::theme::icons::Icon {
    use crate::theme::icons::Icon;
    match mark {
        ChannelMark::Voice => Icon::Speaker,
        ChannelMark::Stage => Icon::Stage,
        ChannelMark::Announcement => Icon::Megaphone,
        ChannelMark::Forum => Icon::Forum,
        ChannelMark::Media => Icon::Media,
        ChannelMark::Thread => Icon::Thread,
    }
}

/// Comme `Label::new(job).wrap().selectable(true)`, avec la mise en page
/// gardée d'une image à l'autre ([`super::text_cache`]) : revenir dans un
/// salon ne refait pas celle de chaque message.
fn wrapped_label(ui: &mut egui::Ui, mut job: LayoutJob, fit: bool) -> (egui::Pos2, std::sync::Arc<egui::Galley>, egui::Response) {
    super::fonts::route_marks(ui, &mut job);
    let layout = *ui.layout();
    // Rangée qui passe à la ligne : egui décale la première ligne, cas laissé à egui.
    if layout.main_dir() == egui::Direction::LeftToRight && layout.main_wrap() {
        return egui::Label::new(job).wrap().selectable(true).layout_in_ui(ui);
    }
    job.wrap.max_width = ui.available_width();
    job.halign = layout.horizontal_placement();
    job.justify = layout.horizontal_justify();
    // Mesure d'un embed : hors du cache, qui ne doit pas garder de mises en page jamais dessinées.
    let galley = if fit { ui.fonts_mut(|f| f.layout_job(job)) } else { super::text_cache::layout(ui, job) };
    egui::Label::new(galley).selectable(true).layout_in_ui(ui)
}

/// Nature du fond arrondi d'un passage.
#[derive(Clone)]
enum Ink {
    /// Fond fixe (code en ligne, horodatage, divulgâcheur révélé).
    Plain(crate::theme::Pill),
    /// Mention : fond `fill`, qui devient d'accent au survol si `hover`.
    Mention { fill: Color32, hover: bool },
    /// Divulgâcheur masqué : un cran plus clair au survol.
    Spoiler,
}

impl Ink {
    /// Marge latérale réservée dans la ligne de chaque côté du passage.
    fn pad(&self) -> f32 {
        match self {
            Ink::Plain(p) => p.pad,
            Ink::Mention { .. } => crate::theme::MENTION_PAD,
            Ink::Spoiler => 0.0,
        }
    }
}

/// Passage de la ligne qui porte un fond arrondi, `id` : clé de son fondu de survol.
struct Mark {
    chars: Range<usize>,
    ink: Ink,
    id: Option<Id>,
}

/// Début de ligne suspendu mis en page : l'heure, le nom et ce qu'il faut pour les poser.
struct Hanging {
    stamp: std::sync::Arc<egui::Galley>,
    name: std::sync::Arc<egui::Galley>,
    hot: Option<Hot>,
    box_w: f32,
    gap: f32,
    off: f32,
}

/// Un bloc en une seule mise en page : interligne régulier, aucun espace
/// égaré en début de ligne quand un lien passe à la ligne ; les passages
/// cliquables sont retrouvés par leurs caractères après la mise en page.
#[derive(Default)]
struct Line {
    job: LayoutJob,
    /// Caractères (et non octets) de chaque passage cliquable, dans l'ordre.
    hot: Vec<(Range<usize>, Hot)>,
    chars: usize,
    /// Emojis en image.
    spots: Vec<super::emoji::Spot>,
    /// Passages à fond arrondi, dans l'ordre.
    marks: Vec<Mark>,
    /// Marge à laisser avant le prochain morceau (le passage qui vient de finir porte un fond arrondi).
    pending: f32,
    /// Heure et auteur du mode compact, peints dans la marge à gauche de la première ligne.
    hang: Option<Hanging>,
    /// Soulignements et barrés, peints par Ferrocord d'après les tables de la police (egui les poserait
    /// au bas et au centre de la boîte de ligne).
    rules: Vec<Rule>,
    /// Mesure de la largeur d'un embed ([`Look::fit`]).
    fit: bool,
    /// Icônes de type des salons cités : caractères réservés, icône, encre.
    icons: Vec<(Range<usize>, crate::theme::icons::Icon, Color32)>,
}

/// Un trait de soulignement ou de barré sur des caractères.
pub(super) struct Rule {
    pub(super) chars: Range<usize>,
    pub(super) strike: bool,
    color: Color32,
    family: FontFamily,
    size: f32,
}

/// Retire de `job` les traits de soulignement et de barré (egui ne les poserait ni à la bonne hauteur ni
/// à la ligne de base) et les rend, en glyphes, pour [`paint_rules`] : la mise en page du champ de saisie.
pub(super) fn take_rules(job: &mut LayoutJob) -> Vec<Rule> {
    let mut out = Vec::new();
    let (mut byte, mut chars) = (0, 0);
    for sec in &mut job.sections {
        let (a, b) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let (underline, strikethrough) = (std::mem::take(&mut sec.format.underline), std::mem::take(&mut sec.format.strikethrough));
        if underline == egui::Stroke::NONE && strikethrough == egui::Stroke::NONE {
            continue;
        }
        if a < byte {
            continue;
        }
        chars += job.text[byte..a].chars().count();
        byte = a;
        let n = job.text[a..b].chars().count();
        for (stroke, strike) in [(underline, false), (strikethrough, true)] {
            if stroke != egui::Stroke::NONE {
                out.push(Rule { chars: chars..chars + n, strike, color: stroke.color, family: sec.format.font_id.family.clone(), size: sec.format.font_id.size });
            }
        }
    }
    out
}

/// Peint les traits de `rules` : pour chaque suite de glyphes d'un passage, une bande de la longueur
/// de la suite, à la hauteur donnée par la police (voir [`super::line_metrics`]).
///
/// Le soulignement s'interrompt autour des jambages qui le traversent (g, j, p, q, y, virgule…), comme
/// `text-decoration-skip-ink: auto` des navigateurs : pour un glyphe dont l'encre descend jusqu'à la
/// bande, le trait s'arrête une épaisseur avant son encre et reprend une épaisseur après. L'encre est
/// la boîte du glyphe dans l'atlas (`uv_rect`, déjà calculée par egui), donc aucune lecture de police
/// ni allocation : deux comparaisons de plus par glyphe d'un passage souligné. Le barré ne s'interrompt
/// pas. Limite assumée : la coupure suit la boîte de l'encre (toute la largeur du glyphe), pas son
/// contour, donc un peu plus large que celle d'un navigateur sous un « y » ou un « j ».
pub(super) fn paint_rules(ui: &egui::Ui, pos: egui::Pos2, galley: &egui::Galley, rules: &[Rule]) {
    let ppp = ui.ctx().pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    for rule in rules.iter().filter(|r| r.color.a() > 0) {
        let rel = super::line_metrics::of(ui.ctx(), &rule.family);
        let band = if rule.strike { super::line_metrics::strike(rel, rule.size, ppp) } else { super::line_metrics::under(rel, rule.size, ppp) };
        // Tronçon en cours : (début du tronçon, fin des glyphes vus, ligne de base).
        let paint = |x0: f32, x1: f32, base: f32| {
            if x1 > x0 {
                // Au pixel près : un trait d'un pixel ne bave pas sur deux rangées de l'écran.
                let top = snap(base + band.top);
                ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(snap(x0), top), egui::pos2(snap(x1), top + band.thick)), 0.0, rule.color);
            }
        };
        let mut c = 0;
        for row in &galley.rows {
            let mut run: Option<(f32, f32, f32)> = None;
            for g in &row.glyphs {
                if rule.chars.contains(&c) {
                    let (x0, x1) = (pos.x + row.pos.x + g.pos.x, pos.x + row.pos.x + g.pos.x + g.advance_width);
                    let base = pos.y + row.pos.y + g.pos.y;
                    if let Some((a, e, b)) = run
                        && (b - base).abs() >= 0.5
                    {
                        paint(a, e, b);
                        run = None;
                    }
                    let (a, _, b) = run.unwrap_or((x0, x1, base));
                    run = Some((a, x1, b));
                    // Jambage : l'encre du glyphe descend jusqu'à la bande du soulignement.
                    if !rule.strike && !g.is_color && !g.uv_rect.is_nothing() && g.uv_rect.offset.y + g.uv_rect.size.y > band.top {
                        let (ink0, ink1) = (x0 + g.uv_rect.offset.x, x0 + g.uv_rect.offset.x + g.uv_rect.size.x);
                        paint(a, ink0 - band.thick, b);
                        run = Some((ink1 + band.thick, x1.max(ink1 + band.thick), b));
                    }
                } else if let Some((a, e, b)) = run.take() {
                    paint(a, e, b);
                }
                c += 1;
            }
            if let Some((a, e, b)) = run {
                paint(a, e, b);
            }
            if row.ends_with_newline {
                c += 1;
            }
        }
    }
}

/// Rectangle de chaque morceau de ligne des passages `ranges` (caractères, dans l'ordre et sans
/// recouvrement) : (numéro du passage, rectangle). `font_box` : la boîte de la police (pour un
/// fond) plutôt que la hauteur de la rangée (pour une zone de clic).
pub(super) fn spans_rects(galley: &egui::Galley, pos: egui::Pos2, ranges: &[Range<usize>], font_box: bool) -> Vec<(usize, egui::Rect)> {
    let mut out = Vec::new();
    // Un glyphe par caractère, sauf les retours à la ligne qui terminent une rangée.
    let mut c = 0;
    let mut k = 0;
    for row in &galley.rows {
        let mut current: Option<(usize, egui::Rect)> = None;
        // Ligne réordonnée (texte de droite à gauche, lot L104) : deux caractères voisins dans le
        // texte ne le sont plus forcément à l'écran, un même passage donne alors plusieurs rectangles.
        let mixed = super::bidi::is_reordered(row);
        for g in &row.glyphs {
            while k < ranges.len() && ranges[k].end <= c {
                k += 1;
            }
            let hit = (k < ranges.len() && ranges[k].contains(&c)).then_some(k);
            let rect = if font_box {
                egui::Rect::from_min_size(pos + row.pos.to_vec2() + egui::vec2(g.pos.x, g.pos.y - g.font_ascent), egui::vec2(g.advance_width, g.font_height))
            } else {
                egui::Rect::from_min_size(pos + row.pos.to_vec2() + egui::vec2(g.pos.x, 0.0), egui::vec2(g.advance_width, row.size.y))
            };
            current = match (current, hit) {
                (Some((a, r)), Some(h)) if a == h && (!mixed || (rect.min.x <= r.max.x + 1.0 && rect.max.x >= r.min.x - 1.0)) => Some((a, r.union(rect))),
                (prev, hit) => {
                    if let Some(p) = prev {
                        out.push(p);
                    }
                    hit.map(|h| (h, rect))
                }
            };
            c += 1;
        }
        if let Some(p) = current {
            out.push(p);
        }
        if row.ends_with_newline {
            c += 1;
        }
    }
    out
}

/// Couleur du texte d'une mention à l'avancement `k` du fondu de survol : 0 ou 1, bascule à mi-fondu.
fn ink_step(k: f32) -> f32 {
    if k >= 0.5 { 1.0 } else { 0.0 }
}

/// Peint les fonds arrondis des passages `marks`, un rectangle par morceau de ligne, et fait
/// avancer le fondu de survol de ceux qui en ont un (mention cliquable : 50 ms ; divulgâcheur : 200 ms).
fn paint_marks(ui: &egui::Ui, t: &Tokens, pos: egui::Pos2, galley: &egui::Galley, marks: &[Mark]) {
    let ranges: Vec<Range<usize>> = marks.iter().map(|m| m.chars.clone()).collect();
    let rects = spans_rects(galley, pos, &ranges, true);
    for (k, mark) in marks.iter().enumerate() {
        let mine = || rects.iter().filter(move |(i, _)| *i == k).map(|(_, r)| *r);
        let (hoverable, secs) = match mark.ink {
            Ink::Mention { hover, .. } => (hover, crate::theme::MENTION_FADE),
            Ink::Spoiler => (true, crate::theme::SPOILER_FADE),
            Ink::Plain(_) => (false, 0.0),
        };
        let mut fade = 0.0;
        if let (true, Some(id)) = (hoverable, mark.id) {
            let hot = mine().any(|r| ui.rect_contains_pointer(r));
            fade = super::motion::toward(ui.ctx(), id, hot, secs);
            if matches!(mark.ink, Ink::Mention { .. }) {
                // Le texte de la mention suit à l'image d'après : sa couleur vient de ce fondu.
                let before = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
                if (before - fade).abs() > 1e-3 {
                    ui.ctx().data_mut(|d| {
                        if fade > 0.0 {
                            d.insert_temp(id, fade);
                        } else {
                            d.remove::<f32>(id);
                        }
                    });
                    ui.ctx().request_repaint();
                }
            }
        }
        let pill = match &mark.ink {
            Ink::Plain(p) => Some(*p),
            Ink::Mention { fill, .. } => t.mention_pill(*fill, fade),
            Ink::Spoiler => t.spoiler_pill(false, fade),
        };
        let Some(pill) = pill else { continue };
        for r in mine() {
            let r = egui::Rect::from_min_max(egui::pos2((r.left() - pill.pad).round(), r.top().round()), egui::pos2((r.right() + pill.pad).round(), r.bottom().round()));
            ui.painter().rect(r, egui::CornerRadius::same(pill.radius), pill.fill, pill.stroke, egui::StrokeKind::Inside);
        }
    }
}

/// Peint l'heure (alignée à droite dans sa boîte) et le nom du début de ligne suspendu, centrés sur
/// la première ligne du texte, dans la marge à gauche de `pos` ; le nom devient une zone cliquable.
fn paint_hang(ui: &egui::Ui, pos: egui::Pos2, galley: &egui::Galley, h: &Hanging, zones: &mut Zones) {
    let (top, height) = galley.rows.first().map_or((0.0, h.name.size().y), |r| (r.pos.y, r.size.y));
    let origin = pos.x - h.off;
    let centered = |g: &egui::Galley| pos.y + top + ((height - g.size().y) / 2.0).max(0.0);
    let stamp_at = egui::pos2((origin + h.box_w - h.stamp.size().x).round(), centered(&h.stamp).round());
    let name_at = egui::pos2((origin + h.box_w.max(h.stamp.size().x) + h.gap).round(), centered(&h.name).round());
    if ui.is_rect_visible(egui::Rect::from_min_size(egui::pos2(origin, pos.y), egui::vec2(h.off, height))) {
        ui.painter().galley(stamp_at, h.stamp.clone(), Color32::PLACEHOLDER);
        ui.painter().galley(name_at, h.name.clone(), Color32::PLACEHOLDER);
    }
    if let Some(hot) = &h.hot {
        zones.push((egui::Rect::from_min_size(name_at, h.name.size()), hot.clone()));
    }
}

impl Line {
    fn append(&mut self, text: &str, format: egui::TextFormat, hot: Option<Hot>) {
        self.append_marked(text, format, hot, None);
    }

    /// Comme `append`, avec un fond arrondi (`mark`) : la marge de ce fond est réservée dans la ligne.
    fn append_marked(&mut self, text: &str, format: egui::TextFormat, hot: Option<Hot>, mark: Option<(Ink, Option<Id>)>) {
        if text.is_empty() {
            return;
        }
        let start = self.chars;
        let mut format = format;
        let count = text.chars().count();
        for (stroke, strike) in [(std::mem::take(&mut format.underline), false), (std::mem::take(&mut format.strikethrough), true)] {
            if stroke != egui::Stroke::NONE {
                self.rules.push(Rule { chars: start..start + count, strike, color: stroke.color, family: format.font_id.family.clone(), size: format.font_id.size });
            }
        }
        let pad = mark.as_ref().map_or(0.0, |(ink, _)| ink.pad());
        let lead = std::mem::take(&mut self.pending) + pad;
        self.job.append(text, lead, format);
        self.chars += text.chars().count();
        if let Some((ink, id)) = mark {
            self.pending = ink.pad();
            self.marks.push(Mark { chars: start..self.chars, ink, id });
        }
        if let Some(h) = hot {
            match self.hot.last_mut() {
                Some((r, last)) if *last == h && r.end == start => r.end = self.chars,
                _ => self.hot.push((start..self.chars, h)),
            }
        }
    }

    /// Mise en page sur la largeur disponible, texte sélectionnable ; les
    /// rectangles des passages cliquables sont ajoutés à `zones`.
    fn show(self, ui: &mut egui::Ui, t: &Tokens, zones: &mut Zones) -> std::sync::Arc<egui::Galley> {
        let (pos, galley, resp) = wrapped_label(ui, self.job, self.fit);
        // Fonds arrondis sous le texte et les emojis (le texte est peint en dernier, par la sélection).
        if !self.marks.is_empty() && ui.is_rect_visible(resp.rect) {
            paint_marks(ui, t, pos, &galley, &self.marks);
        }
        super::emoji::paint_spots(ui, pos, &galley, &self.spots);
        if !self.icons.is_empty() && ui.is_rect_visible(resp.rect) {
            let ranges: Vec<Range<usize>> = self.icons.iter().map(|(r, ..)| r.clone()).collect();
            for (k, slot) in spans_rects(&galley, pos, &ranges, false) {
                let (_, icon, ink) = &self.icons[k];
                let side = Tokens::icon_side(t.typography.body).min(slot.width().max(slot.height()));
                crate::theme::icons::paint(*icon, ui.painter(), egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(side)), *ink);
            }
        }
        if let Some(h) = &self.hang {
            paint_hang(ui, pos, &galley, h, zones);
        }
        if !self.hot.is_empty() {
            let ranges: Vec<Range<usize>> = self.hot.iter().map(|(r, _)| r.clone()).collect();
            zones.extend(spans_rects(&galley, pos, &ranges, false).into_iter().map(|(k, r)| (r, self.hot[k].1.clone())));
        }
        egui::text_selection::LabelSelectionState::label_text_selection(ui, &resp, pos, galley.clone(), t.colors.text, egui::Stroke::NONE);
        // Les traits après le texte : epaint peint le fond d'une section sur toute la boîte du glyphe,
        // donc par-dessus un trait posé avant (code en ligne, mot trouvé, mention).
        if !self.rules.is_empty() && ui.is_rect_visible(resp.rect) {
            paint_rules(ui, pos, &galley, &self.rules);
        }
        galley
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::markdown::{parse, Resolve, TimeStyle};

    struct Fake;
    impl Resolve for Fake {
        fn user(&self, _: u64) -> String {
            "Alice".into()
        }
        fn role(&self, _: u64) -> (String, u32) {
            ("Modo".into(), 0x3498db)
        }
        fn channel(&self, _: u64) -> String {
            "général".into()
        }
        fn time(&self, secs: i64, _: TimeStyle) -> Option<String> {
            Some(secs.to_string())
        }
    }

    /// Deux passes d'egui sans fenêtre, sur `width` points de large ; renvoie
    /// les formes peintes à la seconde.
    pub(crate) fn pass(width: f32, events: Vec<egui::Event>, mut f: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
                events: events.clone(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, &mut f);
            out.textures_delta.clear();
            shapes = std::mem::take(&mut out.shapes);
        }
        shapes
    }

    /// Rangées (position, texte) de toutes les mises en page peintes.
    fn rows(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Pos2, String)> {
        let mut out = Vec::new();
        for s in shapes {
            if let egui::Shape::Text(text) = &s.shape {
                for r in &text.galley.rows {
                    out.push((text.pos + r.pos.to_vec2(), r.glyphs.iter().map(|g| g.chr).collect()));
                }
            }
        }
        out
    }

    fn render(width: f32, src: &str, lead: &[(String, Color32)], zones: &mut Zones) -> Vec<egui::epaint::ClippedShape> {
        let t = Tokens::default();
        let d = parse(src, &Fake);
        pass(width, Vec::new(), |ui| {
            zones.clear();
            doc_ui(ui, &t, Lang::Fr, 1, &d, lead, false, zones);
        })
    }

    /// Paragraphe renvoyé à la ligne avec un lien : interligne identique entre
    /// toutes les lignes, aucune ligne ne commence par une espace, et le lien
    /// est cliquable.
    #[test]
    fn wrapped_text_has_even_lines_and_no_leading_space() {
        let text = format!("{}https://exemple.invalid/une/adresse/assez/longue {}", "mot ".repeat(30), "suite ".repeat(20));
        let mut zones = Zones::new();
        let shapes = render(300.0, &text, &[], &mut zones);
        let rows = rows(&shapes);
        assert!(rows.len() >= 4, "{rows:?}");
        let gaps: Vec<f32> = rows.windows(2).map(|w| w[1].0.y - w[0].0.y).collect();
        assert!(gaps.iter().all(|g| (g - gaps[0]).abs() < 0.01), "interlignes {gaps:?}");
        assert!(rows.iter().all(|(p, s)| p.x == rows[0].0.x && !s.starts_with(' ')), "{rows:?}");
        assert!(!zones.is_empty());
        assert!(
            zones.iter().all(|(r, h)| *h == Hot::Link("https://exemple.invalid/une/adresse/assez/longue".into()) && r.width() > 0.0),
            "{zones:?}"
        );
    }

    /// Survol d'une mention : la couleur du texte n'a que deux états, donc la première fois au plus
    /// deux mises en page nouvelles dans le cache, et aucune aux survols suivants.
    #[test]
    fn mention_hover_reuses_its_two_layouts() {
        assert_eq!([0.0, 0.2, 0.49, 0.5, 0.8, 1.0].map(ink_step), [0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        let t = crate::theme::Preset::Sombre.tokens();
        let d = parse("<@1> salut", &Fake);
        let ctx = egui::Context::default();
        t.apply(&ctx);
        crate::ui::motion::set(&ctx, crate::ui::motion::Motion::default().with_level(crate::ui::motion::Level::Full));
        let mut time = 0.0;
        let mut frame = |pointer: Option<egui::Pos2>| {
            time += 0.01;
            let events = vec![pointer.map_or(egui::Event::PointerGone, egui::Event::PointerMoved)];
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), time: Some(time), events, ..Default::default() };
            let mut zones = Zones::new();
            let mut out = ctx.run_ui(input, |ui| {
                zones.clear();
                doc_ui(ui, &t, Lang::Fr, 9, &d, &[], false, &mut zones);
            });
            out.textures_delta.clear();
            zones
        };
        for _ in 0..3 {
            frame(None);
        }
        let zones = frame(None);
        assert!(zones.iter().any(|(_, h)| matches!(h, Hot::User { .. })), "{zones:?}");
        let at = zones[0].0.center();
        let cycle = |frame: &mut dyn FnMut(Option<egui::Pos2>) -> Zones| {
            for _ in 0..12 {
                frame(Some(at));
            }
            for _ in 0..12 {
                frame(None);
            }
        };
        let before = crate::ui::text_cache::stats(&ctx).0;
        cycle(&mut frame);
        let first = crate::ui::text_cache::stats(&ctx).0;
        cycle(&mut frame);
        let second = crate::ui::text_cache::stats(&ctx).0;
        assert!(first <= before + 2, "premier survol : {before} -> {first}");
        assert_eq!(second, first, "survols suivants : aucune mise en page nouvelle");
    }

    /// Mention d'utilisateur et auteur en début de ligne : zones cliquables
    /// (carte de profil) ; une mention de rôle ne l'est pas.
    #[test]
    fn user_mentions_and_lead_author_are_clickable() {
        let t = Tokens::default();
        let d = parse("salut <@5> et <@&6>", &Fake);
        let mut zones = Zones::new();
        let lead: Vec<Lead> = vec![("Bob : ".into(), t.colors.text, Some(Hot::User { id: 7, name: "Bob".into() }))];
        pass(400.0, Vec::new(), |ui| {
            zones.clear();
            doc_ui_lead(ui, &t, Lang::Fr, 1, &d, &lead, false, &mut zones);
        });
        let hots: Vec<&Hot> = zones.iter().map(|(_, h)| h).collect();
        assert_eq!(hots, vec![&Hot::User { id: 7, name: "Bob".into() }, &Hot::User { id: 5, name: "Alice".into() }, &Hot::Role { id: 6, name: "@Modo".into() }]);
    }

    /// Mode compact : les lignes renvoyées repartent toutes du même bord,
    /// quelle que soit la largeur de l'heure.
    #[test]
    fn compact_continuation_lines_share_one_indent() {
        let t = Tokens::default();
        let mut starts = Vec::new();
        for clock in ["11:11", "00:00", "23:58"] {
            let lead = vec![(clock.to_string(), t.colors.faint), (" Auteur : ".to_string(), t.colors.text)];
            let shapes = render(260.0, &"mot **gras** ".repeat(20), &lead, &mut Zones::new());
            let rows = rows(&shapes);
            assert!(rows.len() > 2, "{rows:?}");
            assert!(rows[0].1.starts_with(clock));
            starts.extend(rows.iter().skip(1).map(|(p, _)| p.x));
        }
        assert!(starts.iter().all(|x| *x == starts[0]), "{starts:?}");
    }

    /// Un emoji du fil est une zone cliquable (sa carte), standard ou personnalisé ; sous un spoiler
    /// fermé, la zone est celle du spoiler.
    #[test]
    fn emojis_are_clickable_zones() {
        let mut zones = Zones::new();
        render(400.0, "a \u{1F525} b <:chat:42> ||<:cache:43>||", &[], &mut zones);
        let emojis: Vec<&Hot> = zones.iter().map(|(_, h)| h).filter(|h| matches!(h, Hot::Emoji { .. })).collect();
        assert_eq!(emojis.len(), 2, "{zones:?}");
        assert!(matches!(emojis[0], Hot::Emoji { id: None, unicode: Some(_), .. }));
        assert!(matches!(emojis[1], Hot::Emoji { id: Some(42), name, .. } if name == "chat"));
        assert!(zones.iter().any(|(_, h)| matches!(h, Hot::Spoiler(_))));
    }

    /// Souligné et barré : egui ne les trace plus (au bas et au centre de la boîte de ligne) ; Ferrocord
    /// peint une bande fine à la hauteur donnée par la police, sous la ligne de base pour le souligné,
    /// au-dessus pour le barré, et rien sur un passage sans trait.
    #[test]
    fn underline_and_strike_follow_the_baseline() {
        let t = Tokens::default();
        let d = parse("a __bas__ ~~fin~~ z", &Fake);
        let mut zones = Zones::new();
        let shapes = pass(400.0, Vec::new(), |ui| {
            zones.clear();
            doc_ui(ui, &t, Lang::Fr, 5, &d, &[], false, &mut zones);
        });
        let mut base = None;
        let mut bands = Vec::new();
        for s in &shapes {
            match &s.shape {
                egui::Shape::Text(x) => {
                    assert!(x.galley.job.sections.iter().all(|s| s.format.underline == egui::Stroke::NONE && s.format.strikethrough == egui::Stroke::NONE), "egui ne doit rien tracer");
                    if let Some(r) = x.galley.rows.first() {
                        base = Some(x.pos.y + r.pos.y + r.glyphs[0].pos.y);
                    }
                }
                egui::Shape::Rect(r) if r.rect.height() < 3.0 && r.rect.width() > 4.0 && r.fill != Color32::TRANSPARENT => bands.push(r.rect),
                _ => {}
            }
        }
        let base = base.expect("une rangée");
        assert_eq!(bands.len(), 2, "{bands:?}");
        let (under, strike) = (bands.iter().find(|r| r.top() >= base).expect("souligné sous la ligne de base"), bands.iter().find(|r| r.bottom() <= base).expect("barré au-dessus"));
        // Le souligné est proche de la ligne de base (pas au bas de la boîte de ligne, ≈ 0,25 corps plus bas).
        assert!(under.top() - base < 3.0 && under.top() - base >= 0.0, "{under:?} base {base}");
        assert!(base - strike.top() > 2.0 && strike.bottom() <= base, "{strike:?} base {base}");
        assert!(under.width() > 10.0 && strike.width() > 10.0);
        // Dans un préréglage non calqué, le code en ligne a un fond de section : epaint le peint sur toute
        // la boîte du glyphe, donc la bande doit venir après le texte pour rester visible.
        let old = crate::theme::Preset::Rouille.tokens();
        let d = parse("~~`code`~~ et __`bas`__", &Fake);
        let shapes = pass(400.0, Vec::new(), |ui| {
            zones.clear();
            doc_ui(ui, &old, Lang::Fr, 5, &d, &[], false, &mut zones);
        });
        let text_at = shapes.iter().rposition(|s| matches!(&s.shape, egui::Shape::Text(x) if x.galley.job.sections.iter().any(|s| s.format.background != Color32::TRANSPARENT))).expect("texte avec fond de section");
        let bands: Vec<usize> = shapes.iter().enumerate().filter(|(_, s)| matches!(&s.shape, egui::Shape::Rect(r) if r.rect.height() < 3.0 && r.rect.width() > 4.0 && r.fill != Color32::TRANSPARENT)).map(|(i, _)| i).collect();
        assert_eq!(bands.len(), 2, "{bands:?}");
        assert!(bands.iter().all(|&i| i > text_at), "bandes {bands:?} après le texte {text_at}");
    }

    /// « Afficher le contenu masqué » ouvert : le spoiler se lit d'emblée, sans zone de clic.
    #[test]
    fn spoiler_is_shown_without_a_click_when_the_setting_opens_it() {
        let t = Tokens::default();
        let d = parse("avant ||secret|| après", &Fake);
        let ctx = egui::Context::default();
        let zones_of = |ctx: &egui::Context| {
            let mut zones = Zones::new();
            for _ in 0..2 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    zones.clear();
                    doc_ui(ui, &t, Lang::Fr, 9, &d, &[], false, &mut zones);
                });
                out.textures_delta.clear();
            }
            zones.len()
        };
        assert_eq!(zones_of(&ctx), 1, "au clic : une zone à cliquer");
        crate::ui::settings::local::set_spoilers_open(&ctx, true);
        assert_eq!(zones_of(&ctx), 0, "ouvert d'emblée : plus rien à cliquer");
        crate::ui::settings::local::set_spoilers_open(&ctx, false);
        assert_eq!(zones_of(&ctx), 1);
    }

    /// Spoiler masqué : texte invisible sous un aplat arrondi de la couleur du jeton, cliquable ;
    /// révélé, le texte reparaît à la même place et un fond léger reste (préréglage calqué).
    #[test]
    fn spoiler_hidden_then_revealed() {
        let t = Tokens::default();
        let d = parse("avant ||secret|| après", &Fake);
        let ctx = egui::Context::default();
        let frame = |events: Vec<egui::Event>| {
            let mut zones = Zones::new();
            let mut sections = Vec::new();
            let mut fills = Vec::new();
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))),
                    events: events.clone(),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    zones.clear();
                    doc_ui(ui, &t, Lang::Fr, 9, &d, &[], false, &mut zones);
                    zones_ui(ui, &t, 9, crate::ui::profile::Seen::Here, zones.clone());
                });
                out.textures_delta.clear();
                sections = out
                    .shapes
                    .iter()
                    .filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x.galley.job.sections.iter().map(|s| (s.format.color, s.format.background)).collect::<Vec<_>>()) } else { None })
                    .flatten()
                    .collect();
                fills = out.shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some((r.fill, r.corner_radius)) } else { None }).collect();
            }
            (zones, sections, fills)
        };
        let (zones, sections, fills) = frame(Vec::new());
        assert_eq!(zones.len(), 1, "{zones:?}");
        assert_eq!(zones[0].1, Hot::Spoiler(0));
        assert!(sections.contains(&(Color32::TRANSPARENT, Color32::TRANSPARENT)), "{sections:?}");
        assert!(fills.contains(&(t.markdown.spoiler, egui::CornerRadius::same(4))), "{fills:?}");
        let at = zones[0].0.center();
        let click = vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
            egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() },
        ];
        frame(click);
        let (zones, sections, fills) = frame(Vec::new());
        assert!(zones.is_empty(), "{zones:?}");
        assert!(!sections.iter().any(|(c, _)| *c == Color32::TRANSPARENT), "{sections:?}");
        assert!(!fills.iter().any(|(c, _)| *c == t.markdown.spoiler), "{fills:?}");
        assert!(fills.contains(&(t.colors.hover, egui::CornerRadius::same(4))), "fond léger une fois révélé : {fills:?}");
        // Un préréglage non calqué garde l'aplat de texte et de fond de la même couleur.
        let old = crate::theme::Preset::Rouille.tokens();
        let mut zones = Zones::new();
        let shapes = pass(400.0, Vec::new(), |ui| {
            zones.clear();
            doc_ui(ui, &old, Lang::Fr, 10, &d, &[], false, &mut zones);
        });
        let sections: Vec<(Color32, Color32)> = shapes
            .iter()
            .filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x.galley.job.sections.iter().map(|s| (s.format.color, s.format.background)).collect::<Vec<_>>()) } else { None })
            .flatten()
            .collect();
        assert!(sections.contains(&(old.markdown.spoiler, old.markdown.spoiler)), "{sections:?}");
    }

    /// Comme `pass`, avec les styles d'egui posés d'après `t` (corps, petit corps, interligne du thème).
    fn themed(t: &Tokens, width: f32, mut f: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        t.apply(&ctx);
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))), ..Default::default() };
            let mut out = ctx.run_ui(input, &mut f);
            out.textures_delta.clear();
            shapes = std::mem::take(&mut out.shapes);
        }
        shapes
    }

    /// Sections de texte peintes : le texte et le format de chacune.
    fn sections(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::TextFormat)> {
        shapes
            .iter()
            .filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x) } else { None })
            .flat_map(|x| x.galley.job.sections.iter().map(|s| (x.galley.job.text[s.byte_range.start.0..s.byte_range.end.0].to_string(), s.format.clone())))
            .collect()
    }

    /// Rectangles peints : (rectangle, fond, rayon, contour).
    fn rects(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, Color32, egui::CornerRadius, egui::Stroke)> {
        shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some((r.rect, r.fill, r.corner_radius, r.stroke)) } else { None }).collect()
    }

    /// Code en ligne : 85 % du corps, fond arrondi de 4 à contour de 1 peint sous le passage ;
    /// un passage coupé en deux lignes a deux rectangles ; les autres préréglages gardent l'aplat.
    #[test]
    fn inline_code_is_a_rounded_pill_at_85_percent() {
        let t = Tokens::default();
        let d = parse("du `code` ici", &Fake);
        let shapes = themed(&t, 500.0, |ui| doc_ui(ui, &t, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let code = sections(&shapes).into_iter().find(|(s, _)| s == "code").map(|(_, f)| f);
        let code = code.unwrap_or_else(|| panic!("passage de code"));
        assert_eq!((code.font_id.size, code.font_id.family, code.background), (14.0, FontFamily::Monospace, Color32::TRANSPARENT));
        let pills: Vec<_> = rects(&shapes).into_iter().filter(|r| r.1 == t.markdown.code_bg).collect();
        assert_eq!(pills.len(), 1, "{pills:?}");
        assert_eq!((pills[0].2, pills[0].3.width), (egui::CornerRadius::same(4), 1.0));
        // Passage sur deux lignes : un rectangle par morceau.
        let long = format!("`{}`", "mot ".repeat(40));
        let d = parse(&long, &Fake);
        let shapes = themed(&t, 240.0, |ui| doc_ui(ui, &t, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let pieces = rects(&shapes).into_iter().filter(|r| r.1 == t.markdown.code_bg).count();
        assert!(pieces >= 2, "{pieces}");
        // Autre préréglage : fond de la police, taille du texte.
        let old = crate::theme::Preset::Rouille.tokens();
        let d = parse("du `code` ici", &Fake);
        let shapes = themed(&old, 500.0, |ui| doc_ui(ui, &old, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let code = sections(&shapes).into_iter().find(|(s, _)| s == "code").map(|(_, f)| f);
        let code = code.unwrap_or_else(|| panic!("passage de code"));
        assert_eq!((code.font_id.size, code.background), (old.typography.body, old.markdown.code_bg));
        assert!(!rects(&shapes).iter().any(|r| r.1 == old.markdown.code_bg));
    }

    /// Mention : pastille arrondie de 3, graisse 500 ; au survol, fond d'accent et texte `on_accent`.
    #[test]
    fn mention_is_a_pill_that_turns_accent_under_the_pointer() {
        let t = Tokens::default();
        let d = parse("salut <@5> et @everyone", &Fake);
        let run = |pointer: Option<egui::Pos2>| {
            let ctx = egui::Context::default();
            let mut last = Vec::new();
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0))),
                    events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| doc_ui(ui, &t, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
                out.textures_delta.clear();
                last = out.shapes;
            }
            last
        };
        let rest = run(None);
        let pills: Vec<_> = rects(&rest).into_iter().filter(|r| r.1 == t.markdown.mention_bg).collect();
        assert_eq!(pills.len(), 2, "{pills:?}");
        assert!(pills.iter().all(|p| p.2 == egui::CornerRadius::same(3)));
        let mention = sections(&rest).into_iter().find(|(s, _)| s.contains("Alice")).map(|(_, f)| f);
        let mention = mention.unwrap_or_else(|| panic!("mention"));
        assert_eq!((mention.font_id.family, mention.color), (crate::ui::fonts::medium(), t.markdown.mention_text));
        // Le pointeur sur la mention d'utilisateur : accent plein, texte `on_accent`.
        let at = pills[0].0.center();
        let hot = run(Some(at));
        assert!(rects(&hot).iter().any(|r| r.1 == t.colors.accent), "{:?}", rects(&hot));
        let mention = sections(&hot).into_iter().find(|(s, _)| s.contains("Alice")).map(|(_, f)| f);
        assert_eq!(mention.map(|f| f.color), Some(t.colors.on_accent));
        // @everyone n'est pas cliquable : il ne change pas.
        let all = pills[1].0.center();
        assert!(!rects(&run(Some(all))).iter().any(|r| r.1 == t.colors.accent));
    }

    /// Bloc de code : 14 sur 18, marge de 7, au plus 90 % de la largeur ; les autres préréglages gardent la pleine largeur.
    #[test]
    fn code_block_is_14_on_18_and_90_percent_wide() {
        let t = Tokens::default();
        let shapes = render(400.0, "```rust\nfn main() {}\n```", &[], &mut Zones::new());
        let code = sections(&shapes).into_iter().find(|(s, _)| s.contains("fn")).map(|(_, f)| f);
        let code = code.unwrap_or_else(|| panic!("code"));
        assert_eq!((code.font_id.size, code.line_height), (14.0, Some(18.0)));
        let boxes: Vec<_> = rects(&shapes).into_iter().filter(|r| r.1 == t.markdown.code_bg).collect();
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        let width = boxes[0].0.width();
        assert!((350.0..=360.5).contains(&width), "{width}");
        assert_eq!(boxes[0].2, egui::CornerRadius::same(4));
        let old = crate::theme::Preset::Rouille.tokens();
        let d = parse("```rust\nfn main() {}\n```", &Fake);
        let shapes = pass(400.0, Vec::new(), |ui| doc_ui(ui, &old, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let boxes: Vec<_> = rects(&shapes).into_iter().filter(|r| r.1 == old.markdown.code_bg).collect();
        assert!(boxes.first().is_some_and(|b| b.0.width() > 390.0), "{boxes:?}");
    }

    /// Titres : 16 avant et 8 après, interligne 1,375 ; listes à 16 par niveau avec « ◦ » au deuxième ;
    /// citation en `muted` ; « (modifié) » en 10.
    #[test]
    fn headings_lists_quotes_and_edited_follow_the_client() {
        let t = Tokens::default();
        let d = parse("texte\n# Titre\nsuite\n> cité\n- un\n  - deux", &Fake);
        let shapes = themed(&t, 500.0, |ui| doc_ui(ui, &t, Lang::Fr, 1, &d, &[], true, &mut Zones::new()));
        let lines = rows(&shapes);
        let y = |w: &str| lines.iter().find(|(_, s)| s.contains(w)).map(|(p, _)| p.y).unwrap_or(f32::NAN);
        let line = 22.0;
        let title = (t.markdown.h1 * 1.375).round();
        assert!((y("Titre") - (y("texte") + line) - 16.0).abs() < 0.6, "avant : {}", y("Titre") - y("texte") - line);
        assert!((y("suite") - (y("Titre") + title) - 8.0).abs() < 0.6, "après : {}", y("suite") - y("Titre") - title);
        let x = |w: &str| lines.iter().find(|(_, s)| s.contains(w)).map(|(p, _)| p.x).unwrap_or(f32::NAN);
        assert!(((x("deux") - x("un")) - 16.0).abs() < 0.6, "{}", x("deux") - x("un"));
        let all = sections(&shapes);
        let color = |w: &str| all.iter().find(|(s, _)| s.contains(w)).map(|(_, f)| f.color);
        assert_eq!(color("cité"), Some(t.colors.muted));
        assert!(lines.iter().any(|(_, s)| s.contains('◦')) && lines.iter().any(|(_, s)| s.contains('•')), "{lines:?}");
        let edited = all.iter().find(|(s, _)| s.contains(tx::EDITED.get(Lang::Fr))).map(|(_, f)| f.font_id.size);
        assert_eq!(edited, Some(10.0));
        // Titre en premier : 8 avant seulement.
        let d = parse("# Titre\nsuite", &Fake);
        let shapes = themed(&t, 500.0, |ui| doc_ui(ui, &t, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        assert!((rows(&shapes)[0].0.y - 8.0).abs() < 0.6, "{:?}", rows(&shapes)[0]);
        // Autres préréglages : l'écart ordinaire.
        let old = crate::theme::Preset::Rouille.tokens();
        let d = parse("texte\n# Titre\nsuite", &Fake);
        let shapes = themed(&old, 500.0, |ui| doc_ui(ui, &old, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let lines = rows(&shapes);
        let (a, b) = (lines[0].0.y, lines[1].0.y);
        assert!(b - a < 30.0, "{}", b - a);
    }

    /// Blocs : code à chasse fixe sur son fond, citation avec sa barre,
    /// titre plus grand, liste en retrait ; la hauteur ne dépend pas de
    /// l'état des spoilers.
    #[test]
    fn blocks_use_theme_fonts_and_colors() {
        let t = Tokens::default();
        let src = "# Titre\n> cité\n- un\n  - deux\n```rust\nfn main() {}\n```\n-# petit";
        let shapes = render(500.0, src, &[], &mut Zones::new());
        let fills: Vec<Color32> = shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some(r.fill) } else { None }).collect();
        assert!(fills.contains(&t.markdown.code_bg), "{fills:?}");
        assert!(fills.contains(&t.markdown.quote_bar), "{fills:?}");
        let fonts: Vec<(String, FontId)> = shapes
            .iter()
            .filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x) } else { None })
            .flat_map(|x| x.galley.job.sections.iter().map(|s| (x.galley.job.text[s.byte_range.start.0..s.byte_range.end.0].to_string(), s.format.font_id.clone())))
            .collect();
        let font = |w: &str| fonts.iter().find(|(s, _)| s.contains(w)).map(|(_, f)| f.clone());
        assert_eq!(font("Titre").map(|f| f.size), Some(t.markdown.h1));
        assert_eq!(font("fn").map(|f| f.family), Some(FontFamily::Monospace));
        // Préréglage calqué : sous-texte en 14, comme dans le client (le petit corps ailleurs : essai dédié).
        assert_eq!(font("petit").map(|f| f.size), t.subtext_text().map(|(s, _)| s));
        let rows = rows(&shapes);
        let x = |w: &str| rows.iter().find(|(_, s)| s.contains(w)).map(|(p, _)| p.x).unwrap_or(f32::NAN);
        assert!(x("deux") > x("un") && x("un") > x("Titre") && x("cité") > x("Titre"), "{rows:?}");
        // Même hauteur, spoiler masqué ou non (les hauteurs mesurées restent justes).
        let height = |src: &str| {
            let d = parse(src, &Fake);
            let mut h = 0.0;
            pass(400.0, Vec::new(), |ui| {
                let r = ui.scope(|ui| doc_ui(ui, &t, Lang::Fr, 3, &d, &[], true, &mut Zones::new())).response.rect;
                h = r.height();
            });
            h
        };
        assert_eq!(height("a ||b|| c\n||```x```||"), height("a b c\n```x```"));
    }

    /// Sous-texte `-#` : 14 sur 19 dans les calqués (Onyx compris), le petit corps ailleurs ; une
    /// citation est bornée à 90 % de la largeur et la barre suit sa hauteur ; la mesure est celle du dessin.
    #[test]
    fn subtext_and_quote_follow_the_client() {
        use crate::theme::Preset;
        let onyx = Preset::Onyx.tokens();
        let d = parse("-# petit\n> cité", &Fake);
        let shapes = themed(&onyx, 500.0, |ui| doc_ui(ui, &onyx, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let small = sections(&shapes).into_iter().find(|(s, _)| s.contains("petit")).map(|(_, f)| f).unwrap_or_else(|| panic!("sous-texte"));
        assert_eq!((small.font_id.size, small.line_height), (14.0, Some(19.0)));
        // Citation : barre peinte, à 90 % de 500 au plus (barre et retrait compris).
        let bar = rects(&shapes).into_iter().find(|r| r.1 == onyx.markdown.quote_bar).unwrap_or_else(|| panic!("barre"));
        let cited: Vec<_> = shapes.iter().filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x) } else { None }).filter(|x| x.galley.job.text.contains("cité")).collect();
        assert!(cited[0].pos.x + cited[0].galley.size().x <= 450.5, "citation bornée à 90 %");
        assert!(bar.0.height() > 10.0);
        // Citation longue : elle renvoie à la ligne avant 90 %.
        let long = format!("> {}", "mot ".repeat(80));
        let d = parse(&long, &Fake);
        let shapes = themed(&onyx, 500.0, |ui| doc_ui(ui, &onyx, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let wide = shapes.iter().filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x.pos.x + x.galley.size().x) } else { None }).fold(0.0_f32, f32::max);
        assert!(wide <= 450.5, "{wide}");
        // Hors calque : le petit corps et la pleine largeur d'avant.
        let old = Preset::Rouille.tokens();
        let d = parse("-# petit", &Fake);
        let shapes = themed(&old, 500.0, |ui| doc_ui(ui, &old, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let small = sections(&shapes).into_iter().find(|(s, _)| s.contains("petit")).map(|(_, f)| f).unwrap_or_else(|| panic!("sous-texte"));
        assert_eq!(small.font_id.size, old.typography.small);
        let d = parse(&long, &Fake);
        let shapes = themed(&old, 500.0, |ui| doc_ui(ui, &old, Lang::Fr, 1, &d, &[], false, &mut Zones::new()));
        let wide = shapes.iter().filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x.pos.x + x.galley.size().x) } else { None }).fold(0.0_f32, f32::max);
        assert!(wide > 451.0, "{wide}");
    }

    /// Lot L104 : rectangles des passages d'une ligne qui mêle hébreu et latin.
    #[test]
    fn spans_rects_follow_the_visual_order_of_mixed_lines() {
        let ctx = egui::Context::default();
        super::super::fonts::install_quiet(&ctx);
        let galley_of = |text: &str| {
            let mut out = None;
            let mut f = ctx.run_ui(egui::RawInput::default(), |ui| {
                let mut job = LayoutJob::simple(text.into(), FontId::proportional(14.0), Color32::WHITE, 400.0);
                job.wrap.max_width = 400.0;
                out = Some(super::super::bidi::layout(ui, job));
            });
            f.textures_delta.clear();
            out.expect("mise en page")
        };
        // Un mot latin au milieu d'une phrase hébraïque : un seul rectangle, de la largeur du mot.
        let g = galley_of("אבג abc דהו");
        let rects = spans_rects(&g, egui::Pos2::ZERO, std::slice::from_ref(&(4..7)), false);
        assert_eq!(rects.len(), 1, "{rects:?}");
        let glyphs = &g.rows[0].glyphs[4..7];
        let (a, b) = (glyphs.iter().map(|g| g.pos.x).fold(f32::INFINITY, f32::min), glyphs.iter().map(|g| g.pos.x + g.advance_width).fold(f32::NEG_INFINITY, f32::max));
        assert!((rects[0].1.min.x - a).abs() < 0.01 && (rects[0].1.max.x - b).abs() < 0.01, "{rects:?} / {a}..{b}");
        // Un passage qui traverse un saut visuel (la fin d'un mot hébreu et le latin qui suit) : deux rectangles.
        let g = galley_of("hello שלום world");
        let rects = spans_rects(&g, egui::Pos2::ZERO, std::slice::from_ref(&(7..14)), false);
        assert_eq!(rects.iter().filter(|(k, _)| *k == 0).count(), 2, "{rects:?}");
        // Texte latin : un rectangle, comme avant.
        let g = galley_of("hello world");
        assert_eq!(spans_rects(&g, egui::Pos2::ZERO, std::slice::from_ref(&(2..9)), false).len(), 1);
    }

    /// Le soulignement s'interrompt autour des jambages (g, y…) et reste d'un seul tenant sur des
    /// lettres sans jambage ; le barré ne s'interrompt jamais.
    #[test]
    fn underline_skips_descenders() {
        let bars_in = |text: &str, strike: bool, family: FontFamily, size: f32| -> Vec<egui::Rect> {
            let shapes = pass(400.0, Vec::new(), |ui| {
                let mut job = LayoutJob::default();
                job.append(text, 0.0, egui::TextFormat { font_id: FontId::new(size, family.clone()), ..Default::default() });
                let galley = ui.painter().layout_job(job);
                let n = text.chars().count();
                let rules = [Rule { chars: 0..n, strike, color: Color32::WHITE, family: family.clone(), size }];
                paint_rules(ui, egui::pos2(10.0, 10.0), &galley, &rules);
            });
            shapes.iter().filter_map(|s| if let egui::Shape::Rect(r) = &s.shape { Some(r.rect) } else { None }).collect()
        };
        let bars = |text: &str, strike: bool| bars_in(text, strike, FontFamily::Proportional, 14.0);
        // Lettres sans jambage : le trait n'est jamais coupé, même en petit corps et en chasse fixe
        // (la boîte du glyphe dans l'atlas déborde d'un pixel sous la ligne de base).
        for (family, size) in [(FontFamily::Monospace, 12.0), (FontFamily::Monospace, 9.0), (FontFamily::Proportional, 10.0)] {
            assert_eq!(bars_in("nouveau", false, family.clone(), size).len(), 1, "{family:?} {size}");
        }
        let plain = bars("aaaa", false);
        assert_eq!(plain.len(), 1, "sans jambage : un seul trait, {plain:?}");
        let cut = bars("aagaa", false);
        assert_eq!(cut.len(), 2, "un jambage coupe le trait en deux, {cut:?}");
        assert!(cut[1].left() - cut[0].right() > 3.0, "écart sous le g, {cut:?}");
        assert_eq!(bars("aagaa", true).len(), 1, "le barré ne s'interrompt pas");
        // Les deux tronçons gardent la même hauteur : le trait reste droit.
        assert!((cut[0].top() - cut[1].top()).abs() < 1e-3);
    }

    /// Résolveur qui nomme toute adresse de salon : pastille « #salon ».
    struct Pill;
    impl Resolve for Pill {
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
        fn chat_link(&self, _: &crate::state::chat_link::ChatLink) -> Option<String> {
            Some("#général".into())
        }
    }

    /// Clic sur une pastille de lien : un message est ouvert ici (`saut-lien`), un salon par la
    /// mention de salon ; jamais d'ouverture dans le navigateur.
    #[test]
    fn chat_link_pills_open_inside() {
        for (url, message) in [("https://discord.com/channels/1/20/300", true), ("https://discord.com/channels/1/20", false)] {
            let t = Tokens::default();
            let d = parse(url, &Pill);
            let ctx = egui::Context::default();
            let frame = |events: Vec<egui::Event>| {
                let mut zones = Zones::new();
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    zones.clear();
                    doc_ui(ui, &t, Lang::Fr, 9, &d, &[], false, &mut zones);
                    zones_ui(ui, &t, 9, crate::ui::profile::Seen::Here, zones.clone());
                });
                out.textures_delta.clear();
                (zones, out)
            };
            frame(Vec::new());
            let (zones, _) = frame(Vec::new());
            assert_eq!(zones.len(), 1, "{zones:?}");
            assert!(matches!(&zones[0].1, Hot::ChatLink { link, .. } if link == url), "{zones:?}");
            let at = zones[0].0.center();
            let (_, out) = frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
                egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() },
            ]);
            let jump = ctx.data_mut(|d| d.remove_temp::<(u64, u64)>(Id::unique("saut-lien")));
            let channel = ctx.data_mut(|d| d.remove_temp::<u64>(Id::unique("ferrocord.mention.salon")));
            assert_eq!(jump, message.then_some((20, 300)), "{url}");
            assert_eq!(channel, (!message).then_some(20), "{url}");
            assert!(!out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::OpenUrl(_))), "{url}");
        }
    }
}
