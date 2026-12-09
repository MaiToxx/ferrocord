//! Menu et infobulle de l'icône de la zone de notification, en données pures
//! (lot L118) : `system.rs` les traduit en éléments de `tray-icon`, et les
//! essais les lisent sans toucher au système.
//!
//! Les commandes vocales (micro, sourdine, déconnexion) existent hors appel
//! aussi : muet et sourdine sont retenus d'un appel à l'autre. Aucune ne
//! montre la fenêtre.

use super::{TrayState, STATUSES};
use crate::i18n::table::notify::{f as nf, p as np, t as nt};
use crate::i18n::table::social::t as so;

/// Une ligne du menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Commande simple (identifiant, texte, active).
    Item { id: &'static str, label: &'static str, enabled: bool },
    /// Commande à case (identifiant, texte, cochée, active).
    Check { id: String, label: &'static str, checked: bool, enabled: bool },
    Separator,
    /// Sous-menu des statuts (texte, actif, cases).
    Status { label: &'static str, enabled: bool, items: Vec<Row> },
}

/// Lignes du menu pour cet état : Afficher ou Masquer, les commandes vocales,
/// le statut, puis Redémarrer et Quitter.
pub fn menu_rows(state: &TrayState) -> Vec<Row> {
    let lang = state.lang;
    let toggle = if state.window_shown { Row::Item { id: "hide", label: nt::TRAY_HIDE.get(lang), enabled: true } } else { Row::Item { id: "show", label: nt::TRAY_SHOW.get(lang), enabled: true } };
    let names = [so::STATUS_ONLINE, so::STATUS_IDLE, so::STATUS_DND, crate::i18n::table::s::t::STATUS_INVISIBLE];
    let known = state.status.is_some();
    let items = STATUSES.iter().zip(names).map(|(s, name)| Row::Check { id: format!("status:{s}"), label: name.get(lang), checked: state.status.as_deref() == Some(*s), enabled: known }).collect();
    vec![
        toggle,
        Row::Separator,
        // La sourdine rend muet : la case du micro est cochée dans les deux cas, comme le bouton du panneau.
        Row::Check { id: "voice:mute".into(), label: nt::TRAY_MUTE.get(lang), checked: state.self_mute || state.self_deaf, enabled: true },
        Row::Check { id: "voice:deaf".into(), label: nt::TRAY_DEAFEN.get(lang), checked: state.self_deaf, enabled: true },
        Row::Item { id: "voice:leave", label: nt::TRAY_LEAVE.get(lang), enabled: state.voice.is_some() },
        Row::Separator,
        Row::Status { label: nt::TRAY_STATUS.get(lang), enabled: known, items },
        Row::Separator,
        Row::Item { id: "restart", label: nt::TRAY_RESTART.get(lang), enabled: true },
        Row::Item { id: "quit", label: nt::TRAY_QUIT.get(lang), enabled: true },
    ]
}

/// Le menu montré n'est plus le même : à refaire. Jamais pour « je parle » ni
/// pour le salon, que le menu ne montre pas.
pub fn menu_changed(old: &TrayState, new: &TrayState) -> bool {
    menu_rows(old) != menu_rows(new)
}

/// Texte de l'infobulle : le nom, l'appel en cours (salon, micro coupé, sourdine) puis les mentions.
/// Ne dépend pas de « je parle » : elle n'est pas refaite à chaque syllabe.
pub fn tooltip(state: &TrayState) -> String {
    let lang = state.lang;
    let mut text = crate::state::notify::APP_NAME.to_string();
    if let Some(v) = &state.voice {
        text.push_str(" — ");
        if v.channel.is_empty() {
            text.push_str(nt::TRAY_IN_CALL.get(lang));
        } else {
            text.push_str(&nf::tray_call(lang, &v.channel));
        }
        if v.deafened {
            text.push_str(&format!(" ({})", nt::TRAY_DEAFENED.get(lang)));
        } else if v.muted {
            text.push_str(&format!(" ({})", nt::TRAY_MUTED.get(lang)));
        }
    }
    if state.mentions > 0 {
        text.push_str(" — ");
        text.push_str(&np::unread_mentions(lang, u64::from(state.mentions)));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{tray_channel, TrayVoice};
    use crate::i18n::Lang;

    pub(crate) fn state() -> TrayState {
        TrayState { visible: true, mentions: 0, window_shown: false, lang: Lang::Fr, status: Some("online".into()), accent: [1, 2, 3], badge: [4, 5, 6], voice: None, self_mute: false, self_deaf: false, online: [7, 8, 9], danger: [10, 11, 12] }
    }

    fn call(muted: bool, deafened: bool, speaking: bool) -> Option<TrayVoice> {
        Some(TrayVoice { muted, deafened, speaking, channel: tray_channel("Général") })
    }

    fn row<'a>(rows: &'a [Row], wanted: &str) -> &'a Row {
        rows.iter().find(|r| matches!(r, Row::Item { id, .. } if *id == wanted) || matches!(r, Row::Check { id, .. } if id == wanted)).expect("ligne absente")
    }

    #[test]
    fn voice_rows_exist_outside_a_call_with_leave_greyed() {
        let rows = menu_rows(&state());
        assert!(matches!(row(&rows, "voice:mute"), Row::Check { checked: false, enabled: true, label: "Couper le micro", .. }));
        assert!(matches!(row(&rows, "voice:deaf"), Row::Check { checked: false, enabled: true, label: "Mettre en sourdine", .. }));
        assert!(matches!(row(&rows, "voice:leave"), Row::Item { enabled: false, label: "Se déconnecter", .. }));
        // En appel, « Se déconnecter » devient actif.
        let in_call = TrayState { voice: call(false, false, false), ..state() };
        assert!(matches!(row(&menu_rows(&in_call), "voice:leave"), Row::Item { enabled: true, .. }));
    }

    #[test]
    fn mute_box_is_checked_when_muted_or_deafened() {
        let muted = TrayState { voice: call(true, false, false), self_mute: true, ..state() };
        let rows = menu_rows(&muted);
        assert!(matches!(row(&rows, "voice:mute"), Row::Check { checked: true, .. }));
        assert!(matches!(row(&rows, "voice:deaf"), Row::Check { checked: false, .. }));
        // La sourdine coche les deux cases.
        let deaf = TrayState { voice: call(true, true, false), self_mute: true, self_deaf: true, ..state() };
        let rows = menu_rows(&deaf);
        assert!(matches!(row(&rows, "voice:mute"), Row::Check { checked: true, .. }));
        assert!(matches!(row(&rows, "voice:deaf"), Row::Check { checked: true, .. }));
        // Hors appel, les cases disent le choix retenu.
        let kept = TrayState { self_mute: true, ..state() };
        assert!(matches!(row(&menu_rows(&kept), "voice:mute"), Row::Check { checked: true, .. }));
    }

    #[test]
    fn the_menu_is_rebuilt_only_for_what_it_shows() {
        let a = TrayState { voice: call(false, false, false), ..state() };
        let talking = TrayState { voice: call(false, false, true), ..state() };
        assert!(!menu_changed(&a, &talking), "« je parle » ne refait pas le menu");
        let other_room = TrayState { voice: Some(TrayVoice { channel: tray_channel("Autre"), ..a.voice.clone().unwrap() }), ..state() };
        assert!(!menu_changed(&a, &other_room), "le salon n'est pas dans le menu");
        let mentions = TrayState { mentions: 3, ..a.clone() };
        assert!(!menu_changed(&a, &mentions));
        assert!(menu_changed(&a, &TrayState { self_mute: true, ..a.clone() }));
        assert!(menu_changed(&a, &TrayState { self_deaf: true, ..a.clone() }));
        assert!(menu_changed(&a, &TrayState { voice: None, ..a.clone() }), "en appel ou non");
        assert!(menu_changed(&a, &TrayState { window_shown: true, ..a.clone() }));
        assert!(menu_changed(&a, &TrayState { lang: Lang::En, ..a.clone() }));
        assert!(menu_changed(&a, &TrayState { status: Some("dnd".into()), ..a.clone() }));
    }

    #[test]
    fn the_tooltip_follows_the_call_and_not_the_speech() {
        assert_eq!(tooltip(&state()), "Ferrocord");
        let a = TrayState { voice: call(false, false, false), ..state() };
        assert_eq!(tooltip(&a), "Ferrocord — En appel\u{a0}: Général");
        let talking = TrayState { voice: call(false, false, true), ..state() };
        assert_eq!(tooltip(&a), tooltip(&talking));
        let muted = TrayState { voice: call(true, false, false), mentions: 2, ..state() };
        assert_eq!(tooltip(&muted), "Ferrocord — En appel\u{a0}: Général (micro coupé) — 2 mentions non lues");
        let deaf = TrayState { voice: call(true, true, false), lang: Lang::En, ..state() };
        assert_eq!(tooltip(&deaf), "Ferrocord — In call: Général (deafened)");
        let bare = TrayState { voice: Some(TrayVoice { channel: "".into(), ..call(false, false, false).unwrap() }), ..state() };
        assert_eq!(tooltip(&bare), "Ferrocord — En appel");
    }

    #[test]
    fn the_channel_name_is_bounded_and_clean() {
        let long = format!("a\nb{}", "x".repeat(200));
        let c = tray_channel(&long);
        assert_eq!(c.chars().count(), 64);
        assert!(!c.contains('\n'));
    }
}
