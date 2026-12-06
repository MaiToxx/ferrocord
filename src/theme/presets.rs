//! Préréglages fournis. Rouille est le thème d'origine, valeur pour valeur.

use super::{AvatarShape, FontFace, Clock, Colors, Density, Layout, Avatars, MediaLoad, MembersPanel, MessageMode, RailStyle, Shapes, Spacing, StatusDots, TitleBar, Tokens, TypingSignal, Typography, Markdown};
use crate::i18n::{t, Lang, Text};
use eframe::egui::Color32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Calqué sur le thème « Dark » du client de bureau : le préréglage par défaut.
    Sombre,
    /// Calqué sur « Ash » (le thème sombre d'avant 2025).
    Cendre,
    /// Calqué sur « Onyx » (noir).
    Onyx,
    Rouille,
    Minuit,
    Clair,
    Contraste,
    Compact,
    Aere,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Preset {
    pub const ALL: [Preset; 9] = [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere];
    /// Préréglage d'une installation neuve (aucun `theme.toml`).
    pub const DEFAULT: Preset = Preset::Sombre;

    /// Nom dans `theme.toml` (`base = "…"`).
    pub fn key(self) -> &'static str {
        match self {
            Preset::Sombre => "sombre",
            Preset::Cendre => "cendre",
            Preset::Onyx => "onyx",
            Preset::Rouille => "rouille",
            Preset::Minuit => "minuit",
            Preset::Clair => "clair",
            Preset::Contraste => "contraste",
            Preset::Compact => "compact",
            Preset::Aere => "aere",
        }
    }

    /// Nom affiché.
    pub fn name(self) -> Text {
        match self {
            Preset::Sombre => t::PRESET_SOMBRE,
            Preset::Cendre => t::PRESET_CENDRE,
            Preset::Onyx => t::PRESET_ONYX,
            Preset::Rouille => t::PRESET_ROUILLE,
            Preset::Minuit => t::PRESET_MINUIT,
            Preset::Clair => t::PRESET_CLAIR,
            Preset::Contraste => t::PRESET_CONTRASTE,
            Preset::Compact => t::PRESET_COMPACT,
            Preset::Aere => t::PRESET_AERE,
        }
    }

    pub fn label(self, lang: Lang) -> &'static str {
        self.name().get(lang)
    }

    /// Accepte la clé du fichier ou le libellé (dans l'une des langues),
    /// sans tenir compte de la casse.
    pub fn from_name(name: &str) -> Option<Preset> {
        let n = name.trim().to_lowercase();
        Self::ALL.into_iter().find(|p| p.key() == n || Lang::ALL.iter().any(|l| p.label(*l).to_lowercase() == n))
    }

    /// Préréglage calqué sur le client de bureau (géométrie de `discord()`).
    pub(super) fn calque(self) -> bool {
        matches!(self, Preset::Sombre | Preset::Cendre | Preset::Onyx | Preset::Clair)
    }

    /// Préréglage dont les couleurs sont celles relevées sur le client (Sombre,
    /// Onyx, Clair) : Cendre garde les siennes, qui sont celles d'avant ce relevé.
    pub(super) fn exact(self) -> bool {
        matches!(self, Preset::Sombre | Preset::Onyx | Preset::Clair)
    }

    pub fn tokens(self) -> Tokens {
        let mut t = if self.calque() { discord() } else { rouille() };
        t.base = self;
        self.paint(&mut t);
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 2 (avant les
    /// préréglages calqués) : la géométrie de Rouille. Les jetons nés depuis
    /// ont leur valeur de Rouille, celle qu'un tel fichier reçoit à la lecture.
    pub(super) fn tokens_v2(self) -> Tokens {
        let mut t = rouille();
        (t.shapes.rail, t.shapes.rail_selected) = V3_RAIL;
        t.layout.status_dots = StatusDots::Shown;
        t.base = self;
        self.paint(&mut t);
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 3 : celui
    /// d'aujourd'hui, avec les pastilles rondes du rail (carrées arrondies une
    /// fois ouvertes) des préréglages à la géométrie de Rouille.
    pub(super) fn tokens_v3(self) -> Tokens {
        let mut t = self.tokens_v4();
        if matches!(self, Preset::Rouille | Preset::Minuit | Preset::Contraste) {
            (t.shapes.rail, t.shapes.rail_selected) = V3_RAIL;
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 13 : celui d'aujourd'hui, avec les
    /// valeurs d'avant le gabarit commun des préréglages calqués (lot L00) : aplat critique de
    /// Clair calculé, texte des boutons secondaires d'Onyx à `#fbfbfb` (posé par `paint`) et barre de ses citations (de `discord()`),
    /// surface la plus haute absente (transparente) de Sombre, Onyx et Clair.
    pub(super) fn tokens_v13(self) -> Tokens {
        let mut t = self.tokens();
        if self.exact() {
            t.colors.highest_bg = Color32::TRANSPARENT;
        }
        match self {
            Preset::Clair => t.colors.danger_bg = Color32::TRANSPARENT,
            Preset::Onyx => {
                t.colors.button_text = rgb(0xfbfbfb);
                t.markdown.quote_bar = rgb(0x4e5058);
            }
            _ => {}
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 12 : celui de la version 13, avec les
    /// valeurs d'avant les écarts du banc de comparaison (passe 1) : marges du panneau utilisateur
    /// de 10 dans les préréglages calqués.
    pub(super) fn tokens_v12(self) -> Tokens {
        let mut t = self.tokens_v13();
        if self.calque() {
            (t.spacing.user_bar_x, t.spacing.user_bar_y) = (10.0, 10.0);
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 11 : celui de la version 12,
    /// avec les valeurs d'avant le relevé de la colonne des salons, de la discussion, de la
    /// saisie et des membres sur le client : embeds de 520 au plus et titres de groupe des
    /// membres de 40 dans les préréglages calqués.
    pub(super) fn tokens_v11(self) -> Tokens {
        let mut t = self.tokens_v12();
        if self.calque() {
            t.layout.embed_width = 520.0;
            t.spacing.member_header = 40.0;
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 10 : celui de la version 11,
    /// avec les valeurs d'avant le relevé de la page Amis sur le client : marge haute du
    /// rail de 12 dans les préréglages calqués ; pour Onyx, les fonds de survol et de ligne
    /// choisie, et les couleurs de statut de Rouille.
    pub(super) fn tokens_v10(self) -> Tokens {
        let mut t = self.tokens_v11();
        if !self.calque() {
            return t;
        }
        t.spacing.rail_y = 12.0;
        if self == Preset::Onyx {
            let r = rouille();
            let c = &mut t.colors;
            c.selected = rgb(0x202024);
            c.row_hover = rgb(0x151518);
            c.hover = Color32::from_white_alpha(10);
            (c.online, c.idle, c.dnd, c.offline) = (r.colors.online, r.colors.idle, r.colors.dnd, r.colors.offline);
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 9 : celui d'aujourd'hui,
    /// avec les textes et les menus de Cendre d'avant leur relevé sur le client.
    pub(super) fn tokens_v9(self) -> Tokens {
        let mut t = self.tokens_v10();
        if self == Preset::Cendre {
            let c = &mut t.colors;
            c.text = rgb(0xdbdee1);
            c.text_strong = rgb(0xf2f3f5);
            c.muted = rgb(0xb5bac1);
            c.faint = rgb(0xa2a7b0);
            c.link = rgb(0x00a8fc);
            c.danger = rgb(0xfb8389);
            c.menu_bg = rgb(0x111214);
            // Ligne de menu survolée : aplat d'accent, comme dans « Ash ».
            c.menu_hover = c.accent;
            c.danger_bg = Color32::TRANSPARENT;
            c.channel_idle = rgb(0x949ba4);
            t.markdown.spoiler = rgb(0x1e1f22);
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 8 : celui
    /// d'aujourd'hui, avec les valeurs d'avant le relevé du fil de discussion
    /// et de la zone de saisie dans les préréglages calqués : bloc de code à
    /// 8 de marge (et rayon 6 sauf Cendre), retrait des listes de 20, retrait
    /// du mode compact de 48, retrait vertical de la saisie de 14.
    pub(super) fn tokens_v8(self) -> Tokens {
        let mut t = self.tokens_v9();
        if !self.calque() {
            return t;
        }
        (t.markdown.code_pad, t.markdown.list_indent) = (8.0, 20.0);
        (t.spacing.compact_indent, t.spacing.composer_inner_y) = (48.0, 14.0);
        if self.exact() {
            t.markdown.code_radius = 6.0;
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 7 : celui
    /// d'aujourd'hui, avec les valeurs d'avant le relevé des menus, fenêtres et
    /// ombres (Sombre, Onyx, Clair) : le jeton `window_bg` n'existait pas
    /// (transparent, donc le fond d'avant), le fond des boutons de Sombre et
    /// l'ombre étaient ceux d'avant.
    pub(super) fn tokens_v7(self) -> Tokens {
        let mut t = self.tokens_v8();
        if !self.exact() {
            return t;
        }
        let c = &mut t.colors;
        c.window_bg = Color32::TRANSPARENT;
        match self {
            Preset::Sombre => {
                c.button_bg = rgb(0x2c2c31);
                c.shadow = Color32::from_black_alpha(140);
            }
            Preset::Onyx => c.shadow = Color32::from_black_alpha(160),
            _ => c.shadow = Color32::from_black_alpha(46),
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 6 : celui de la
    /// version 7, avec les valeurs d'avant le relevé exact du client dans
    /// les préréglages calqués (Sombre, Onyx, Clair pour les couleurs ; tous
    /// pour les largeurs et la marge des messages). Les jetons `panel_bg` et
    /// `danger_bg` n'existaient pas : transparents, donc calculés.
    pub(super) fn tokens_v6(self) -> Tokens {
        let mut t = self.tokens_v7();
        if !self.calque() {
            return t;
        }
        (t.layout.channels_width, t.layout.members_width, t.spacing.message_right) = (240.0, 240.0, 48.0);
        let r = rouille();
        let (c, m) = (&mut t.colors, &mut t.markdown);
        (c.panel_bg, c.danger_bg) = (Color32::TRANSPARENT, Color32::TRANSPARENT);
        match self {
            Preset::Sombre => {
                c.selected = rgb(0x29292e);
                c.row_hover = rgb(0x1f1f23);
                c.text = rgb(0xdfe0e2);
                c.danger = rgb(0xfa777c);
                c.hover = Color32::from_white_alpha(8);
                c.scrim = Color32::from_black_alpha(217);
                c.panel_border = Color32::from_white_alpha(20);
                (c.link, c.focus, c.online, c.idle, c.dnd, c.offline) = (r.colors.link, r.colors.focus, r.colors.online, r.colors.idle, r.colors.dnd, r.colors.offline);
                m.code_bg = rgb(0x121214);
                m.mention_bg = r.markdown.mention_bg;
                m.mention_text = rgb(0xc9cdfb);
                m.mention_row = r.markdown.mention_row;
                m.spoiler = rgb(0x2e2e33);
                (m.quote_bar, m.keyword, m.string, m.number, m.comment) = (r.markdown.quote_bar, r.markdown.keyword, r.markdown.string, r.markdown.number, r.markdown.comment);
            }
            Preset::Onyx => {
                (c.bg1, c.bg2, c.bg3) = (rgb(0x070709), rgb(0x0a0a0c), rgb(0x131416));
                c.text = rgb(0xdfe0e2);
                c.text_strong = rgb(0xfbfbfb);
                c.muted = rgb(0xaaaab1);
                c.danger = rgb(0xfa777c);
                c.link = r.colors.link;
                c.panel_border = Color32::from_white_alpha(20);
                c.menu_bg = rgb(0x131416);
                c.channel_idle = rgb(0x82838b);
            }
            Preset::Clair => {
                (c.bg0, c.bg1, c.bg2, c.bg3) = (rgb(0xe3e5e8), rgb(0xf2f3f5), rgb(0xffffff), rgb(0xebedef));
                c.border = rgb(0xd0d2d6);
                c.selected = rgb(0xd7d9dc);
                c.row_hover = rgb(0xe1e3e6);
                c.menu_hover = rgb(0xe1e3e6);
                c.text = rgb(0x313338);
                c.text_strong = rgb(0x060607);
                c.muted = rgb(0x4e5058);
                c.danger = rgb(0xad2222);
                c.link = rgb(0x0068e0);
                c.scrim = Color32::from_black_alpha(120);
                (c.online, c.dnd, c.offline) = (rgb(0x248046), rgb(0xc62828), rgb(0x747780));
                c.channel_idle = rgb(0x5c5e66);
            }
            _ => {}
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 5 : celui
    /// d'aujourd'hui, avec la zone de saisie des préréglages calqués à 16 des
    /// bords et du bas (8 depuis le lot « profils », comme le client).
    pub(super) fn tokens_v5(self) -> Tokens {
        let mut t = self.tokens_v6();
        if t.spacing.composer_inner_y == 14.0 && t.spacing.composer_bottom == 8.0 {
            (t.spacing.composer_x, t.spacing.composer_bottom) = (16.0, 16.0);
        }
        t
    }

    /// Ce que valait ce préréglage dans un fichier de version 4 : celui
    /// d'aujourd'hui, avec la pastille de statut sur les avatars des messages
    /// (le client n'en met pas : elle est masquée depuis le lot « chatmp ») et
    /// la zone de saisie plus basse des préréglages calqués.
    pub(super) fn tokens_v4(self) -> Tokens {
        let mut t = self.tokens_v5();
        t.layout.status_dots = StatusDots::Shown;
        // Zone de saisie des préréglages calqués : 50 de haut avant, 56 depuis.
        if t.spacing.composer_inner_y == 14.0 {
            t.spacing.composer_inner_y = 11.0;
        }
        t
    }

    /// Couleurs et retouches propres au préréglage, posées sur sa géométrie.
    fn paint(self, t: &mut Tokens) {
        match self {
            Preset::Rouille => {}
            Preset::Sombre => {
                let c = &mut t.colors;
                // Rail et colonne des salons du même fond ; la discussion, plus claire.
                c.bg0 = rgb(0x121214);
                c.bg1 = rgb(0x121214);
                c.bg2 = rgb(0x1a1a1e);
                c.bg3 = rgb(0x222327);
                c.border = rgb(0x2f2f34);
                c.pill = rgb(0x222327);
                c.selected = rgb(0x2d2d30);
                c.row_hover = rgb(0x222225);
                c.text = rgb(0xefeff1);
                c.text_strong = rgb(0xfbfbfb);
                c.muted = rgb(0xaaaab1);
                // Un cran plus clair que dans le client : 4,5:1 sur la ligne ouverte.
                c.faint = rgb(0x94959c);
                c.accent = rgb(0x5865f2);
                c.danger = rgb(0xf87e7a);
                c.hover = Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 31);
                c.widget_text = rgb(0xaaaab1);
                c.button_bg = rgb(0x323237);
                c.button_text = rgb(0xfbfbfb);
                c.control_bg = rgb(0x37373d);
                c.separator = rgb(0x2c2c30);
                c.scrim = Color32::from_black_alpha(184);
                c.shadow = Color32::from_black_alpha(61);
                c.panel_border = Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 31);
                c.menu_bg = rgb(0x28282d);
                c.menu_hover = rgb(0x36363b);
                c.channel_idle = rgb(0x82838b);
                c.link = rgb(0x4d96ee);
                c.focus = rgb(0x6aa8f4);
                c.online = rgb(0x3d9e60);
                c.idle = rgb(0xffcb6e);
                c.dnd = rgb(0xdc4247);
                c.offline = rgb(0x9d9ea5);
                // Fond du panneau utilisateur et aplat rouge du client.
                c.panel_bg = rgb(0x202024);
                c.danger_bg = rgb(0xd22d39);
                c.window_bg = rgb(0x242429);
                // Surface la plus haute (valeur relevée sur le client).
                c.highest_bg = rgb(0x2c2d32);
                let m = &mut t.markdown;
                m.code_bg = rgb(0x1f202f);
                m.mention_bg = Color32::from_rgba_unmultiplied(0x58, 0x65, 0xf2, 61);
                m.mention_text = rgb(0xa9bbff);
                m.mention_row = Color32::from_rgba_unmultiplied(0xf8, 0xa3, 0x00, 20);
                m.spoiler = rgb(0x666770);
                m.quote_bar = rgb(0x474851);
                (m.keyword, m.string, m.number, m.comment) = (rgb(0xff9691), rgb(0x73c48b), rgb(0xefa275), rgb(0x999aa1));
            }
            Preset::Onyx => {
                let c = &mut t.colors;
                c.bg0 = rgb(0x000000);
                c.bg1 = rgb(0x000000);
                c.bg2 = rgb(0x000000);
                c.bg3 = rgb(0x101013);
                c.border = rgb(0x26262b);
                c.pill = rgb(0x131416);
                // Ligne choisie et ligne survolée relevées sur la page Amis.
                c.selected = rgb(0x242426);
                c.row_hover = rgb(0x121213);
                c.text = rgb(0xd4d5d8);
                c.text_strong = rgb(0xdcdcdf);
                c.muted = rgb(0x96979e);
                c.faint = rgb(0x8b8c94);
                c.accent = rgb(0x5865f2);
                c.danger = rgb(0xeb5f5e);
                c.link = rgb(0x2781e7);
                c.hover = Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 31);
                c.widget_text = rgb(0xaaaab1);
                c.button_bg = rgb(0x222226);
                c.button_text = rgb(0xfbfbfb);
                c.control_bg = rgb(0x2e2e33);
                c.separator = rgb(0x1e1e1f);
                c.scrim = Color32::from_black_alpha(217);
                c.shadow = Color32::from_black_alpha(61);
                c.panel_border = Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, 51);
                c.menu_bg = rgb(0x121214);
                c.menu_hover = rgb(0x26262b);
                c.channel_idle = rgb(0x7a7b83);
                c.panel_bg = rgb(0x000000);
                c.danger_bg = rgb(0xd22d39);
                c.window_bg = rgb(0x0a0a0c);
                // Surface la plus haute, et texte des boutons secondaires (valeurs relevées sur le client).
                c.highest_bg = rgb(0x17181b);
                c.button_text = rgb(0xdcdcdf);
                // Pastilles de statut relevées sur le client (Onyx n'avait que celles de Rouille).
                (c.online, c.idle, c.dnd, c.offline) = (rgb(0x45a366), rgb(0xffc04e), rgb(0xda3e44), rgb(0x84858d));
                let m = &mut t.markdown;
                m.code_bg = rgb(0x131416);
                m.mention_text = rgb(0xc9cdfb);
                m.spoiler = rgb(0x26262b);
                // Barre des citations (valeur relevée sur le client).
                m.quote_bar = rgb(0x383940);
            }
            Preset::Cendre => {
                // Les fonds d'« Ash » ne tiennent pas le contraste AA (accent et
                // texte discret sur la discussion) : ce sont ceux de Rouille, un
                // cran plus sombres. Les textes et les menus sont ceux relevés sur
                // le client ; le reste suit le client d'avant 2025 : pas de
                // filet entre les zones, petits rayons, pastilles rondes de 48.
                let c = &mut t.colors;
                c.text = rgb(0xf3f3f4);
                c.text_strong = rgb(0xffffff);
                c.muted = rgb(0xc5c6ca);
                c.faint = rgb(0xabacb2);
                c.link = rgb(0x76aff6);
                c.danger = rgb(0xffa09b);
                c.button_bg = rgb(0x4e5058);
                c.control_bg = rgb(0x62646e);
                c.scrim = Color32::from_black_alpha(217);
                c.panel_border = Color32::TRANSPARENT;
                c.menu_bg = rgb(0x3c3d45);
                c.menu_hover = rgb(0x47484f);
                c.danger_bg = rgb(0xd22d39);
                c.channel_idle = rgb(0x999aa1);
                t.markdown.spoiler = rgb(0x7d7e87);
                let sh = &mut t.shapes;
                sh.card = 8.0;
                sh.rail = 24.0;
                sh.rail_selected = 16.0;
                sh.row = 4.0;
                sh.control = 4.0;
                sh.embed = 4.0;
                t.markdown.code_radius = 4.0;
                t.spacing.rail_x = 12.0;
                t.layout.rail_button = 48.0;
            }
            Preset::Minuit => {
                let c = &mut t.colors;
                c.bg0 = rgb(0x000000);
                c.bg1 = rgb(0x0a0a0c);
                c.bg2 = rgb(0x000000);
                c.bg3 = rgb(0x1a1b20);
                c.border = rgb(0x2a2b31);
                c.pill = rgb(0x1a1b20);
                c.selected = rgb(0x1f2027);
                c.row_hover = rgb(0x141518);
                c.text = rgb(0xe4e5ea);
                c.text_strong = rgb(0xffffff);
                c.muted = rgb(0xa3a5b0);
                c.faint = rgb(0x8d8f99);
                c.accent = rgb(0x5865f2);
                c.on_accent = rgb(0xffffff);
                c.danger = rgb(0xff6a70);
                c.link = rgb(0x3db8ff);
                c.hover = Color32::from_white_alpha(8);
                c.widget_text = rgb(0xb4b6c0);
                c.button_bg = rgb(0x1c1d22);
                c.button_text = rgb(0xdcdde2);
                c.control_bg = rgb(0x2a2b31);
                c.separator = rgb(0x1f2025);
                c.shadow = Color32::from_black_alpha(160);
                c.authors = [
                    rgb(0xff8f5a),
                    rgb(0x4cd391),
                    rgb(0x6f9bff),
                    rgb(0xe07ae4),
                    rgb(0xf0c55a),
                    rgb(0x55d3d9),
                    rgb(0xff7a86),
                    rgb(0xa99aff),
                ];
                markdown_colors(
                    t,
                    [
                        rgb(0x0e0f12),
                        Color32::from_rgba_unmultiplied(0x58, 0x65, 0xf2, 0x4d),
                        rgb(0xd5d9ff),
                        rgb(0x1c1d22),
                        rgb(0x3a3c45),
                        rgb(0xa99aff),
                        rgb(0x7fe0a6),
                        rgb(0xffc37a),
                        rgb(0x8a8d98),
                    ],
                );
            }
            Preset::Clair => {
                let c = &mut t.colors;
                c.bg0 = rgb(0xf3f3f4);
                c.bg1 = rgb(0xf3f3f4);
                c.bg2 = rgb(0xfbfbfb);
                c.bg3 = rgb(0xffffff);
                c.border = rgb(0xdfdfe1);
                c.pill = rgb(0xffffff);
                c.selected = rgb(0xdddde0);
                c.row_hover = rgb(0xe8e8ea);
                c.text = rgb(0x2e2e34);
                c.text_strong = rgb(0x28282d);
                c.muted = rgb(0x595a63);
                c.faint = rgb(0x5c5e66);
                c.accent = rgb(0x5865f2);
                c.on_accent = rgb(0xffffff);
                c.danger = rgb(0xb92733);
                c.link = rgb(0x006dd4);
                c.hover = Color32::from_black_alpha(8);
                c.widget_text = rgb(0x4e5058);
                c.button_bg = rgb(0xd9dbde);
                c.button_text = rgb(0x313338);
                c.control_bg = rgb(0xc7c9cd);
                c.separator = rgb(0xe1e2e4);
                c.scrim = Color32::from_black_alpha(133);
                c.shadow = Color32::from_black_alpha(31);
                c.focus = rgb(0x0b5cd5);
                c.online = rgb(0x01783e);
                c.idle = rgb(0xa87708);
                c.dnd = rgb(0xd22d39);
                c.offline = rgb(0x5f606a);
                c.panel_border = Color32::from_black_alpha(22);
                c.menu_bg = rgb(0xffffff);
                c.menu_hover = rgb(0xf2f2f3);
                c.channel_idle = rgb(0x666770);
                c.panel_bg = rgb(0xfbfbfb);
                c.window_bg = rgb(0xffffff);
                // Surface la plus haute et aplat critique (valeurs relevées sur le client).
                c.highest_bg = rgb(0xffffff);
                c.danger_bg = rgb(0xd22d39);
                c.authors = [
                    rgb(0xb24a16),
                    rgb(0x1b7a4b),
                    rgb(0x2f5fc4),
                    rgb(0x9a3aa0),
                    rgb(0x855600),
                    rgb(0x0f7279),
                    rgb(0xbf3346),
                    rgb(0x6247c9),
                ];
                markdown_colors(
                    t,
                    [
                        rgb(0xf2f3f5),
                        Color32::from_rgba_unmultiplied(0x58, 0x65, 0xf2, 0x26),
                        rgb(0x3b45b0),
                        rgb(0xc4c9ce),
                        rgb(0xc4c9ce),
                        rgb(0x4752c4),
                        rgb(0x1b6e43),
                        rgb(0x9a4a00),
                        rgb(0x5c5e66),
                    ],
                );
                // Fond clair : un ambre plus soutenu, pour que le fond et la barre se voient.
                t.markdown.mention_row = Color32::from_rgba_unmultiplied(0xc8, 0x7a, 0x00, 0x2e);
            }
            Preset::Contraste => {
                let c = &mut t.colors;
                c.bg0 = rgb(0x000000);
                c.bg1 = rgb(0x0a0a0a);
                c.bg2 = rgb(0x000000);
                c.bg3 = rgb(0x1f1f1f);
                c.border = rgb(0x9a9a9a);
                c.pill = rgb(0x262626);
                c.selected = rgb(0x3a3a3a);
                c.row_hover = rgb(0x1f1f1f);
                c.text = rgb(0xffffff);
                c.text_strong = rgb(0xffffff);
                c.muted = rgb(0xe0e0e0);
                c.faint = rgb(0xc4c4c4);
                c.accent = rgb(0xffc21a);
                c.on_accent = rgb(0x000000);
                c.danger = rgb(0xff8080);
                c.link = rgb(0x7fd4ff);
                c.hover = Color32::from_white_alpha(28);
                c.widget_text = rgb(0xf0f0f0);
                c.button_bg = rgb(0x1a1a1a);
                c.button_text = rgb(0xffffff);
                c.control_bg = rgb(0x3a3a3a);
                c.separator = rgb(0xb0b0b0);
                c.shadow = Color32::from_black_alpha(200);
                c.focus = rgb(0x7fd4ff);
                c.authors = [
                    rgb(0xffa070),
                    rgb(0x5cf0a8),
                    rgb(0x8fb6ff),
                    rgb(0xf29cf5),
                    rgb(0xffd866),
                    rgb(0x6ff0f5),
                    rgb(0xff9aa4),
                    rgb(0xc4b8ff),
                ];
                t.shapes.border = 2.0;
                t.shapes.unread_ring = 4.0;
                t.shapes.mention_dot = 5.0;
                markdown_colors(
                    t,
                    [
                        rgb(0x0a0a0a),
                        Color32::from_rgba_unmultiplied(0xff, 0xc2, 0x1a, 0x40),
                        rgb(0xffe08a),
                        rgb(0x3a3a3a),
                        rgb(0xb0b0b0),
                        rgb(0xffc21a),
                        rgb(0x5cf0a8),
                        rgb(0xf29cf5),
                        rgb(0xc4c4c4),
                    ],
                );
            }
            Preset::Compact => {
                // Style IRC : une ligne par message, peu d'air, mêmes couleurs que Rouille.
                t.layout.density = Density::Compact;
                t.layout.messages = MessageMode::Compact;
                t.layout.rail_button = 36.0;
                t.layout.rail_width = 52.0;
                t.layout.channels_width = 208.0;
                t.layout.avatar_size = 28.0;
                t.layout.small_avatar = 20.0;
                t.typography.body = 13.0;
                t.typography.button = 12.5;
                t.typography.small = 11.0;
                t.typography.rail = 12.0;
                t.typography.title = 14.5;
                t.typography.icon = 17.0;
                t.shapes.rail = 11.0;
                t.shapes.rail_selected = 11.0;
                t.shapes.composer = 8.0;
                t.shapes.embed = 6.0;
                t.spacing.rail_x = 8.0;
                t.spacing.control_x = 9.0;
                t.spacing.message_x = 12.0;
                t.spacing.chat_head_x = 12.0;
                t.spacing.composer_x = 12.0;
            }
            Preset::Aere => {
                t.layout.density = Density::Airy;
                t.layout.rail_button = 52.0;
                t.layout.rail_width = 80.0;
                t.layout.channels_width = 272.0;
                t.layout.avatar_size = 44.0;
                t.layout.small_avatar = 30.0;
                t.spacing.avatar_gap = 16.0;
                t.spacing.rail_x = 14.0;
                t.typography.body = 15.0;
                t.typography.button = 14.5;
                t.typography.small = 12.0;
                t.typography.title = 17.5;
                t.typography.icon = 22.0;
                t.typography.rail = 16.0;
                t.shapes.rail = 18.0;
                t.shapes.rail_selected = 18.0;
                t.shapes.composer = 14.0;
                t.shapes.embed = 10.0;
                t.shapes.hover = 8.0;
                t.spacing.message_x = 24.0;
                t.spacing.chat_head_x = 24.0;
                t.spacing.composer_x = 24.0;
                t.spacing.item_x = 10.0;
            }
        }
        // Avant les préréglages calqués : menus sur le fond principal, filet
        // ordinaire entre les zones, salons au repos en texte secondaire.
        if !self.calque() {
            let c = &mut t.colors;
            (c.panel_border, c.menu_bg, c.menu_hover, c.channel_idle) = (c.separator, c.bg2, c.control_bg, c.muted);
        }
    }
}

/// Rayons du rail (`rail`, `rail_selected`) de la géométrie de Rouille jusqu'à
/// la version 3 des fichiers de thème : rond au repos, carré arrondi une fois
/// survolé ou ouvert.
const V3_RAIL: (f32, f32) = (24.0, 16.0);

/// Thème sombre par défaut (clé `rouille`, gardée pour les fichiers existants) :
/// gris neutres-froids et accent bleu-violet (`docs/design.md`).
fn rouille() -> Tokens {
    Tokens {
        base: Preset::Rouille,
        colors: Colors {
            // Quatre gris neutres-froids, du plus sombre (rail) au plus clair (saisie).
            bg0: rgb(0x1a1b1e),
            bg1: rgb(0x232428),
            bg2: rgb(0x2b2d31),
            bg3: rgb(0x34363c),
            border: rgb(0x3d3f46),
            pill: rgb(0x2b2d31),
            selected: rgb(0x393b41),
            row_hover: rgb(0x31333a),
            text: rgb(0xdbdee1),
            text_strong: rgb(0xf7f8f9),
            muted: rgb(0xa9aeb7),
            faint: rgb(0xa2a7b0),
            accent: rgb(0x5966f2),
            on_accent: rgb(0xffffff),
            danger: rgb(0xfb8389),
            link: rgb(0x00a8fc),
            hover: Color32::from_black_alpha(22),
            widget_text: rgb(0xb5bac1),
            button_bg: rgb(0x4a4c54),
            button_text: rgb(0xf2f3f5),
            control_bg: rgb(0x5a5c66),
            separator: rgb(0x35373d),
            scrim: Color32::from_black_alpha(180),
            shadow: Color32::from_black_alpha(110),
            focus: rgb(0x00a8fc),
            online: rgb(0x23a55a),
            idle: rgb(0xf0b232),
            dnd: rgb(0xf23f43),
            offline: rgb(0x80848e),
            authors: [
                rgb(0xee8450),
                rgb(0x56c690),
                rgb(0x6e9df2),
                rgb(0xd67fda),
                rgb(0xe3ba52),
                rgb(0x55c5cb),
                rgb(0xf07e8a),
                rgb(0xa797f6),
            ],
            panel_border: rgb(0x35373d),
            menu_bg: rgb(0x2b2d31),
            menu_hover: rgb(0x5a5c66),
            channel_idle: rgb(0xa9aeb7),
            // Transparents : fond du panneau et aplat rouge calculés.
            panel_bg: Color32::TRANSPARENT,
            danger_bg: Color32::TRANSPARENT,
            window_bg: Color32::TRANSPARENT,
            highest_bg: Color32::TRANSPARENT,
        },
        typography: Typography { body: 15.0, small: 12.0, button: 14.0, title: 16.0, icon: 20.0, rail: 15.0, logo: 30.0, line_height: 0.0, family: FontFace::Figtree },
        shapes: Shapes {
            roundness: 1.0,
            card: 12.0,
            // Carré très arrondi (30 % du côté), comme les icônes de serveur du client.
            rail: 14.0,
            rail_selected: 14.0,
            row: 6.0,
            control: 8.0,
            composer: 8.0,
            embed: 6.0,
            embed_bar: 4.0,
            toast: 8.0,
            hover: 0.0,
            avatar: 10.0,
            border: 1.0,
            unread_ring: 4.0,
            mention_dot: 4.0,
            status_dot: 5.0,
            focus: 2.0,
        },
        // Grille de 4 points.
        spacing: Spacing {
            item_x: 8.0,
            item_y: 4.0,
            control_x: 12.0,
            control_y: 6.0,
            rail_x: 12.0,
            rail_y: 12.0,
            rail_gap: 8.0,
            channels_pad: 8.0,
            category_gap: 16.0,
            channel_row: 32.0,
            channel_indent: 0.0,
            mention_inset: 12.0,
            user_bar_x: 10.0,
            user_bar_y: 10.0,
            guild_title_x: 16.0,
            guild_title_y: 10.0,
            chat_head_x: 16.0,
            chat_head_y: 10.0,
            composer_x: 16.0,
            composer_top: 4.0,
            composer_bottom: 16.0,
            composer_inner_x: 14.0,
            composer_inner_y: 10.0,
            message_x: 16.0,
            message_gap: 16.0,
            message_gap_grouped: 2.0,
            avatar_gap: 14.0,
            chat_pad: 12.0,
            embed_pad: 12.0,
            media_gap: 6.0,
            compact_indent: 48.0,
            card_pad: 28.0,
            login_title_gap: 20.0,
            login_field_gap: 8.0,
            login_button_gap: 12.0,
            login_error_gap: 8.0,
            login_notice_gap: 16.0,
            toast_pad: 10.0,
            toast_offset: 76.0,
            member_row: 42.0,
            member_header: 40.0,
            // 0 : hauteur d'en-tête déduite du texte et des marges, comme avant.
            header_height: 0.0,
            message_right: 16.0,
            control_height: 20.0,
        },
        layout: Layout {
            zoom: 1.0,
            density: Density::Normal,
            messages: MessageMode::Grouped,
            clock: Clock::H24,
            rail_style: RailStyle::Pills,
            avatars: Avatars::Shown,
            avatar_shape: AvatarShape::Round,
            media_load: MediaLoad::Auto,
            media_width: 400.0,
            media_height: 300.0,
            embed_width: 520.0,
            embed_thumb: 80.0,
            avatar_size: 40.0,
            small_avatar: 32.0,
            rail_width: 72.0,
            rail_list_width: 220.0,
            rail_button: 48.0,
            rail_list_row: 40.0,
            channels_width: 240.0,
            members: MembersPanel::Shown,
            members_width: 240.0,
            card_width: 400.0,
            button_height: 40.0,
            composer_rows: 10.0,
            typing: TypingSignal::Sent,
            status_dots: StatusDots::Hidden,
            profile_width: 320.0,
            profile_avatar: 80.0,
            titlebar: TitleBar::Integrated,
            titlebar_height: 32.0,
        },
        markdown: Markdown {
            code_bg: rgb(0x1e1f22),
            mention_bg: Color32::from_rgba_unmultiplied(0x58, 0x65, 0xf2, 0x4d),
            mention_text: rgb(0xd5d9ff),
            mention_row: Color32::from_rgba_unmultiplied(0xf0, 0xb2, 0x32, 0x1a),
            spoiler: rgb(0x111214),
            quote_bar: rgb(0x4e5058),
            keyword: rgb(0x8ea1ff),
            string: rgb(0x7ed4a0),
            number: rgb(0xf0b27a),
            comment: rgb(0x8b919b),
            h1: 24.0,
            h2: 20.0,
            h3: 17.0,
            quote_width: 3.0,
            quote_gap: 12.0,
            list_indent: 20.0,
            code_pad: 10.0,
            code_radius: 6.0,
            emoji: 20.0,
            jumbo: 48.0,
            picker_emoji: 32.0,
            sticker: 160.0,
        },
    }
}

/// Géométrie du client de bureau de 2025 (thème « Dark »), posée sur Rouille :
/// texte de 16 à l'interligne de 22, en-têtes de 48, contrôles de 32, rayons
/// de 8, pastilles du rail de 40 en carré arrondi (`docs/ecarts-visuels.md`).
fn discord() -> Tokens {
    let mut t = rouille();
    let ty = &mut t.typography;
    ty.body = 16.0;
    ty.icon = 24.0;
    ty.line_height = 22.0;
    let sh = &mut t.shapes;
    sh.rail = 12.0;
    sh.rail_selected = 12.0;
    sh.row = 8.0;
    sh.embed = 8.0;
    let s = &mut t.spacing;
    s.control_x = 16.0;
    s.rail_x = 16.0;
    s.guild_title_y = 8.0;
    s.chat_head_y = 8.0;
    // Rail collé à la barre de titre : la première pastille est au ras du haut.
    s.rail_y = 0.0;
    s.header_height = 48.0;
    // Panneau utilisateur : 12 de marge de chaque côté (carte de 57,33 de haut).
    s.user_bar_x = 12.0;
    s.user_bar_y = 12.0;
    // Zone de saisie de 56 de haut (une ligne de boutons de 32 et ses marges), comme le client.
    s.composer_inner_y = 12.0;
    // Zone de saisie à 8 des bords et du bas de la fenêtre, alignée sur le panneau utilisateur.
    s.composer_x = 8.0;
    s.composer_bottom = 8.0;
    // 17 entre deux groupes, plus les 2 de marge de chaque message.
    s.message_gap = 19.0;
    s.message_right = 24.0;
    // Mode compact : lignes renvoyées et pièces jointes à 80 du bord du message.
    s.compact_indent = 80.0;
    s.avatar_gap = 16.0;
    s.media_gap = 4.0;
    s.card_pad = 24.0;
    s.control_height = 32.0;
    let l = &mut t.layout;
    l.media_width = 550.0;
    l.media_height = 350.0;
    l.rail_button = 40.0;
    l.card_width = 440.0;
    l.channels_width = 268.0;
    l.members_width = 264.0;
    l.button_height = 44.0;
    l.profile_width = 300.0;
    // Embeds de 432 au plus (relevé sur le client) ; titres de groupe des membres de 42.
    l.embed_width = 432.0;
    s.member_header = 42.0;
    let m = &mut t.markdown;
    m.h3 = 16.0;
    m.quote_width = 4.0;
    // Bloc de code : marge de 7 et rayon de 4 ; listes à 16 par niveau (valeurs relevées sur le client).
    m.code_pad = 7.0;
    m.code_radius = 4.0;
    m.list_indent = 16.0;
    m.emoji = 22.0;
    t
}

/// Couleurs du texte mis en forme propres à un préréglage (le reste vient de Rouille).
fn markdown_colors(t: &mut Tokens, colors: [Color32; 9]) {
    let m = &mut t.markdown;
    [m.code_bg, m.mention_bg, m.mention_text, m.spoiler, m.quote_bar, m.keyword, m.string, m.number, m.comment] = colors;
}

#[cfg(test)]
mod tests {
    use super::super::contrast_ratio;
    use super::*;

    #[test]
    fn names_round_trip() {
        for p in Preset::ALL {
            assert_eq!(Preset::from_name(p.key()), Some(p));
            assert!(Lang::ALL.iter().all(|l| Preset::from_name(p.label(*l)) == Some(p)));
            assert_eq!(p.tokens().base, p);
        }
        assert_eq!(Preset::from_name(" CLAIR "), Some(Preset::Clair));
        assert_eq!(Preset::from_name("inconnu"), None);
    }

    /// Fil de discussion et saisie des préréglages calqués : bloc de code à 7 de
    /// marge et rayon 4, listes à 16, mode compact à 80 du bord, saisie à 12 de
    /// retrait vertical (cibles de 32). Rouille garde ses valeurs.
    #[test]
    fn calque_presets_use_the_chat_geometry() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!((t.markdown.code_pad, t.markdown.code_radius, t.markdown.list_indent), (7.0, 4.0, 16.0), "{}", p.key());
            assert_eq!((t.spacing.compact_indent, t.spacing.composer_inner_y), (80.0, 12.0), "{}", p.key());
        }
        let r = Preset::Rouille.tokens();
        assert_eq!((r.markdown.code_pad, r.markdown.code_radius, r.markdown.list_indent, r.spacing.compact_indent, r.spacing.composer_inner_y), (10.0, 6.0, 20.0, 48.0, 10.0));
    }

    /// Rail collé à la barre de titre dans les préréglages calqués (marge verticale nulle), 12 ailleurs.
    #[test]
    fn calque_presets_have_no_rail_margin() {
        for p in Preset::ALL {
            assert_eq!(p.tokens().spacing.rail_y, if p.calque() { 0.0 } else { 12.0 }, "{}", p.key());
        }
    }

    /// Valeurs relevées sur le client pour les préréglages calqués (Sombre,
    /// Onyx, Clair) : quelques jetons clés de chacun, les largeurs et la marge
    /// des messages, le fond du panneau utilisateur et l'aplat rouge.
    #[test]
    fn calque_presets_use_the_client_values() {
        let grey = |a: u8| Color32::from_rgba_unmultiplied(0x97, 0x97, 0x9f, a);
        let s = Preset::Sombre.tokens();
        let c = &s.colors;
        assert_eq!((c.text, c.link, c.scrim, c.hover), (rgb(0xefeff1), rgb(0x4d96ee), Color32::from_black_alpha(184), grey(31)));
        assert_eq!((c.online, c.idle, c.dnd, c.offline), (rgb(0x3d9e60), rgb(0xffcb6e), rgb(0xdc4247), rgb(0x9d9ea5)));
        assert_eq!((c.danger, c.focus, c.selected, c.row_hover), (rgb(0xf87e7a), rgb(0x6aa8f4), rgb(0x2d2d30), rgb(0x222225)));
        assert_eq!((c.panel_bg, c.danger_bg, c.panel_border), (rgb(0x202024), rgb(0xd22d39), grey(31)));
        // Menus et fenêtres : surface haute, fond des boutons secondaires, ombre à 24 %.
        assert_eq!((c.window_bg, c.button_bg, c.shadow), (rgb(0x242429), rgb(0x323237), Color32::from_black_alpha(61)));
        // Surface la plus haute (valeur relevée sur le client).
        assert_eq!(c.highest_bg, rgb(0x2c2d32));
        let m = &s.markdown;
        assert_eq!(m.mention_bg, Color32::from_rgba_unmultiplied(0x58, 0x65, 0xf2, 61));
        assert_eq!((m.mention_text, m.mention_row, m.spoiler), (rgb(0xa9bbff), Color32::from_rgba_unmultiplied(0xf8, 0xa3, 0x00, 20), rgb(0x666770)));
        assert_eq!((m.code_bg, m.keyword, m.string, m.number, m.comment, m.quote_bar), (rgb(0x1f202f), rgb(0xff9691), rgb(0x73c48b), rgb(0xefa275), rgb(0x999aa1), rgb(0x474851)));

        let o = Preset::Onyx.tokens();
        let c = &o.colors;
        assert_eq!((c.bg0, c.bg1, c.bg2, c.bg3, c.menu_bg), (rgb(0x000000), rgb(0x000000), rgb(0x000000), rgb(0x101013), rgb(0x121214)));
        assert_eq!((c.text, c.text_strong, c.muted, c.channel_idle), (rgb(0xd4d5d8), rgb(0xdcdcdf), rgb(0x96979e), rgb(0x7a7b83)));
        assert_eq!((c.link, c.danger, c.panel_border, c.panel_bg, c.danger_bg), (rgb(0x2781e7), rgb(0xeb5f5e), grey(51), rgb(0x000000), rgb(0xd22d39)));
        assert_eq!(c.faint, rgb(0x8b8c94), "faint reste celui d'avant : #81828a ne tient pas 4,5:1 sur la ligne choisie (#242426)");
        // Page Amis : ligne choisie, ligne survolée, survol translucide et pastilles de statut relevés.
        assert_eq!((c.selected, c.row_hover, c.hover), (rgb(0x242426), rgb(0x121213), grey(31)));
        assert_eq!((c.online, c.idle, c.dnd, c.offline), (rgb(0x45a366), rgb(0xffc04e), rgb(0xda3e44), rgb(0x84858d)));
        assert!(contrast_ratio(rgb(0x81828a), c.selected) < 4.5, "la raison de garder faint : la valeur relevée casserait la règle");
        assert_eq!((c.window_bg, c.shadow), (rgb(0x0a0a0c), Color32::from_black_alpha(61)));
        // Surface la plus haute, texte des boutons secondaires et barre des citations (valeurs relevées sur le client).
        assert_eq!((c.highest_bg, c.button_text, o.markdown.quote_bar), (rgb(0x17181b), rgb(0xdcdcdf), rgb(0x383940)));

        let l = Preset::Clair.tokens();
        let c = &l.colors;
        assert_eq!((c.bg0, c.bg1, c.bg2, c.bg3), (rgb(0xf3f3f4), rgb(0xf3f3f4), rgb(0xfbfbfb), rgb(0xffffff)));
        assert_eq!((c.selected, c.row_hover, c.menu_hover, c.border), (rgb(0xdddde0), rgb(0xe8e8ea), rgb(0xf2f2f3), rgb(0xdfdfe1)));
        assert_eq!((c.text, c.text_strong, c.muted, c.channel_idle), (rgb(0x2e2e34), rgb(0x28282d), rgb(0x595a63), rgb(0x666770)));
        assert_eq!((c.link, c.danger, c.online, c.dnd, c.offline), (rgb(0x006dd4), rgb(0xb92733), rgb(0x01783e), rgb(0xd22d39), rgb(0x5f606a)));
        assert_eq!((c.scrim, c.panel_bg, c.danger_bg), (Color32::from_black_alpha(133), rgb(0xfbfbfb), rgb(0xd22d39)));
        assert_eq!(c.highest_bg, rgb(0xffffff));
        assert_eq!(l.danger_fill(), rgb(0xd22d39));
        assert_eq!((c.faint, c.idle), (rgb(0x5c5e66), rgb(0xa87708)), "faint et idle : le contraste les garde");
        assert_eq!((c.window_bg, c.shadow), (rgb(0xffffff), Color32::from_black_alpha(31)));

        // Cendre garde ses fonds : fond du panneau calculé ; l'aplat rouge est celui du client.
        let a = Preset::Cendre.tokens();
        assert_eq!((a.colors.panel_bg, a.colors.danger_bg, a.colors.bg2), (Color32::TRANSPARENT, rgb(0xd22d39), rgb(0x2b2d31)));
        assert_eq!((a.colors.window_bg, a.colors.shadow), (Color32::TRANSPARENT, Color32::from_black_alpha(110)));
        // Cendre et les préréglages non calqués n'ont pas de surface la plus haute : chaque usage garde son fond.
        for p in [Preset::Cendre, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(p.tokens().colors.highest_bg, Color32::TRANSPARENT, "{}", p.key());
        }

        // Largeurs et marge des messages : toute la géométrie calquée ; les autres gardent les leurs.
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let t = p.tokens();
            assert_eq!((t.layout.members_width, t.layout.channels_width, t.spacing.message_right), (264.0, 268.0, 24.0), "{}", p.key());
        }
        for p in [Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Aere] {
            let t = p.tokens();
            assert_eq!(t.layout.members_width, 240.0, "{}", p.key());
            assert_eq!(t.colors.panel_bg, Color32::TRANSPARENT, "{}", p.key());
        }
    }

    /// Cendre (« Ash ») : textes et menus relevés sur le client, fonds et formes inchangés.
    #[test]
    fn cendre_takes_the_client_text_and_menu_values() {
        let a = Preset::Cendre.tokens();
        let c = &a.colors;
        assert_eq!((c.text, c.text_strong, c.muted, c.faint), (rgb(0xf3f3f4), rgb(0xffffff), rgb(0xc5c6ca), rgb(0xabacb2)));
        assert_eq!((c.link, c.danger, c.channel_idle), (rgb(0x76aff6), rgb(0xffa09b), rgb(0x999aa1)));
        assert_eq!(c.danger_bg, rgb(0xd22d39));
        assert_eq!((c.menu_bg, c.menu_hover, a.markdown.spoiler), (rgb(0x3c3d45), rgb(0x47484f), rgb(0x7d7e87)));
        // Ce qui ne bouge pas : les fonds, la sélection, le survol, l'accent, les formes de Cendre.
        let old = Preset::Cendre.tokens_v9();
        let o = &old.colors;
        assert_eq!((c.bg0, c.bg1, c.bg2, c.bg3, c.selected, c.row_hover, c.accent), (o.bg0, o.bg1, o.bg2, o.bg3, o.selected, o.row_hover, o.accent));
        assert_eq!((c.bg1, c.bg2, c.accent), (rgb(0x232428), rgb(0x2b2d31), rgb(0x5966f2)));
        assert_eq!(a.shapes, old.shapes);
        assert_eq!((a.layout.rail_button, a.spacing.rail_x), (48.0, 12.0));
        // Les valeurs d'avant : celles d'« Ash » avant le relevé, dont l'aplat d'accent des menus.
        assert_eq!((o.text_strong, o.muted, o.channel_idle, o.menu_bg, o.menu_hover, old.markdown.spoiler), (rgb(0xf2f3f5), rgb(0xb5bac1), rgb(0x949ba4), rgb(0x111214), o.accent, rgb(0x1e1f22)));
        assert_eq!(o.danger_bg, Color32::TRANSPARENT, "l'aplat rouge était calculé");
        // Les autres préréglages ne changent pas d'un octet.
        for p in [Preset::Sombre, Preset::Onyx, Preset::Clair, Preset::Rouille, Preset::Minuit, Preset::Contraste, Preset::Compact, Preset::Aere] {
            assert_eq!(p.tokens_v9(), p.tokens_v10(), "{}", p.key());
        }
    }

    /// WCAG : 4,5:1 pour le texte courant, 3:1 pour le texte atténué, sur
    /// chaque fond où ce texte apparaît, pour tous les préréglages.
    #[test]
    fn presets_meet_contrast() {
        for p in Preset::ALL {
            let t = p.tokens();
            let c = &t.colors;
            let mut fails = Vec::new();
            let mut check = |what: &str, fg: Color32, bg: Color32, min: f64| {
                let r = contrast_ratio(fg, bg);
                if r < min {
                    fails.push(format!("{what} : {r:.2} < {min}"));
                }
            };
            for (bg_name, bg) in [("bg0", c.bg0), ("bg1", c.bg1), ("bg2", c.bg2)] {
                check(&format!("text/{bg_name}"), c.text, bg, 4.5);
                check(&format!("text_strong/{bg_name}"), c.text_strong, bg, 4.5);
                check(&format!("widget_text/{bg_name}"), c.widget_text, bg, 4.5);
                check(&format!("muted/{bg_name}"), c.muted, bg, 3.0);
                check(&format!("faint/{bg_name}"), c.faint, bg, 3.0);
            }
            check("link/bg2", c.link, c.bg2, 4.5);
            check("on_accent/accent", c.on_accent, c.accent, 4.5);
            // Initiales de la pastille d'un compte importé pas encore vérifié.
            let (fill, initials) = t.placeholder_avatar();
            check("placeholder_avatar (initiales/fond)", initials, fill, 4.5);
            check("button_text/button_bg", c.button_text, c.button_bg, 4.5);
            check("danger/bg1", c.danger, c.bg1, 3.0);
            check("danger/bg2", c.danger, c.bg2, 3.0);
            check("accent/bg2", c.accent, c.bg2, 3.0);
            check("text/bg3", c.text, c.bg3, 4.5);
            // Raison affichée dans la zone de saisie fermée (texte à lire, pas un simple indice).
            check("muted/bg3", c.muted, c.bg3, 4.5);
            check("text_strong/pill", c.text_strong, c.pill, 4.5);
            check("text_strong/selected", c.text_strong, c.selected, 4.5);
            check("text_strong/row_hover", c.text_strong, c.row_hover, 4.5);
            check("muted/row_hover", c.muted, c.row_hover, 3.0);
            check("muted/selected", c.muted, c.selected, 3.0);
            for (i, a) in c.authors.iter().enumerate() {
                check(&format!("authors[{i}]/bg2"), *a, c.bg2, 4.5);
            }
            // Surface la plus haute (notifications, bulles, encarts) : texte et texte discret y restent lisibles.
            if c.highest_bg.a() > 0 {
                check("text/highest_bg", c.text, c.highest_bg, 4.5);
                check("muted/highest_bg", c.muted, c.highest_bg, 4.5);
            }
            // Fenêtre d'autocomplétion de la saisie : texte et texte discret sur la fenêtre, sur le survol
            // du jeton et sur le survol du gris du client à 12 %.
            if p.calque() {
                let window = t.window_fill();
                for (name, ground) in [("window_fill", window), ("hover", super::super::over(c.hover, window)), ("tint_subtle", super::super::over(t.tint_subtle(), window))] {
                    check(&format!("text/{name}"), c.text, ground, 4.5);
                    check(&format!("muted/{name}"), c.muted, ground, 4.5);
                }
            }
            // Pastilles de statut sur le fond de la liste des membres (élément graphique : 3:1).
            for (name, s) in [("online", c.online), ("idle", c.idle), ("dnd", c.dnd), ("offline", c.offline)] {
                check(&format!("{name}/bg1"), s, c.bg1, 3.0);
            }
            assert!(fails.is_empty(), "{} : {fails:#?}", p.key());
        }
    }

    /// Texte mis en forme lisible : coloration sur le fond du code, mention
    /// sur son fond (posé sur le fond principal), spoiler masqué visible.
    #[test]
    fn markdown_colors_meet_contrast() {
        let over = |fg: Color32, bg: Color32| {
            let a = f32::from(fg.a()) / 255.0;
            let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
            let fg = fg.to_srgba_unmultiplied();
            Color32::from_rgb(mix(fg[0], bg.r()), mix(fg[1], bg.g()), mix(fg[2], bg.b()))
        };
        for p in Preset::ALL {
            let t = p.tokens();
            let (c, m) = (&t.colors, &t.markdown);
            let mut fails = Vec::new();
            for (what, fg, bg, min) in [
                ("text/code_bg", c.text, m.code_bg, 4.5),
                ("keyword/code_bg", m.keyword, m.code_bg, 4.5),
                ("string/code_bg", m.string, m.code_bg, 4.5),
                ("number/code_bg", m.number, m.code_bg, 4.5),
                ("comment/code_bg", m.comment, m.code_bg, 3.0),
                ("danger/code_bg", c.danger, m.code_bg, 3.0),
                ("mention_text/mention_bg", m.mention_text, over(m.mention_bg, c.bg2), 4.5),
                ("spoiler/bg2", m.spoiler, c.bg2, 1.15),
                ("quote_bar/bg2", m.quote_bar, c.bg2, 1.5),
            ] {
                let r = contrast_ratio(fg, bg);
                if r < min {
                    fails.push(format!("{what} : {r:.2} < {min}"));
                }
            }
            assert!(fails.is_empty(), "{} : {fails:#?}", p.key());
        }
    }

    /// Chaque préréglage respecte les bornes des jetons.
    #[test]
    fn presets_within_bounds() {
        for p in Preset::ALL {
            let mut t = p.tokens();
            for f in t.fields_mut() {
                if let super::super::FieldMut::Number(v, b) = f.value {
                    assert!((b.min..=b.max).contains(v), "{} : {}.{} = {v}", p.key(), f.section, f.key);
                }
            }
        }
    }
}
