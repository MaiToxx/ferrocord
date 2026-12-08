//! Textes de la connexion par identifiant et mot de passe, de l'A2F et de la
//! fenêtre de vérification (lot L106). Module enfant de `table`, mêmes macros.
//! Les refus de connexion sont des cas fixes : le texte de Discord n'est
//! jamais montré.

/// Textes constants.
pub mod t {
    use super::super::super::Text;

    texts! {
        // Formulaire.
        LOGIN_LABEL = "E-MAIL OU NUMÉRO DE TÉLÉPHONE", "EMAIL OR PHONE NUMBER";
        PASSWORD_LABEL = "MOT DE PASSE", "PASSWORD";
        FORGOT = "Mot de passe oublié\u{a0}?", "Forgot your password?";
        SIGN_IN = "Se connecter", "Log in";
        SIGNING_IN = "Connexion…", "Logging in…";
        NEED_ACCOUNT = "Besoin d'un compte\u{a0}?", "Need an account?";
        REGISTER = "S'inscrire", "Register";
        TOKEN_LINK = "Se connecter avec un jeton", "Log in with a token";
        HIDE_TOKEN = "Masquer le jeton", "Hide the token";
        // Seconde étape.
        MFA_TITLE = "Authentification à deux facteurs", "Two-factor authentication";
        MFA_TOTP = "Saisissez le code à 6 chiffres de votre application d'authentification.", "Enter the 6-digit code from your authenticator app.";
        MFA_SMS = "Saisissez le code à 6 chiffres reçu par SMS.", "Enter the 6-digit code you received by text message.";
        MFA_BACKUP = "Saisissez un de vos codes de secours (8 caractères).", "Enter one of your backup codes (8 characters).";
        MFA_CODE = "CODE", "CODE";
        MFA_USE_TOTP = "Utiliser l'application d'authentification", "Use the authenticator app";
        MFA_USE_SMS = "Recevoir un code par SMS", "Get a code by text message";
        MFA_USE_BACKUP = "Utiliser un code de secours", "Use a backup code";
        MFA_RESEND = "Renvoyer le SMS", "Resend the text message";
        MFA_SMS_SENT = "Un SMS vient d'être envoyé.", "A text message was just sent.";
        MFA_BACK = "Retour", "Back";
        MFA_CHECKING = "Vérification du code…", "Checking the code…";
        // Fenêtre de vérification.
        VERIFY_TITLE = "Vérification", "Verification";
        VERIFY_NOW = "Vérifier", "Verify";
        VERIFY_CANCEL = "Annuler", "Cancel";
        VERIFY_PREPARING = "Préparation de la vérification…", "Preparing the verification…";
        VERIFY_WAITING = "Terminez la vérification dans la zone ci-dessous. Échap annule.", "Complete the verification in the area below. Esc cancels.";
        VERIFY_LOGIN = "Connexion à Discord", "Logging in to Discord";
        VERIFY_CONSENT = "La vérification est fournie par hCaptcha, un service tiers\u{a0}: elle se charge quand vous cliquez sur «\u{a0}Vérifier\u{a0}».", "The verification is provided by hCaptcha, a third-party service: it loads when you click “Verify”.";
        VERIFY_RISK = "Discord peut ensuite demander à un compte récent de vérifier un numéro de téléphone\u{a0}; faire cette vérification dans l'application officielle est plus sûr.", "Discord may then ask a recent account to verify a phone number; doing that check in the official app is safer.";
        VERIFY_INVISIBLE = "Cette vérification se lance d'un clic.", "This verification starts with a click.";
        VERIFY_FAILED = "La vérification n'a pas abouti. Réessayez.", "The verification did not complete. Try again.";
        VERIFY_NO_VIEW = "Discord demande une vérification que Ferrocord ne peut pas afficher ici. Faites cette action dans l'application officielle.", "Discord is asking for a verification that Ferrocord cannot show here. Do this action in the official app.";
        VERIFY_DONE = "Vérification terminée.", "Verification complete.";
        // Cas de refus de la connexion.
        E_INVALID_LOGIN = "Identifiant ou mot de passe incorrect.", "Wrong login or password.";
        E_NEW_LOCATION = "Discord vous a envoyé un e-mail pour confirmer cette connexion. Ouvrez le lien, puis reconnectez-vous.", "Discord emailed you to confirm this login. Open the link, then log in again.";
        E_PASSWORD_RESET = "Discord exige de changer le mot de passe de ce compte. Faites-le sur le site de Discord, puis reconnectez-vous.", "Discord requires this account's password to be reset. Do it on Discord's website, then log in again.";
        E_INVALID_CODE = "Ce code n'a pas été accepté. Vérifiez-le et réessayez.", "That code was not accepted. Check it and try again.";
        E_TICKET_EXPIRED = "La connexion a pris trop de temps. Saisissez de nouveau votre mot de passe.", "This login took too long. Enter your password again.";
        E_CAPTCHA_REJECTED = "Discord a redemandé une vérification. Réessayez plus tard.", "Discord asked for another verification. Try again later.";
        E_CAPTCHA_ABANDONED = "La vérification a été annulée ou a expiré. Réessayez.", "The verification was cancelled or expired. Try again.";
        E_UNSUPPORTED_MFA = "Ce compte n'accepte ici qu'une clé de sécurité ou une clé d'accès. Utilisez le QR code ou un jeton.", "This account only accepts a security key or passkey here. Use the QR code or a token.";
        E_REQUIRED_ACTION = "Terminez cette étape sur le site de Discord, puis reconnectez-vous.", "Finish this step on Discord's website, then log in again.";
        E_UNSUPPORTED_CAPTCHA = "Discord demande une vérification que Ferrocord ne sait pas afficher. Utilisez le QR code ou un jeton.", "Discord is asking for a verification Ferrocord cannot show. Use the QR code or a token.";
        E_NO_CAPTCHA_VIEW = "Discord demande une vérification que Ferrocord ne peut pas afficher ici. Utilisez le QR code ou un jeton.", "Discord is asking for a verification Ferrocord cannot show here. Use the QR code or a token.";
        E_RESTRICTED = "Discord a arrêté cette connexion pour une raison liée au compte. Consultez l'application officielle.", "Discord stopped this login for an account-related reason. Check the official app.";
        E_BLOCKED = "Discord a bloqué cette demande. Patientez avant de réessayer.", "Discord blocked this request. Wait before trying again.";
        E_NETWORK = "Impossible de joindre Discord. Vérifiez votre connexion et réessayez.", "Could not reach Discord. Check your connection and try again.";
        E_PROTOCOL = "Discord a envoyé une réponse de connexion que Ferrocord ne comprend pas.", "Discord sent a login response Ferrocord does not understand.";
        // Sous-titre discret après un refus du pare-feu ou du compte.
        QR_ADVISED = "Le QR code reste la voie la plus sûre.", "The QR code remains the safest way in.";
    }
}

/// Textes à paramètres.
pub mod f {
    use super::super::super::{fill::fill, Lang};

    templates! {
        retry_in(n) = "Réessayez dans {n}\u{a0}s", "Try again in {n} s";
        e_rate_limited(n) = "Discord limite les connexions. Patientez {n}\u{a0}s avant de réessayer.", "Discord is limiting logins. Wait {n} s before trying again.";
        e_rejected(status) = "Discord a répondu {status} à la connexion.", "Discord answered the login with {status}.";
        verify_join(name) = "Rejoindre le serveur {name}", "Join the server {name}";
        verify_friend(name) = "Demande d'ami à {name}", "Friend request to {name}";
        verify_accept(name) = "Accepter la demande de {name}", "Accept the request from {name}";
        verify_dm(name) = "Message privé à {name}", "Direct message to {name}";
    }
}
