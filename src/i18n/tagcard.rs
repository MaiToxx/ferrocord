//! Textes de la carte du tag de serveur et des pastilles de liens de salon (lot L117).
//! Module enfant de `table`.

/// Textes constants.
pub mod t {
    use super::super::super::Text;

    texts! {
        GO_TO_SERVER = "Aller au serveur", "Go to server";
        RETRY = "Réessayer", "Retry";
        UNAVAILABLE = "Informations du serveur indisponibles", "Server information unavailable";
        TRY_LATER = "Réessayez dans un instant", "Try again in a moment";
        OFFLINE = "Hors ligne", "Offline";
        LOADING = "Chargement…", "Loading…";
        SERVER_TAG = "Tag de serveur", "Server tag";
        PILL_UNKNOWN_CHANNEL = "salon inconnu", "unknown channel";
        GUIDE_CUSTOMIZE = "Personnaliser", "Customize";
        GUIDE_BROWSE = "Parcourir les salons", "Browse channels";
        GUIDE_GUIDE = "Guide du serveur", "Server guide";
        PILL_UNKNOWN_DM = "Conversation inconnue", "Unknown conversation";
    }
}
