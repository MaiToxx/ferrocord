//! Vérification des membres et demandes d'adhésion (lot ND).
//!
//! Source : docs.discord.food, resources/guild : « Member Verification
//! Object », « Member Verification Form Field Structure », « Get Guild
//! Member Verification », « Get Current User Guild Join Request »,
//! « Create Guild Join Request », « List Guild Join Requests », « Action
//! Guild Join Request », « Guild Join Request Object ».
//!
//! Tout part d'un clic : « Règles et vérification » dans le menu du
//! serveur lit le formulaire et l'état de la demande du compte ;
//! « Envoyer » dépose les réponses saisies par l'utilisateur, une fois ;
//! un modérateur lit les demandes en attente et en accepte ou refuse une
//! par clic. Aucun envoi automatique, aucune action groupée.
//!
//! Édition du formulaire (« Modify Guild Member Verification »,
//! `PATCH /guilds/{id}/member-verification`, MANAGE_GUILD) : corps
//! `{ enabled, description, form_fields }`, un envoi à la fois, à « Enregistrer ».

use super::event::Cmd;
use super::quests::Refused;
use super::usersettings::Remote;
use super::{Problem, Store};

/// Longueurs maximales (source) : réponse courte, paragraphe, motif de refus.
pub const TEXT_MAX: usize = 150;
pub const PARAGRAPH_MAX: usize = 1000;
pub const REASON_MAX: usize = 160;
/// Demandes lues par liste.
pub const REQUESTS_PAGE: usize = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Terms,
    Text,
    Paragraph,
    Choice,
    /// Type inconnu de Ferrocord : affiché, sans réponse possible ici.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub kind: FieldKind,
    pub label: String,
    pub description: String,
    pub required: bool,
    /// Règles à accepter (`Terms`).
    pub rules: Vec<String>,
    /// Réponses possibles (`Choice`).
    pub choices: Vec<String>,
    pub placeholder: String,
    /// Le champ tel que Discord l'a envoyé (objet JSON) : il est renvoyé
    /// tel quel avec la réponse.
    pub raw: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    /// La vérification est active (absent de la réponse : active).
    pub enabled: bool,
    /// Date de dernière modification, renvoyée avec les réponses.
    pub version: Option<String>,
    pub description: String,
    pub fields: Vec<Field>,
}

/// État de la demande du compte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Aucune demande connue.
    Unknown,
    Started,
    Submitted,
    Approved,
    Rejected(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    /// `None` : le serveur n'a pas de vérification.
    pub form: Option<Form>,
    pub status: Status,
}

/// Champs d'un formulaire (la source en accepte cinq).
pub const FORM_FIELDS_MAX: usize = 5;
/// Règles par champ de règles, choix par champ à choix.
pub const RULES_MAX: usize = 16;
pub const CHOICES_MAX: usize = 8;
pub const LABEL_MAX: usize = 300;

/// Un champ du formulaire en cours d'édition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldEdit {
    pub kind: FieldKind,
    pub label: String,
    pub description: String,
    pub required: bool,
    /// Règles (`Terms`) ou réponses possibles (`Choice`), une par ligne.
    pub items: String,
    pub placeholder: String,
    /// Champ de type inconnu : renvoyé tel que reçu, non modifiable ici.
    pub raw: Option<String>,
}

impl FieldEdit {
    pub fn new(kind: FieldKind) -> FieldEdit {
        FieldEdit { kind, label: String::new(), description: String::new(), required: kind == FieldKind::Terms, items: String::new(), placeholder: String::new(), raw: None }
    }

    fn lines(&self) -> Vec<String> {
        self.items.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()
    }

    fn valid(&self) -> bool {
        if self.raw.is_some() {
            return true;
        }
        let label = self.label.trim().chars().count();
        let items = self.lines();
        let sized = |v: &[String], n: usize, max: usize| v.len() <= n && v.iter().all(|l| l.chars().count() <= max);
        (1..=LABEL_MAX).contains(&label)
            && self.description.chars().count() <= LABEL_MAX
            && self.placeholder.chars().count() <= TEXT_MAX
            && match self.kind {
                FieldKind::Terms => !items.is_empty() && sized(&items, RULES_MAX, LABEL_MAX),
                FieldKind::Choice => items.len() >= 2 && sized(&items, CHOICES_MAX, TEXT_MAX),
                FieldKind::Text | FieldKind::Paragraph => true,
                FieldKind::Other => false,
            }
    }

    fn json(&self) -> Option<serde_json::Value> {
        use serde_json::{json, Value};
        if let Some(raw) = &self.raw {
            let mut o: serde_json::Map<String, Value> = serde_json::from_str(raw).ok()?;
            o.remove("response");
            return Some(Value::Object(o));
        }
        let ty = match self.kind {
            FieldKind::Terms => "TERMS",
            FieldKind::Text => "TEXT_INPUT",
            FieldKind::Paragraph => "PARAGRAPH",
            FieldKind::Choice => "MULTIPLE_CHOICE",
            FieldKind::Other => return None,
        };
        let mut o = json!({ "field_type": ty, "label": self.label.trim(), "required": self.required });
        let text = |s: &str| (!s.trim().is_empty()).then(|| Value::from(s.trim()));
        if let Some(d) = text(&self.description) {
            o["description"] = d;
        }
        match self.kind {
            FieldKind::Terms => o["values"] = self.lines().into(),
            // La source nomme les réponses possibles `choices` ; son exemple les met sous `values` : les deux sont envoyés.
            FieldKind::Choice => {
                o["choices"] = self.lines().into();
                o["values"] = self.lines().into();
            }
            _ => {
                if let Some(p) = text(&self.placeholder) {
                    o["placeholder"] = p;
                }
            }
        }
        Some(o)
    }
}

/// Sort des demandes en attente quand on désactive la vérification (`bulk_action`) :
/// c'est une décision groupée, que l'utilisateur prend en connaissance de cause.
/// Par défaut le refus : personne n'entre sans qu'on l'ait choisi.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pending {
    Approve,
    #[default]
    Reject,
}

/// Formulaire en cours d'édition (« Modifier le formulaire »).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormEdit {
    /// État lu avant l'édition : sert à reconnaître le passage d'actif à inactif.
    pub was_enabled: bool,
    pub pending: Pending,
    pub enabled: bool,
    pub description: String,
    pub fields: Vec<FieldEdit>,
}

impl FormEdit {
    /// Part du formulaire lu (ou d'un formulaire vide, activé, si le serveur n'en a pas).
    pub fn of(form: Option<&Form>) -> FormEdit {
        let Some(f) = form else { return FormEdit { was_enabled: false, pending: Pending::default(), enabled: true, description: String::new(), fields: Vec::new() } };
        let fields = f
            .fields
            .iter()
            .map(|x| FieldEdit {
                kind: x.kind,
                label: x.label.clone(),
                description: x.description.clone(),
                required: x.required,
                items: if x.kind == FieldKind::Terms { x.rules.join("\n") } else { x.choices.join("\n") },
                placeholder: x.placeholder.clone(),
                raw: (x.kind == FieldKind::Other).then(|| x.raw.clone()),
            })
            .collect();
        FormEdit { was_enabled: f.enabled, pending: Pending::default(), enabled: f.enabled, description: f.description.clone(), fields }
    }

    /// La désactivation décide du sort des demandes en attente : l'éditeur doit le dire.
    pub fn turns_off(&self) -> bool {
        self.was_enabled && !self.enabled
    }

    /// Le formulaire peut-il partir ? (Tailles de la source ; un formulaire actif a au moins un champ.)
    pub fn valid(&self) -> bool {
        self.fields.len() <= FORM_FIELDS_MAX && (self.fields.is_empty() || self.fields.iter().all(FieldEdit::valid)) && self.description.chars().count() <= LABEL_MAX && (!self.enabled || !self.fields.is_empty())
    }

    /// Corps de « Modify Guild Member Verification ».
    pub fn body(&self) -> Option<serde_json::Value> {
        let fields: Option<Vec<serde_json::Value>> = self.fields.iter().map(FieldEdit::json).collect();
        let mut body = serde_json::json!({ "enabled": self.enabled, "description": self.description.trim(), "form_fields": fields? });
        // Sans `bulk_action`, Discord accepte seul toutes les demandes : le choix part toujours, mais
        // seulement quand la vérification passe d'active à inactive.
        if self.turns_off() {
            body["bulk_action"] = match self.pending {
                Pending::Approve => "APPROVED",
                Pending::Reject => "REJECTED",
            }
            .into();
        }
        Some(body)
    }
}

/// Réponse saisie pour un champ, dans l'ordre du formulaire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Agreed(bool),
    Text(String),
    Choice(Option<usize>),
}

impl Answer {
    pub fn empty(kind: FieldKind) -> Answer {
        match kind {
            FieldKind::Terms => Answer::Agreed(false),
            FieldKind::Text | FieldKind::Paragraph | FieldKind::Other => Answer::Text(String::new()),
            FieldKind::Choice => Answer::Choice(None),
        }
    }

    /// Valeur de `response`, ou `None` si rien n'est répondu.
    fn response(&self, field: &Field) -> Option<serde_json::Value> {
        match (self, field.kind) {
            (Answer::Agreed(true), FieldKind::Terms) => Some(true.into()),
            (Answer::Text(s), FieldKind::Text | FieldKind::Paragraph) => {
                let max = if field.kind == FieldKind::Text { TEXT_MAX } else { PARAGRAPH_MAX };
                let s: String = s.trim().chars().take(max).collect();
                (!s.is_empty()).then(|| s.into())
            }
            (Answer::Choice(Some(i)), FieldKind::Choice) if *i < field.choices.len() => Some((*i as u64).into()),
            _ => None,
        }
    }
}

/// Une demande d'adhésion vue par un modérateur.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinRequest {
    pub id: u64,
    pub user_id: u64,
    /// Nom affiché, puis nom d'utilisateur.
    pub name: String,
    pub username: String,
    pub created_ms: Option<i64>,
    /// Question et réponse, en clair.
    pub answers: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyCmd {
    Load { guild_id: u64 },
    /// `body` : le corps JSON construit par [`Store::verification_submit`].
    Submit { guild_id: u64, body: String },
    Requests { guild_id: u64 },
    Action { guild_id: u64, request_id: u64, approve: bool, reason: String },
    /// `PATCH /guilds/{id}/member-verification` ; `body` : le JSON de [`FormEdit::body`].
    Edit { guild_id: u64, body: String },
}

#[derive(Debug)]
pub enum VerifyEvent {
    Loaded { guild_id: u64, result: Result<Gate, Problem> },
    Submitted { guild_id: u64, result: Result<Status, Refused> },
    Requests { guild_id: u64, result: Result<Vec<JoinRequest>, Problem> },
    Actioned { guild_id: u64, request_id: u64, result: Result<(), Refused> },
    Edited { guild_id: u64, result: Result<(), Refused> },
}

#[derive(Default)]
pub struct Verification {
    /// Serveur dont la fenêtre est ouverte.
    pub guild: Option<u64>,
    pub gate: Remote<Gate>,
    pub requests: Remote<Vec<JoinRequest>>,
    /// Une écriture est en cours (envoi des réponses, ou décision sur cette demande).
    pub sending: bool,
    pub deciding: Option<u64>,
    /// L'édition du formulaire est en cours d'envoi.
    pub saving: bool,
    /// Le formulaire vient d'être enregistré (lu une fois par la fenêtre).
    saved: bool,
    pub refused: Option<Refused>,
}

impl Verification {
    pub fn clear(&mut self) {
        *self = Verification::default();
    }
}

/// Tous les champs obligatoires ont-ils une réponse ?
pub fn complete(form: &Form, answers: &[Answer]) -> bool {
    form.fields.len() == answers.len() && form.fields.iter().zip(answers).all(|(f, a)| !f.required || a.response(f).is_some())
}

/// Corps de « Create Guild Join Request » : tous les champs du formulaire,
/// tels que reçus, chacun avec sa réponse.
fn submit_body(form: &Form, answers: &[Answer]) -> Option<String> {
    let mut fields = Vec::with_capacity(form.fields.len());
    for (f, a) in form.fields.iter().zip(answers) {
        let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&f.raw).ok()?;
        match a.response(f) {
            Some(r) => raw.insert("response".into(), r),
            None => raw.remove("response"),
        };
        fields.push(serde_json::Value::Object(raw));
    }
    let mut body = serde_json::Map::new();
    if let Some(v) = &form.version {
        body.insert("version".into(), v.clone().into());
    }
    body.insert("form_fields".into(), fields.into());
    Some(serde_json::Value::Object(body).to_string())
}

impl Store {
    /// « Règles et vérification » : formulaire et état de la demande, lus à
    /// chaque ouverture de la fenêtre.
    pub fn verification_open(&mut self, guild_id: u64) {
        self.verification = Verification { guild: Some(guild_id), gate: Remote::Loading, ..Verification::default() };
        self.push_command(Cmd::Verification(VerifyCmd::Load { guild_id }));
    }

    pub fn verification_close(&mut self) {
        self.verification.clear();
    }

    /// Peut-on encore envoyer des réponses ? (Pas de demande déposée ni acceptée.)
    pub fn verification_can_submit(&self) -> bool {
        matches!(&self.verification.gate, Remote::Ready(Gate { form: Some(f), status: Status::Unknown | Status::Started | Status::Rejected(_) }) if f.enabled)
    }

    /// « Envoyer » : une fois, si tous les champs obligatoires sont remplis.
    pub fn verification_submit(&mut self, answers: &[Answer]) -> bool {
        let Some(guild_id) = self.verification.guild else { return false };
        if self.verification.sending || !self.verification_can_submit() {
            return false;
        }
        let Remote::Ready(Gate { form: Some(form), .. }) = &self.verification.gate else { return false };
        if !complete(form, answers) {
            return false;
        }
        let Some(body) = submit_body(form, answers) else { return false };
        self.verification.sending = true;
        self.verification.refused = None;
        self.push_command(Cmd::Verification(VerifyCmd::Submit { guild_id, body }));
        true
    }

    /// Puis-je modifier le formulaire de vérification ? (MANAGE_GUILD, source.)
    pub fn can_edit_verification(&self, guild_id: u64) -> bool {
        self.guild_can(guild_id, super::perms::Permissions::MANAGE_GUILD)
    }

    /// « Enregistrer » le formulaire modifié : un envoi à la fois, formulaire lu, tailles de la source respectées.
    pub fn verification_edit(&mut self, edit: &FormEdit) -> bool {
        let Some(guild_id) = self.verification.guild else { return false };
        if self.verification.saving || !matches!(self.verification.gate, Remote::Ready(_)) || !self.can_edit_verification(guild_id) || !edit.valid() {
            return false;
        }
        let Some(body) = edit.body() else { return false };
        self.verification.saving = true;
        self.verification.saved = false;
        self.verification.refused = None;
        self.push_command(Cmd::Verification(VerifyCmd::Edit { guild_id, body: body.to_string() }));
        true
    }

    /// Le formulaire a-t-il été enregistré depuis le dernier appel ? (Une seule fois par enregistrement.)
    pub fn verification_take_saved(&mut self) -> bool {
        std::mem::take(&mut self.verification.saved)
    }

    /// Puis-je voir et traiter les demandes d'adhésion ? (KICK_MEMBERS, source.)
    pub fn can_review_requests(&self, guild_id: u64) -> bool {
        self.guild_can(guild_id, super::perms::Permissions::KICK_MEMBERS)
    }

    /// « Voir les demandes » (ou « Actualiser ») : les demandes en attente.
    pub fn join_requests_load(&mut self) -> bool {
        let Some(guild_id) = self.verification.guild else { return false };
        if matches!(self.verification.requests, Remote::Loading) || !self.can_review_requests(guild_id) {
            return false;
        }
        self.verification.requests = Remote::Loading;
        self.push_command(Cmd::Verification(VerifyCmd::Requests { guild_id }));
        true
    }

    /// Accepter ou refuser une demande listée : une décision à la fois.
    pub fn join_request_decide(&mut self, request_id: u64, approve: bool, reason: &str) -> bool {
        let Some(guild_id) = self.verification.guild else { return false };
        let listed = matches!(&self.verification.requests, Remote::Ready(l) if l.iter().any(|r| r.id == request_id));
        if !listed || self.verification.deciding.is_some() || !self.can_review_requests(guild_id) {
            return false;
        }
        self.verification.deciding = Some(request_id);
        self.verification.refused = None;
        let reason: String = if approve { String::new() } else { reason.trim().chars().filter(|c| !c.is_control()).take(REASON_MAX).collect() };
        self.push_command(Cmd::Verification(VerifyCmd::Action { guild_id, request_id, approve, reason }));
        true
    }

    pub(super) fn apply_verification(&mut self, e: VerifyEvent) {
        let v = &mut self.verification;
        match e {
            // Réponse pour une fenêtre fermée ou rouverte ailleurs : ignorée.
            VerifyEvent::Loaded { guild_id, .. } | VerifyEvent::Submitted { guild_id, .. } | VerifyEvent::Requests { guild_id, .. } | VerifyEvent::Actioned { guild_id, .. } | VerifyEvent::Edited { guild_id, .. } if v.guild != Some(guild_id) => {}
            VerifyEvent::Edited { result, .. } => {
                v.saving = false;
                match result {
                    Ok(()) => v.saved = true,
                    Err(r) => v.refused = Some(r),
                }
            }
            VerifyEvent::Loaded { result, .. } => v.gate = result.map_or_else(Remote::Failed, Remote::Ready),
            VerifyEvent::Submitted { result, .. } => {
                v.sending = false;
                match result {
                    Ok(status) => {
                        if let Remote::Ready(g) = &mut v.gate {
                            // Sans état lisible dans la réponse, la demande est au moins déposée.
                            g.status = if status == Status::Unknown { Status::Submitted } else { status };
                        }
                    }
                    Err(r) => v.refused = Some(r),
                }
            }
            VerifyEvent::Requests { result, .. } => v.requests = result.map_or_else(Remote::Failed, Remote::Ready),
            VerifyEvent::Actioned { request_id, result, .. } => {
                v.deciding = None;
                match result {
                    Ok(()) => {
                        if let Remote::Ready(l) = &mut v.requests {
                            l.retain(|r| r.id != request_id);
                        }
                    }
                    Err(r) => v.refused = Some(r),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Event;

    fn field(kind: FieldKind, required: bool, raw: &str) -> Field {
        Field { kind, label: "Q".into(), description: String::new(), required, rules: vec!["Règle".into()], choices: vec!["A".into(), "B".into()], placeholder: String::new(), raw: raw.into() }
    }

    fn form() -> Form {
        Form {
            enabled: true,
            version: Some("2026-01-01T00:00:00+00:00".into()),
            description: String::new(),
            fields: vec![
                field(FieldKind::Terms, true, r#"{"field_type":"TERMS","label":"Q","required":true,"values":["Règle"],"automations":null,"inconnu":1}"#),
                field(FieldKind::Text, false, r#"{"field_type":"TEXT_INPUT","label":"Q","required":false}"#),
                field(FieldKind::Choice, true, r#"{"field_type":"MULTIPLE_CHOICE","label":"Q","required":true,"choices":["A","B"]}"#),
            ],
        }
    }

    #[test]
    fn answers_are_sent_once_with_every_field_echoed() {
        let mut s = Store::new();
        assert!(!s.verification_submit(&[]));
        s.verification_open(9);
        assert_eq!(s.take_commands(), vec![Cmd::Verification(VerifyCmd::Load { guild_id: 9 })]);
        s.apply(Event::Verification(VerifyEvent::Loaded { guild_id: 8, result: Err(Problem::Forbidden) }));
        assert_eq!(s.verification.gate, Remote::Loading, "réponse d'un autre serveur ignorée");
        s.apply(Event::Verification(VerifyEvent::Loaded { guild_id: 9, result: Ok(Gate { form: Some(form()), status: Status::Unknown }) }));
        let partial = [Answer::Agreed(true), Answer::Text(String::new()), Answer::Choice(None)];
        assert!(!s.verification_submit(&partial), "champ obligatoire sans réponse");
        assert!(!s.verification_submit(&[Answer::Agreed(true), Answer::Text("x".into()), Answer::Choice(Some(7))]), "choix hors liste");
        let full = [Answer::Agreed(true), Answer::Text("  ".into()), Answer::Choice(Some(1))];
        assert!(s.verification_submit(&full));
        assert!(!s.verification_submit(&full), "un envoi à la fois");
        let cmds = s.take_commands();
        let [Cmd::Verification(VerifyCmd::Submit { guild_id: 9, body })] = cmds.as_slice() else { panic!("envoi attendu : {cmds:?}") };
        let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        assert_eq!(v["version"], "2026-01-01T00:00:00+00:00");
        assert_eq!(v["form_fields"][0], serde_json::json!({"field_type":"TERMS","label":"Q","required":true,"values":["Règle"],"automations":null,"inconnu":1,"response":true}));
        assert!(v["form_fields"][1].get("response").is_none());
        assert_eq!(v["form_fields"][2]["response"], 1);
        s.apply(Event::Verification(VerifyEvent::Submitted { guild_id: 9, result: Ok(Status::Unknown) }));
        assert!(matches!(&s.verification.gate, Remote::Ready(g) if g.status == Status::Submitted));
        assert!(!s.verification_submit(&full), "demande déposée : rien ne repart");
    }

    /// Moi, avec ou sans « Gérer le serveur », dans le serveur 9.
    fn store_with(perms: crate::state::Permissions) -> Store {
        use crate::state::model::{Guild, Member, Role, User};
        let mut s = Store::new();
        let mut g = Guild::new(9, "g".into(), Vec::new());
        g.owner_id = Some(999);
        g.roles = vec![
            Role { id: 9, name: "@everyone".into(), color: 0, position: 0, permissions: crate::state::Permissions::VIEW_CHANNEL, mentionable: false },
            Role { id: 50, name: "r".into(), color: 0, position: 1, permissions: perms, mentionable: false },
        ];
        g.me = Some(Member { roles: vec![50], ..Default::default() });
        s.apply(Event::Ready { me: User::new(1, "moi".into()), guilds: vec![g], dms: Vec::new() });
        s
    }

    #[test]
    fn the_form_is_edited_once_and_only_with_manage_guild() {
        let mut s = store_with(crate::state::Permissions::MANAGE_GUILD);
        s.verification_open(9);
        s.take_commands();
        let edit = FormEdit::of(Some(&form()));
        assert!(!s.verification_edit(&edit), "formulaire pas encore lu");
        s.apply(Event::Verification(VerifyEvent::Loaded { guild_id: 9, result: Ok(Gate { form: Some(form()), status: Status::Unknown }) }));
        let mut invalid = edit.clone();
        invalid.fields[0].label = "  ".into();
        assert!(!s.verification_edit(&invalid), "intitulé vide");
        assert!(s.verification_edit(&edit));
        assert!(!s.verification_edit(&edit), "un envoi à la fois");
        let cmds = s.take_commands();
        let [Cmd::Verification(VerifyCmd::Edit { guild_id: 9, body })] = cmds.as_slice() else { panic!("modification attendue : {cmds:?}") };
        let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        assert_eq!((v["enabled"].as_bool(), v["form_fields"].as_array().map(Vec::len)), (Some(true), Some(3)));
        // Refus : le motif est gardé, un nouvel essai est permis ; succès : la fenêtre le sait une fois.
        s.apply(Event::Verification(VerifyEvent::Edited { guild_id: 9, result: Err(Refused::Captcha) }));
        assert_eq!((s.verification.saving, s.verification.refused.clone(), s.verification_take_saved()), (false, Some(Refused::Captcha), false));
        assert!(s.verification_edit(&edit));
        s.apply(Event::Verification(VerifyEvent::Edited { guild_id: 9, result: Ok(()) }));
        assert!(s.verification_take_saved() && !s.verification_take_saved());
        // Un formulaire désactivé ne reçoit plus de réponse.
        let mut off = form();
        off.enabled = false;
        s.apply(Event::Verification(VerifyEvent::Loaded { guild_id: 9, result: Ok(Gate { form: Some(off), status: Status::Unknown }) }));
        assert!(!s.verification_can_submit());
        // Sans « Gérer le serveur » : rien ne part.
        let mut other = store_with(crate::state::Permissions::KICK_MEMBERS);
        other.verification_open(9);
        other.apply(Event::Verification(VerifyEvent::Loaded { guild_id: 9, result: Ok(Gate { form: Some(form()), status: Status::Unknown }) }));
        other.take_commands();
        assert!(!other.verification_edit(&edit) && other.take_commands().is_empty());
    }

    #[test]
    fn a_refusal_is_kept_and_nothing_is_retried() {
        let mut s = Store::new();
        s.verification_open(9);
        s.apply(Event::Verification(VerifyEvent::Loaded { guild_id: 9, result: Ok(Gate { form: Some(form()), status: Status::Rejected("non".into()) }) }));
        let full = [Answer::Agreed(true), Answer::Text("oui".into()), Answer::Choice(Some(0))];
        assert!(s.verification_submit(&full));
        s.take_commands();
        s.apply(Event::Verification(VerifyEvent::Submitted { guild_id: 9, result: Err(Refused::Captcha) }));
        assert_eq!((s.verification.sending, s.verification.refused.clone()), (false, Some(Refused::Captcha)));
        assert!(s.take_commands().is_empty());
        // Sans le droit d'expulser, aucune lecture ni décision sur les demandes.
        assert!(!s.join_requests_load() && !s.join_request_decide(1, true, ""));
        assert!(s.take_commands().is_empty());
    }
}
