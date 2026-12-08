// Pilotage de la vue inspiré de Serein (apps/desktop/src/captcha.rs), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
//! Fenêtre de vérification (lot L106) : UNE fenêtre modale de Ferrocord pour
//! tous les cas (connexion, QR code, rejoindre un serveur, demande d'ami,
//! message privé). La personne résout elle-même le défi dans la vue WebView2
//! temporaire dont la zone est réservée ici ; rien d'egui n'y est peint.
//!
//! « Vérifier » ouvre la vue (le clic vaut accord pour charger hCaptcha,
//! service tiers). La vue est lâchée dès qu'un résultat arrive, sur Annuler,
//! Échap, au bout de 300 s, au changement de session ou si le défi est
//! remplacé. Aucune image en continu : réveil par l'IPC de la vue
//! (`request_repaint`) et une image à l'échéance du défi.

use super::App;
use crate::i18n::table::login::{f as lf, t as lt};
use crate::platform::captcha::{self as platform, Look, Outcome, Params, Texts, View, ViewError};
use crate::state::challenge::{Gone, Target};
use crate::state::Cmd;
use crate::state::login::LoginError;
use eframe::egui::{self, RichText};
use std::sync::Arc;
use std::time::Instant;
use zeroize::Zeroizing;

/// Où en est la fenêtre pour ce défi.
enum Phase {
    /// Avant le clic : rien n'est chargé.
    Ask,
    /// Clic reçu : l'indicateur d'attente est dessiné, la vue s'ouvre à l'image suivante
    /// (WebView2 pompe les messages de Windows le temps de démarrer).
    Opening,
    /// Vue ouverte.
    Live(View),
    /// Vue impossible à ouvrir ou widget en échec : message, rien d'autre.
    Failed(ViewError),
}

struct Shown {
    target: Target,
    request: u64,
    phase: Phase,
}

/// La fenêtre de vérification de l'application.
pub(super) struct CaptchaUi {
    /// Une vue peut s'ouvrir ici (runtime présent, pas l'aperçu hors ligne).
    enabled: bool,
    shown: Option<Shown>,
}

impl CaptchaUi {
    /// Selon le système : vue possible si le runtime WebView2 est installé.
    pub(super) fn detect() -> Self {
        Self { enabled: platform::runtime_present(), shown: None }
    }

    /// Aperçu hors ligne et essais : avec ou sans vue (aucune ne s'ouvre sans clic sur « Vérifier »).
    pub(super) fn fixed(enabled: bool) -> Self {
        Self { enabled, shown: None }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }
}

/// `#rrggbb` d'une couleur du thème.
fn hex(c: egui::Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

impl App {
    /// Chaque image : la fenêtre, si un défi attend la personne.
    pub(super) fn captcha_ui(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let now = Instant::now();
        // Délai passé : l'action est refusée avec son message ; le défi n'est plus rejouable.
        if let Some(gone) = self.store.challenge.expire(now) {
            self.captcha_abandon(&gone.target, gone.request, true);
        }
        let Some(pending) = self.store.challenge.pending() else {
            self.captcha.shown = None;
            return;
        };
        let (target, request, invisible, rqdata, sitekey, expires) = (pending.target.clone(), pending.request, pending.challenge.invisible(), pending.challenge.rqdata().map(|d| Zeroizing::new(d.to_owned())), pending.challenge.sitekey().to_owned(), pending.challenge.expires());
        // Un autre défi : la vue du précédent est lâchée.
        if self.captcha.shown.as_ref().is_none_or(|s| s.target != target || s.request != request) {
            // Sans WebView2, rien à charger : le repli est dit tout de suite.
            let phase = if self.captcha.enabled { Phase::Ask } else { Phase::Failed(ViewError::Unavailable) };
            self.captcha.shown = Some(Shown { target: target.clone(), request, phase });
        }
        // Une image à l'échéance, pas de sondage.
        ctx.request_repaint_after(expires.saturating_duration_since(now));
        let t = self.theme.clone();
        let lang = self.lang;
        // Ouverture : l'indicateur a été dessiné à l'image d'avant.
        if matches!(self.captcha.shown.as_ref().map(|s| &s.phase), Some(Phase::Opening)) {
            let wake: Arc<dyn Fn() + Send + Sync> = {
                let ctx = ctx.clone();
                Arc::new(move || ctx.request_repaint())
            };
            let params = Params {
                sitekey,
                rqdata,
                invisible,
                look: Look { dark: !t.is_light(), background: hex(t.window_fill()), foreground: hex(t.colors.text), accent: hex(t.colors.accent), on_accent: hex(t.colors.on_accent), lang: if lang == crate::i18n::Lang::Fr { "fr" } else { "en" } },
                texts: Texts {
                    loading: lt::VERIFY_PREPARING.get(lang).into(),
                    start: lt::VERIFY_NOW.get(lang).into(),
                    complete: lt::VERIFY_WAITING.get(lang).into(),
                    verified: lt::VERIFY_DONE.get(lang).into(),
                    error: lt::VERIFY_FAILED.get(lang).into(),
                },
            };
            let opened = View::open(frame, &params, wake);
            if let Some(s) = self.captcha.shown.as_mut() {
                s.phase = match opened {
                    Ok(view) => Phase::Live(view),
                    Err(e) => Phase::Failed(e),
                };
            }
            ctx.request_repaint();
        }
        // Résultat de la page, s'il est arrivé.
        let outcome = match self.captcha.shown.as_ref().map(|s| &s.phase) {
            Some(Phase::Live(view)) => view.poll(),
            _ => None,
        };
        if let Some(outcome) = outcome {
            self.captcha_resolve(&target, request, outcome);
            return;
        }
        let context = self.captcha_context(&target);
        let (mut verify, mut cancel) = (false, false);
        let mut area = None;
        let (opening, live, failed) = match self.captcha.shown.as_ref().map(|s| &s.phase) {
            Some(Phase::Opening) => (true, false, None),
            Some(Phase::Live(_)) => (false, true, None),
            Some(Phase::Failed(e)) => (false, false, Some(*e)),
            _ => (false, false, None),
        };
        let width = crate::ui::mobile::card_width(ctx, &t, 1.4);
        let modal = super::widgets::modal(
            ctx,
            &t,
            egui::Id::unique("verification-captcha"),
            width,
            lt::VERIFY_TITLE.get(lang),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                ui.label(RichText::new(context).family(crate::ui::fonts::demi()).color(t.colors.text_strong));
                ui.add_space(t.spacing.item_y);
                if live {
                    ui.add(egui::Label::new(RichText::new(lt::VERIFY_WAITING.get(lang)).small().color(t.colors.muted)).wrap());
                    ui.add_space(t.spacing.item_y);
                    // Zone de la vue : réservée, rien d'egui n'y est peint.
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 430.0), egui::Sense::hover());
                    area = Some(rect);
                } else if opening {
                    crate::ui::spinner::tinted(ui, t.colors.accent);
                    ui.label(RichText::new(lt::VERIFY_PREPARING.get(lang)).color(t.colors.text));
                } else if failed.is_some() {
                    // Seul « Annuler » reste : le texte dit le repli (vue absente ou refusée à l'ouverture).
                    let text = if matches!(target, Target::Login | Target::Qr) { lt::E_NO_CAPTCHA_VIEW } else { lt::VERIFY_NO_VIEW };
                    ui.add(egui::Label::new(RichText::new(text.get(lang)).color(t.colors.danger)).wrap());
                } else {
                    ui.add(egui::Label::new(RichText::new(lt::VERIFY_CONSENT.get(lang)).small().color(t.colors.muted)).wrap());
                    if invisible {
                        ui.add(egui::Label::new(RichText::new(lt::VERIFY_INVISIBLE.get(lang)).small().color(t.colors.muted)).wrap());
                    }
                }
                if !live {
                    ui.add_space(t.spacing.item_y);
                    ui.add(egui::Label::new(RichText::new(lt::VERIFY_RISK.get(lang)).small().color(t.colors.faint)).wrap());
                }
            },
            |ui| {
                if !live && !opening && failed.is_none() && super::widgets::button(ui, &t, super::widgets::Kind::Primary, lt::VERIFY_NOW.get(lang)).clicked() {
                    verify = true;
                }
                if super::widgets::button(ui, &t, super::widgets::Kind::Secondary, lt::VERIFY_CANCEL.get(lang)).clicked() {
                    cancel = true;
                }
            },
        );
        cancel |= modal.closed;
        // La vue suit la zone : pixels physiques, masquée si la zone sort de l'écran.
        if let (Some(rect), Some(Phase::Live(view))) = (area, self.captcha.shown.as_ref().map(|s| &s.phase)) {
            let ppp = ctx.pixels_per_point();
            let visible = ctx.content_rect().contains_rect(rect);
            view.place((rect.min.x * ppp).round() as i32, (rect.min.y * ppp).round() as i32, (rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32, visible);
        }
        if verify && let Some(s) = self.captcha.shown.as_mut() {
            s.phase = Phase::Opening;
            ctx.request_repaint();
        }
        if cancel {
            self.store.challenge.clear();
            self.captcha_abandon(&target, request, false);
        }
    }

    /// Une ligne de contexte : l'action qui a reçu le défi.
    fn captcha_context(&self, target: &Target) -> String {
        let lang = self.lang;
        let name = |id: u64| {
            let n = self.store.relations.display_name(id);
            if n.is_empty() { id.to_string() } else { n.to_owned() }
        };
        match target {
            Target::Login | Target::Qr => lt::VERIFY_LOGIN.get(lang).into(),
            Target::Invite { code } => lf::verify_join(lang, code),
            Target::Friend { name } => lf::verify_friend(lang, name),
            Target::Accept { user_id } => lf::verify_accept(lang, name(*user_id)),
            Target::Dm { user_id } => lf::verify_dm(lang, name(*user_id)),
        }
    }

    /// Le résultat de la page : la réponse rejoue l'action ; le reste l'abandonne.
    fn captcha_resolve(&mut self, target: &Target, request: u64, outcome: Outcome) {
        self.captcha.shown = None;
        match outcome {
            Outcome::Verified(answer) => match self.store.challenge.solve(target, request, answer.to_string(), Instant::now()) {
                Ok(solved) => match target {
                    Target::Login => self.pw_solved(solved),
                    Target::Qr => self.qr_answer(Some(solved)),
                    _ => self.backend.send(vec![Cmd::Replay { request, solved }]),
                },
                Err(gone) => self.captcha_abandon(target, request, gone == Gone::Expired),
            },
            Outcome::Cancelled | Outcome::Expired | Outcome::Failed => {
                self.store.challenge.clear();
                self.captcha_abandon(target, request, false);
            }
        }
    }

    /// Défi annulé, expiré ou jeté : l'action prend son repli.
    fn captcha_abandon(&mut self, target: &Target, request: u64, expired: bool) {
        self.captcha.shown = None;
        match target {
            Target::Login => self.pw_abandoned(LoginError::CaptchaAbandoned),
            Target::Qr => self.qr_answer(None),
            _ => self.store.challenge_abandoned(target, request, expired),
        }
    }

    /// Aperçu hors ligne : un défi en attente, la fenêtre avant le clic.
    #[doc(hidden)]
    pub fn preview_captcha_window(&mut self, target: Option<Target>, with_view: bool) {
        self.captcha = CaptchaUi::fixed(with_view);
        use crate::net::captcha::Challenge;
        let target = target.unwrap_or(Target::Login);
        let challenge = Challenge::new("cle-de-site-fictive".into(), None, None, None, false);
        if let Some(challenge) = challenge {
            let request = self.store.challenge.next_request();
            self.store.challenge.offer(crate::state::challenge::Pending { target, request, challenge }, Instant::now());
        }
    }
}
