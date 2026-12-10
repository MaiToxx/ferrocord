// Disposition de l'écran inspirée de Serein (apps/desktop/src/native_login.rs), © 2026 Serein contributors, MIT OR Apache-2.0 ; `secret_input` repris sous MIT.
//! Connexion par identifiant (e-mail ou téléphone) et mot de passe, puis
//! étape A2F (lot L106). Le réseau est dans `net::login` ; l'écran ne voit
//! que `state::login`.
//!
//! Une seule tentative à la fois : le mot de passe envoyé, le QR code est
//! lâché jusqu'à la fin ; un QR lu désactive le formulaire. Le mot de passe
//! vit dans un tampon effacé (512 octets réservés d'avance, jamais déplacé),
//! l'historique d'annulation d'egui est vidé à chaque image, et le tout est
//! effacé à la fin de chaque tentative (refus, défi annulé, étape A2F,
//! écran quitté). Aucune animation : une image à l'échéance d'un 429.

use super::accounts::{Phase, TOKEN_FIELD};
use super::App;
use crate::i18n::table::login::{f as lf, t as lt};
use crate::i18n::verbatim::{f as vf, t as vt};
use crate::i18n::Lang;
use crate::net::captcha::Solved;
use crate::state::challenge::{Pending, Target};
use crate::state::login::{LoginError, LoginEvent, LoginRequest, LoginSession, LoginStep, MfaChallenge, MfaMethod};
use crate::theme::Tokens;
use eframe::egui::{self, Key, RichText};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub(super) const LOGIN_FIELD: &str = "ferrocord_champ_identifiant";
pub(super) const PASSWORD_FIELD: &str = "ferrocord_champ_mot_de_passe";
pub(super) const CODE_FIELD: &str = "ferrocord_champ_code_a2f";
/// Octets réservés au mot de passe avant la première frappe : il ne se réalloue jamais.
const PASSWORD_ROOM: usize = 512;
const MAX_LOGIN: usize = 254;
const MAX_PASSWORD: usize = 128;
const FORGOT_URL: &str = "https://discord.com/login";
const REGISTER_URL: &str = "https://discord.com/register";

/// Étape de la tentative.
enum Stage {
    /// Formulaire libre.
    Form,
    /// Demande partie : champs et bouton désactivés.
    Sending,
    /// Défi posé : la fenêtre de vérification attend la personne.
    Verify,
    /// Seconde étape.
    Mfa(Mfa),
}

struct Mfa {
    challenge: Arc<MfaChallenge>,
    method: MfaMethod,
    code: Zeroizing<String>,
    /// Une demande (code ou SMS) est partie.
    sending: bool,
    sms_sent: bool,
    error: Option<LoginError>,
    focus: bool,
}

pub(super) struct PasswordLogin {
    session: Option<LoginSession>,
    /// La tentative a déjà été ouverte pour cet écran (une seule fois).
    tried: bool,
    /// Identifiant : non secret, gardé jusqu'à la fermeture de l'écran.
    login: String,
    password: Zeroizing<String>,
    stage: Stage,
    error: Option<LoginError>,
    token_open: bool,
    focus_pending: bool,
}

impl Default for PasswordLogin {
    fn default() -> Self {
        Self { session: None, tried: false, login: String::new(), password: Zeroizing::default(), stage: Stage::Form, error: None, token_open: false, focus_pending: true }
    }
}

/// Texte d'un cas de refus (jamais celui de Discord).
pub(super) fn error_text(lang: Lang, e: &LoginError) -> String {
    let t = |k: crate::i18n::Text| k.get(lang).to_string();
    match e {
        LoginError::InvalidLogin => t(lt::E_INVALID_LOGIN),
        LoginError::NewLocation => t(lt::E_NEW_LOCATION),
        LoginError::PasswordReset => t(lt::E_PASSWORD_RESET),
        LoginError::InvalidCode => t(lt::E_INVALID_CODE),
        LoginError::TicketExpired => t(lt::E_TICKET_EXPIRED),
        LoginError::CaptchaRejected => t(lt::E_CAPTCHA_REJECTED),
        LoginError::CaptchaAbandoned => t(lt::E_CAPTCHA_ABANDONED),
        LoginError::UnsupportedMfa => t(lt::E_UNSUPPORTED_MFA),
        LoginError::RequiredAction => t(lt::E_REQUIRED_ACTION),
        LoginError::UnsupportedCaptcha => t(lt::E_UNSUPPORTED_CAPTCHA),
        LoginError::NoCaptchaView => t(lt::E_NO_CAPTCHA_VIEW),
        LoginError::Restricted => t(lt::E_RESTRICTED),
        LoginError::Blocked => t(lt::E_BLOCKED),
        LoginError::RateLimited(n) => lf::e_rate_limited(lang, n),
        LoginError::Network => t(lt::E_NETWORK),
        LoginError::Rejected(status) => lf::e_rejected(lang, status),
        LoginError::Protocol => t(lt::E_PROTOCOL),
    }
}

/// Vide l'historique d'annulation d'un champ de secret : egui y garde des
/// copies du texte tapé, même pour un champ de mot de passe.
fn forget_undo(ctx: &egui::Context, id: egui::Id) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        state.clear_undoer();
        state.store(ctx, id);
    }
}

fn pressed_enter(ui: &egui::Ui, field: &egui::Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// Bouton plein de la connexion, sur toute la largeur et de la hauteur `button_height` (44 dans les
/// préréglages calqués) : dans ceux-ci, le bouton du gabarit (survol et appui du client) ; ailleurs,
/// le bouton d'egui à fond d'accent.
pub(super) fn primary_button(ui: &mut egui::Ui, t: &Tokens, text: &str, enabled: bool) -> egui::Response {
    if t.calque() {
        return ui.add_enabled_ui(enabled, |ui| crate::ui::widgets::button_tall(ui, t, crate::ui::widgets::Kind::Primary, text, t.layout.button_height)).inner;
    }
    let text = RichText::new(text).family(crate::ui::fonts::demi()).strong().color(t.colors.on_accent);
    ui.add_enabled(enabled, egui::Button::new(text).fill(t.colors.accent).min_size(egui::vec2(ui.available_width(), t.layout.button_height)))
}

impl App {
    /// Une limite de débit retient formulaire et QR jusqu'à l'échéance ; une
    /// seule image est demandée, à l'échéance.
    pub(super) fn login_waiting(&self, ctx: &egui::Context) -> bool {
        let Some(until) = self.login_wait else { return false };
        let now = Instant::now();
        if now >= until {
            return false;
        }
        ctx.request_repaint_after(until - now);
        true
    }

    /// Le formulaire est libre : ni envoi, ni défi, ni A2F, ni QR lu.
    pub(super) fn pw_free(&self) -> bool {
        matches!(self.pw.stage, Stage::Form) && !self.qr_holds_form()
    }

    /// L'écran quitté (ou une session ouverte) : tentative lâchée, secrets effacés.
    pub(super) fn pw_reset(&mut self) {
        self.pw_wipe_password();
        self.ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(CODE_FIELD)));
        if let Stage::Verify = self.pw.stage
            && self.store.challenge.is_pending_for(&Target::Login)
        {
            self.store.challenge.clear();
        }
        self.pw = PasswordLogin::default();
        self.login_wait = None;
        self.qr_auto = true;
        self.qr_hidden = false;
    }

    /// Mot de passe effacé : le tampon, et l'état egui du champ (dont l'historique).
    fn pw_wipe_password(&mut self) {
        zeroize::Zeroize::zeroize(&mut *self.pw.password);
        self.ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(PASSWORD_FIELD)));
    }

    /// Chaque image de logique : ouverture de la tentative, réponses du réseau.
    pub(super) fn pw_tick(&mut self) {
        if self.phase != Phase::Login {
            if self.pw.tried || !self.pw.login.is_empty() || !matches!(self.pw.stage, Stage::Form) {
                self.pw_reset();
            }
            return;
        }
        if !self.pw.tried {
            self.pw.tried = true;
            self.pw.session = self.backend.password_login();
        }
        // Le défi jeté (autre session, délai passé) : la tentative est finie.
        if let Stage::Verify = self.pw.stage
            && !self.store.challenge.is_pending_for(&Target::Login)
        {
            self.pw_wipe_password();
            self.pw.stage = Stage::Form;
            self.pw.error = Some(LoginError::CaptchaAbandoned);
            self.qr_auto = true;
        }
        let Some(events) = self.pw.session.as_ref().map(LoginSession::poll) else { return };
        for event in events {
            match event {
                LoginEvent::Step(Ok(LoginStep::Token(token))) => {
                    self.pw_reset();
                    self.qr_close();
                    let remember = self.remember;
                    self.add_account(token, remember);
                    return;
                }
                LoginEvent::Step(Ok(LoginStep::Mfa(challenge))) => {
                    self.pw_wipe_password();
                    self.pw_mfa(challenge);
                }
                LoginEvent::Step(Ok(LoginStep::Captcha(challenge))) => {
                    let request = self.store.challenge.next_request();
                    let shown = self.captcha.enabled() && self.store.challenge.offer(Pending { target: Target::Login, request, challenge }, Instant::now());
                    if shown {
                        self.pw.stage = Stage::Verify;
                    } else {
                        // Pas de vue pour l'afficher (ou un défi déjà en attente) : le repli est dit.
                        self.pw_failed(LoginError::NoCaptchaView);
                    }
                }
                LoginEvent::Step(Err(e)) => self.pw_failed(e),
                LoginEvent::SmsSent(r) => {
                    if let Stage::Mfa(m) = &mut self.pw.stage {
                        m.sending = false;
                        match r {
                            Ok(()) => m.sms_sent = true,
                            Err(e) => m.error = Some(e),
                        }
                    }
                    if let Stage::Mfa(m) = &self.pw.stage
                        && let Some(LoginError::RateLimited(secs)) = m.error
                    {
                        self.pw_hold(secs);
                    }
                }
            }
        }
    }

    /// Une limite de débit retient formulaire et QR.
    fn pw_hold(&mut self, secs: u32) {
        self.login_wait = Some(Instant::now() + Duration::from_secs(u64::from(secs)));
        self.login_wait_secs = secs;
    }

    /// La seconde étape : méthode par défaut, et SMS d'office s'il est seul.
    fn pw_mfa(&mut self, challenge: MfaChallenge) {
        let Some(method) = challenge.default_method() else {
            return self.pw_failed(LoginError::UnsupportedMfa);
        };
        let challenge = Arc::new(challenge);
        let mut m = Mfa { challenge: challenge.clone(), method, code: Zeroizing::default(), sending: false, sms_sent: false, error: None, focus: true };
        if challenge.sms_only() {
            m.sending = self.pw.session.as_ref().is_some_and(|s| s.send(LoginRequest::Sms { challenge }));
        }
        self.pw.stage = Stage::Mfa(m);
        self.pw.error = None;
    }

    /// Fin d'une tentative sur un refus. Dans l'étape A2F, seul un ticket
    /// expiré en sort ; un code faux reste devant son champ.
    fn pw_failed(&mut self, e: LoginError) {
        if let LoginError::RateLimited(secs) = e {
            self.pw_hold(secs);
        }
        if let Stage::Mfa(m) = &mut self.pw.stage
            && !matches!(e, LoginError::TicketExpired | LoginError::UnsupportedMfa)
        {
            m.sending = false;
            m.error = Some(e);
            m.focus = true;
            return;
        }
        self.pw_wipe_password();
        self.pw.stage = Stage::Form;
        self.pw.error = Some(e);
        self.pw.focus_pending = true;
        self.qr_auto = true;
    }

    /// Envoi du mot de passe (Entrée ou bouton). Un champ vide : le focus y va.
    fn pw_submit(&mut self) {
        // Une seule tentative à la fois : ni pendant un envoi, ni devant un défi, ni à l'étape A2F.
        if !matches!(self.pw.stage, Stage::Form) {
            return;
        }
        let login = self.pw.login.trim().to_string();
        if login.is_empty() || self.pw.password.is_empty() {
            self.pw.focus_pending = true;
            return;
        }
        let request = LoginRequest::Password { login: Zeroizing::new(login), password: Zeroizing::new(self.pw.password.to_string()), solved: None };
        self.pw_send(request);
    }

    fn pw_send(&mut self, request: LoginRequest) {
        // Une seule tentative à la fois : le QR code est lâché (connexion fermée).
        self.qr_close();
        self.pw.error = None;
        self.login_error = None;
        let sent = self.pw.session.as_ref().is_some_and(|s| s.send(request));
        if sent {
            self.pw.stage = Stage::Sending;
        } else {
            self.pw_failed(LoginError::Network);
        }
    }

    /// La personne a résolu le défi de la connexion : la demande part à nouveau, une fois.
    pub(super) fn pw_solved(&mut self, solved: Solved) {
        let login = self.pw.login.trim().to_string();
        let request = LoginRequest::Password { login: Zeroizing::new(login), password: Zeroizing::new(self.pw.password.to_string()), solved: Some(solved) };
        self.pw_send(request);
    }

    /// Défi annulé, expiré ou jeté : la tentative se termine, le mot de passe est effacé.
    pub(super) fn pw_abandoned(&mut self, e: LoginError) {
        self.pw_failed(e);
    }

    /// Bouton « Se connecter » de la seconde étape ; longueur fausse : aucune requête.
    fn mfa_submit(&mut self) {
        let Stage::Mfa(m) = &mut self.pw.stage else { return };
        if m.sending || m.method.normalize(&m.code).is_none() {
            m.focus = true;
            return;
        }
        let request = LoginRequest::Mfa { challenge: m.challenge.clone(), method: m.method, code: Zeroizing::new(m.code.to_string()) };
        m.error = None;
        let sent = self.pw.session.as_ref().is_some_and(|s| s.send(request));
        if let Stage::Mfa(m) = &mut self.pw.stage {
            m.sending = sent;
            if !sent {
                m.error = Some(LoginError::Network);
            }
        }
    }

    fn mfa_sms(&mut self) {
        let Stage::Mfa(m) = &mut self.pw.stage else { return };
        if m.sending {
            return;
        }
        m.method = MfaMethod::Sms;
        m.error = None;
        m.code.clear();
        m.focus = true;
        let sent = self.pw.session.as_ref().is_some_and(|s| s.send(LoginRequest::Sms { challenge: m.challenge.clone() }));
        m.sending = sent;
    }

    /// Retour au mot de passe : le code et le ticket sont lâchés.
    fn mfa_back(&mut self) {
        self.ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(CODE_FIELD)));
        self.pw.stage = Stage::Form;
        self.pw.error = None;
        self.pw.focus_pending = true;
        self.qr_auto = true;
    }

    /// Formulaire d'identifiant et de mot de passe, puis le jeton collé, replié.
    pub(super) fn credentials_ui(&mut self, ui: &mut egui::Ui, t: &Tokens, side_qr: bool) {
        let lang = self.lang;
        let waiting = self.login_waiting(ui.ctx());
        let sending = matches!(self.pw.stage, Stage::Sending | Stage::Verify);
        let locked = sending || waiting || self.qr_holds_form();
        let width = ui.available_width();
        let pad = (t.spacing.item_x + t.spacing.item_y).round() as i8;
        let mut submit = false;
        if self.pw.password.capacity() < PASSWORD_ROOM {
            self.pw.password.reserve(PASSWORD_ROOM);
        }
        let pw = &mut self.pw;
        ui.add_enabled_ui(!locked, |ui| {
            super::widgets::field_label(ui, t, lt::LOGIN_LABEL.get(lang));
            let login = ui.add_sized(
                [width, t.field_height()],
                egui::TextEdit::singleline(&mut pw.login).id(egui::Id::unique(LOGIN_FIELD)).char_limit(MAX_LOGIN).margin(egui::Margin::symmetric(pad, 0)).align(egui::Align2::LEFT_CENTER),
            );
            ui.add_space(t.spacing.login_field_gap);
            super::widgets::field_label(ui, t, lt::PASSWORD_LABEL.get(lang));
            let password = ui.add_sized(
                [width, t.field_height()],
                egui::TextEdit::singleline(&mut *pw.password)
                    .id(egui::Id::unique(PASSWORD_FIELD))
                    .password(true)
                    .char_limit(MAX_PASSWORD)
                    .margin(egui::Margin::symmetric(pad, 0))
                    .align(egui::Align2::LEFT_CENTER),
            );
            forget_undo(ui.ctx(), password.id);
            // Le premier champ encore à remplir.
            if std::mem::take(&mut pw.focus_pending) {
                if pw.login.trim().is_empty() {
                    login.request_focus();
                } else {
                    password.request_focus();
                }
            }
            submit = pressed_enter(ui, &login) || pressed_enter(ui, &password);
        });
        ui.add_space(t.spacing.login_field_gap);
        if super::widgets::button(ui, t, super::widgets::Kind::Link, lt::FORGOT.get(lang)).clicked() {
            crate::install::browser::open(FORGOT_URL);
        }
        ui.add_space(t.spacing.login_button_gap);
        let label = if sending {
            lt::SIGNING_IN.get(lang).to_string()
        } else if waiting {
            lf::retry_in(lang, self.login_wait_secs)
        } else {
            lt::SIGN_IN.get(lang).to_string()
        };
        // Actif même avec un champ vide, comme le formulaire de Discord : le clic envoie le focus au champ.
        if primary_button(ui, t, &label, !locked).clicked() {
            submit = true;
        }
        if submit && !locked {
            self.pw_submit();
        }
        ui.add_space(t.spacing.login_field_gap);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(lt::NEED_ACCOUNT.get(lang)).small().color(t.colors.muted));
            if super::widgets::button(ui, t, super::widgets::Kind::Link, lt::REGISTER.get(lang)).clicked() {
                crate::install::browser::open(REGISTER_URL);
            }
        });
        ui.add_space(t.spacing.login_field_gap);
        match self.accounts.vault_name() {
            Some(vault) => {
                crate::ui::choice::check_box(ui, t, &mut self.remember, vt::REMEMBER_ME.get(lang));
                let note = if self.remember { vf::saved_once_accepted(lang, vault) } else { vt::SESSION_ONLY.get(lang).into() };
                ui.label(RichText::new(note).small().color(t.colors.faint));
            }
            None => {
                ui.label(RichText::new(vt::NO_VAULT_SESSION_ONLY.get(lang)).small().color(t.colors.faint));
            }
        }
        if let Some(e) = &self.prefs.file_error {
            ui.label(RichText::new(vf::account_list_not_saved(lang, e)).small().color(t.colors.danger));
        }
        if let Some(e) = &self.pw.error {
            ui.add_space(t.spacing.login_error_gap);
            ui.add(egui::Label::new(RichText::new(error_text(lang, e)).color(t.colors.danger)).wrap());
            if matches!(e, LoginError::Blocked | LoginError::Restricted | LoginError::UnsupportedCaptcha | LoginError::NoCaptchaView) {
                ui.label(RichText::new(lt::QR_ADVISED.get(lang)).small().color(t.colors.faint));
            }
        }
        // Le jeton collé : option repliée sous le formulaire.
        ui.add_space(t.spacing.login_field_gap);
        let link = if self.pw.token_open { lt::HIDE_TOKEN } else { lt::TOKEN_LINK };
        if super::widgets::button(ui, t, super::widgets::Kind::Link, link.get(lang)).clicked() {
            self.pw.token_open = !self.pw.token_open;
        }
        if self.pw.token_open {
            self.token_block_ui(ui, t);
        }
        if !side_qr {
            ui.add_space(t.spacing.login_field_gap);
            let qr = crate::i18n::table::qr::t::WITH_QR.get(lang);
            if ui.add_enabled(!locked, egui::Button::new(qr).min_size(egui::vec2(ui.available_width(), t.layout.button_height))).clicked() {
                self.qr_open();
            }
        }
        if let Some(e) = &self.login_error {
            ui.add_space(t.spacing.login_error_gap);
            ui.label(RichText::new(e).color(t.colors.danger));
        }
    }

    /// Champ du jeton et son bouton (le chemin d'avant, replié derrière un lien).
    fn token_block_ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let pad = (t.spacing.item_x + t.spacing.item_y).round() as i8;
        super::widgets::field_label(ui, t, vt::TOKEN_HEADING.get(lang));
        let resp = ui.add_sized(
            [ui.available_width(), t.field_height()],
            egui::TextEdit::singleline(&mut self.token_input)
                .id(egui::Id::unique(TOKEN_FIELD))
                .password(true)
                .hint_text(RichText::new(vt::TOKEN_HINT.get(lang)).color(t.colors.faint))
                .margin(egui::Margin::symmetric(pad, 0))
                .align(egui::Align2::LEFT_CENTER),
        );
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(t.spacing.login_button_gap);
        let go = primary_button(ui, t, vt::LOG_IN.get(lang), true).clicked();
        if go || enter {
            self.submit_token();
        }
    }

    /// Seconde étape : remplace le formulaire, le QR code est caché.
    pub(super) fn mfa_ui(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let lang = self.lang;
        let waiting = self.login_waiting(ui.ctx());
        let pad = (t.spacing.item_x + t.spacing.item_y).round() as i8;
        let Stage::Mfa(m) = &mut self.pw.stage else { return };
        ui.add(egui::Label::new(RichText::new(lt::MFA_TITLE.get(lang)).size(t.typography.title).family(crate::ui::fonts::demi()).color(t.colors.text_strong)).wrap());
        ui.add_space(t.spacing.login_field_gap);
        let hint = match m.method {
            MfaMethod::Totp => lt::MFA_TOTP,
            MfaMethod::Sms => lt::MFA_SMS,
            MfaMethod::Backup => lt::MFA_BACKUP,
        };
        ui.add(egui::Label::new(RichText::new(hint.get(lang)).color(t.colors.muted)).wrap());
        ui.add_space(t.spacing.login_field_gap);
        let (mut submit, mut sms, mut back) = (false, false, false);
        let mut switch = None;
        let locked = m.sending || waiting;
        super::widgets::field_label(ui, t, lt::MFA_CODE.get(lang));
        let field = ui
            .add_enabled_ui(!locked, |ui| {
                let r = ui.add_sized(
                    [ui.available_width(), t.field_height()],
                    egui::TextEdit::singleline(&mut *m.code).id(egui::Id::unique(CODE_FIELD)).char_limit(24).margin(egui::Margin::symmetric(pad, 0)).align(egui::Align2::LEFT_CENTER),
                );
                forget_undo(ui.ctx(), r.id);
                r
            })
            .inner;
        if std::mem::take(&mut m.focus) {
            field.request_focus();
        }
        submit |= pressed_enter(ui, &field);
        ui.add_space(t.spacing.login_button_gap);
        let label = if m.sending { lt::MFA_CHECKING.get(lang).to_string() } else if waiting { lf::retry_in(lang, self.login_wait_secs) } else { lt::SIGN_IN.get(lang).to_string() };
        if primary_button(ui, t, &label, !locked).clicked() {
            submit = true;
        }
        ui.add_space(t.spacing.login_field_gap);
        if m.method == MfaMethod::Sms {
            if m.sms_sent {
                ui.label(RichText::new(lt::MFA_SMS_SENT.get(lang)).small().color(t.colors.faint));
            }
            if super::widgets::button(ui, t, super::widgets::Kind::Link, lt::MFA_RESEND.get(lang)).clicked() && !locked {
                sms = true;
            }
        }
        for (method, text) in [(MfaMethod::Totp, lt::MFA_USE_TOTP), (MfaMethod::Backup, lt::MFA_USE_BACKUP), (MfaMethod::Sms, lt::MFA_USE_SMS)] {
            if method != m.method && m.challenge.allows(method) && super::widgets::button(ui, t, super::widgets::Kind::Link, text.get(lang)).clicked() && !locked {
                switch = Some(method);
            }
        }
        if let Some(e) = &m.error {
            ui.add_space(t.spacing.login_error_gap);
            ui.add(egui::Label::new(RichText::new(error_text(lang, e)).color(t.colors.danger)).wrap());
        }
        ui.add_space(t.spacing.login_field_gap);
        if super::widgets::button(ui, t, super::widgets::Kind::Link, lt::MFA_BACK.get(lang)).clicked() {
            back = true;
        }
        match switch {
            Some(MfaMethod::Sms) => sms = true,
            Some(method) => {
                m.method = method;
                m.error = None;
                m.code.clear();
                m.focus = true;
            }
            None => {}
        }
        if back {
            self.mfa_back();
        } else if sms {
            self.mfa_sms();
        } else if submit && !waiting {
            self.mfa_submit();
        }
    }

    /// Aperçu hors ligne : l'étape A2F, sans réseau.
    #[doc(hidden)]
    pub fn preview_mfa_login(&mut self) {
        self.pw.tried = true;
        self.pw.stage = Stage::Mfa(Mfa {
            challenge: Arc::new(MfaChallenge::fixture(true, true, true)),
            method: MfaMethod::Totp,
            code: Zeroizing::default(),
            sending: false,
            sms_sent: false,
            error: None,
            focus: false,
        });
    }

    /// Aperçu hors ligne : le formulaire rempli, avec un refus.
    #[doc(hidden)]
    pub fn preview_password_login(&mut self, filled: bool, error: Option<LoginError>) {
        self.pw.tried = true;
        self.pw.focus_pending = false;
        if filled {
            self.pw.login = "alice@exemple.test".into();
            self.pw.password = Zeroizing::new("exemple".into());
        }
        self.pw.error = error;
    }

    /// La seconde étape (A2F) remplace le formulaire.
    pub(super) fn pw_in_mfa(&self) -> bool {
        matches!(self.pw.stage, Stage::Mfa(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_has_a_text_in_both_languages_and_none_is_discords() {
        for lang in [Lang::Fr, Lang::En] {
            for e in [
                LoginError::InvalidLogin,
                LoginError::NewLocation,
                LoginError::PasswordReset,
                LoginError::InvalidCode,
                LoginError::TicketExpired,
                LoginError::CaptchaRejected,
                LoginError::CaptchaAbandoned,
                LoginError::UnsupportedMfa,
                LoginError::RequiredAction,
                LoginError::UnsupportedCaptcha,
                LoginError::NoCaptchaView,
                LoginError::Restricted,
                LoginError::Blocked,
                LoginError::RateLimited(12),
                LoginError::Network,
                LoginError::Rejected(502),
                LoginError::Protocol,
            ] {
                assert!(!error_text(lang, &e).is_empty(), "{e:?}");
            }
        }
        assert!(error_text(Lang::Fr, &LoginError::RateLimited(12)).contains("12\u{a0}s"));
        assert!(error_text(Lang::Fr, &LoginError::NewLocation).contains("e-mail"));
    }

    #[test]
    fn the_password_field_keeps_no_undo_history() {
        use egui::text::CCursorRange;
        let ctx = egui::Context::default();
        let id = egui::Id::unique(PASSWORD_FIELD);
        // egui a gardé des instantanés du texte tapé dans l'historique d'annulation du champ.
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
        let mut undoer = state.undoer();
        undoer.add_undo(&(CCursorRange::default(), "premier".to_owned()));
        undoer.add_undo(&(CCursorRange::default(), "second".to_owned()));
        state.set_undoer(undoer);
        state.store(&ctx, id);
        let now = (CCursorRange::default(), "troisieme".to_owned());
        assert!(egui::TextEdit::load_state(&ctx, id).unwrap().undoer().has_undo(&now), "l'historique existe avant");
        forget_undo(&ctx, id);
        assert!(!egui::TextEdit::load_state(&ctx, id).unwrap().undoer().has_undo(&now), "plus rien après");
    }

    // ---- L'écran, sur une application sans fenêtre ni réseau ----

    use super::super::tests::{frame, offline_boot};
    use crate::net::captcha::Challenge;
    use std::sync::Mutex;

    /// Les deux bouts de la tentative que le faux réseau tient.
    #[derive(Default)]
    struct Wire {
        requests: Option<tokio::sync::mpsc::Receiver<LoginRequest>>,
        events: Option<std::sync::mpsc::Sender<LoginEvent>>,
    }

    struct Net(Arc<Mutex<Wire>>);

    impl super::super::Backend for Net {
        fn set_wake(&mut self, _: crate::net::Wake) {}
        fn connect(&mut self, _: crate::account::Token) {}
        fn disconnect(&mut self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn poll(&mut self) -> Vec<crate::state::Event> {
            Vec::new()
        }
        fn send(&mut self, _: Vec<crate::state::Cmd>) {}
        fn password_login(&mut self) -> Option<LoginSession> {
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            let (events_tx, events) = std::sync::mpsc::channel();
            let mut wire = self.0.lock().unwrap();
            wire.requests = Some(rx);
            wire.events = Some(events_tx);
            Some(LoginSession::new(tx, events, Box::new(())))
        }
    }

    /// Écran de connexion ouvert, la tentative prête ; `view` : une vue de vérification existe.
    fn login_app(view: bool) -> (App, Arc<Mutex<Wire>>) {
        let wire = Arc::new(Mutex::new(Wire::default()));
        let ctx = egui::Context::default();
        let images = crate::images::Images::disabled(ctx.clone());
        let mut app = App::with_context(ctx, offline_boot(Box::new(Net(wire.clone())), crate::state::Store::new(), images));
        app.lang = Lang::Fr;
        app.set_phase(Phase::Login);
        app.captcha = super::super::captcha::CaptchaUi::fixed(view);
        // Ne pas ouvrir le QR code : l'essai ne dépend pas du réseau.
        app.qr_auto = false;
        frame(&mut app, Vec::new());
        assert!(wire.lock().unwrap().requests.is_some(), "la tentative s'ouvre avec l'écran");
        (app, wire)
    }

    fn deliver(app: &mut App, wire: &Mutex<Wire>, event: LoginEvent) {
        wire.lock().unwrap().events.as_ref().unwrap().send(event).unwrap();
        frame(app, Vec::new());
    }

    fn request(wire: &Mutex<Wire>) -> Option<LoginRequest> {
        wire.lock().unwrap().requests.as_mut().unwrap().try_recv().ok()
    }

    fn fill(app: &mut App) {
        app.pw.login = "alice@exemple.test".into();
        app.pw.password = Zeroizing::new("mot-de-passe-de-test".into());
    }

    fn challenge() -> Challenge {
        Challenge::new("cle-fictive".into(), None, None, None, false).unwrap()
    }

    #[test]
    fn an_empty_form_sends_nothing_and_sends_the_focus_to_the_field() {
        let (mut app, wire) = login_app(true);
        app.pw.focus_pending = false;
        app.pw_submit();
        assert!(request(&wire).is_none());
        assert!(app.pw.focus_pending);
        app.pw.login = "alice@exemple.test".into();
        app.pw_submit();
        assert!(request(&wire).is_none(), "sans mot de passe non plus");
    }

    #[test]
    fn the_password_leaves_once_and_a_refusal_wipes_it() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        assert!(matches!(request(&wire), Some(LoginRequest::Password { solved: None, .. })));
        assert!(matches!(app.pw.stage, Stage::Sending));
        // Une seule tentative à la fois : une seconde demande n'envoie rien.
        app.pw_submit();
        assert!(request(&wire).is_none());
        deliver(&mut app, &wire, LoginEvent::Step(Err(LoginError::InvalidLogin)));
        assert!(matches!(app.pw.stage, Stage::Form));
        assert_eq!(app.pw.error, Some(LoginError::InvalidLogin));
        assert!(app.pw.password.is_empty(), "le mot de passe est effacé");
        assert_eq!(app.pw.login, "alice@exemple.test", "l'identifiant est gardé");
    }

    #[test]
    fn the_password_is_sent_without_the_old_token_field_being_touched() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.token_input = "pas-un-jeton".into();
        app.pw_submit();
        assert!(request(&wire).is_some());
        assert_eq!(app.token_input, "pas-un-jeton");
    }

    #[test]
    fn the_second_step_replaces_the_form_and_wipes_the_password() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Mfa(MfaChallenge::fixture(true, true, true)))));
        assert!(app.pw_in_mfa());
        assert!(app.pw.password.is_empty());
        let Stage::Mfa(m) = &app.pw.stage else { panic!("A2F attendue") };
        assert_eq!(m.method, MfaMethod::Totp);
        assert!(request(&wire).is_none(), "avec l'application, le SMS n'est pas envoyé d'office");
    }

    #[test]
    fn a_code_error_stays_on_the_step_but_an_expired_ticket_goes_back_to_the_password() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Mfa(MfaChallenge::fixture(true, false, false)))));
        deliver(&mut app, &wire, LoginEvent::Step(Err(LoginError::InvalidCode)));
        let Stage::Mfa(m) = &app.pw.stage else { panic!("toujours l'A2F") };
        assert_eq!(m.error, Some(LoginError::InvalidCode));
        deliver(&mut app, &wire, LoginEvent::Step(Err(LoginError::TicketExpired)));
        assert!(matches!(app.pw.stage, Stage::Form));
        assert_eq!(app.pw.error, Some(LoginError::TicketExpired));
    }

    #[test]
    fn the_text_message_is_sent_at_once_when_it_is_the_only_method() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Mfa(MfaChallenge::fixture(false, true, false)))));
        assert!(matches!(request(&wire), Some(LoginRequest::Sms { .. })));
        let Stage::Mfa(m) = &app.pw.stage else { panic!("A2F attendue") };
        assert_eq!(m.method, MfaMethod::Sms);
        assert!(m.sending);
    }

    #[test]
    fn a_challenge_without_a_view_is_the_old_fallback() {
        let (mut app, wire) = login_app(false);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Captcha(challenge()))));
        assert!(matches!(app.pw.stage, Stage::Form));
        assert_eq!(app.pw.error, Some(LoginError::NoCaptchaView));
        assert!(app.pw.password.is_empty());
        assert!(app.store.challenge.pending().is_none());
    }

    #[test]
    fn a_challenge_waits_for_the_person_then_the_same_request_leaves_once_with_the_answer() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Captcha(challenge()))));
        assert!(matches!(app.pw.stage, Stage::Verify));
        assert!(app.store.challenge.is_pending_for(&Target::Login));
        assert!(!app.pw.password.is_empty(), "le mot de passe attend le rejeu");
        let request_no = app.store.challenge.pending().unwrap().request;
        let solved = app.store.challenge.solve(&Target::Login, request_no, "reponse".into(), Instant::now()).unwrap();
        app.pw_solved(solved);
        assert!(matches!(request(&wire), Some(LoginRequest::Password { solved: Some(_), .. })));
        assert!(matches!(app.pw.stage, Stage::Sending));
        assert!(request(&wire).is_none(), "un seul rejeu");
        // Un second défi après la réponse : refus de la tentative, pas de nouvelle fenêtre.
        deliver(&mut app, &wire, LoginEvent::Step(Err(LoginError::CaptchaRejected)));
        assert_eq!(app.pw.error, Some(LoginError::CaptchaRejected));
        assert!(app.pw.password.is_empty());
        assert!(app.store.challenge.pending().is_none());
    }

    #[test]
    fn a_cancelled_challenge_ends_the_attempt_and_wipes_the_password() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Captcha(challenge()))));
        app.store.challenge.clear();
        app.pw_abandoned(LoginError::CaptchaAbandoned);
        assert!(matches!(app.pw.stage, Stage::Form));
        assert_eq!(app.pw.error, Some(LoginError::CaptchaAbandoned));
        assert!(app.pw.password.is_empty());
    }

    #[test]
    fn a_challenge_thrown_away_by_a_new_session_ends_the_attempt() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Ok(LoginStep::Captcha(challenge()))));
        app.store.challenge.clear();
        frame(&mut app, Vec::new());
        assert!(matches!(app.pw.stage, Stage::Form));
        assert_eq!(app.pw.error, Some(LoginError::CaptchaAbandoned));
        assert!(app.pw.password.is_empty());
    }

    #[test]
    fn leaving_the_login_screen_wipes_everything() {
        let (mut app, _wire) = login_app(true);
        fill(&mut app);
        app.set_phase(Phase::Session);
        frame(&mut app, Vec::new());
        assert!(app.pw.password.is_empty());
        assert!(app.pw.login.is_empty());
        assert!(app.pw.session.is_none());
        assert!(!app.pw.tried);
    }

    #[test]
    fn a_rate_limit_holds_the_form_and_the_qr_until_its_deadline() {
        let (mut app, wire) = login_app(true);
        fill(&mut app);
        app.pw_submit();
        request(&wire);
        deliver(&mut app, &wire, LoginEvent::Step(Err(LoginError::RateLimited(30))));
        assert_eq!(app.login_wait_secs, 30);
        let until = app.login_wait.unwrap();
        assert!(until > Instant::now() + Duration::from_secs(25));
        assert!(app.login_waiting(&app.ctx.clone()));
        assert_eq!(app.pw.error, Some(LoginError::RateLimited(30)));
    }

    #[test]
    fn the_qr_code_opening_by_itself_keeps_the_refusal_that_brought_the_person_back() {
        let (mut app, _wire) = login_app(true);
        app.login_error = Some("jeton refusé".into());
        app.qr_auto_open();
        assert_eq!(app.login_error.as_deref(), Some("jeton refusé"));
    }

    #[test]
    fn the_password_closes_the_qr_code_and_a_read_qr_holds_the_form() {
        let (mut app, wire) = login_app(true);
        app.preview_qr_login(false);
        assert!(app.qr_is_open());
        fill(&mut app);
        app.pw_submit();
        assert!(!app.qr_is_open(), "une seule tentative à la fois");
        request(&wire);
        app.preview_qr_login(true);
        assert!(app.qr_holds_form());
        assert!(!app.pw_free());
    }
}
