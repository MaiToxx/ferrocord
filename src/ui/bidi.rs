//! Texte bidirectionnel : arabe et hébreu mêlés au latin, dans le bon ordre (lot L104).
//!
//! egui 0.37 met chaque passage en forme avec HarfBuzz (un mot arabe ou hébreu seul s'écrit bien
//! de droite à gauche), mais n'applique pas l'algorithme bidirectionnel d'Unicode (UAX n° 9) :
//! dans une ligne qui mêle les deux sens, les passages restent rangés de gauche à droite dans
//! l'ordre où ils sont tapés. Ce module range les passages d'une ligne dans l'ordre visuel, sans
//! toucher au texte latin seul (voir [`needs_bidi`]).
//!
//! # Ce que fait egui d'un passage de droite à gauche (relevé par `probe_glyphs_rtl`)
//!
//! - HarfBuzz reçoit une section à la fois et devine **une seule direction** d'après le premier
//!   caractère fort : une section qui mêle hébreu et latin est mise en forme d'un seul sens.
//!   [`split_sections`] découpe donc le texte avant la mise en page : un mot de droite à gauche
//!   par section, chaque neutre ou chiffre arabe seul, le latin par morceaux de même niveau.
//! - Les glyphes d'un mot de droite à gauche sont rangés dans l'**ordre visuel** de HarfBuzz
//!   (dernier caractère à gauche), puis suivis de `n - g` glyphes de continuation de largeur
//!   nulle, sans pixels (`n` caractères du mot, `g` glyphes de son premier amas). Le nombre de
//!   glyphes d'une ligne n'est donc plus le nombre de ses caractères.
//! - Chaque glyphe visible a un quadrilatère de 4 sommets à partir de `first_vertex` dans le
//!   maillage de la ligne, après les fonds et avant les soulignés ; un glyphe sans pixels
//!   partage le `first_vertex` du suivant.
//!
//! # Ce que fait [`reorder`]
//!
//! Pour chaque ligne (déjà coupée par egui dans l'ordre logique, comme UAX n° 9 le demande) :
//! niveaux des règles L1 et L2 d'`unicode-bidi`, nouvelles abscisses de chaque passage, puis
//! remise en forme de la ligne : un glyphe par caractère **dans l'ordre logique** (comme le reste
//! de Ferrocord le suppose), maillage refait (fonds, glyphes, soulignés et barrés) aux nouvelles
//! places. Les x ne sont plus croissants dans ces lignes : le test de position maison
//! [`char_at`] remplace `Row::char_at`. Si la ligne n'a pas la forme décrite plus haut (mot
//! coupé par le retour à la ligne, police de secours au milieu d'un mot, texte tronqué), rien
//! n'est changé : [`layout`] remet alors en page le texte d'origine, comme avant ce lot.
//!
//! # Limites connues
//!
//! - Parenthèses et guillemets d'un passage de droite à gauche : inversés en position, mais sans
//!   symétrie de glyphe (`unicode-bidi` 0.3.18 n'a pas de table de symétrie).
//! - Lignes alignées à gauche, comme le reste du fil, y compris un paragraphe de base droite à
//!   gauche.
//! - Le surlignage d'une sélection qui traverse un saut visuel reste approché (le texte copié
//!   est exact : il vient du texte, pas des glyphes) ; les flèches de la saisie se déplacent
//!   dans l'ordre logique.
//! - Au-delà de [`MAX_BYTES`] octets ou de [`MAX_ROWS`] lignes : affichage d'avant ce lot.
//! - Mot de droite à gauche plus long que [`MAX_WORD`] caractères : coupé en plusieurs sections
//!   (la jointure arabe y est interrompue).

use eframe::emath::GuiRounding as _;
use eframe::egui::{
    self,
    epaint::{
        text::{Galley, Glyph, PlacedRow, Row, RowVisuals},
        Mesh,
    },
    text::{ByteIndex, LayoutJob, LayoutSection},
    Color32, Pos2, Rect,
};
use std::sync::Arc;
use unicode_bidi::{bidi_class, BidiClass, BidiInfo, Level};

/// Texte au-delà duquel rien n'est réordonné (octets).
pub const MAX_BYTES: usize = 16 << 10;
/// Lignes d'une mise en page au-delà desquelles rien n'est réordonné.
pub const MAX_ROWS: usize = 128;
/// Caractères d'un mot de droite à gauche gardés dans une même section.
pub const MAX_WORD: usize = 192;

/// Vrai si le texte contient un caractère qui demande l'algorithme bidirectionnel : classe R, AL
/// ou AN, ou contrôle de direction vers la droite (U+200F, U+061C, U+202B, U+202E, U+2067).
/// Un texte ASCII ne paie qu'un parcours d'octets.
pub fn needs_bidi(text: &str) -> bool {
    if text.is_ascii() {
        return false;
    }
    text.chars().any(|c| maybe_rtl(c) && matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::AN | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI))
}

/// Pré-test : le caractère est dans un bloc où se trouvent des classes de droite à gauche.
fn maybe_rtl(c: char) -> bool {
    let u = c as u32;
    (0x590..=0x8FF).contains(&u) || matches!(u, 0x200F | 0x202B | 0x202E | 0x2067) || (0xFB1D..=0xFDFF).contains(&u) || (0xFE70..=0xFEFF).contains(&u) || u >= 0x10800
}

/// Nature d'un morceau de texte coupé par [`split_sections`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Retour à la ligne : seul dans sa section.
    Newline,
    /// Mot de droite à gauche (lettres fortes R ou AL et leurs marques), de niveau impair.
    Word(u8),
    /// Un seul caractère (neutre de niveau impair, chiffre arabe, mot forcé de gauche à droite).
    Single,
    /// Texte qui se met en forme de gauche à droite, à ce niveau.
    Even(u8),
}

/// Caractères d'une séquence d'emoji que rien ne sépare de ce qui précède : joint, sélecteurs de
/// variante, teintes, étiquettes, touche U+20E3.
fn joins_emoji(ch: char) -> bool {
    matches!(ch as u32, 0x200d | 0xfe0e | 0xfe0f | 0x20e3 | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f)
}

/// Caractères d'un morceau seul au plus (une séquence d'emoji longue reste d'un bloc).
const MAX_EMOJI: usize = 32;

fn classify(ch: char, class: BidiClass, level: Level, prev: Option<Kind>) -> Kind {
    let rtl_letter = matches!(class, BidiClass::R | BidiClass::AL);
    if ch == '\n' {
        Kind::Newline
    } else if level.is_rtl() && (rtl_letter || (matches!(class, BidiClass::NSM | BidiClass::BN) && prev == Some(Kind::Word(level.number())))) {
        Kind::Word(level.number())
    } else if level.is_rtl() || rtl_letter || class == BidiClass::AN {
        Kind::Single
    } else {
        Kind::Even(level.number())
    }
}

/// Le `job` coupé pour qu'egui mette en forme des passages d'un seul sens : à chaque frontière de
/// niveau d'UAX n° 9 et de nature (mot de droite à gauche, caractère seul, retour à la ligne).
/// Chaque morceau garde le `TextFormat` de sa section d'origine. `None` si le texte n'a aucun
/// passage de droite à gauche, ou dépasse les bornes : on met alors en page `job` tel quel.
pub fn split_sections(job: &LayoutJob) -> Option<LayoutJob> {
    if job.text.len() > MAX_BYTES {
        return None;
    }
    let info = BidiInfo::new(&job.text, None);
    if !info.has_rtl() {
        return None;
    }
    let mut out = job.clone();
    out.sections = Vec::with_capacity(job.sections.len() + 8);
    for s in &job.sections {
        let (a, b) = (s.byte_range.start.0, s.byte_range.end.0);
        let seg = job.text.get(a..b)?;
        let mut piece: Option<(usize, Kind, usize)> = None; // début, nature, caractères
        let mut first = true;
        let mut prev_ch: Option<char> = None;
        let mut push = |from: usize, to: usize, first: &mut bool| {
            let leading_space = if std::mem::take(first) { s.leading_space } else { 0.0 };
            out.sections.push(LayoutSection { leading_space, byte_range: ByteIndex(from)..ByteIndex(to), format: s.format.clone() });
        };
        for (off, ch) in seg.char_indices() {
            let i = a + off;
            let (class, level) = (*info.original_classes.get(i)?, *info.levels.get(i)?);
            let kind = classify(ch, class, level, piece.map(|p| p.1));
            let before = prev_ch.replace(ch);
            let joins = match (piece, kind) {
                (Some((_, Kind::Word(x), n)), Kind::Word(y)) => x == y && n < MAX_WORD,
                (Some((_, Kind::Even(x), _)), Kind::Even(y)) => x == y,
                // Une séquence d'emoji ne se coupe jamais : le joint, le sélecteur de variante, la
                // teinte, l'étiquette, la touche (U+20E3) et le caractère qui suit un joint
                // rejoignent le morceau précédent, qui reste d'un bloc de gauche à droite.
                (Some((_, Kind::Single, n)), Kind::Single) => n < MAX_EMOJI && (joins_emoji(ch) || before == Some('\u{200d}')),
                _ => false,
            };
            if joins {
                if let Some(p) = piece.as_mut() {
                    p.2 += 1;
                }
            } else {
                if let Some((from, _, _)) = piece {
                    push(from, i, &mut first);
                }
                piece = Some((i, kind, 1));
            }
        }
        if let Some((from, _, _)) = piece {
            push(from, b, &mut first);
        }
    }
    Some(out)
}

/// Mise en page de `job` avec l'ordre visuel de la ligne : celle d'egui seule si le texte n'a rien
/// de droite à gauche (aucune allocation de plus), sinon [`split_sections`], mise en page, puis
/// [`reorder`]. Une ligne qu'on ne sait pas ranger redonne la mise en page d'origine.
pub fn layout(ui: &egui::Ui, job: LayoutJob) -> Arc<Galley> {
    if !needs_bidi(&job.text) {
        return ui.fonts_mut(|f| f.layout_job(job));
    }
    let Some(split) = split_sections(&job) else {
        return ui.fonts_mut(|f| f.layout_job(job));
    };
    let galley = ui.fonts_mut(|f| f.layout_job(split));
    match reorder(&galley) {
        Some(g) => Arc::new(g),
        None => ui.fonts_mut(|f| f.layout_job(job)),
    }
}

/// Section du texte mis en page.
struct Sec {
    /// Premier caractère et nombre de caractères.
    c0: usize,
    n: usize,
    /// Mot de droite à gauche de plusieurs caractères : glyphes en ordre visuel, suivis des
    /// glyphes de continuation d'egui.
    word: bool,
}

/// Morceau d'une ligne : une section entière ou, pour du texte de gauche à droite que le retour
/// à la ligne a coupé, une partie de section.
struct Unit {
    /// Section, premier caractère (global) et nombre de caractères.
    si: usize,
    c0: usize,
    n: usize,
    /// Glyphes de la ligne : `real` visibles puis `junk` de continuation (mots seulement).
    g0: usize,
    real: usize,
    junk: usize,
    word: bool,
}

/// Glyphe en cours de repositionnement.
struct Placed {
    glyph: Glyph,
    /// Premier sommet de son quadrilatère dans l'ancien maillage (glyphes visibles).
    old_vertex: Option<u32>,
    /// Écart ajouté à son abscisse (et à celle de ses sommets).
    dx: f32,
    /// Section de ses caractères (format des fonds et des traits).
    si: usize,
}

/// Les glyphes d'un mot de droite à gauche de `chars` caractères dans `glyphs` (qui commence à ce
/// mot) : (glyphes visibles, glyphes de continuation d'egui). Le dernier amas visuel (le premier
/// du mot) porte `chars[0]`, et les glyphes de continuation sont les caractères suivants du mot,
/// sans largeur ni pixels.
fn word_glyphs(glyphs: &[Glyph], chars: &[char]) -> Option<(usize, usize)> {
    let n = chars.len();
    for real in (1..=n.min(glyphs.len())).rev() {
        for first_cluster in 1..=n.min(real).min(4) {
            let junk = n - first_cluster;
            let Some(tail) = glyphs.get(real..real + junk) else { continue };
            let ok_tail = tail.iter().zip(&chars[first_cluster..]).all(|(g, &c)| g.chr == c && g.advance_width == 0.0 && g.uv_rect.is_nothing());
            if ok_tail && glyphs[real - first_cluster..real].iter().all(|g| g.chr == chars[0]) {
                return Some((real, junk));
            }
        }
    }
    None
}

/// Pose les passages de chaque ligne de `galley` dans l'ordre visuel d'UAX n° 9. `None` si le
/// texte dépasse les bornes, n'a rien de droite à gauche, ou si une ligne n'a pas la forme que
/// [`split_sections`] produit (rien n'est alors changé).
pub fn reorder(galley: &Galley) -> Option<Galley> {
    let text = galley.job.text.as_str();
    if text.len() > MAX_BYTES || galley.rows.len() > MAX_ROWS || galley.elided {
        return None;
    }
    let info = BidiInfo::new(text, None);
    if !info.has_rtl() {
        return None;
    }
    // Octet de chaque caractère (et la fin du texte).
    let mut char_bytes: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    char_bytes.push(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut secs: Vec<Sec> = Vec::with_capacity(galley.job.sections.len());
    let mut at = 0;
    for s in &galley.job.sections {
        let (b0, b1) = (s.byte_range.start.0, s.byte_range.end.0);
        let c0 = char_bytes.binary_search(&b0).ok()?;
        let c1 = char_bytes.binary_search(&b1).ok()?;
        if b0 != at || c1 < c0 {
            return None;
        }
        at = b1;
        let word = c1 - c0 > 1 && matches!(info.original_classes.get(b0)?, BidiClass::R | BidiClass::AL);
        secs.push(Sec { c0, n: c1 - c0, word });
    }
    if at != text.len() {
        return None;
    }
    let ppp = galley.pixels_per_point.max(0.01);
    let mut out = galley.clone();
    let (mut si, mut so) = (0usize, 0usize);
    let mut changed = false;
    for placed_row in &mut out.rows {
        let glyphs = &placed_row.row.glyphs;
        // 1. Les morceaux de la ligne, dans l'ordre logique.
        let mut units: Vec<Unit> = Vec::new();
        let mut g = 0;
        while g < glyphs.len() {
            let sec = secs.get(si)?;
            if sec.word {
                if so != 0 {
                    return None;
                }
                let word = chars.get(sec.c0..sec.c0 + sec.n)?;
                let (real, junk) = word_glyphs(&glyphs[g..], word)?;
                units.push(Unit { si, c0: sec.c0, n: sec.n, g0: g, real, junk, word: true });
                g += real + junk;
                si += 1;
            } else {
                let take = (sec.n - so).min(glyphs.len() - g);
                for k in 0..take {
                    // Une ligature d'emoji (famille à joints) laisse des glyphes de continuation
                    // sans largeur ni pixels, dont le caractère est celui de la ligature.
                    let gl = &glyphs[g + k];
                    if gl.chr != *chars.get(sec.c0 + so + k)? && !(gl.advance_width == 0.0 && gl.uv_rect.is_nothing()) {
                        return None;
                    }
                }
                units.push(Unit { si, c0: sec.c0 + so, n: take, g0: g, real: take, junk: 0, word: false });
                g += take;
                so += take;
                if so == sec.n {
                    si += 1;
                    so = 0;
                }
            }
        }
        if placed_row.ends_with_newline {
            let sec = secs.get(si)?;
            if *chars.get(sec.c0 + so)? != '\n' {
                return None;
            }
            so += 1;
            if so == sec.n {
                si += 1;
                so = 0;
            }
        }
        let (Some(first), Some(last)) = (units.first(), units.last()) else { continue };
        // 2. Niveaux de la ligne (règles L1 et L2) et ordre visuel des morceaux.
        let line = char_bytes[first.c0]..char_bytes[last.c0 + last.n];
        let para = info.paragraphs.iter().find(|p| p.range.start <= line.start && line.start < p.range.end)?;
        if line.end > para.range.end {
            return None;
        }
        let levels = info.reordered_levels(para, line);
        let unit_levels: Vec<Level> = units.iter().map(|u| levels.get(char_bytes[u.c0]).copied()).collect::<Option<_>>()?;
        let order = BidiInfo::reorder_visual(&unit_levels);
        let needs_rebuild = units.iter().any(|u| u.word) || order.iter().enumerate().any(|(v, &l)| v != l);
        if !needs_rebuild {
            continue;
        }
        // 3. Nouvelles abscisses : chaque morceau garde la marge qui le précède.
        let row_glyphs = &placed_row.row.glyphs;
        let extent = |u: &Unit| -> (f32, f32) {
            let seg = &row_glyphs[u.g0..u.g0 + u.real];
            let x0 = seg.iter().map(|g| g.pos.x).fold(f32::INFINITY, f32::min);
            let x1 = seg.iter().map(|g| g.pos.x + g.advance_width).fold(f32::NEG_INFINITY, f32::max);
            (x0, x1)
        };
        let extents: Vec<(f32, f32)> = units.iter().map(extent).collect();
        if extents.iter().any(|(a, b)| !a.is_finite() || !b.is_finite()) {
            return None;
        }
        // La marge de tête de ligne (place de l'heure et du nom en mode compact, `leading_space`
        // de la première section) reste au bord gauche : elle ne suit pas le premier morceau.
        let mut gaps = Vec::with_capacity(units.len());
        let mut prev_end = extents[0].0;
        for &(x0, x1) in &extents {
            gaps.push(x0 - prev_end);
            prev_end = x1;
        }
        let mut shifts = vec![0.0f32; units.len()];
        let mut cursor = extents[0].0;
        for &k in &order {
            let new_start = ((cursor + gaps[k]) * ppp).round() / ppp;
            shifts[k] = new_start - extents[k].0;
            cursor += gaps[k] + (extents[k].1 - extents[k].0);
        }
        // 4. Un glyphe par caractère, dans l'ordre logique.
        let mut logical: Vec<Placed> = Vec::with_capacity(row_glyphs.len());
        for (k, u) in units.iter().enumerate() {
            let dx = shifts[k];
            let vis = &row_glyphs[u.g0..u.g0 + u.real];
            let make = |g: &Glyph| {
                let mut g = *g;
                let old_vertex = (!g.uv_rect.is_nothing()).then_some(g.first_vertex);
                g.pos.x += dx;
                Placed { old_vertex, glyph: g, dx, si: u.si }
            };
            if !u.word {
                logical.extend(vis.iter().map(make));
                continue;
            }
            // Mot de droite à gauche : glyphes visuels, du dernier amas au premier. Chaque glyphe
            // couvre les caractères jusqu'au suivant (retrouvé par son premier caractère) ; les
            // caractères sans glyphe propre (marque sans glyphe, seconde lettre d'une ligature)
            // prennent un glyphe de continuation, sans largeur, à la fin du précédent.
            let word = &chars[u.c0..u.c0 + u.n];
            let mut slot = vec![None::<usize>; u.n];
            let mut at = 0;
            for (k2, gi) in (0..vis.len()).rev().enumerate() {
                if let Some(s) = slot.get_mut(at) {
                    s.get_or_insert(gi);
                }
                let next = (0..vis.len()).rev().nth(k2 + 1).map(|n| vis[n].chr);
                let step = next.and_then(|c| word.get(at + 1..).and_then(|rest| rest.iter().position(|&w| w == c)).map(|p| p + 1));
                at += step.unwrap_or(1);
            }
            let template = row_glyphs.get(u.g0 + u.real..u.g0 + u.real + u.junk).and_then(|j| j.first()).or(vis.last()).copied();
            let mut end_of_previous = vis.iter().map(|g| g.pos.x + g.advance_width).fold(f32::INFINITY, f32::min) + dx;
            for (ci, ch) in word.iter().enumerate() {
                match slot[ci] {
                    Some(gi) => {
                        let placed = make(&vis[gi]);
                        end_of_previous = placed.glyph.pos.x + placed.glyph.advance_width;
                        logical.push(placed);
                    }
                    None => {
                        let mut g = template?;
                        g.chr = *ch;
                        g.pos.x = end_of_previous;
                        g.advance_width = 0.0;
                        g.uv_rect = Default::default();
                        g.is_color = false;
                        logical.push(Placed { glyph: g, old_vertex: None, dx: 0.0, si: u.si });
                    }
                }
            }
        }
        // 5. Maillage refait aux nouvelles places.
        let row = Arc::make_mut(&mut placed_row.row);
        let visuals = rebuild_mesh(&galley.job, &row.visuals.mesh, &mut logical, ppp)?;
        row.glyphs = logical.into_iter().map(|p| p.glyph).collect();
        row.visuals = visuals;
        changed = true;
    }
    if si != secs.len() || so != 0 {
        // Le texte n'a pas été consommé en entier : egui a rendu autre chose que le texte.
        return None;
    }
    if !changed {
        return Some(out);
    }
    out.num_vertices = out.rows.iter().map(|r| r.visuals.mesh.vertices.len()).sum();
    out.num_indices = out.rows.iter().map(|r| r.visuals.mesh.indices.len()).sum();
    let mut bounds = Rect::NOTHING;
    for r in &out.rows {
        if !r.visuals.mesh.is_empty() {
            bounds = bounds.union(r.visuals.mesh_bounds.translate(r.pos.to_vec2()));
        }
    }
    out.mesh_bounds = bounds;
    Some(out)
}

/// Maillage d'une ligne remis dans l'ordre logique : fonds, glyphes (4 sommets chacun, copiés de
/// l'ancien maillage et décalés), puis soulignés et barrés. Donne leur nouveau `first_vertex` aux
/// glyphes (non décroissant le long de la ligne : le tesselleur d'epaint s'en sert).
fn rebuild_mesh(job: &LayoutJob, old: &Mesh, glyphs: &mut [Placed], ppp: f32) -> Option<RowVisuals> {
    let mut mesh = Mesh::default();
    let format_of = |p: &Placed| job.sections.get(p.si).map(|s| &s.format);
    // Ordre visuel des glyphes : par abscisse (stable : les glyphes de largeur nulle gardent leur ordre).
    let mut visual: Vec<usize> = (0..glyphs.len()).collect();
    visual.sort_by(|&a, &b| glyphs[a].glyph.pos.x.total_cmp(&glyphs[b].glyph.pos.x));
    // Fonds : un rectangle par suite de glyphes voisins de même fond.
    let mut run: Option<(Color32, Rect, f32)> = None;
    let mut last = Rect::NAN;
    let end_run = |run: Option<(Color32, Rect, f32)>, stop_x: f32, mesh: &mut Mesh| {
        if let Some((color, start, expand)) = run {
            let rect = Rect::from_min_max(start.left_top(), Pos2::new(stop_x, start.bottom())).expand(expand).round_to_pixels(ppp);
            mesh.add_colored_rect(rect, color);
        }
    };
    for &i in &visual {
        let p = &glyphs[i];
        let f = format_of(p)?;
        let rect = p.glyph.logical_rect();
        if f.background == Color32::TRANSPARENT {
            end_run(run.take(), last.right(), &mut mesh);
        } else if let Some((color, start, expand)) = run {
            if color == f.background && start.top() == rect.top() && start.bottom() == rect.bottom() && expand == f.expand_bg {
                // même rectangle
            } else {
                end_run(run.take(), last.right(), &mut mesh);
                run = Some((f.background, rect, f.expand_bg));
            }
        } else {
            run = Some((f.background, rect, f.expand_bg));
        }
        last = rect;
    }
    end_run(run.take(), last.right(), &mut mesh);
    let glyph_index_start = mesh.indices.len();
    let glyph_vertex_start = mesh.vertices.len();
    // Glyphes, dans l'ordre logique.
    for p in glyphs.iter_mut() {
        p.glyph.first_vertex = mesh.vertices.len() as u32;
        if let Some(v) = p.old_vertex {
            let quad = old.vertices.get(v as usize..v as usize + 4)?;
            let base = mesh.vertices.len() as u32;
            for vtx in quad {
                let mut vtx = *vtx;
                vtx.pos.x += p.dx;
                mesh.vertices.push(vtx);
            }
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 2, base + 1, base + 3);
        }
    }
    let glyph_vertex_end = mesh.vertices.len();
    // Soulignés puis barrés : une barre par suite de glyphes voisins de même trait.
    for strike in [false, true] {
        let mut line: Option<(egui::Stroke, f32, f32)> = None; // trait, y, x de départ
        let mut last_right = f32::NAN;
        let end_line = |line: Option<(egui::Stroke, f32, f32)>, stop_x: f32, mesh: &mut Mesh| {
            if let Some((stroke, y, x0)) = line {
                let rect = Rect::from_min_max(Pos2::new(x0, y - stroke.width * 0.5), Pos2::new(stop_x, y + stroke.width * 0.5));
                mesh.add_colored_rect(rect, stroke.color);
            }
        };
        for &i in &visual {
            let p = &glyphs[i];
            let f = format_of(p)?;
            let stroke = if strike { f.strikethrough } else { f.underline };
            let r = p.glyph.logical_rect();
            let mut y = if strike { r.center().y } else { r.bottom() };
            stroke.round_center_to_pixel(ppp, &mut y);
            if stroke.is_empty() {
                end_line(line.take(), last_right, &mut mesh);
            } else if let Some((s, ly, _)) = line {
                if !(s == stroke && ly == y) {
                    end_line(line.take(), last_right, &mut mesh);
                    line = Some((stroke, y, p.glyph.pos.x));
                }
            } else {
                line = Some((stroke, y, p.glyph.pos.x));
            }
            last_right = p.glyph.max_x();
        }
        end_line(line.take(), last_right, &mut mesh);
    }
    let mesh_bounds = mesh.calc_bounds();
    Some(RowVisuals { mesh, mesh_bounds, glyph_index_start, glyph_vertex_range: glyph_vertex_start..glyph_vertex_end })
}

/// Caractère de la ligne `row` sous l'abscisse `x` (relative à la ligne), borne de curseur : un
/// indice entre 0 et le nombre de glyphes. Test de position sans hypothèse sur l'ordre des x
/// (lignes réordonnées) ; le côté du curseur suit la direction du glyphe touché : avant le
/// caractère si `x` est du côté de son début de lecture.
pub fn char_at(row: &Row, x: f32) -> usize {
    let rtl = |g: &Glyph| matches!(bidi_class(g.chr), BidiClass::R | BidiClass::AL);
    let Some(i) = glyph_at(row, x) else { return row.glyphs.len() };
    let g = &row.glyphs[i];
    let center = g.pos.x + g.advance_width * 0.5;
    let before = (x < center) != rtl(g);
    if before {
        i
    } else {
        i + 1
    }
}

/// Glyphe visible de la ligne le plus proche de l'abscisse `x` (relative à la ligne).
fn glyph_at(row: &Row, x: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, g) in row.glyphs.iter().enumerate() {
        if g.advance_width <= 0.0 {
            continue;
        }
        let (a, b) = (g.pos.x, g.pos.x + g.advance_width);
        let dist = if x < a {
            a - x
        } else if x > b {
            x - b
        } else {
            0.0
        };
        if best.is_none_or(|(_, d)| dist < d) {
            best = Some((i, dist));
        }
    }
    best.map(|(i, _)| i)
}

/// Ligne touchée par le point `pos` d'une mise en page posée en `galley_pos`, si elle a été
/// réordonnée : (caractères avant la ligne, ligne, abscisse relative à la ligne).
fn locate(galley: &Galley, galley_pos: Pos2, pos: Pos2) -> Option<(usize, &PlacedRow, f32)> {
    let rel = pos - galley_pos;
    let mut before = 0;
    for (i, placed) in galley.rows.iter().enumerate() {
        if rel.y < placed.max_y() || i + 1 == galley.rows.len() {
            if !is_reordered(placed) {
                return None;
            }
            return Some((before, placed, rel.x - placed.pos.x));
        }
        before += placed.glyphs.len() + usize::from(placed.ends_with_newline);
    }
    None
}

/// Borne de curseur (indice entre les caractères) sous le point `pos` d'une mise en page posée en
/// `galley_pos`, si la ligne touchée a été réordonnée ; `None` pour une ligne ordinaire, que le
/// test de position d'egui traite bien.
pub fn cursor_at(galley: &Galley, galley_pos: Pos2, pos: Pos2) -> Option<usize> {
    let (before, placed, x) = locate(galley, galley_pos, pos)?;
    Some(before + char_at(&placed.row, x))
}

/// Caractère (indice dans le texte) sous le point `pos`, dans une ligne réordonnée.
fn char_under(galley: &Galley, galley_pos: Pos2, pos: Pos2) -> Option<usize> {
    let (before, placed, x) = locate(galley, galley_pos, pos)?;
    glyph_at(&placed.row, x).map(|i| before + i)
}

/// Bornes (en caractères) du mot autour du caractère `i` : la suite de lettres, chiffres, `_` et
/// marques qui le porte ; à défaut, la suite d'espaces ou de signes identiques. Ne franchit jamais
/// un retour à la ligne. (Celui d'egui n'est pas public.)
pub fn word_bounds(chars: &[char], i: usize) -> (usize, usize) {
    if chars.is_empty() {
        return (0, 0);
    }
    let i = i.min(chars.len() - 1);
    let class = |c: char| -> u8 {
        if c == '\n' {
            3
        } else if c.is_alphanumeric() || c == '_' || bidi_class(c) == BidiClass::NSM {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let k = class(chars[i]);
    let mut a = i;
    while a > 0 && class(chars[a - 1]) == k {
        a -= 1;
    }
    let mut b = i + 1;
    while b < chars.len() && class(chars[b]) == k {
        b += 1;
    }
    (a, b)
}

/// Bornes (en caractères) de la ligne de texte (entre retours à la ligne) autour du caractère `i`.
pub fn paragraph_bounds(chars: &[char], i: usize) -> (usize, usize) {
    let i = i.min(chars.len());
    let a = chars[..i].iter().rposition(|&c| c == '\n').map_or(0, |p| p + 1);
    let b = chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p);
    (a, b)
}

/// Pose le curseur d'un champ de saisie là où le pointeur appuie ou glisse, dans une ligne
/// réordonnée : `Row::char_at` d'egui suppose des abscisses croissantes. Le double clic prend le
/// mot, le triple clic la ligne de texte ; avec Maj, l'ancre reste et seul le bout se déplace. Appelé
/// après le champ ; le curseur posé s'affiche à l'image suivante.
pub fn follow_pointer(ui: &egui::Ui, response: &egui::Response, galley: &Galley, galley_pos: Pos2) {
    use egui::text::{CCursor, CCursorRange};
    let primary = egui::PointerButton::Primary;
    let started = response.drag_started_by(primary);
    let (double, triple) = (response.double_clicked(), response.triple_clicked());
    let press = response.clicked() || started;
    if !(press || double || triple || response.dragged_by(primary)) || !galley.rows.iter().any(is_reordered) {
        return;
    }
    // Au début d'un glissé, le point d'appui : le pointeur a déjà passé le seuil de glissé.
    let (origin, now, shift) = ui.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos(), i.modifiers.shift));
    let Some(pos) = (if started { origin.or(now) } else { now }) else { return };
    let Some(index) = cursor_at(galley, galley_pos, pos) else { return };
    let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) else { return };
    let here = CCursor::new(index);
    let anchor = state.cursor.char_range().map_or(here, |r| r.secondary);
    let range = if double || triple {
        let Some(under) = char_under(galley, galley_pos, pos) else { return };
        let chars: Vec<char> = galley.job.text.chars().collect();
        let (a, b) = if triple { paragraph_bounds(&chars, under) } else { word_bounds(&chars, under) };
        CCursorRange::two(CCursor::new(a), CCursor::new(b))
    } else if press && !shift {
        CCursorRange::one(here)
    } else {
        CCursorRange::two(anchor, here)
    };
    state.cursor.set_char_range(Some(range));
    state.store(ui.ctx(), response.id);
    ui.ctx().request_repaint();
}

/// Vrai si une ligne a été réordonnée (des x qui ne croissent plus d'un glyphe à l'autre).
pub fn is_reordered(row: &PlacedRow) -> bool {
    row.glyphs.windows(2).any(|w| w[1].pos.x < w[0].pos.x - 0.01)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{text::LayoutJob, Color32, FontId};

    fn ctx() -> egui::Context {
        let ctx = egui::Context::default();
        super::super::fonts::install_quiet(&ctx);
        ctx
    }

    fn job(text: &str, width: f32) -> LayoutJob {
        let mut j = LayoutJob::simple(text.into(), FontId::proportional(14.0), Color32::WHITE, width);
        j.wrap.max_width = width;
        j
    }

    /// Mise en page de `j` par [`layout`], dans une image.
    fn laid(ctx: &egui::Context, j: LayoutJob) -> Arc<Galley> {
        let mut out = None;
        let mut f = ctx.run_ui(egui::RawInput::default(), |ui| out = Some(layout(ui, j.clone())));
        f.textures_delta.clear();
        out.expect("mise en page")
    }

    fn plain(ctx: &egui::Context, j: LayoutJob) -> Arc<Galley> {
        let mut out = None;
        let mut f = ctx.run_ui(egui::RawInput::default(), |ui| out = Some(ui.fonts_mut(|f| f.layout_job(j.clone()))));
        f.textures_delta.clear();
        out.expect("mise en page")
    }

    /// Caractères de la ligne triés de gauche à droite à l'écran (glyphes visibles ou espaces).
    fn visual(row: &Row) -> String {
        let mut v: Vec<&Glyph> = row.glyphs.iter().filter(|g| g.advance_width > 0.0).collect();
        v.sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x));
        v.iter().map(|g| g.chr).collect()
    }

    /// Essai sonde : forme des glyphes d'egui pour un passage de droite à gauche (figée ici : si
    /// une montée d'egui la change, cet essai échoue avant tous les autres).
    #[test]
    fn probe_glyphs_rtl() {
        let ctx = ctx();
        let mut j = job("", 400.0);
        j.text = "אבג abc".into();
        let mut f = egui::TextFormat::simple(FontId::proportional(14.0), Color32::WHITE);
        f.background = Color32::RED;
        for (a, b) in [(0, 6), (6, 7), (7, 10)] {
            j.sections.push(LayoutSection { leading_space: 0.0, byte_range: ByteIndex(a)..ByteIndex(b), format: f.clone() });
        }
        j.sections.remove(0);
        let g = plain(&ctx, j);
        let row = &g.rows[0].row;
        // Mot hébreu de 3 lettres : 3 glyphes visibles en ordre visuel (dernière lettre à gauche),
        // puis 2 glyphes de continuation sans largeur ni pixels.
        let word: Vec<(char, bool)> = row.glyphs[0..5].iter().map(|g| (g.chr, g.uv_rect.is_nothing() || g.advance_width == 0.0)).collect();
        assert_eq!(word[0].0, '\u{5d2}', "{word:?}");
        assert_eq!(word[2].0, '\u{5d0}', "{word:?}");
        assert!(row.glyphs[3].advance_width == 0.0 && row.glyphs[3].uv_rect.is_nothing(), "continuation");
        assert!(row.glyphs[0].pos.x < row.glyphs[1].pos.x && row.glyphs[1].pos.x < row.glyphs[2].pos.x);
        // Un quadrilatère de 4 sommets par glyphe visible, `first_vertex` croissant, fond d'abord.
        let v: Vec<u32> = row.glyphs.iter().filter(|g| !g.uv_rect.is_nothing()).map(|g| g.first_vertex).collect();
        assert!(v.windows(2).all(|w| w[1] == w[0] + 4), "{v:?}");
        assert_eq!(row.visuals.glyph_vertex_range.start, 4, "un fond avant les glyphes");
        assert_eq!(row.visuals.glyph_vertex_range.len(), 4 * v.len());
    }

    #[test]
    fn latin_text_is_untouched() {
        assert!(!needs_bidi("abc déjà vu, ça va ? 123 😀 “ok” — €"));
        assert!(needs_bidi("abc \u{5d0}"));
        assert!(needs_bidi("x \u{627}"));
        assert!(needs_bidi("x \u{661}\u{662}"), "chiffres arabes (AN)");
        assert!(needs_bidi("x \u{200f}"));
        let ctx = ctx();
        let j = job("bonjour tout le monde, voici un message assez long pour passer à la ligne", 120.0);
        assert!(split_sections(&j).is_none());
        let (a, b) = (laid(&ctx, j.clone()), plain(&ctx, j));
        assert_eq!(*a, *b, "galley identique pour du latin");
    }

    #[test]
    fn hebrew_before_latin_goes_right() {
        let ctx = ctx();
        // Base droite à gauche (premier caractère fort : hébreu) : « abc » à gauche de « אבג ».
        let g = laid(&ctx, job("אבג abc", 400.0));
        assert_eq!(visual(&g.rows[0].row), "abc \u{5d2}\u{5d1}\u{5d0}");
        // Un glyphe par caractère, dans l'ordre logique.
        let chars: String = g.rows[0].row.glyphs.iter().map(|g| g.chr).collect();
        assert_eq!(chars, "אבג abc");
    }

    #[test]
    fn latin_hebrew_latin_keeps_reading_order() {
        let ctx = ctx();
        let g = laid(&ctx, job("hello שלום world", 400.0));
        // Base gauche à droite : hello, puis שלום écrit de droite à gauche, puis world.
        assert_eq!(visual(&g.rows[0].row), "hello \u{5dd}\u{5d5}\u{5dc}\u{5e9} world");
    }

    #[test]
    fn arabic_number_stays_left_to_right_on_the_left() {
        let ctx = ctx();
        let g = laid(&ctx, job("مرحبا 123", 400.0));
        assert_eq!(visual(&g.rows[0].row), "123 \u{627}\u{628}\u{62d}\u{631}\u{645}");
    }

    #[test]
    fn name_with_emoji_keeps_emoji_logically_last() {
        let ctx = ctx();
        let g = laid(&ctx, job("مرحبا \u{1f600}", 400.0));
        let row = &g.rows[0].row;
        let last = row.glyphs.last().expect("glyphe");
        assert_eq!(last.chr, '\u{1f600}');
        let min = row.glyphs.iter().map(|g| g.pos.x).fold(f32::INFINITY, f32::min);
        assert!(last.pos.x <= min + 0.01, "l'émoji, dernier du texte, est tout à gauche dans un paragraphe de droite à gauche");
        assert_eq!(row.glyphs.len(), "مرحبا \u{1f600}".chars().count());
    }

    #[test]
    fn wrapped_lines_are_reordered_one_by_one() {
        let ctx = ctx();
        let text = "אבג דהו זחט יכל מנס עפצ קרש תאב גדה ווז חטי כלמ נסע פצק רשת";
        let g = laid(&ctx, job(text, 90.0));
        assert!(g.rows.len() > 1, "{} lignes", g.rows.len());
        let all: String = g.rows.iter().flat_map(|r| r.row.glyphs.iter().map(|g| g.chr)).collect();
        assert_eq!(all.replace(' ', ""), text.replace(' ', ""), "texte intact, dans l'ordre logique");
        // Chaque ligne, lue de gauche à droite, est l'inverse (mot à mot) de son ordre logique.
        for r in &g.rows {
            let words: Vec<String> = r.row.glyphs.iter().map(|g| g.chr).collect::<String>().split_whitespace().map(str::to_string).collect();
            let seen: Vec<String> = visual(&r.row).split_whitespace().map(|w| w.chars().rev().collect()).collect();
            let mut expect = words.clone();
            expect.reverse();
            assert_eq!(seen, expect);
        }
    }

    #[test]
    fn glyphs_do_not_overlap_and_width_is_unchanged() {
        let ctx = ctx();
        for text in ["אבג abc דהו", "hello שלום world 123", "مرحبا بالعالم hello 42 !"] {
            let j = job(text, 400.0);
            let (old, new) = (plain(&ctx, j.clone()), laid(&ctx, j));
            assert!((old.rows[0].size.x - new.rows[0].size.x).abs() <= 0.5, "{text}");
            let mut v: Vec<&Glyph> = new.rows[0].row.glyphs.iter().filter(|g| g.advance_width > 0.0).collect();
            v.sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x));
            for w in v.windows(2) {
                assert!(w[0].pos.x + w[0].advance_width <= w[1].pos.x + 1.0, "{text}: {:?} / {:?}", w[0].chr, w[1].chr);
            }
            let first = v.first().expect("glyphe");
            let last = v.last().expect("glyphe");
            let width = last.pos.x + last.advance_width - first.pos.x;
            assert!(width <= new.rows[0].size.x + 0.5, "{text}");
        }
    }

    #[test]
    fn each_quad_follows_its_glyph() {
        let ctx = ctx();
        let g = laid(&ctx, job("אבג abc \u{5d3}\u{5d4}", 400.0));
        let r = &g.rows[0].row;
        let mut seen = 0;
        for gl in &r.glyphs {
            if gl.uv_rect.is_nothing() {
                continue;
            }
            let q = &r.visuals.mesh.vertices[gl.first_vertex as usize..gl.first_vertex as usize + 4];
            let left = q.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min);
            let want = gl.pos.x + gl.uv_rect.offset.x;
            assert!((left - want).abs() <= 1.0, "{:?}: sommet {left}, glyphe {want}", gl.chr);
            seen += 1;
        }
        assert!(seen >= 8, "{seen}");
        assert!(r.glyphs.windows(2).all(|w| w[0].first_vertex <= w[1].first_vertex), "first_vertex non décroissant");
        assert_eq!(r.visuals.glyph_vertex_range.len(), 4 * seen);
        let bound = r.visuals.mesh.calc_bounds();
        assert_eq!(bound, r.visuals.mesh_bounds);
    }

    #[test]
    fn background_and_underline_follow_the_new_order() {
        let ctx = ctx();
        let mut j = job("", 400.0);
        j.text = "x אבג y".into();
        let mut plainf = egui::TextFormat::simple(FontId::proportional(14.0), Color32::WHITE);
        let mut marked = plainf.clone();
        marked.background = Color32::RED;
        marked.underline = egui::Stroke::new(1.0, Color32::GREEN);
        plainf.background = Color32::TRANSPARENT;
        j.sections.clear();
        for (a, b, f) in [(0, 2, &plainf), (2, 8, &marked), (8, 10, &plainf)] {
            j.sections.push(LayoutSection { leading_space: 0.0, byte_range: ByteIndex(a)..ByteIndex(b), format: f.clone() });
        }
        let g = laid(&ctx, j);
        let r = &g.rows[0].row;
        let bg: Vec<_> = r.visuals.mesh.vertices.iter().filter(|v| v.color == Color32::RED).collect();
        assert_eq!(bg.len(), 4, "un seul fond, d'un seul tenant");
        let green: Vec<_> = r.visuals.mesh.vertices.iter().filter(|v| v.color == Color32::GREEN).collect();
        assert_eq!(green.len(), 4, "un seul souligné");
        let (a, b) = (bg.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min), bg.iter().map(|v| v.pos.x).fold(f32::NEG_INFINITY, f32::max));
        let word: Vec<&Glyph> = r.glyphs.iter().filter(|g| ('\u{5d0}'..='\u{5d2}').contains(&g.chr) && g.advance_width > 0.0).collect();
        let (wa, wb) = (word.iter().map(|g| g.pos.x).fold(f32::INFINITY, f32::min), word.iter().map(|g| g.pos.x + g.advance_width).fold(f32::NEG_INFINITY, f32::max));
        assert!(a <= wa + 1.0 && b >= wb - 1.0, "le fond couvre le mot : fond {a}..{b}, mot {wa}..{wb}");
    }

    #[test]
    fn random_texts_never_panic_and_keep_the_glyph_count() {
        let ctx = ctx();
        let alphabet: Vec<char> = "abc xyz 123 .,-()\n\t אבג דהו שלום مرحبا ١٢٣ لا َ ً \u{200f}\u{200e}\u{202b}\u{202c}\u{2067}\u{2069}\u{200c}\u{200d} 😀 é€".chars().collect();
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let (mut tried, mut done) = (0u32, 0u32);
        let mut f = ctx.run_ui(egui::RawInput::default(), |ui| {
            for i in 0..10_000 {
                let len = 1 + (next() % 40) as usize;
                let text: String = (0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize]).collect();
                let width = [40.0, 90.0, 400.0][i % 3];
                let g = layout(ui, job(&text, width));
                let glyphs: usize = g.rows.iter().map(|r| r.row.glyphs.len()).sum();
                let newlines = g.rows.iter().filter(|r| r.ends_with_newline).count();
                let chars = text.chars().count();
                // Autant de glyphes que de caractères (sauf retours à la ligne), ou la mise en page d'avant.
                let legacy = ui.fonts_mut(|f| f.layout_job(job(&text, width)));
                let legacy_glyphs: usize = legacy.rows.iter().map(|r| r.row.glyphs.len()).sum();
                assert!(glyphs == chars - newlines || glyphs == legacy_glyphs, "{text:?}: {glyphs} glyphes, {chars} caractères");
                // Sur une seule ligne large, le réordonnancement doit presque toujours réussir.
                if width == 400.0
                    && let Some(split) = split_sections(&job(&text, width))
                {
                    tried += 1;
                    let laid = ui.fonts_mut(|f| f.layout_job(split));
                    done += u32::from(reorder(&laid).is_some());
                }
            }
        });
        f.textures_delta.clear();
        assert!(tried > 500 && done * 10 >= tried * 9, "{done} réussis sur {tried}");
    }

    #[test]
    fn beyond_the_bounds_nothing_changes() {
        let ctx = ctx();
        let long = format!("אבג abc {}", "x".repeat(MAX_BYTES));
        let j = job(&long, 400.0);
        assert!(split_sections(&j).is_none());
        let rows = format!("אבג{}", "\nabc".repeat(MAX_ROWS + 5));
        let j = job(&rows, 400.0);
        let split = split_sections(&j).expect("coupé");
        let galley = plain(&ctx, split);
        assert!(galley.rows.len() > MAX_ROWS);
        assert!(reorder(&galley).is_none());
    }

    #[test]
    fn click_position_picks_the_right_logical_char() {
        let ctx = ctx();
        let g = laid(&ctx, job("hello שלום world", 400.0));
        let row = &g.rows[0].row;
        // Au milieu du premier mot hébreu visible (« ש » est à la droite de « םולש ») : le glyphe
        // sous le pointeur donne le caractère logique, côté début de lecture.
        for (i, gl) in row.glyphs.iter().enumerate() {
            if gl.advance_width <= 0.0 || gl.chr == ' ' {
                continue;
            }
            let rtl = ('\u{5d0}'..='\u{5ea}').contains(&gl.chr);
            let left = gl.pos.x + gl.advance_width * 0.25;
            let right = gl.pos.x + gl.advance_width * 0.75;
            let (l, r) = (char_at(row, left), char_at(row, right));
            if rtl {
                assert_eq!((l, r), (i + 1, i), "{:?}", gl.chr);
            } else {
                assert_eq!((l, r), (i, i + 1), "{:?}", gl.chr);
            }
        }
        // Hors de la ligne : jamais hors borne.
        assert!(char_at(row, -50.0) <= row.glyphs.len());
        assert!(char_at(row, 5000.0) <= row.glyphs.len());
    }

    #[test]
    fn selection_painting_does_not_panic_on_reordered_rows() {
        let ctx = ctx();
        let g = laid(&ctx, job("hello שלום world", 400.0));
        let row = &g.rows[0].row;
        for x in [-10.0, 0.0, 3.3, 20.0, 40.0, 70.0, 500.0] {
            assert!(row.char_at(x).0 <= row.glyphs.len());
        }
        assert_eq!(g.job.text, "hello שלום world");
    }

    #[test]
    fn pointer_position_maps_to_logical_chars_across_rows() {
        let ctx = ctx();
        let text = "שלום עולם שלום עולם שלום עולם שלום עולם";
        let g = laid(&ctx, job(text, 70.0));
        assert!(g.rows.len() >= 3, "{} lignes", g.rows.len());
        let origin = Pos2::new(10.0, 20.0);
        let mut before = 0;
        for placed in &g.rows {
            let y = origin.y + placed.pos.y + placed.size.y * 0.5;
            for (i, gl) in placed.row.glyphs.iter().enumerate() {
                if gl.advance_width <= 0.0 || gl.chr == ' ' {
                    continue;
                }
                // Du côté de la fin de lecture d'une lettre hébraïque (à gauche) : après elle.
                let x = origin.x + placed.pos.x + gl.pos.x + gl.advance_width * 0.25;
                assert_eq!(cursor_at(&g, origin, Pos2::new(x, y)), Some(before + i + 1), "{:?}", gl.chr);
            }
            before += placed.glyphs.len() + usize::from(placed.ends_with_newline);
        }
        // Une ligne ordinaire reste au test d'egui.
        let latin = laid(&ctx, job("hello world", 400.0));
        assert_eq!(cursor_at(&latin, Pos2::ZERO, Pos2::new(5.0, 5.0)), None);
    }

    #[test]
    fn copied_text_stays_logical() {
        let ctx = ctx();
        let g = laid(&ctx, job("hello שלום world", 400.0));
        // La copie d'une sélection passe par le texte et par les indices de caractères : les deux
        // restent dans l'ordre logique, quelle que soit la place des glyphes.
        let all = egui::text::CCursorRange::select_all(&g);
        let from = g.rows[0].glyphs.len();
        assert_eq!(all.primary.index.0, from);
        let copied: String = g.job.text.chars().skip(all.secondary.index.0).take(all.primary.index.0 - all.secondary.index.0).collect();
        assert_eq!(copied, "hello שלום world");
        let part: String = g.job.text.chars().skip(4).take(8).collect();
        assert_eq!(part, "o שלום w");
    }

    /// Retouche : la marge de tête de ligne (place de l'heure et du nom en mode compact) reste au
    /// bord gauche, même quand le premier mot logique passe à droite.
    #[test]
    fn leading_margin_stays_on_the_left() {
        let ctx = ctx();
        let mut j = job("שלום עולם", 400.0);
        j.sections[0].leading_space = 60.0;
        let g = laid(&ctx, j);
        let row = &g.rows[0].row;
        let min = row.glyphs.iter().filter(|g| g.advance_width > 0.0).map(|g| g.pos.x).fold(f32::INFINITY, f32::min);
        assert!(min >= 60.0 - 0.01, "un glyphe est à x = {min}, sur la place réservée");
        assert_eq!(row.glyphs.len(), 9);
    }

    /// Retouche : une séquence d'emoji au milieu d'un texte de droite à gauche reste d'un bloc, de
    /// gauche à droite, ses glyphes contigus et sa largeur celle de la séquence mise en forme seule.
    #[test]
    fn emoji_sequences_are_never_split() {
        let ctx = ctx();
        for (text, seq) in [("مرحبا \u{1f44d}\u{1f3fd}", "\u{1f44d}\u{1f3fd}"), ("שלום \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}"), ("مرحبا \u{1f441}\u{fe0f} שלום", "\u{1f441}\u{fe0f}")] {
            let g = laid(&ctx, job(text, 400.0));
            let row = &g.rows[0].row;
            assert_eq!(row.glyphs.len(), text.chars().count(), "{text}");
            let n = seq.chars().count();
            let start = text.chars().position(|c| c == seq.chars().next().unwrap_or(' ')).expect("début de séquence");
            let part = &row.glyphs[start..start + n];
            assert_eq!(Some(part[0].chr), seq.chars().next(), "{text}");
            // Une ligature d'emoji laisse des glyphes de continuation sans largeur : ils suivent.
            for w in part.windows(2) {
                assert!(w[1].pos.x >= w[0].pos.x - 0.01, "ordre logique de gauche à droite : {text}");
                assert!(w[1].pos.x <= w[0].pos.x + w[0].advance_width + 0.05, "glyphes contigus : {text}");
            }
            let alone = plain(&ctx, job(seq, 400.0));
            let (w1, w2): (f32, f32) = (part.iter().map(|g| g.advance_width).sum(), alone.rows[0].glyphs.iter().map(|g| g.advance_width).sum());
            assert!((w1 - w2).abs() < 0.01, "largeur {w1} contre {w2} : {text}");
        }
    }

    /// Retouche : les bornes d'un mot et d'une ligne de texte.
    #[test]
    fn word_and_paragraph_bounds() {
        let c: Vec<char> = "hello שלום world\nabc".chars().collect();
        assert_eq!(word_bounds(&c, 7), (6, 10));
        assert_eq!(word_bounds(&c, 5), (5, 6));
        assert_eq!(word_bounds(&c, 100), (17, 20));
        assert_eq!(paragraph_bounds(&c, 3), (0, 16));
        assert_eq!(paragraph_bounds(&c, 18), (17, 20));
    }

    /// Retouche : dans une vraie `TextEdit` à ligne réordonnée, le double clic prend le mot hébreu,
    /// le triple clic la ligne, et Maj + clic garde l'ancre.
    #[test]
    fn real_text_edit_selects_word_on_double_click() {
        use egui::{Event, Modifiers, PointerButton};
        let ctx = ctx();
        let id = egui::Id::unique("bidi-edit");
        let mut text = String::from("hello שלום world");
        let mut t = 0.0f64;
        type Seen = (Option<(Arc<Galley>, Pos2)>, Option<egui::text::CCursorRange>);
        let frame = |events: Vec<Event>, _modifiers: Modifiers, text: &mut String, t: &mut f64| -> Seen {
            let (mut galley, mut range) = (None, None);
            *t += 0.05;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0))), time: Some(*t), events, ..Default::default() };
            let mut f = ctx.run_ui(input, |ui| {
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                    let mut j = LayoutJob::simple(buf.as_str().to_owned(), FontId::proportional(14.0), Color32::WHITE, wrap);
                    j.wrap.max_width = wrap;
                    layout(ui, j)
                };
                let out = egui::TextEdit::multiline(text).id(id).layouter(&mut layouter).desired_width(300.0).show(ui);
                follow_pointer(ui, &out.response, &out.galley, out.galley_pos);
                galley = Some((out.galley.clone(), out.galley_pos));
                range = egui::TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range());
            });
            f.textures_delta.clear();
            (galley, range)
        };
        frame(vec![], Modifiers::NONE, &mut text, &mut t);
        let (galley, _) = frame(vec![], Modifiers::NONE, &mut text, &mut t);
        let (g, origin) = galley.expect("mise en page");
        // Centre du 2e caractère de « שלום » (indice 7).
        let gl = &g.rows[0].row.glyphs[7];
        let at = origin + egui::vec2(gl.pos.x + gl.advance_width * 0.5, g.rows[0].pos.y + g.rows[0].size.y * 0.5);
        let button = |pressed: bool, modifiers: Modifiers| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
        frame(vec![Event::PointerMoved(at)], Modifiers::NONE, &mut text, &mut t);
        let mut range = None;
        for pressed in [true, false, true, false] {
            range = frame(vec![button(pressed, Modifiers::NONE)], Modifiers::NONE, &mut text, &mut t).1;
        }
        let r = range.expect("curseur");
        let (a, b) = (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0));
        assert_eq!((a, b), (6, 10), "le double clic sélectionne le mot hébreu");
        for pressed in [true, false] {
            range = frame(vec![button(pressed, Modifiers::NONE)], Modifiers::NONE, &mut text, &mut t).1;
        }
        let r = range.expect("curseur");
        let (a, b) = (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0));
        assert_eq!((a, b), (0, 16), "le triple clic sélectionne la ligne");
    }

    /// Mesure du lot (à la main : `cargo test --lib bidi::tests::measure -- --ignored --nocapture`,
    /// de préférence en `--release`) : cycles du fil par message, texte latin puis texte mixte.
    #[test]
    #[ignore]
    fn measure_costs() {
        let cycles = crate::voice::sante::cycles;
        let ctx = ctx();
        let latin = |i: usize| format!("Salut tout le monde, voici le message numéro {i} : il est assez long pour passer à la ligne, avec un peu d'accentué (déjà, où, ça) et des chiffres 12345.");
        let mixed = |i: usize| format!("שלום לכולם, זו הודעה מספר {i} שמכילה גם מילים באנגלית like this one, ומספרים 12345, ועוד קצת טקסט בעברית כדי להגיע לכמאתיים תווים בערך, ועוד מילה אחת או שתיים.");
        let mut f = ctx.run_ui(egui::RawInput::default(), |ui| {
            // Réchauffe l'atlas et le cache de polices.
            for i in 0..50 {
                layout(ui, job(&latin(i), 400.0));
                layout(ui, job(&mixed(i), 400.0));
            }
            let t0 = cycles();
            let hits = (0..1000).filter(|&i| needs_bidi(&latin(i))).count();
            let filter = cycles() - t0;
            let t0 = cycles();
            for i in 1000..2000 {
                ui.fonts_mut(|f| f.layout_job(job(&latin(i), 400.0)));
            }
            let plain_latin = cycles() - t0;
            let t0 = cycles();
            for i in 2000..2200 {
                ui.fonts_mut(|f| f.layout_job(job(&mixed(i), 400.0)));
            }
            let plain_mixed = cycles() - t0;
            let t0 = cycles();
            for i in 3000..3200 {
                layout(ui, job(&mixed(i), 400.0));
            }
            let bidi_mixed = cycles() - t0;
            let t0 = cycles();
            for i in 4000..4200 {
                let split = split_sections(&job(&mixed(i), 400.0)).expect("coupé");
                std::hint::black_box(split);
            }
            let split_only = cycles() - t0;
            let mut split_layout = 0;
            let mut reorder_only = 0;
            for i in 5000..5200 {
                let split = split_sections(&job(&mixed(i), 400.0)).expect("coupé");
                let t0 = cycles();
                let g = ui.fonts_mut(|f| f.layout_job(split));
                split_layout += cycles() - t0;
                let t0 = cycles();
                std::hint::black_box(reorder(&g));
                reorder_only += cycles() - t0;
            }
            eprintln!("mise en page du job coupé : {} cycles/message", split_layout / 200);
            eprintln!("reorder seul : {} cycles/message", reorder_only / 200);
            eprintln!("needs_bidi : {} cycles/message ({hits} positifs)", filter / 1000);
            eprintln!("mise en page latin : {} cycles/message", plain_latin / 1000);
            eprintln!("mise en page mixte seule : {} cycles/message", plain_mixed / 200);
            eprintln!("split + mise en page + reorder : {} cycles/message", bidi_mixed / 200);
            eprintln!("split_sections seul : {} cycles/message", split_only / 200);
        });
        f.textures_delta.clear();
    }
}
