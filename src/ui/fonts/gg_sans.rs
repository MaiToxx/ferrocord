//! gg sans, quand l'utilisateur l'a installée dans Windows.
//!
//! Ferrocord ne fournit pas cette police (elle n'est pas libre) : il la lit
//! seulement, en place, parmi les polices installées de Windows (valeurs du
//! registre, puis dossier des polices de l'utilisateur). Le fichier est
//! projeté en mémoire comme les autres polices du système : rien n'est copié,
//! écrit ni envoyé, aucun chemin n'est consigné. Sans elle, rien ne change :
//! Figtree reste la police de l'interface.
//!
//! La ligne de base et l'interligne se calculent sur les tables du fichier,
//! sans aucune métrique codée en dur (voir [`baseline_offset`]).

use super::{read, Bytes, MAX_FONT_BYTES};
use crate::look::{sfnt_facts, LineMetrics, SfntFacts};
use std::path::{Component, Path, PathBuf};

/// Nom de famille attendu (casse ignorée).
const FAMILY: &str = "gg sans";
/// Clé du registre des polices installées (machine, puis utilisateur).
#[cfg(windows)]
const FONTS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";
/// Graisses retenues.
const WEIGHTS: [u16; 4] = [400, 500, 600, 700];

/// Un fichier retenu.
#[derive(Clone)]
pub(super) struct File {
    pub bytes: Bytes,
    pub lines: LineMetrics,
}

/// Une face de la famille d'interface : quel fichier, et à quelle graisse
/// l'axe `wght` d'un fichier variable est réglé.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slot {
    pub file: usize,
    pub wght: Option<f32>,
}

/// gg sans, telle que Windows la fournit.
#[derive(Clone)]
pub(super) struct GgSans {
    pub files: Vec<File>,
    pub regular: Slot,
    pub medium: Slot,
    pub demi: Slot,
    pub bold: Slot,
    pub italic: Option<Slot>,
    pub bold_italic: Option<Slot>,
    /// Décalage vertical de Consolas (fraction du corps) pour que le code en
    /// ligne se pose sur la ligne de base de gg sans.
    pub code_y: Option<f32>,
}

impl GgSans {
    /// Nombre de faces distinctes retenues (pour le journal).
    pub fn faces(&self) -> usize {
        let mut seen: Vec<Slot> = Vec::new();
        for s in [Some(self.regular), Some(self.medium), Some(self.demi), Some(self.bold), self.italic, self.bold_italic].into_iter().flatten() {
            if !seen.contains(&s) {
                seen.push(s);
            }
        }
        seen.len()
    }

    /// Fichier de la face normale (ses métriques servent de référence).
    pub fn lines(&self) -> LineMetrics {
        self.files[self.regular.file].lines
    }

    /// Place du code en ligne : voir [`code_offset`].
    pub fn with_code(mut self, code: Option<&[u8]>) -> Self {
        self.code_y = code.and_then(sfnt_facts).map(|c| code_offset(&self.lines(), &c.lines));
        self
    }

    /// Interligne « normal » d'une page pour `size` points, quand il diffère de
    /// plus d'un demi-point de la hauteur de ligne d'egui.
    pub fn natural_leading(&self, size: f32) -> Option<f32> {
        natural_leading(&self.lines(), size)
    }
}

// ---------------------------------------------------------------------------
// Métriques.

/// Ascendante, descendante (positive) et interligne qu'epaint retient pour une
/// police : ceux de `hhea`, ou ceux de `OS/2` si le bit 7 est posé, ou à défaut
/// ceux de `OS/2` quand `hhea` est vide. Unités de la police.
fn epaint_lines(m: &LineMetrics) -> (f32, f32, f32) {
    let typo = (f32::from(m.typo[0]), -f32::from(m.typo[1]), f32::from(m.typo[2]));
    if m.use_typo {
        return typo;
    }
    if m.hhea[0] == 0 && m.hhea[1] == 0 {
        return if m.typo[0] != 0 || m.typo[1] != 0 { typo } else { (f32::from(m.win[0]), f32::from(m.win[1]), 0.0) };
    }
    (f32::from(m.hhea[0]), -f32::from(m.hhea[1]), f32::from(m.hhea[2]))
}

/// Ascendante, descendante (positive) et interligne du texte d'une page sous
/// Windows : `OS/2` Win, ou les valeurs typographiques si le bit 7 est posé.
fn page_lines(m: &LineMetrics) -> (f32, f32, f32) {
    if m.use_typo {
        (f32::from(m.typo[0]), -f32::from(m.typo[1]), f32::from(m.typo[2]))
    } else {
        (f32::from(m.win[0]), f32::from(m.win[1]), f32::from(m.hhea[2]))
    }
}

/// Décalage vertical (fraction du corps, vers le bas) qui pose la ligne de base
/// d'egui sur celle d'une page.
///
/// Dans une ligne de hauteur L, une page place la ligne de base à
/// `(L - (A + D)) / 2 + A` ; egui, qui centre le texte dans la hauteur de ligne,
/// à `a + (L - (a + d + g)) / 2`, avec les métriques d'epaint (`a`, `d`, `g`).
/// L s'élimine : l'écart vaut `((A - D) - (a - d - g)) / 2`.
pub(super) fn baseline_offset(m: &LineMetrics) -> f32 {
    let (page_a, page_d, _) = page_lines(m);
    let (a, d, g) = epaint_lines(m);
    ((page_a - page_d) - (a - d - g)) / 2.0 / f32::from(m.units_per_em)
}

/// Décalage de la police du code pour que sa ligne de base d'egui tombe sur
/// celle de la police d'interface décalée par [`baseline_offset`] : la ligne de
/// base de la page, `(A - D) / 2` sous le milieu de la ligne, moins celle que
/// le code aurait sans décalage.
pub(super) fn code_offset(interface: &LineMetrics, code: &LineMetrics) -> f32 {
    let (page_a, page_d, _) = page_lines(interface);
    let (a, d, g) = epaint_lines(code);
    (page_a - page_d) / 2.0 / f32::from(interface.units_per_em) - (a - d - g) / 2.0 / f32::from(code.units_per_em)
}

/// Interligne normal d'une page (`A + D + interligne`) pour `size` points ;
/// `None` quand il tombe à un demi-point près sur la hauteur de ligne d'egui.
pub(super) fn natural_leading(m: &LineMetrics, size: f32) -> Option<f32> {
    let scale = size / f32::from(m.units_per_em);
    let (page_a, page_d, page_g) = page_lines(m);
    let (a, d, g) = epaint_lines(m);
    let natural = (page_a + page_d + page_g) * scale;
    ((natural - (a + d + g) * scale).abs() > 0.5).then_some(natural)
}

// ---------------------------------------------------------------------------
// Détection.

/// Fichiers désignés par des paires (nom, donnée) des valeurs du registre :
/// le nom commence par « gg sans » (casse ignorée) ; la donnée est un chemin
/// complet, ou un nom de fichier relatif au dossier des polices de Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn registry_files(entries: &[(String, String)], fonts_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for (name, data) in entries {
        if !name.trim_start().to_lowercase().starts_with(FAMILY) {
            continue;
        }
        let path = PathBuf::from(data.trim());
        let path = if path.is_absolute() {
            // Chemin complet : sans « .. » ni partage réseau (UNC).
            let unc = matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::UNC(..) | std::path::Prefix::VerbatimUNC(..)));
            if unc || path.components().any(|c| matches!(c, Component::ParentDir)) {
                continue;
            }
            path
        } else if path.components().all(|c| matches!(c, Component::Normal(_))) && !path.as_os_str().is_empty() {
            match fonts_dir {
                Some(dir) => dir.join(path),
                None => continue,
            }
        } else {
            continue;
        };
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Valeurs « gg sans » des polices installées (machine, puis utilisateur).
#[cfg(windows)]
fn registry_entries() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for hive in [windows_registry::LOCAL_MACHINE, windows_registry::CURRENT_USER] {
        let Ok(values) = hive.open(FONTS_KEY).and_then(|k| k.values().map(|v| v.collect::<Vec<_>>())) else { continue };
        for (name, value) in values {
            if name.trim_start().to_lowercase().starts_with(FAMILY)
                && let Ok(data) = String::try_from(value)
            {
                out.push((name, data));
            }
        }
    }
    out
}

/// Fichiers du dossier des polices de l'utilisateur, en repli quand le registre ne dit rien.
#[cfg_attr(not(windows), allow(dead_code))]
fn user_dir_files() -> Vec<PathBuf> {
    let Some(dir) = crate::look::user_font_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf")))
        .collect()
}

/// Les fichiers `paths` lus, gardés s'ils sont bien de la famille.
#[cfg_attr(not(windows), allow(dead_code))]
fn read_files(paths: &[PathBuf]) -> Vec<(Bytes, SfntFacts)> {
    paths
        .iter()
        .filter_map(|p| {
            let bytes = read(Path::new(""), &p.to_string_lossy(), MAX_FONT_BYTES)?;
            let facts = sfnt_facts((*bytes).as_ref())?;
            is_family(&facts).then_some((bytes, facts))
        })
        .collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_family(facts: &SfntFacts) -> bool {
    facts.family.trim().eq_ignore_ascii_case(FAMILY)
}

/// gg sans installée, ou `None`. À appeler sur le fil « polices » seulement.
#[cfg(windows)]
pub(super) fn detect(fonts_dir: Option<&Path>) -> Option<GgSans> {
    let mut found = read_files(&registry_files(&registry_entries(), fonts_dir));
    if assemble(&found).is_none() {
        found = read_files(&user_dir_files());
    }
    let gg = assemble(&found);
    match &gg {
        Some(g) => log::info!("gg sans : trouvée, {} faces", g.faces()),
        None => log::info!("gg sans : absente"),
    }
    gg
}

#[cfg(not(windows))]
pub(super) fn detect(_fonts_dir: Option<&Path>) -> Option<GgSans> {
    None
}

/// Range les fichiers lus : graisses 400, 500, 600 et 700 (la plus proche à
/// défaut), italiques s'il y en a. Sans la normale, `None`.
pub(super) fn assemble(found: &[(Bytes, SfntFacts)]) -> Option<GgSans> {
    let mut files: Vec<File> = Vec::new();
    // (graisse, italique, variable, rang du fichier), un seul par (graisse, pente).
    let mut kept: Vec<(u16, bool, bool, usize)> = Vec::new();
    for (bytes, facts) in found.iter().filter(|(_, f)| is_family(f)) {
        let variable = facts.variable;
        if !variable && !WEIGHTS.contains(&facts.weight) {
            continue;
        }
        if kept.iter().any(|(w, i, v, _)| *i == facts.italic && (*w == facts.weight || *v || variable)) {
            continue;
        }
        files.push(File { bytes: bytes.clone(), lines: facts.lines });
        kept.push((facts.weight, facts.italic, variable, files.len() - 1));
    }
    let pick = |target: u16, italic: bool| -> Option<Slot> {
        let same: Vec<_> = kept.iter().filter(|(_, i, _, _)| *i == italic).collect();
        if let Some((_, _, _, file)) = same.iter().find(|(_, _, v, _)| *v) {
            return Some(Slot { file: *file, wght: Some(f32::from(target)) });
        }
        // La plus proche ; à égalité, vers le bas pour 500 et vers le haut pour 600.
        same.iter()
            .min_by_key(|(w, _, _, _)| (w.abs_diff(target), if target <= 500 { *w } else { u16::MAX - *w }))
            .map(|(_, _, _, file)| Slot { file: *file, wght: None })
    };
    // Sans la normale (ou un fichier variable), la police actuelle reste : aucune graisse ne la remplace.
    kept.iter().find(|(w, i, v, _)| !*i && (*w == 400 || *v))?;
    let regular = pick(400, false)?;
    let bold = pick(700, false).unwrap_or(regular);
    let italic = pick(400, true);
    let gg = GgSans {
        medium: pick(500, false).unwrap_or(regular),
        demi: pick(600, false).unwrap_or(bold),
        bold_italic: if italic.is_some() { pick(700, true) } else { None },
        files,
        regular,
        bold,
        italic,
        code_y: None,
    };
    Some(gg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{test_font, TestFont};
    use std::sync::Arc;

    const LINES: LineMetrics = LineMetrics { units_per_em: 1000, hhea: [900, -300, 0], typo: [800, -200, 100], win: [1000, 250], use_typo: false };

    fn font(family: &str, preferred: bool, weight: u16, italic: bool, lines: LineMetrics) -> Vec<u8> {
        test_font(&TestFont { family, preferred, weight, italic, variable: false, lines })
    }

    fn found(files: &[Vec<u8>]) -> Vec<(Bytes, SfntFacts)> {
        files.iter().filter_map(|f| Some((Arc::new(f.clone()) as Bytes, sfnt_facts(f)?))).collect()
    }

    #[test]
    fn family_is_read_from_id_16_then_1_and_other_families_are_refused() {
        for preferred in [true, false] {
            let facts = sfnt_facts(&font("GG Sans", preferred, 400, false, LINES)).unwrap();
            assert!(is_family(&facts), "identifiant {}", if preferred { 16 } else { 1 });
        }
        for other in ["gg sans Mono", "Figtree", "gg sansa"] {
            assert!(!is_family(&sfnt_facts(&font(other, true, 400, false, LINES)).unwrap()), "{other}");
        }
    }

    #[test]
    fn weights_and_italics_are_filed() {
        let files: Vec<Vec<u8>> = [(400, false), (500, false), (600, false), (700, false), (400, true), (700, true)].iter().map(|(w, i)| font("gg sans", true, *w, *i, LINES)).collect();
        let gg = assemble(&found(&files)).unwrap();
        let weight_of = |s: Slot| sfnt_facts((*gg.files[s.file].bytes).as_ref()).map(|f| (f.weight, f.italic)).unwrap();
        assert_eq!(weight_of(gg.regular), (400, false));
        assert_eq!(weight_of(gg.medium), (500, false));
        assert_eq!(weight_of(gg.demi), (600, false));
        assert_eq!(weight_of(gg.bold), (700, false));
        assert_eq!(weight_of(gg.italic.unwrap()), (400, true));
        assert_eq!(weight_of(gg.bold_italic.unwrap()), (700, true));
        assert_eq!(gg.faces(), 6);
    }

    #[test]
    fn a_missing_weight_takes_the_nearest_and_no_regular_fails() {
        let only = |ws: &[u16]| assemble(&found(&ws.iter().map(|w| font("gg sans", true, *w, false, LINES)).collect::<Vec<_>>()));
        // 500 → 400, 600 → 700.
        let gg = only(&[400, 700]).unwrap();
        assert_eq!((gg.medium, gg.demi, gg.italic), (gg.regular, gg.bold, None));
        assert_ne!(gg.regular, gg.bold);
        // Sans la 400 : détection ratée, la police actuelle reste.
        assert!(only(&[500, 600, 700]).is_none());
        assert!(only(&[]).is_none());
        // Un fichier d'une autre famille ou d'une graisse hors liste est ignoré.
        let files = [font("gg sans", true, 400, false, LINES), font("Figtree", true, 700, false, LINES), font("gg sans", true, 300, false, LINES)];
        assert_eq!(assemble(&found(&files)).unwrap().faces(), 1);
    }

    #[test]
    fn a_variable_file_serves_every_weight() {
        let var = test_font(&TestFont { family: "gg sans", preferred: true, weight: 400, italic: false, variable: true, lines: LINES });
        let gg = assemble(&found(&[var])).unwrap();
        assert_eq!([gg.regular.wght, gg.medium.wght, gg.demi.wght, gg.bold.wght], [Some(400.0), Some(500.0), Some(600.0), Some(700.0)]);
        assert_eq!(gg.files.len(), 1);
    }

    #[test]
    fn broken_files_are_refused_without_panic() {
        let good = font("gg sans", true, 400, false, LINES);
        for cut in 0..good.len() {
            let _ = sfnt_facts(&good[..cut]);
        }
        assert!(sfnt_facts(&good[..good.len() - 1]).is_none(), "table `name` tronquée");
        assert!(sfnt_facts(b"ttcf\0\x01\0\0\0\0\0\0").is_none(), "collection");
        assert!(sfnt_facts(&[]).is_none());
        // Table hors du fichier.
        let mut bad = good.clone();
        bad[12 + 8..12 + 12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(sfnt_facts(&bad).is_none());
        // Corps de la police nul.
        let zero = LineMetrics { units_per_em: 0, ..LINES };
        assert!(sfnt_facts(&font("gg sans", true, 400, false, zero)).is_none());
    }

    #[test]
    fn registry_values_become_files() {
        let windows = Path::new(r"C:\Windows\Fonts");
        let entries: Vec<(String, String)> = [
            ("gg sans Regular (TrueType)", "ggsans-Regular.ttf"),
            ("GG SANS Bold (TrueType)", r"C:\Users\moi\AppData\Local\Microsoft\Windows\Fonts\ggsans-Bold.ttf"),
            ("gg sans Medium (TrueType)", r"..\evasion.ttf"),
            ("gg sans Light (TrueType)", r"C:\Windows\Fonts\..\evasion.ttf"),
            ("gg sans Thin (TrueType)", r"\\serveur\partage\ggsans-Thin.ttf"),
            ("Segoe UI (TrueType)", "segoeui.ttf"),
            ("gg sans Doublon", "ggsans-Regular.ttf"),
        ]
        .iter()
        .map(|(n, d)| ((*n).to_string(), (*d).to_string()))
        .collect();
        assert_eq!(registry_files(&entries, Some(windows)), [windows.join("ggsans-Regular.ttf"), PathBuf::from(r"C:\Users\moi\AppData\Local\Microsoft\Windows\Fonts\ggsans-Bold.ttf")]);
        assert!(registry_files(&entries[..1], None).is_empty(), "nom relatif sans dossier des polices");
    }

    /// Métriques synthétiques : le décalage est celui du calcul à la main.
    #[test]
    fn baseline_offset_follows_the_tables() {
        // hhea (900, 300, 0) pour epaint ; page : Win (1000, 250) → ((1000 - 250) - (900 - 300 - 0)) / 2 = 75.
        assert!((baseline_offset(&LINES) - 0.075).abs() < 1e-6);
        // Bit 7 : les deux côtés lisent les valeurs typographiques (800, 200, 100) :
        // ((800 - 200) - (800 - 200 - 100)) / 2 = 50.
        let typo = LineMetrics { use_typo: true, ..LINES };
        assert!((baseline_offset(&typo) - 0.050).abs() < 1e-6);
        // Mêmes métriques des deux côtés, sans interligne : aucun décalage.
        let same = LineMetrics { units_per_em: 2048, hhea: [1900, -500, 0], typo: [1900, -500, 0], win: [1900, 500], use_typo: false };
        assert_eq!(baseline_offset(&same), 0.0);
        // `hhea` vide : epaint prend les valeurs typographiques.
        let empty = LineMetrics { hhea: [0, 0, 0], ..LINES };
        assert!((baseline_offset(&empty) - ((1000.0 - 250.0) - (800.0 - 200.0 - 100.0)) / 2000.0).abs() < 1e-6);
    }

    #[test]
    fn code_sits_on_the_interface_baseline() {
        let code = LineMetrics { units_per_em: 2000, hhea: [1500, -500, 0], typo: [0; 3], win: [0; 2], use_typo: false };
        // Ligne de base de la page : (1000 - 250) / 2 = 375 / 1000 ; celle du code sans décalage : (1500 - 500) / 2 / 2000 = 250 / 1000.
        assert!((code_offset(&LINES, &code) - 0.125).abs() < 1e-6);
        // Interface et code identiques : la ligne de base d'egui est déjà la bonne.
        let same = LineMetrics { units_per_em: 1000, hhea: [900, -300, 0], typo: [900, -300, 0], win: [900, 300], use_typo: false };
        assert_eq!(code_offset(&same, &same), baseline_offset(&same));
    }

    /// Consolas prend le décalage `code_y` calculé sur gg sans ; sans lui, la constante.
    #[test]
    fn definitions_take_code_y_for_the_code_font() {
        let code = LineMetrics { units_per_em: 2000, hhea: [1500, -500, 0], typo: [0; 3], win: [0; 2], use_typo: false };
        let code_file = font("Consolas", true, 400, false, code);
        let gg = assemble(&found(&[font("gg sans", true, 400, false, LINES)])).unwrap().with_code(Some(&code_file));
        let mut files: [Option<Bytes>; super::super::N] = Default::default();
        files[super::super::CODE] = Some(Arc::new(code_file) as Bytes);
        let (with, _) = super::super::definitions_with(files.clone(), true, Some(&gg));
        assert!((with.font_data["segoe-6"].tweak.y_offset_factor - 0.125).abs() < 1e-6);
        let (without, _) = super::super::definitions_with(files, true, None);
        assert!((without.font_data["segoe-6"].tweak.y_offset_factor - 0.19).abs() < 1e-6);
    }

    #[test]
    fn gg_sans_leads_the_interface_families_with_figtree_behind() {
        use eframe::egui::FontFamily;
        let files: Vec<Vec<u8>> = [(400, false), (700, false), (400, true)].iter().map(|(w, i)| font("gg sans", true, *w, *i, LINES)).collect();
        let gg = assemble(&found(&files)).unwrap();
        let (defs, real) = super::super::definitions_with(Default::default(), true, Some(&gg));
        assert_eq!(real, super::super::Real { bold: true, italic: true });
        for family in [FontFamily::Proportional, FontFamily::Name(super::super::MEDIUM.into()), FontFamily::Name(super::super::DEMI.into()), FontFamily::Name(super::super::BOLD.into()), FontFamily::Name(super::super::ITALIC.into()), FontFamily::Name(super::super::BOLD_ITALIC.into())] {
            let chain = &defs.families[&family];
            assert!(chain[0].starts_with("gg-sans-"), "{family:?} : gg sans en tête");
            assert!(chain[1].starts_with("figtree-"), "{family:?} : Figtree derrière");
            let tweak = &defs.font_data[&chain[0]].tweak;
            assert!((tweak.y_offset_factor - baseline_offset(&LINES)).abs() < 1e-6, "ligne de base posée sur les tables");
        }
        // Sonde de `route_marks` : gg sans seule, pour qu'un diacritique absent de gg sans bascule.
        let solo = &defs.families[&super::super::solo()];
        assert_eq!(solo.len(), 1);
        assert!(solo[0].starts_with("gg-sans-"));
        // La demi-grasse retombe sur la grasse, la moyenne sur la normale.
        assert_eq!(defs.families[&FontFamily::Name(super::super::MEDIUM.into())][0], defs.families[&FontFamily::Proportional][0]);
        assert_eq!(defs.families[&FontFamily::Name(super::super::DEMI.into())][0], defs.families[&FontFamily::Name(super::super::BOLD.into())][0]);
        // Les polices de nom prennent la demi-grasse de gg sans derrière leur propre fichier.
        let named = super::super::NAMES.iter().map(super::super::NameFont::family).find(|f| *f != super::super::demi()).unwrap();
        assert_eq!(defs.families[&named][0], defs.families[&super::super::demi()][0]);
        // Police du système : gg sans n'y est pas.
        let (defs, _) = super::super::definitions_with(Default::default(), false, Some(&gg));
        assert!(defs.font_data.keys().all(|k| !k.starts_with("gg-sans-")));
        // Sans gg sans : les familles d'aujourd'hui.
        let (plain, _) = super::super::definitions_with(Default::default(), true, None);
        let (old, _) = super::super::definitions(Default::default(), true);
        assert_eq!(plain.families, old.families);
        assert!(plain.font_data.keys().all(|k| !k.starts_with("gg-sans-")));
    }

    #[test]
    fn family_name_and_leading_without_gg_sans() {
        use super::super::{body_leading, interface_name};
        assert_eq!([interface_name(true, true), interface_name(true, false), interface_name(false, true), interface_name(false, false)], ["gg sans", "figtree", "segoe", "segoe"]);
        // Interligne imposé par le thème (22 points) : toujours lui ; sinon, sans gg sans, celui d'egui.
        assert_eq!(body_leading(Some(22.0), 13.0), Some(22.0));
        assert_eq!(body_leading(None, 13.0), None);
    }

    #[test]
    fn natural_leading_is_left_to_the_chosen_font() {
        let files: Vec<Vec<u8>> = vec![font("gg sans", true, 400, false, LINES)];
        let gg = assemble(&found(&files)).unwrap();
        let on = super::super::leading_of(true, false, Some(&gg), 12.0);
        assert!(on.is_some_and(|v| (v - 15.0).abs() < 1e-4));
        assert_eq!(super::super::leading_of(true, true, Some(&gg), 12.0), None, "police choisie : gg sans non affichée");
        assert_eq!(super::super::leading_of(false, false, Some(&gg), 12.0), None, "police du système");
        assert_eq!(super::super::leading_of(true, false, None, 12.0), None);
    }

    #[test]
    fn natural_leading_only_when_it_differs() {
        // Page : (1000 + 250 + 0) / 1000 ; egui : (900 + 300) / 1000 → 15 points contre 14,4 à 12 points.
        assert!(natural_leading(&LINES, 12.0).is_some_and(|v| (v - 15.0).abs() < 1e-4));
        // Écart sous le demi-point : rien.
        let close = LineMetrics { win: [900, 300], ..LINES };
        assert_eq!(natural_leading(&close, 12.0), None);
        // Bit 7 : l'interligne de la police entre dans la page : (800 + 200 + 100) contre (800 + 200 + 100) chez epaint.
        assert_eq!(natural_leading(&LineMetrics { use_typo: true, ..LINES }, 12.0), None);
    }
}

/// Mesure (à lancer à la main : `cargo test --lib -- --ignored --nocapture detection_cycles`) :
/// cycles du fil pour la détection, 15 passes, cas « absente » comme « trouvée ».
#[cfg(all(test, windows))]
mod mesure {
    #[test]
    #[ignore = "mesure à la main"]
    fn detection_cycles() {
        let dir = std::env::var_os("SystemRoot").map(|r| std::path::PathBuf::from(r).join("Fonts"));
        let mut v: Vec<u64> = (0..15)
            .map(|_| {
                let t = crate::voice::sante::cycles();
                let g = super::detect(dir.as_deref());
                let c = crate::voice::sante::cycles() - t;
                std::hint::black_box(&g);
                c
            })
            .collect();
        v.sort_unstable();
        eprintln!("detection_cycles : minimum {} médiane {} maximum {} (trouvée : {})", v[0], v[7], v[14], super::detect(dir.as_deref()).is_some());
    }
}
