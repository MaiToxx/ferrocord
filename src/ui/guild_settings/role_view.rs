//! Onglet « Voir en tant que ce rôle » de l'éditeur de rôle : simulation locale
//! des salons que verrait un membre n'ayant que @everyone et ce rôle. Le calcul
//! (`state::perms::simulate_role`) part des permissions du brouillon, donc se
//! voit avant l'enregistrement ; aucune requête, rien n'est écrit.

use crate::i18n::table::roles::t as rt;
use crate::i18n::{Lang, Text};
use crate::state::model::{Channel, ChannelKind, Guild};
use crate::state::perms::simulate_role;
use crate::state::Permissions;
use crate::theme::Tokens;
use eframe::egui::{self, RichText};

/// Ce que le rôle simulé peut faire dans un salon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    Write,
    Read,
    Hidden,
    Unknown,
}

/// Une ligne de la liste : un salon (ou une catégorie) et ce que le rôle y peut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub name: String,
    pub category: bool,
    pub access: Access,
}

fn access(guild: &Guild, role_id: u64, perms: Permissions, channel: &Channel) -> Access {
    match simulate_role(guild, role_id, perms, channel) {
        None => Access::Unknown,
        Some(p) if !p.contains(Permissions::VIEW_CHANNEL) => Access::Hidden,
        // Forums et médias : SEND_MESSAGES y est le droit de créer des publications,
        // SEND_MESSAGES_IN_THREADS celui d'y répondre ; sans l'un ni l'autre, lecture seule.
        Some(p) if channel.kind.is_forum() && (p.contains(Permissions::SEND_MESSAGES) || p.contains(Permissions::SEND_MESSAGES_IN_THREADS)) => Access::Write,
        Some(p) if !channel.kind.is_forum() && p.contains(Permissions::SEND_MESSAGES) => Access::Write,
        Some(_) => Access::Read,
    }
}

/// Salons dans l'ordre du serveur : ceux sans catégorie, puis chaque catégorie suivie des siens.
pub(super) fn rows(guild: &Guild, role_id: u64, perms: Permissions) -> Vec<Row> {
    let mut cats: Vec<&Channel> = guild.channels.iter().filter(|c| c.kind == ChannelKind::Category).collect();
    cats.sort_by_key(|c| (c.position, c.id));
    // Un salon dont la catégorie manque (données partielles) est rangé avec ceux sans catégorie.
    let orphan = |c: &Channel| c.parent.is_none_or(|p| !cats.iter().any(|k| k.id == p));
    let in_cat = |parent: Option<u64>| {
        let mut v: Vec<&Channel> = guild.channels.iter().filter(|c| c.kind != ChannelKind::Category && if parent.is_none() { orphan(c) } else { c.parent == parent }).collect();
        v.sort_by_key(|c| (c.position, c.id));
        v
    };
    let mut out = Vec::new();
    let mut push = |c: &Channel, category: bool| out.push(Row { name: c.name.clone(), category, access: access(guild, role_id, perms, c) });
    for c in in_cat(None) {
        push(c, false);
    }
    for cat in &cats {
        push(cat, true);
        for c in in_cat(Some(cat.id)) {
            push(c, false);
        }
    }
    out
}

fn label(a: Access) -> Text {
    match a {
        Access::Write => rt::VIEW_AS_WRITE,
        Access::Read => rt::VIEW_AS_READ,
        Access::Hidden => rt::VIEW_AS_HIDDEN,
        Access::Unknown => rt::VIEW_AS_UNKNOWN,
    }
}

pub(super) fn show(ui: &mut egui::Ui, t: &Tokens, lang: Lang, guild: &Guild, role_id: u64, perms: Permissions) {
    super::super::settings::note(ui, t, rt::VIEW_AS_NOTE.get(lang));
    ui.add_space(t.spacing.item_y);
    let everyone = guild.roles.iter().find(|r| r.id == guild.id).map_or(Permissions::NONE, |r| r.permissions);
    if (everyone | perms).contains(Permissions::ADMINISTRATOR) {
        ui.label(RichText::new(rt::VIEW_AS_ADMIN.get(lang)).color(t.colors.text_strong));
        return;
    }
    let list = rows(guild, role_id, perms);
    if list.is_empty() {
        ui.label(RichText::new(rt::VIEW_AS_NONE.get(lang)).color(t.colors.muted));
        return;
    }
    for r in list {
        ui.horizontal(|ui| {
            let name = if r.category { r.name.to_uppercase() } else { format!("# {}", r.name) };
            let color = match r.access {
                Access::Hidden => t.colors.faint,
                _ if r.category => t.colors.muted,
                _ => t.colors.text,
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(label(r.access).get(lang)).small().color(t.colors.muted));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(name).color(color)).truncate());
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::{Member, Overwrite, OverwriteKind, Role};

    const G: u64 = 1;
    const R: u64 = 50;

    fn chan(id: u64, kind: ChannelKind, parent: Option<u64>, position: i32, overwrites: Option<Vec<Overwrite>>) -> Channel {
        Channel { id, name: format!("c{id}"), kind, position, parent, overwrites, slowmode: 0 }
    }

    fn guild(channels: Vec<Channel>) -> Guild {
        let role = |id, permissions| Role { id, name: format!("r{id}"), color: 0, position: 0, permissions, mentionable: false };
        Guild {
            id: G,
            name: "g".into(),
            channels,
            owner_id: Some(9),
            roles: vec![role(G, Permissions::VIEW_CHANNEL), role(R, Permissions::NONE)],
            me: Some(Member { roles: vec![], nick: None, timeout_until: None }),
            roles_unreadable: false,
            icon: None,
            emojis: Vec::new(),
            premium_tier: 0,
            boosts: 0,
            banner: None,
            tag: None,
            default_level: Default::default(),
        }
    }

    #[test]
    fn rows_follow_server_order_and_report_access() {
        let hide_everyone = Overwrite { id: G, kind: OverwriteKind::Role, allow: Permissions::NONE, deny: Permissions::VIEW_CHANNEL };
        let show_role = Overwrite { id: R, kind: OverwriteKind::Role, allow: Permissions::VIEW_CHANNEL, deny: Permissions::NONE };
        let g = guild(vec![
            chan(20, ChannelKind::Text, Some(10), 1, Some(vec![hide_everyone.clone()])),
            chan(10, ChannelKind::Category, None, 0, Some(vec![])),
            chan(21, ChannelKind::Text, Some(10), 0, Some(vec![hide_everyone, show_role])),
            chan(5, ChannelKind::Text, None, 3, Some(vec![])),
            chan(6, ChannelKind::Text, None, 4, None),
        ]);
        let r = rows(&g, R, Permissions::SEND_MESSAGES);
        assert_eq!(r.iter().map(|x| (x.name.as_str(), x.category, x.access)).collect::<Vec<_>>(), vec![
            ("c5", false, Access::Write),
            ("c6", false, Access::Unknown),
            ("c10", true, Access::Write),
            ("c21", false, Access::Write),
            ("c20", false, Access::Hidden),
        ]);
        // Sans le droit d'écrire (brouillon) : lecture seule là où il voit.
        assert_eq!(rows(&g, R, Permissions::NONE)[0].access, Access::Read);
    }

    #[test]
    fn forum_needs_a_posting_right_and_orphans_stay_listed() {
        let g = guild(vec![chan(30, ChannelKind::Forum, None, 0, Some(vec![])), chan(31, ChannelKind::Text, Some(99), 1, Some(vec![]))]);
        let forum = |perms| rows(&g, R, perms).into_iter().find(|x| x.name == "c30").map(|x| x.access);
        assert_eq!(forum(Permissions::NONE), Some(Access::Read), "forum vu sans droit d'y écrire");
        assert_eq!(forum(Permissions::SEND_MESSAGES), Some(Access::Write), "créer des publications");
        assert_eq!(forum(Permissions::SEND_MESSAGES_IN_THREADS), Some(Access::Write), "répondre dans les publications");
        assert!(rows(&g, R, Permissions::NONE).iter().any(|x| x.name == "c31"), "salon dont la catégorie manque");
    }
}
