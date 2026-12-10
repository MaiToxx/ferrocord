//! Fenêtre « Règles et vérification » d'un serveur (lot ND), ouverte par le
//! menu du serveur : le formulaire de vérification des membres, l'état de
//! la demande du compte, et, pour qui peut expulser, les demandes
//! d'adhésion en attente (accepter ou refuser, une par clic).

use super::App;
use crate::i18n::table::nd::{f as nf, t as nt};
use crate::state::quests::Refused;
use crate::state::usersettings::Remote;
use crate::state::verification::{complete, Answer, Field, FieldEdit, FieldKind, FormEdit, Gate, JoinRequest, Pending, Status, FORM_FIELDS_MAX, LABEL_MAX, PARAGRAPH_MAX, REASON_MAX, TEXT_MAX};
use crate::theme::Tokens;
use eframe::egui::{self, Id, RichText};

pub(super) struct VerifyWindow {
    guild: u64,
    /// Réponses saisies, dans l'ordre du formulaire (vide tant qu'il n'est pas lu).
    answers: Vec<Answer>,
    /// Demande en cours de refus, et le motif saisi.
    rejecting: Option<u64>,
    reason: String,
    /// Formulaire en cours de modification (« Modifier le formulaire »).
    edit: Option<FormEdit>,
    /// Aperçu : ouvrir l'éditeur dès que le formulaire est lu.
    edit_when_ready: bool,
    /// Aperçu : l'éditeur s'ouvre avec « activée » décoché.
    off_when_ready: bool,
}

/// Ce qu'un clic dans la fenêtre demande.
enum Act {
    Submit,
    Requests,
    Decide(u64, bool),
    BeginEdit,
    CancelEdit,
    SaveEdit,
}

fn cap(s: &mut String, max: usize) {
    if s.chars().count() > max {
        *s = s.chars().take(max).collect();
    }
}

fn field_ui(ui: &mut egui::Ui, t: &Tokens, lang: crate::i18n::Lang, index: usize, f: &Field, a: &mut Answer, enabled: bool) {
    let c = &t.colors;
    let label = if f.required { format!("{} *", f.label) } else { f.label.clone() };
    ui.add(egui::Label::new(RichText::new(label).family(crate::ui::fonts::demi()).color(c.text_strong)).wrap());
    if !f.description.is_empty() {
        ui.add(egui::Label::new(RichText::new(&f.description).small().color(c.muted)).wrap());
    }
    ui.add_enabled_ui(enabled, |ui| match (f.kind, a) {
        (FieldKind::Terms, Answer::Agreed(ok)) => {
            for (i, rule) in f.rules.iter().enumerate() {
                ui.add(egui::Label::new(RichText::new(format!("{}. {rule}", i + 1)).color(c.text)).wrap());
            }
            crate::ui::choice::check_box(ui, t, ok, nt::VERIFY_AGREE.get(lang));
        }
        (FieldKind::Text, Answer::Text(s)) => {
            crate::ui::widgets::field(ui, t, s, &f.placeholder);
            cap(s, TEXT_MAX);
        }
        (FieldKind::Paragraph, Answer::Text(s)) => {
            ui.add(egui::TextEdit::multiline(s).id_salt(("verification-paragraphe", index)).hint_text(RichText::new(&f.placeholder).color(c.faint)).desired_rows(3).desired_width(f32::INFINITY));
            cap(s, PARAGRAPH_MAX);
        }
        (FieldKind::Choice, Answer::Choice(pick)) => {
            for (i, choice) in f.choices.iter().enumerate() {
                if crate::ui::choice::radio(ui, t, *pick == Some(i), choice).clicked() {
                    *pick = Some(i);
                }
            }
        }
        _ => {
            ui.add(egui::Label::new(RichText::new(nt::VERIFY_UNSUPPORTED.get(lang)).small().color(c.muted)).wrap());
        }
    });
    ui.add_space(t.spacing.item_x);
}

impl App {
    /// Entrée du menu d'un serveur ; `true` si elle est choisie.
    pub(super) fn verification_entry(&self, ui: &mut egui::Ui) -> bool {
        crate::ui::menu::item(ui, &self.theme, nt::VERIFY.get(self.lang), Some(crate::theme::icons::Icon::Check), false).clicked()
    }

    /// Ouvre la fenêtre (menu du serveur, aperçu, tests) : c'est ce geste qui
    /// lit le formulaire et l'état de la demande.
    pub fn show_verification(&mut self, guild: u64) {
        self.verify = Some(VerifyWindow { guild, answers: Vec::new(), rejecting: None, reason: String::new(), edit: None, edit_when_ready: false, off_when_ready: false });
        self.store.verification_open(guild);
    }

    /// Aperçu : la fenêtre, avec l'éditeur du formulaire ouvert dès que celui-ci est lu.
    pub fn show_verification_edit(&mut self, guild: u64) {
        self.show_verification(guild);
        if let Some(w) = self.verify.as_mut() {
            w.edit_when_ready = true;
        }
    }

    /// Aperçu : l'éditeur, la vérification déjà décochée (choix du sort des demandes en attente).
    pub fn show_verification_edit_off(&mut self, guild: u64) {
        self.show_verification_edit(guild);
        if let Some(w) = self.verify.as_mut() {
            w.off_when_ready = true;
        }
    }

    /// « Voir les demandes » dans la fenêtre ouverte (aperçu, tests).
    pub fn show_join_requests(&mut self) -> bool {
        self.store.join_requests_load()
    }

    pub(super) fn verification_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(guild) = self.verify.as_ref().map(|w| w.guild) else { return };
        let Some(gname) = self.store.guilds.iter().find(|g| g.id == guild).map(|g| super::words::guild_name(self.lang, &g.name).to_string()) else {
            self.verify = None;
            self.store.verification_close();
            return;
        };
        // Formulaire enregistré : on quitte l'édition, le formulaire relu s'affiche.
        if self.store.verification_take_saved()
            && let Some(w) = self.verify.as_mut()
        {
            w.edit = None;
        }
        let t = self.theme.clone();
        let lang = self.lang;
        let c = &t.colors;
        let h24 = self.h24();
        let manager = self.store.can_edit_verification(guild);
        if let (Some(w), Remote::Ready(g)) = (self.verify.as_mut(), &self.store.verification.gate)
            && w.edit_when_ready
            && manager
        {
            let mut e = FormEdit::of(g.form.as_ref());
            e.enabled &= !w.off_when_ready;
            w.edit = Some(e);
            w.edit_when_ready = false;
        }
        let v = &self.store.verification;
        let can_submit = self.store.verification_can_submit();
        let reviewer = self.store.can_review_requests(guild);
        let Some(w) = self.verify.as_mut() else { return };
        // Formulaire lu : une réponse vide par champ.
        if let Remote::Ready(Gate { form: Some(form), .. }) = &v.gate
            && w.answers.len() != form.fields.len()
        {
            w.answers = form.fields.iter().map(|f| Answer::empty(f.kind)).collect();
        }
        let ready = matches!(&v.gate, Remote::Ready(Gate { form: Some(form), .. }) if complete(form, &w.answers));
        let mut act = None;
        let (mut close, mut submit) = (false, false);
        let mut foot = None;
        let editing = w.edit.is_some();
        let edit_ok = w.edit.as_ref().is_some_and(FormEdit::valid);
        let width = crate::ui::mobile::card_width(ui.ctx(), &t, 1.2);
        let modal = super::widgets::modal(
            ui.ctx(),
            &t,
            Id::unique("verification"),
            width,
            &nf::verify_title(lang, &gname),
            crate::i18n::t::CLOSE_TIP.get(lang),
            |ui| {
                crate::ui::settings::shell::page_style(ui, &t);
                let note = |ui: &mut egui::Ui, text: &str, color| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                };
                match &v.gate {
                    Remote::Idle | Remote::Loading => {
                        crate::ui::spinner::spinner(ui);
                    }
                    Remote::Failed(p) => note(ui, &super::words::problem(lang, p, h24), c.danger),
                    Remote::Ready(_) if w.edit.is_some() => {
                        if let Some(e) = w.edit.as_mut() {
                            edit_ui(ui, &t, lang, e);
                        }
                    }
                    Remote::Ready(Gate { form: None, .. }) => note(ui, nt::VERIFY_NONE.get(lang), c.muted),
                    Remote::Ready(Gate { form: Some(form), .. }) if !form.enabled && !manager => note(ui, nt::VERIFY_NONE.get(lang), c.muted),
                    Remote::Ready(Gate { form: Some(form), status }) => {
                        if !form.enabled {
                            note(ui, nt::VERIFY_OFF.get(lang), c.muted);
                        }
                        if !form.description.is_empty() {
                            note(ui, &form.description, c.text);
                            ui.add_space(t.spacing.item_y);
                        }
                        match status {
                            Status::Submitted => note(ui, nt::VERIFY_SUBMITTED.get(lang), c.online),
                            Status::Approved => note(ui, nt::VERIFY_APPROVED.get(lang), c.online),
                            Status::Rejected(reason) if reason.is_empty() => note(ui, nt::VERIFY_REJECTED.get(lang), c.danger),
                            Status::Rejected(reason) => note(ui, &nf::verify_rejected(lang, reason), c.danger),
                            Status::Unknown | Status::Started => {}
                        }
                        ui.add_space(t.spacing.item_x);
                        for (i, (f, a)) in form.fields.iter().zip(w.answers.iter_mut()).enumerate() {
                            field_ui(ui, &t, lang, i, f, a, can_submit && !v.sending);
                        }
                    }
                }
                match &v.refused {
                    Some(Refused::Captcha) => note(ui, nt::CAPTCHA.get(lang), c.danger),
                    Some(Refused::Other(p)) => note(ui, &format!("{} {}", nt::VERIFY_REFUSED.get(lang), super::words::problem(lang, p, h24)), c.danger),
                    None => {}
                }
                if manager && !editing && matches!(v.gate, Remote::Ready(_)) {
                    let label = if matches!(v.gate, Remote::Ready(Gate { form: Some(_), .. })) { nt::VERIFY_EDIT } else { nt::VERIFY_CREATE };
                    if ui.add(super::form::btn(&t, label.get(lang))).clicked() {
                        act = Some(Act::BeginEdit);
                    }
                }
                if reviewer && !editing {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(nt::JOIN_REQUESTS.get(lang)).family(crate::ui::fonts::demi()).strong().color(c.text_strong));
                        let label = if matches!(v.requests, Remote::Idle) { nt::JOIN_REQUESTS_SHOW } else { nt::REFRESH };
                        if ui.add_enabled(!matches!(v.requests, Remote::Loading), super::form::btn(&t, label.get(lang))).clicked() {
                            act = Some(Act::Requests);
                        }
                    });
                    match &v.requests {
                        Remote::Idle => {}
                        Remote::Loading => {
                            crate::ui::spinner::spinner(ui);
                        }
                        Remote::Failed(p) => note(ui, &super::words::problem(lang, p, h24), c.danger),
                        Remote::Ready(list) if list.is_empty() => note(ui, nt::JOIN_REQUESTS_EMPTY.get(lang), c.muted),
                        Remote::Ready(list) => {
                            for r in list {
                                if let Some(a) = request_ui(ui, &t, lang, r, v.deciding, &mut w.rejecting, &mut w.reason) {
                                    act = Some(a);
                                }
                                ui.add_space(t.spacing.item_y);
                            }
                        }
                    }
                }
            },
            |ui| {
                if editing {
                    if ui.add_enabled(edit_ok && !v.saving, crate::ui::form::primary(&t, nt::VERIFY_SAVE.get(lang))).clicked() {
                        foot = Some(Act::SaveEdit);
                    }
                    if ui.add_enabled(!v.saving, crate::ui::form::link(&t, crate::i18n::table::guilds::t::CANCEL.get(lang))).clicked() {
                        foot = Some(Act::CancelEdit);
                    }
                } else if can_submit && ui.add_enabled(ready && !v.sending, crate::ui::form::primary(&t, nt::VERIFY_SEND.get(lang))).clicked() {
                    submit = true;
                }
                close = ui.add(crate::ui::form::link(&t, crate::i18n::table::guilds::t::CLOSE.get(lang))).clicked();
                if v.sending || v.saving {
                    crate::ui::spinner::spinner(ui);
                }
            },
        );
        match act.or(foot).or(submit.then_some(Act::Submit)) {
            Some(Act::Submit) => {
                let answers = w.answers.clone();
                self.store.verification_submit(&answers);
            }
            Some(Act::Requests) => {
                self.store.join_requests_load();
            }
            Some(Act::BeginEdit) => {
                if let Remote::Ready(g) = &self.store.verification.gate {
                    w.edit = Some(FormEdit::of(g.form.as_ref()));
                }
            }
            Some(Act::CancelEdit) => w.edit = None,
            Some(Act::SaveEdit) => {
                if let Some(e) = w.edit.clone() {
                    self.store.verification_edit(&e);
                }
            }
            Some(Act::Decide(id, approve)) => {
                let reason = std::mem::take(&mut w.reason);
                w.rejecting = None;
                self.store.join_request_decide(id, approve, &reason);
            }
            None => {}
        }
        if close || modal.closed {
            self.verify = None;
            self.store.verification_close();
        }
    }
}

/// Éditeur du formulaire : active ou non, description, puis les champs (type, intitulé,
/// précision, obligatoire, règles ou choix, un par ligne) ; ajout et retrait de champs.
fn edit_ui(ui: &mut egui::Ui, t: &Tokens, lang: crate::i18n::Lang, e: &mut FormEdit) {
    let c = &t.colors;
    crate::ui::choice::check_box(ui, t, &mut e.enabled, nt::VERIFY_ENABLED.get(lang));
    // Désactiver décide aussi des demandes en attente : le choix est dit et envoyé explicitement.
    if e.turns_off() {
        ui.add(egui::Label::new(RichText::new(nt::VERIFY_BULK_NOTE.get(lang)).small().color(c.muted)).wrap());
        crate::ui::choice::radio_value(ui, t, &mut e.pending, Pending::Reject, nt::VERIFY_BULK_REJECT.get(lang));
        crate::ui::choice::radio_value(ui, t, &mut e.pending, Pending::Approve, nt::VERIFY_BULK_APPROVE.get(lang));
        ui.add_space(t.spacing.item_y);
    }
    ui.add(egui::TextEdit::multiline(&mut e.description).id_salt("verification-description").hint_text(RichText::new(nt::VERIFY_DESCRIPTION_HINT.get(lang)).color(c.faint)).desired_rows(2).desired_width(f32::INFINITY));
    cap(&mut e.description, LABEL_MAX);
    ui.add(egui::Label::new(RichText::new(nt::VERIFY_EDIT_LIMITS.get(lang)).small().color(c.muted)).wrap());
    ui.add_space(t.spacing.item_y);
    let mut remove = None;
    for (i, f) in e.fields.iter_mut().enumerate() {
        egui::Frame::new().fill(t.card_fill()).stroke(t.border()).corner_radius(t.r_row()).inner_margin(egui::Margin::symmetric(t.spacing.item_x as i8, t.spacing.item_y as i8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let kind = |k: FieldKind| match k {
                    FieldKind::Terms => nt::VERIFY_KIND_TERMS.get(lang),
                    FieldKind::Text => nt::VERIFY_KIND_TEXT.get(lang),
                    FieldKind::Paragraph => nt::VERIFY_KIND_PARAGRAPH.get(lang),
                    FieldKind::Choice => nt::VERIFY_KIND_CHOICE.get(lang),
                    FieldKind::Other => nt::VERIFY.get(lang),
                };
                ui.label(RichText::new(format!("{}. {}", i + 1, kind(f.kind))).family(crate::ui::fonts::demi()).color(c.text_strong));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(crate::ui::form::link(t, nt::VERIFY_REMOVE_FIELD.get(lang))).clicked() {
                        remove = Some(i);
                    }
                });
            });
            if f.raw.is_some() {
                ui.add(egui::Label::new(RichText::new(nt::VERIFY_KEPT.get(lang)).small().color(c.muted)).wrap());
                return;
            }
            crate::ui::form::field(ui, t, &mut f.label, nt::VERIFY_FIELD_LABEL_HINT.get(lang), LABEL_MAX);
            crate::ui::form::field(ui, t, &mut f.description, nt::VERIFY_FIELD_NOTE_HINT.get(lang), LABEL_MAX);
            match f.kind {
                FieldKind::Terms | FieldKind::Choice => {
                    let hint = if f.kind == FieldKind::Terms { nt::VERIFY_RULES_HINT } else { nt::VERIFY_CHOICES_HINT };
                    ui.add(egui::TextEdit::multiline(&mut f.items).id_salt(("verification-lignes", i)).hint_text(RichText::new(hint.get(lang)).color(c.faint)).desired_rows(3).desired_width(f32::INFINITY));
                }
                _ => {
                    crate::ui::form::field(ui, t, &mut f.placeholder, nt::VERIFY_FIELD_PLACEHOLDER_HINT.get(lang), TEXT_MAX);
                }
            }
            crate::ui::choice::check_box(ui, t, &mut f.required, nt::VERIFY_REQUIRED.get(lang));
        });
        ui.add_space(t.spacing.item_y);
    }
    if let Some(i) = remove {
        e.fields.remove(i);
    }
    ui.horizontal_wrapped(|ui| {
        for (kind, label) in [(FieldKind::Terms, nt::VERIFY_ADD_TERMS), (FieldKind::Text, nt::VERIFY_ADD_TEXT), (FieldKind::Paragraph, nt::VERIFY_ADD_PARAGRAPH), (FieldKind::Choice, nt::VERIFY_ADD_CHOICE)] {
            if ui.add_enabled(e.fields.len() < FORM_FIELDS_MAX, crate::ui::form::btn(t, label.get(lang))).clicked() {
                e.fields.push(FieldEdit::new(kind));
            }
        }
    });
}

fn request_ui(ui: &mut egui::Ui, t: &Tokens, lang: crate::i18n::Lang, r: &JoinRequest, deciding: Option<u64>, rejecting: &mut Option<u64>, reason: &mut String) -> Option<Act> {
    let c = &t.colors;
    let mut act = None;
    egui::Frame::new().fill(t.card_fill()).stroke(t.border()).corner_radius(t.r_row()).inner_margin(egui::Margin::symmetric(t.spacing.item_x as i8, t.spacing.item_y as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut who = if r.username.is_empty() || r.username == r.name { r.name.clone() } else { format!("{} ({})", r.name, r.username) };
        if who.is_empty() {
            who = r.user_id.to_string();
        }
        ui.add(egui::Label::new(RichText::new(who).family(crate::ui::fonts::demi()).color(c.text_strong)).truncate());
        if let Some(at) = r.created_ms {
            ui.label(RichText::new(crate::i18n::time::long_date(lang, at)).small().color(c.muted));
        }
        for (question, reply) in &r.answers {
            ui.add(egui::Label::new(RichText::new(question).small().color(c.muted)).wrap());
            ui.add(egui::Label::new(RichText::new(reply).color(c.text)).wrap());
        }
        let free = deciding.is_none();
        if *rejecting == Some(r.id) {
            crate::ui::widgets::field(ui, t, reason, nt::JOIN_REASON_HINT.get(lang));
            cap(reason, REASON_MAX);
            ui.horizontal(|ui| {
                if ui.add_enabled(free, crate::ui::form::danger(t, nt::JOIN_REJECT_CONFIRM.get(lang))).clicked() {
                    act = Some(Act::Decide(r.id, false));
                }
                if ui.add(crate::ui::form::link(t, crate::i18n::table::guilds::t::CANCEL.get(lang))).clicked() {
                    *rejecting = None;
                    reason.clear();
                }
            });
        } else {
            ui.horizontal(|ui| {
                if ui.add_enabled(free, crate::ui::form::btn(t, nt::JOIN_APPROVE.get(lang))).clicked() {
                    act = Some(Act::Decide(r.id, true));
                }
                if ui.add_enabled(free, crate::ui::form::btn(t, nt::JOIN_REJECT.get(lang))).clicked() {
                    *rejecting = Some(r.id);
                    reason.clear();
                }
                if deciding == Some(r.id) {
                    crate::ui::spinner::spinner(ui);
                }
            });
        }
    });
    act
}
