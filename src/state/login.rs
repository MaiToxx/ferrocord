// Adapté de Serein (crates/discord-api/src/login.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Connexion par e-mail (ou téléphone) et mot de passe : ce que le réseau
//! (`net::login`) apprend à l'interface. Les erreurs sont des CAS FIXES,
//! traduits par `i18n::login` : le texte de refus de Discord n'est jamais
//! montré. Mot de passe, code, ticket et jeton sont effacés de la mémoire
//! à leur libération et n'entrent dans aucun `Debug` ni journal.

use crate::account::Token;
use crate::net::captcha::{Challenge, Solved};
use std::fmt;
use std::sync::Arc;
use tokio::sync::mpsc as tmpsc;
use zeroize::Zeroizing;

/// Pourquoi une tentative de connexion s'est arrêtée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginError {
    /// Identifiant ou mot de passe refusé.
    InvalidLogin,
    /// Discord a envoyé un e-mail pour confirmer ce nouvel emplacement.
    NewLocation,
    /// Discord exige de changer le mot de passe avant tout.
    PasswordReset,
    /// Code A2F refusé.
    InvalidCode,
    /// Le ticket de l'A2F a expiré : retour au mot de passe.
    TicketExpired,
    /// Un second défi a suivi un défi résolu : il n'est pas résolu à nouveau.
    CaptchaRejected,
    /// Le défi n'a pas été résolu à temps ou a été annulé.
    CaptchaAbandoned,
    /// Aucune méthode d'A2F utilisable ici (clé de sécurité, clé d'accès).
    UnsupportedMfa,
    /// Discord veut une étape sur son site avant d'ouvrir la session.
    RequiredAction,
    /// Un défi que Ferrocord ne sait pas afficher.
    UnsupportedCaptcha,
    /// Le défi est exigé, mais aucune vue ne peut l'afficher ici.
    NoCaptchaView,
    /// Compte restreint (suspendu, désactivé…) : voir l'application officielle.
    Restricted,
    /// Page de blocage du pare-feu.
    Blocked,
    /// Secondes d'attente demandées par Discord (429).
    RateLimited(u32),
    Network,
    Rejected(u16),
    /// Réponse mal formée.
    Protocol,
}

/// Méthode de la seconde étape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MfaMethod {
    Totp,
    Sms,
    Backup,
}

impl MfaMethod {
    pub fn route(self) -> &'static str {
        match self {
            Self::Totp => "/auth/mfa/totp",
            Self::Sms => "/auth/mfa/sms",
            Self::Backup => "/auth/mfa/backup",
        }
    }

    /// Longueur du code : 6 chiffres (application, SMS) ou 8 caractères (secours).
    pub fn code_len(self) -> usize {
        if self == Self::Backup { 8 } else { 6 }
    }

    /// Le code tel que le formulaire de Discord l'envoie : espaces et tirets
    /// retirés, minuscules pour un code de secours ; `None` si sa longueur
    /// est fausse (aucune requête ne part alors).
    pub fn normalize(self, code: &str) -> Option<Zeroizing<String>> {
        let code = Zeroizing::new(match self {
            Self::Totp | Self::Sms => code.chars().filter(char::is_ascii_digit).collect::<String>(),
            Self::Backup => code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect(),
        });
        (code.len() == self.code_len()).then_some(code)
    }
}

/// La seconde étape demandée après un mot de passe juste.
pub struct MfaChallenge {
    pub(crate) ticket: Zeroizing<String>,
    pub(crate) instance: Option<String>,
    pub totp: bool,
    pub sms: bool,
    pub backup: bool,
}

impl MfaChallenge {
    /// Méthode proposée d'abord : application, puis code de secours, puis SMS.
    pub fn default_method(&self) -> Option<MfaMethod> {
        [MfaMethod::Totp, MfaMethod::Backup, MfaMethod::Sms].into_iter().find(|m| self.allows(*m))
    }

    pub fn allows(&self, method: MfaMethod) -> bool {
        match method {
            MfaMethod::Totp => self.totp,
            MfaMethod::Sms => self.sms,
            MfaMethod::Backup => self.backup,
        }
    }

    /// Le SMS est la seule méthode : il est envoyé d'office.
    pub fn sms_only(&self) -> bool {
        self.sms && !self.totp && !self.backup
    }

    /// Une étape fictive pour l'aperçu hors ligne.
    #[doc(hidden)]
    pub fn fixture(totp: bool, sms: bool, backup: bool) -> Self {
        Self { ticket: Zeroizing::new("ticket-fictif".into()), instance: None, totp, sms, backup }
    }
}

impl fmt::Debug for MfaChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MfaChallenge(<masqué>)")
    }
}

/// Suite d'une demande de connexion.
#[derive(Debug)]
pub enum LoginStep {
    Token(Token),
    Mfa(MfaChallenge),
    /// Défi à résoudre par la personne, puis la demande est rejouée une fois.
    Captcha(Challenge),
}

/// Une demande à la tâche réseau (une à la fois).
pub enum LoginRequest {
    Password { login: Zeroizing<String>, password: Zeroizing<String>, solved: Option<Solved> },
    Mfa { challenge: Arc<MfaChallenge>, method: MfaMethod, code: Zeroizing<String> },
    Sms { challenge: Arc<MfaChallenge> },
}

impl fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoginRequest(<masqué>)")
    }
}

/// Réponse à une demande.
#[derive(Debug)]
pub enum LoginEvent {
    /// Mot de passe ou code : la suite, ou le refus.
    Step(Result<LoginStep, LoginError>),
    /// SMS demandé.
    SmsSent(Result<(), LoginError>),
}

/// Une tentative de connexion ouverte : une tâche, une file d'une place.
/// La lâcher arrête la tâche et efface ce qu'elle tient.
pub struct LoginSession {
    requests: tmpsc::Sender<LoginRequest>,
    events: std::sync::mpsc::Receiver<LoginEvent>,
    _guard: Box<dyn Send>,
}

impl LoginSession {
    pub fn new(requests: tmpsc::Sender<LoginRequest>, events: std::sync::mpsc::Receiver<LoginEvent>, guard: Box<dyn Send>) -> Self {
        Self { requests, events, _guard: guard }
    }

    /// Met la demande en file ; `false` si la tâche est arrêtée ou si la file d'une place est pleine
    /// (elle se vide dès que la tâche prend la demande : le garde réel d'« une tentative à la fois »
    /// est l'étape de l'interface).
    pub fn send(&self, request: LoginRequest) -> bool {
        self.requests.try_send(request).is_ok()
    }

    /// Réponses arrivées depuis le dernier appel.
    pub fn poll(&self) -> Vec<LoginEvent> {
        self.events.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(m: MfaMethod, s: &str) -> Option<String> {
        m.normalize(s).map(|c| c.to_string())
    }

    #[test]
    fn codes_are_normalised_as_the_form_sends_them() {
        assert_eq!(norm(MfaMethod::Totp, "123 456").as_deref(), Some("123456"));
        assert_eq!(norm(MfaMethod::Sms, "123-456 ").as_deref(), Some("123456"));
        assert_eq!(norm(MfaMethod::Backup, "ABCD-1234").as_deref(), Some("abcd1234"));
        assert_eq!(norm(MfaMethod::Totp, "12345"), None);
        assert_eq!(norm(MfaMethod::Totp, "1234567"), None);
        assert_eq!(norm(MfaMethod::Backup, "abcd123"), None);
        assert_eq!(norm(MfaMethod::Totp, "abcdef"), None, "des lettres ne sont pas un code à chiffres");
    }

    #[test]
    fn default_method_is_totp_then_backup_then_sms() {
        let m = |t, s, b| MfaChallenge::fixture(t, s, b).default_method();
        assert_eq!(m(true, true, true), Some(MfaMethod::Totp));
        assert_eq!(m(false, true, true), Some(MfaMethod::Backup));
        assert_eq!(m(false, true, false), Some(MfaMethod::Sms));
        assert_eq!(m(false, false, false), None);
        assert!(MfaChallenge::fixture(false, true, false).sms_only());
        assert!(!MfaChallenge::fixture(true, true, false).sms_only());
    }

    #[test]
    fn debug_hides_the_ticket() {
        let c = MfaChallenge::fixture(true, false, false);
        assert!(!format!("{c:?}").contains("fictif"));
    }
}
