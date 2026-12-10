//! Textes des notifications de bureau, des sons, de la pastille et de la
//! zone de notification (lot S5). Module enfant de `table` (il en reprend
//! les macros), tenu à part pour que les ajouts des lots parallèles ne se
//! mêlent pas.

/// Textes constants.
pub mod t {
    use super::super::super::Text;

    texts! {
        SECTION_DESKTOP = "Bureau", "Desktop";
        DESKTOP_TIP = "Réglages de cet ordinateur (fichier notify.toml)\u{a0}: ils ne partent pas chez Discord. Les réglages par serveur et par salon décident quels messages notifient\u{a0}; rien ne notifie en statut Ne pas déranger, ni le salon ouvert quand la fenêtre est au premier plan.", "Settings of this computer (notify.toml file): they aren't sent to Discord. Per-server and per-channel settings decide which messages notify; nothing notifies in Do Not Disturb, nor the open channel while the window is in front.";
        BLOCKED = "Windows bloque les notifications de Ferrocord. Autorisez-les dans Paramètres de Windows › Système › Notifications.", "Windows is blocking Ferrocord's notifications. Allow them in Windows Settings › System › Notifications.";
        TOASTS = "Notifications de bureau", "Desktop notifications";
        TOASTS_TIP = "Une notification de Windows par message qui vous notifie (au plus une par salon toutes les quelques secondes). Un clic ouvre le salon.", "A Windows notification for each message that notifies you (at most one per channel every few seconds). Clicking opens the channel.";
        SOUNDS = "Sons", "Sounds";
        SOUNDS_TIP = "Messages, mentions, vocal et appels", "Messages, mentions, voice and calls";
        VOLUME = "Volume des sons", "Sound volume";
        VOLUME_TIP = "De 0 à 100", "From 0 to 100";
        TEST_SOUND = "Écouter", "Listen";
        BADGE = "Pastille", "Badge";
        BADGE_TIP = "Nombre de mentions non lues dans le titre de la fenêtre, sur l'icône de la zone de notification et sur le bouton de la barre des tâches.", "Unread mention count in the window title, on the notification area icon and on the taskbar button.";
        FLASH = "Clignotement dans la barre des tâches", "Taskbar flashing";
        FLASH_TIP = "Le bouton de Ferrocord clignote dans la barre des tâches à chaque mention (ou message privé) quand la fenêtre n'est pas au premier plan\u{a0}; indépendant de la pastille.", "Ferrocord's taskbar button flashes on each mention (or direct message) while the window is in the background; independent of the badge.";
        TRAY = "Icône dans la zone de notification", "Notification area icon";
        TRAY_TIP = "Près de l'horloge\u{a0}: afficher ou masquer la fenêtre, micro, sourdine, déconnexion, statut, redémarrer, quitter. L'icône change pendant un appel.", "Next to the clock: show or hide the window, mute, deafen, disconnect, status, restart, quit. The icon changes during a call.";
        CLOSE_TO_TRAY = "Fermer dans la zone de notification", "Close to the notification area";
        CLOSE_TO_TRAY_TIP = "La croix de la fenêtre la masque au lieu de quitter\u{a0}; «\u{a0}Quitter\u{a0}» dans le menu de l'icône ferme Ferrocord.", "The window's close button hides it instead of quitting; “Quit” in the icon's menu closes Ferrocord.";
        TRAY_SHOW = "Afficher Ferrocord", "Show Ferrocord";
        TRAY_HIDE = "Masquer Ferrocord", "Hide Ferrocord";
        TRAY_STATUS = "Statut", "Status";
        TRAY_RESTART = "Redémarrer Ferrocord", "Restart Ferrocord";
        TRAY_QUIT = "Quitter Ferrocord", "Quit Ferrocord";
        // Commandes vocales du menu de l'icône (lot L118).
        TRAY_MUTE = "Couper le micro", "Mute";
        TRAY_DEAFEN = "Mettre en sourdine", "Deafen";
        TRAY_LEAVE = "Se déconnecter", "Disconnect";
        // Infobulle de l'icône pendant un appel.
        TRAY_IN_CALL = "En appel", "In call";
        TRAY_MUTED = "micro coupé", "muted";
        TRAY_DEAFENED = "sourdine", "deafened";
        // Canal des notifications d'Android (réglages du système).
        CHANNEL_MESSAGES = "Messages", "Messages";
        ATTACHMENT = "Pièce jointe", "Attachment";
        EMBED = "Contenu intégré", "Embed";
        SPOILER = "(spoiler)", "(spoiler)";
    }
}

/// Textes à paramètres.
pub mod f {
    use super::super::super::{fill::fill, Lang};

    templates! {
        tray_call(channel) = "En appel\u{a0}: {channel}", "In call: {channel}";
        save_failed(reason) = "Réglages de bureau non enregistrés\u{a0}: {reason}", "Desktop settings not saved: {reason}";
    }
}

/// Pluriels.
pub mod p {
    use super::super::super::{fill::fill, number, Lang};

    plurals! {
        unread_mentions = ["{n} mention non lue", "{n} mentions non lues"], ["{n} unread mention", "{n} unread mentions"];
    }
}
