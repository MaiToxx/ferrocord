//! Textes du vocal des serveurs (phase 4, lot V4). Module enfant de `table`
//! (il en reprend les macros), tenu à part pour la fusion.

/// Textes constants.
pub mod t {
    use super::super::super::Text;

    texts! {
        ACT_MUTE = "Couper ou réactiver le micro", "Toggle mute";
        ACT_DEAFEN = "Mettre ou retirer la sourdine", "Toggle deafen";
        ACT_PTT = "Appui pour parler (touche tenue)", "Push to talk (hold)";
        ACT_PTT2 = "Appui pour parler (second raccourci)", "Push to talk (second shortcut)";
        ACT_PTM = "Appui pour couper le micro (touche tenue)", "Push to mute (hold)";
        ACT_PTP = "Voix prioritaire (touche tenue)", "Priority speaker (hold)";
        ACT_INPUT_MODE = "Basculer entre appui-pour-parler et détection de la voix", "Toggle push to talk and voice activity";
        ACT_STREAMER = "Activer ou couper le mode streamer", "Toggle streamer mode";
        ACT_SOUNDBOARD = "Ouvrir ou fermer le tableau de sons", "Open or close the soundboard";
        ACT_RETURN_VOICE = "Revenir au salon audio connecté", "Return to the connected voice channel";
        ACT_PREV_MENTION = "Non lu avec mention précédent", "Previous unread mention";
        ACT_NEXT_MENTION = "Non lu avec mention suivant", "Next unread mention";
        PTT_REQUIRED = "Ce salon demande l'appui-pour-parler", "This channel requires push to talk";
        PTT_SET_KEY = "Régler une touche", "Set a key";
        MUTE = "Couper le micro", "Mute";
        UNMUTE = "Réactiver le micro", "Unmute";
        DEAFEN = "Mettre en sourdine", "Deafen";
        UNDEAFEN = "Retirer la sourdine", "Undeafen";
        JOINING = "Connexion au vocal…", "Connecting to voice…";
        CONNECTED = "Connecté au vocal", "Voice connected";
        LEAVE = "Se déconnecter du vocal", "Disconnect from voice";
        NO_CONNECT = "Vous n'avez pas la permission de rejoindre ce salon vocal.", "You don't have permission to join this voice channel.";
        FULL = "Ce salon vocal est plein.", "This voice channel is full.";
        GONE = "Ce salon vocal n'existe plus.", "This voice channel no longer exists.";
        CANT_SPEAK = "Vous ne pouvez pas parler dans ce salon.", "You can't speak in this channel.";
        SERVER_MUTED = "Rendu muet par le serveur", "Server muted";
        SERVER_DEAFENED = "Mis en sourdine par le serveur", "Server deafened";
        SELF_MUTED = "Micro coupé", "Muted";
        SELF_DEAFENED = "Sourdine", "Deafened";
        VIDEO = "Caméra allumée", "Camera on";
        LIVE = "EN DIRECT", "LIVE";
        LIVE_TIP = "Partage son écran", "Sharing their screen";
        HAND = "Demande la parole", "Requested to speak";
        VOICE_TIP = "Salon vocal", "Voice channel";
        STAGE_TIP = "Salon de conférence", "Stage channel";
        LOCKED_TIP = "Vous ne pouvez pas rejoindre ce salon", "You can't join this channel";
        FULL_TIP = "Salon plein", "Channel full";
        USER_VOLUME = "Volume de l'utilisateur", "User volume";
        SOUNDS_MUTE = "Couper ses sons du tableau (pour moi)", "Mute their soundboard sounds (for me)";
        LOCAL_MUTE = "Rendre muet (pour moi)", "Mute (for me)";
        SERVER_MUTE = "Rendre muet sur le serveur", "Server mute";
        SERVER_UNMUTE = "Rétablir la voix sur le serveur", "Server unmute";
        SERVER_DEAFEN = "Mettre en sourdine sur le serveur", "Server deafen";
        SERVER_UNDEAFEN = "Retirer la sourdine du serveur", "Server undeafen";
        MOVE_TO = "Déplacer vers", "Move to";
        DISCONNECT = "Déconnecter du vocal", "Disconnect from voice";
        REASON = "Raison (journal d'audit, facultative)", "Reason (audit log, optional)";
        CONFIRM = "Confirmer", "Confirm";
        CANCEL = "Annuler", "Cancel";
        DONE = "C'est fait.", "Done.";
        UNKNOWN_USER = "Utilisateur inconnu", "Unknown user";
        // Connexion vocale (lot V7).
        NO_ANSWER = "Discord n'a pas répondu", "Discord did not answer";
        UNSUPPORTED = "aucun chiffrement commun avec le serveur vocal", "no encryption mode in common with the voice server";
        BAD_ENDPOINT = "adresse du serveur vocal refusée", "voice server address refused";
        UNREACHABLE = "serveur vocal injoignable", "voice server unreachable";
        EXPIRED_LOOP = "la session vocale expire sans cesse, rejoignez le salon à nouveau", "the voice session keeps expiring; join the channel again";
        INTERRUPTED = "appel interrompu par la reconnexion, rejoignez le salon à nouveau", "call interrupted by the reconnection; join the channel again";
        TAKEN_OVER = "L'appel continue sur un autre appareil.", "The call continues on another device.";
        AUDIO_FAILED = "Impossible d'ouvrir les périphériques audio.", "Couldn't open the audio devices.";
        CODES = "Codes de vérification", "Verification codes";
        CODES_TIP = "Comparez ces codes avec ceux des autres participants pour vérifier le chiffrement de bout en bout.", "Compare these codes with the other participants' to verify end-to-end encryption.";
        CALL_CODE = "Code de l'appel", "Call code";
        NO_E2EE = "Cet appel n'est pas chiffré de bout en bout.", "This call isn't end-to-end encrypted.";
        E2EE_OFF = "Pas chiffré de bout en bout", "Not end-to-end encrypted";
        E2EE_OFF_TIP = "L'appel n'est protégé qu'entre chaque appareil et Discord, par exemple parce qu'un participant n'a pas le chiffrement de bout en bout.", "The call is only protected between each device and Discord, for instance because a participant doesn't have end-to-end encryption.";
        CODES_LOADING = "Calcul des codes…", "Computing codes…";
        CODE_UNKNOWN = "indisponible", "unavailable";
        CLOSE = "Fermer", "Close";
        // Présence vocale (lot « vocal ») : amis en vocal, rail, aperçu d'un direct.
        IN_VOICE = "Dans un salon vocal", "In a voice channel";
        STREAMING = "Streame", "Streaming";
        WATCH_STREAM = "Regarder le stream", "Watch Stream";
        // Étapes de la connexion vocale et latence.
        STEP_DISCORD = "En attente de Discord…", "Waiting for Discord…";
        STEP_ASSIGN = "Attribution d'un serveur vocal…", "Waiting for a voice server…";
        STEP_SERVER = "Connexion au serveur vocal…", "Reaching the voice server…";
        STEP_NETWORK = "Recherche d'une route réseau…", "Looking for a network route…";
        STEP_DEVICES = "Ouverture du micro et du casque…", "Opening the microphone and headphones…";
        STEP_E2EE = "Mise en place du chiffrement…", "Setting up encryption…";
        ALONE = "Connecté, en attente des autres", "Connected, waiting for others";
        RINGING_OTHERS = "Ça sonne…", "Ringing…";
        PING_TITLE = "Latence de la connexion vocale", "Voice connection latency";
        PING_PENDING = "Aucune mesure pour l'instant.", "No measurement yet.";
        MIC_SILENT = "Le micro n'envoie aucun son.", "The microphone isn't sending any sound.";
        MIC_SILENT_FIX = "Voix et vidéo", "Voice & Video";
        PING_E2EE_ON = "Chiffrement de bout en bout\u{a0}: actif", "End-to-end encryption: on";
        PING_E2EE_PENDING = "Chiffrement de bout en bout\u{a0}: en cours de mise en place", "End-to-end encryption: being set up";
        PING_E2EE_OFF = "Chiffrement de bout en bout\u{a0}: inactif", "End-to-end encryption: off";
        PING_NOTE = "Temps d'un aller-retour du battement de la connexion vocale avec le serveur de Discord.", "Round-trip time of the voice connection heartbeat with Discord's server.";
    }
}

/// Textes à paramètres nommés.
pub mod f {
    use super::super::super::{fill::fill, Lang};

    templates! {
        ping(ms) = "{ms}\u{a0}ms", "{ms} ms";
        step_network(tries) = "Recherche d'une route réseau… ({tries} essais)", "Looking for a network route… ({tries} tries)";
        ping_average(ms) = "Moyenne\u{a0}: {ms}\u{a0}ms", "Average: {ms} ms";
        ping_host(host) = "Serveur vocal\u{a0}: {host}", "Voice server: {host}";
        ping_loss(pct) = "Perte de paquets (son)\u{a0}: {pct}\u{a0}%", "Packet loss (audio): {pct}%";
        ping_last(ms) = "Dernière\u{a0}: {ms}\u{a0}ms", "Last: {ms} ms";
        place(channel, guild) = "{channel} / {guild}", "{channel} / {guild}";
        limit(count, max) = "{count}/{max}", "{count}/{max}";
        failed(why) = "Échec de la connexion vocale\u{a0}: {why}", "Voice connection failed: {why}";
        refused(code) = "refusée par le serveur vocal (code {code})", "refused by the voice server (code {code})";
        volume(pct) = "{pct}\u{a0}%", "{pct}%";
        mod_failed(why) = "Action refusée\u{a0}: {why}", "Action refused: {why}";
        confirm_mute(name) = "Rendre {name} muet sur tout le serveur\u{a0}?", "Server mute {name}?";
        confirm_unmute(name) = "Rétablir la voix de {name} sur le serveur\u{a0}?", "Server unmute {name}?";
        confirm_deafen(name) = "Mettre {name} en sourdine sur tout le serveur\u{a0}?", "Server deafen {name}?";
        confirm_undeafen(name) = "Retirer la sourdine de {name} sur le serveur\u{a0}?", "Server undeafen {name}?";
        confirm_move(name, channel) = "Déplacer {name} vers {channel}\u{a0}?", "Move {name} to {channel}?";
        confirm_disconnect(name) = "Déconnecter {name} du vocal\u{a0}?", "Disconnect {name} from voice?";
        // Colonne « En ligne » de la page Amis (lot « vocal »).
        and(names, last) = "{names} et {last}", "{names} and {last}";
        elapsed(time) = "Temps écoulé\u{a0}: {time}", "Elapsed: {time}";
    }
}
