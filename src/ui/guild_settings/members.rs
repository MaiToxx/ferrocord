//! Page « Membres » (lot A3) : membres connus de Ferrocord (liste des
//! membres, messages, recherche sur le serveur), filtre par rôle, tri par
//! nom ou date d'arrivée, et les actions permises sur chacun.

use crate::ui::widgets;
use super::super::App;
use super::roles::{matches, member_names, member_roles};
use super::rgb;
use crate::i18n::table::roles::{p, t as rt};
use crate::i18n::time::long_date;
use crate::state::admin::roles as admin;
use crate::state::model::Avatar;
use crate::theme::Tokens;
use eframe::egui::{self, RichText, Sense};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Name,
    Newest,
    Oldest,
}

/// Ancienneté demandée à la recherche avancée (arrivée sur le serveur, création du compte).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Age {
    #[default]
    Any,
    Day,
    Week,
    Month,
    Older,
}

const DAY_MS: i64 = 86_400_000;

impl Age {
    const ALL: [Age; 5] = [Age::Any, Age::Day, Age::Week, Age::Month, Age::Older];

    /// (au plus tôt, au plus tard) en millisecondes Unix.
    fn range(self, now_ms: i64) -> (Option<i64>, Option<i64>) {
        match self {
            Age::Any => (None, None),
            Age::Day => (Some(now_ms - DAY_MS), None),
            Age::Week => (Some(now_ms - 7 * DAY_MS), None),
            Age::Month => (Some(now_ms - 30 * DAY_MS), None),
            Age::Older => (None, Some(now_ms - 30 * DAY_MS)),
        }
    }

    fn text(self) -> crate::i18n::Text {
        match self {
            Age::Any => rt::ADV_ANY,
            Age::Day => rt::ADV_DAY,
            Age::Week => rt::ADV_WEEK,
            Age::Month => rt::ADV_MONTH,
            Age::Older => rt::ADV_OLDER,
        }
    }
}

/// Filtres de la recherche avancée tels que saisis : noms (séparés par des virgules), rôle, dates.
fn advanced_query(names: &str, role: Option<u64>, joined: Age, created: Age, now_ms: i64) -> admin::MemberQuery {
    admin::MemberQuery {
        usernames: names.split(',').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect(),
        role: role.filter(|r| *r != NO_ROLE),
        joined: joined.range(now_ms),
        created: created.range(now_ms),
    }
}

/// Ligne calculée une fois par changement de filtre (pas à chaque image).
#[derive(Clone)]
struct Row {
    user_id: u64,
    name: String,
    handle: String,
    joined: Option<i64>,
    roles: Option<Vec<u64>>,
    avatar: Avatar,
}

type Key = (u64, String, Option<u64>, Sort, (usize, usize, usize), u64);

#[derive(Default)]
pub(in crate::ui) struct MembersPage {
    query: String,
    role: Option<u64>,
    sort: Sort,
    /// Recherche avancée : panneau ouvert, noms saisis, anciennetés choisies.
    advanced: bool,
    names: String,
    joined: Age,
    created: Age,
    rows: Vec<Row>,
    key: Option<Key>,
    /// Les rôles d'un membre changent sans changer la taille des tables :
    /// la liste est refaite au plus toutes les secondes pendant qu'on la regarde.
    built: Option<Instant>,
}

/// Les actions d'un membre vont dans le menu « ⋮ » : toujours dans les préréglages calqués (comme
/// le client, même en disposition large), sinon en disposition mobile ou quand la place manque.
fn actions_in_menu(calque: bool, mobile: bool, cramped: bool) -> bool {
    calque || mobile || cramped
}

const REFRESH: Duration = Duration::from_secs(1);

/// Actions de modération sur un membre (lot A4) : exclure ou lever
/// l'exclusion, expulser, bannir, selon mes droits et la hiérarchie ; chacune
/// ouvre sa fenêtre de confirmation (`ui::moderation`).
fn moderation_actions(app: &mut App, ui: &mut egui::Ui, t: &Tokens, guild_id: u64, user_id: u64, name: &str) {
    let lang = app.lang;
    // De droite à gauche : la plus grave au bout de la ligne.
    for k in app.moderation_picks_in(guild_id, user_id).into_iter().rev() {
        let label = k.label().get(lang);
        if ui.add(if k.danger() { crate::ui::form::danger(t, label) } else { crate::ui::form::btn(t, label) }).clicked() {
            app.open_member_action_in(guild_id, user_id, name, k);
        }
    }
}

/// Filtre par rôle : `NO_ROLE` ne garde que les membres connus sans aucun rôle (hors @everyone),
/// un rôle ne garde que ses membres ; rôles inconnus, le membre est écarté dans les deux cas.
const NO_ROLE: u64 = 0;

fn role_matches(filter: Option<u64>, roles: Option<&[u64]>) -> bool {
    match (filter, roles) {
        (None, _) => true,
        (Some(NO_ROLE), r) => r.is_some_and(<[u64]>::is_empty),
        (Some(id), r) => r.is_some_and(|rs| rs.contains(&id)),
    }
}

fn rows(app: &App, guild_id: u64, q: &str, role: Option<u64>, sort: Sort, only: Option<&[u64]>) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    for u in app.store.known_members(guild_id) {
        // Résultat de la recherche avancée affiché : lui seul.
        if only.is_some_and(|ids| !ids.contains(&u)) {
            continue;
        }
        let roles = member_roles(app, guild_id, u);
        if !role_matches(role, roles.as_deref()) {
            continue;
        }
        let (name, handle) = member_names(app, guild_id, u);
        if !(matches(&name, q) || matches(&handle, q)) {
            continue;
        }
        let people = app.store.people.lock();
        let joined = people.member(guild_id, u).and_then(|m| m.joined_at);
        let avatar = people.user(u).map_or_else(|| Avatar::default_for(u), |x| x.avatar);
        out.push(Row { user_id: u, name, handle, joined, roles, avatar });
    }
    match sort {
        Sort::Name => out.sort_by_cached_key(|r| crate::state::nav::sort_key(&r.name)),
        // Dates inconnues en dernier.
        Sort::Newest => out.sort_by_key(|r| std::cmp::Reverse(r.joined.unwrap_or(i64::MIN))),
        Sort::Oldest => out.sort_by_key(|r| r.joined.unwrap_or(i64::MAX)),
    }
    out
}

/// Panneau « Filtres avancés » : recherche sur le serveur (`members-search`), geste de l'utilisateur.
fn advanced_panel(app: &mut App, ui: &mut egui::Ui, t: &Tokens, guild_id: u64) {
    let lang = app.lang;
    let (loading, filtered) = app.store.roles_admin.search(guild_id).map_or((false, false), |s| (s.loading, s.filtered));
    let (mut search, mut clear) = (false, false);
    let page = &mut app.roles_admin.members;
    ui.add_space(t.spacing.item_y);
    ui.horizontal(|ui| {
        // Chevron dessiné (aucune police n'a les triangles) : vers le bas ouvert, vers la droite fermé.
        let (chev, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
        let icon = if page.advanced { crate::theme::icons::Icon::ChevronDown } else { crate::theme::icons::Icon::ChevronRight };
        crate::theme::icons::paint(icon, ui.painter(), chev, t.colors.link);
        if ui.add(crate::ui::form::link(t, rt::ADV_FILTERS.get(lang))).on_hover_text(rt::ADV_FILTERS_TIP.get(lang)).clicked() {
            page.advanced = !page.advanced;
        }
        if filtered && ui.add_enabled(!loading, crate::ui::form::link(t, rt::ADV_CLEAR.get(lang))).clicked() {
            clear = true;
        }
        if loading {
            crate::ui::spinner::spinner(ui);
        }
    });
    if page.advanced {
        ui.horizontal_wrapped(|ui| {
            ui.add(widgets::field_edit(t, egui::TextEdit::singleline(&mut page.names).hint_text(rt::ADV_NAMES_HINT.get(lang)).desired_width(t.layout.card_width * 0.7)));
            for (id, value, title) in [("membres-arrivee", &mut page.joined, rt::ADV_JOINED), ("membres-compte", &mut page.created, rt::ADV_CREATED)] {
                crate::ui::widgets::combo(ui, (id, guild_id), value.text().get(lang)).show_ui(ui, |ui| {
                    for a in Age::ALL {
                        crate::ui::widgets::option_value(ui, value, a, a.text().get(lang));
                    }
                }).response.on_hover_text(title.get(lang));
            }
            let query = advanced_query(&page.names, page.role, page.joined, page.created, crate::state::store::now_ms());
            search = ui.add_enabled(!loading && !query.is_empty(), crate::ui::form::btn(t, rt::ADV_SEARCH.get(lang))).clicked();
        });
    }
    if search {
        let query = advanced_query(&page.names, page.role, page.joined, page.created, crate::state::store::now_ms());
        app.store.filter_members(guild_id, query);
    }
    if clear {
        app.store.clear_member_filter(guild_id);
    }
}

impl App {
    /// Aperçu : page Membres filtrée sur « Sans rôle ».
    pub fn show_members_without_role(&mut self, guild_id: u64) {
        self.show_guild_settings(guild_id, super::Page::Members);
        self.roles_admin.members.role = Some(NO_ROLE);
    }

    /// Aperçu : page Membres, filtres avancés ouverts avec ces noms, et la recherche lancée.
    pub fn show_members_filters(&mut self, guild_id: u64, names: &str) {
        self.show_guild_settings(guild_id, super::Page::Members);
        let page = &mut self.roles_admin.members;
        page.advanced = true;
        page.names = names.to_owned();
        page.joined = Age::Month;
        let q = advanced_query(names, None, page.joined, page.created, crate::state::store::now_ms());
        self.store.filter_members(guild_id, q);
    }
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui, t: &Tokens, guild_id: u64) {
    let lang = app.lang;
    super::super::settings::note(ui, t, rt::MEMBERS_INTRO.get(lang));
    ui.add_space(t.spacing.item_y);
    let Some(g) = app.store.guilds.iter().find(|g| g.id == guild_id) else { return };
    let roles: Vec<(u64, String, u32)> = admin::sorted(&g.roles).into_iter().filter(|r| r.id != guild_id).map(|r| (r.id, r.name.clone(), r.color)).collect();
    let loading = app.store.roles_admin.search(guild_id).is_some_and(|s| s.loading);
    let mut search = false;
    {
        let page = &mut app.roles_admin.members;
        if page.role.is_some_and(|r| r != NO_ROLE && !roles.iter().any(|(id, _, _)| *id == r)) {
            page.role = None;
        }
        // Une seule ligne, jusqu'au bord droit de la page : les filtres d'abord
        // (de droite à gauche), le champ dans la place qui reste. Disposition
        // mobile : renvoi à la ligne, comme avant.
        // Page étroite : pas la place d'une seule ligne, le champ serait écrasé.
        let mobile = crate::ui::mobile::is_active(ui.ctx()) || ui.available_width() < 1.75 * t.layout.card_width;
        let by_role = |ui: &mut egui::Ui, page: &mut MembersPage| {
            let current = match page.role {
                Some(NO_ROLE) => rt::NO_ROLE_FILTER.get(lang).to_string(),
                r => r.and_then(|r| roles.iter().find(|(id, _, _)| *id == r)).map_or(rt::ALL_ROLES.get(lang).to_string(), |(_, n, _)| n.clone()),
            };
            crate::ui::widgets::combo(ui, ("membres-role", guild_id), current).show_ui(ui, |ui| {
                crate::ui::widgets::option_value(ui, &mut page.role, None, rt::ALL_ROLES.get(lang));
                crate::ui::widgets::option_value(ui, &mut page.role, Some(NO_ROLE), rt::NO_ROLE_FILTER.get(lang));
                for (id, name, _) in &roles {
                    crate::ui::widgets::option_value(ui, &mut page.role, Some(*id), name);
                }
            }).response.on_hover_text(rt::FILTER_ROLE.get(lang));
        };
        let by_sort = |ui: &mut egui::Ui, page: &mut MembersPage| {
            let sort_text = |s: Sort| match s {
                Sort::Name => rt::SORT_NAME.get(lang),
                Sort::Newest => rt::SORT_NEWEST.get(lang),
                Sort::Oldest => rt::SORT_OLDEST.get(lang),
            };
            crate::ui::widgets::combo(ui, ("membres-tri", guild_id), sort_text(page.sort)).show_ui(ui, |ui| {
                for s in [Sort::Name, Sort::Newest, Sort::Oldest] {
                    crate::ui::widgets::option_value(ui, &mut page.sort, s, sort_text(s));
                }
            });
        };
        let find = |ui: &mut egui::Ui, page: &mut MembersPage, search: &mut bool| {
            *search = ui.add_enabled(!page.query.trim().is_empty() && !loading, crate::ui::form::btn(t, rt::SEARCH_SERVER.get(lang))).clicked();
            if loading {
                crate::ui::spinner::spinner(ui);
            }
        };
        if mobile {
            ui.horizontal_wrapped(|ui| {
                let w = (ui.available_width() * 0.4).max(t.layout.button_height);
                ui.add(widgets::field_edit(t, egui::TextEdit::singleline(&mut page.query).hint_text(rt::SEARCH_MEMBERS.get(lang)).desired_width(w)));
                find(ui, page, &mut search);
                by_role(ui, page);
                by_sort(ui, page);
            });
        } else {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ui.spacing().interact_size.y), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                by_sort(ui, page);
                by_role(ui, page);
                find(ui, page, &mut search);
                crate::ui::form::field(ui, t, &mut page.query, rt::SEARCH_MEMBERS.get(lang), 0);
            });
        }
    }
    if search {
        let q = app.roles_admin.members.query.clone();
        app.store.search_members(guild_id, &q);
    }
    advanced_panel(app, ui, t, guild_id);
    // Liste refaite si un filtre, les tables ou les rôles changent.
    let page = &app.roles_admin.members;
    let q = page.query.trim().to_lowercase();
    let key: Key = (guild_id, q.clone(), page.role, page.sort, app.store.people.lock().sizes(), app.store.roles_admin.rev());
    let stale = page.key.as_ref() != Some(&key) || page.built.is_none_or(|at| at.elapsed() > REFRESH);
    if stale {
        let only = app.store.roles_admin.search(guild_id).filter(|s| s.filtered).map(|s| s.users.as_slice());
        let built = rows(app, guild_id, &q, page.role, page.sort, only);
        let page = &mut app.roles_admin.members;
        page.rows = built;
        page.key = Some(key);
        page.built = Some(Instant::now());
    }
    let n = app.roles_admin.members.rows.len();
    ui.add_space(t.spacing.item_y);
    let count = match app.store.roles_admin.search(guild_id).filter(|s| s.filtered) {
        Some(s) => match s.total {
            Some(total) => crate::i18n::table::roles::f::found_of(lang, n.to_string(), total.to_string()),
            None => p::found_members(lang, n as u64),
        },
        None => p::known_members(lang, n as u64),
    };
    ui.label(RichText::new(count).small().family(crate::ui::fonts::demi()).strong().color(t.colors.muted));
    ui.separator();
    if n == 0 {
        ui.label(RichText::new(if q.is_empty() { rt::NO_MEMBERS.get(lang) } else { rt::NO_MEMBER_FOUND.get(lang) }).color(t.colors.muted));
        return;
    }
    let can_roles = app.store.can_manage_roles(guild_id);
    let row_h = t.spacing.member_row;
    let avatar = t.layout.small_avatar;
    // Colonne des boutons : aussi large que la ligne qui en a le plus, pour
    // que dates et rôles tombent au même endroit sur toutes les lignes.
    let actions_id = ui.scope_id().with(("membres-actions", guild_id));
    let reserve = ui.data(|d| d.get_temp::<f32>(actions_id)).unwrap_or(0.0);
    let mut widest = reserve;
    // Page étroite : les boutons ne laissent plus de place au nom, ils passent dans un menu.
    // Préréglages calqués : toujours le menu, comme le client (un bouton « ⋯ » par ligne).
    let narrow = actions_in_menu(t.calque(), crate::ui::mobile::is_active(ui.ctx()), ui.available_width() < reserve + avatar + t.layout.card_width / 2.0);
    let mut open = None;
    let name_w = (ui.available_width() * 0.14).clamp(96.0, 150.0);
    let small = egui::FontId::proportional(t.typography.small);
    egui::ScrollArea::vertical().id_salt(("membres-liste", guild_id)).auto_shrink([false, false]).show_rows(ui, row_h, n, |ui, range| {
        for i in range {
            let Some(r) = app.roles_admin.members.rows.get(i).cloned() else { continue };
            ui.horizontal(|ui| {
                ui.set_height(row_h);
                let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(avatar), Sense::hover());
                super::super::util::paint_avatar(ui, &app.images, t, rect, &r.avatar, &r.name);
                ui.vertical(|ui| {
                    // Colonne du nom de largeur fixe : les rôles et la date, posés depuis la
                    // droite, s'arrêtent à son bord au lieu de passer dessus.
                    ui.set_width(name_w);
                    ui.add(egui::Label::new(RichText::new(&r.name).color(t.colors.text_strong)).truncate());
                    ui.add(egui::Label::new(RichText::new(&r.handle).small().color(t.colors.faint)).truncate());
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let nick = app.store.can_set_nick(guild_id, r.user_id);
                    // Disposition mobile : les actions dans un menu, le nom reste lisible.
                    if narrow {
                        // Aucune action possible sur ce membre (au-dessus de moi, par exemple) :
                        // pas de menu vide ; dans les calqués la place de l'icône est gardée,
                        // pour que les dates restent alignées.
                        let has_action = (can_roles && r.roles.is_some()) || nick || !app.moderation_picks_in(guild_id, r.user_id).is_empty();
                        let more = |ui: &mut egui::Ui| {
                            if ((can_roles && r.roles.is_some()) || nick) && ui.add(crate::ui::form::btn(t, if can_roles { rt::MENU_ROLES } else { rt::MENU_NICK }.get(lang))).clicked() {
                                open = Some(r.user_id);
                            }
                            moderation_actions(app, ui, t, guild_id, r.user_id, &r.name);
                        };
                        if crate::ui::mobile::is_active(ui.ctx()) {
                            // Pas de menu vide : sans action, rien n'est posé.
                            if has_action {
                                crate::ui::mobile::more_menu(ui, more);
                            }
                            return;
                        }
                        if !has_action {
                            if t.calque() {
                                // `add_space` n'ajoute pas l'espacement d'élément que laisse
                                // l'icône : on le compte pour que les dates s'alignent.
                                ui.add_space(crate::theme::Tokens::icon_button_side(t.typography.button, ui.spacing().button_padding.y) + ui.spacing().item_spacing.x);
                            }
                        } else if t.calque() {
                            let resp = crate::ui::util::icon_button(ui, t, crate::theme::icons::Icon::MoreVertical, rt::MORE.get(lang));
                            egui::Popup::menu(&resp).show(more);
                        } else {
                            egui::containers::menu::MenuButton::new("…").ui(ui, more);
                        }
                    } else {
                    ui.allocate_ui_with_layout(egui::vec2(reserve, ui.available_height()), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if (can_roles && r.roles.is_some()) || nick {
                            let label = if can_roles { rt::MENU_ROLES } else { rt::MENU_NICK };
                            if ui.add(crate::ui::form::btn(t, label.get(lang))).clicked() {
                                open = Some(r.user_id);
                            }
                        }
                        moderation_actions(app, ui, t, guild_id, r.user_id, &r.name);
                        widest = widest.max(ui.min_rect().width());
                        ui.expand_to_include_x(ui.max_rect().left());
                    });
                    }
                    // Ce qui suit ne se pose que s'il tient en entier : rien ne déborde sur le nom.
                    let gap = ui.spacing().item_spacing.x;
                    let wide = |ui: &egui::Ui, text: &str| ui.painter().layout_no_wrap(text.to_owned(), small.clone(), t.colors.muted).size().x + gap;
                    let joined = r.joined.map_or_else(|| rt::UNKNOWN_DATE.get(lang).to_string(), |ms| long_date(lang, ms));
                    if wide(ui, &joined) <= ui.available_width() {
                        ui.label(RichText::new(joined).small().color(t.colors.muted)).on_hover_text(rt::COL_JOINED.get(lang));
                    }
                    // Puces des rôles : les plus hauts d'abord, trois au plus.
                    let mine: Vec<&(u64, String, u32)> = roles.iter().filter(|(id, _, _)| r.roles.as_ref().is_some_and(|rs| rs.contains(id))).collect();
                    // Trois au plus, et seulement ceux qui tiennent ; le reste est compté (« +2 »).
                    let more_w = wide(ui, "+9");
                    let mut room = ui.available_width() - more_w;
                    let fit = mine.iter().take(3).take_while(|(_, name, _)| {
                        room -= wide(ui, &format!(" {name} "));
                        room >= 0.0
                    }).count();
                    if mine.len() > fit {
                        ui.label(RichText::new(format!("+{}", mine.len() - fit)).small().color(t.colors.muted));
                    }
                    for (_, name, color) in mine.iter().take(fit).rev() {
                        let c = if *color == 0 { t.colors.muted } else { rgb(*color) };
                        ui.add(egui::Label::new(RichText::new(format!(" {name} ")).small().color(c).background_color(t.colors.bg1)).selectable(false));
                    }
                });
            });
        }
    });
    if widest > reserve + 0.5 {
        ui.data_mut(|d| d.insert_temp(actions_id, widest));
        ui.ctx().request_discard("colonne des actions des membres");
    }
    if let Some(u) = open {
        app.open_member_dialog(guild_id, u);
    }
}

#[cfg(test)]
mod tests {
    use crate::theme::{icons::Icon, Preset, Tokens};

    #[test]
    fn advanced_query_reads_names_role_and_ages() {
        use super::{advanced_query, Age, NO_ROLE, DAY_MS};
        let now = 100 * DAY_MS;
        let q = advanced_query(" alice, ,bob ", Some(7), Age::Week, Age::Older, now);
        assert_eq!((q.usernames.as_slice(), q.role), (["alice".to_owned(), "bob".to_owned()].as_slice(), Some(7)));
        assert_eq!((q.joined, q.created), ((Some(93 * DAY_MS), None), (None, Some(70 * DAY_MS))));
        assert!(advanced_query("", None, Age::Any, Age::Any, now).is_empty(), "aucun filtre : rien à chercher");
        assert!(advanced_query("", Some(NO_ROLE), Age::Any, Age::Any, now).is_empty(), "« Sans rôle » n'est pas un filtre du serveur");
    }

    #[test]
    fn role_filter_keeps_members_without_role_or_with_the_chosen_one() {
        use super::role_matches;
        assert!(role_matches(None, None));
        assert!(role_matches(Some(super::NO_ROLE), Some(&[])));
        assert!(!role_matches(Some(super::NO_ROLE), Some(&[7])));
        assert!(!role_matches(Some(super::NO_ROLE), None));
        assert!(role_matches(Some(7), Some(&[3, 7])));
        assert!(!role_matches(Some(7), Some(&[])));
        assert!(!role_matches(Some(7), None));
    }

    /// Bord droit d'une date posée après la place de l'icône « ⋮ », avec l'icône ou sans elle.
    fn date_right(with_icon: bool) -> f32 {
        let t = Preset::Sombre.tokens();
        let ctx = egui::Context::default();
        crate::ui::fonts::install_quiet(&ctx);
        t.apply(&ctx);
        let mut x = 0.0;
        for _ in 0..2 {
            let mut done = ctx.run_ui(Default::default(), |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if with_icon {
                        crate::ui::util::icon_button(ui, &t, Icon::MoreVertical, "");
                    } else {
                        ui.add_space(Tokens::icon_button_side(t.typography.button, ui.spacing().button_padding.y) + ui.spacing().item_spacing.x);
                    }
                    x = ui.label("12/03/2024").rect.right();
                });
            });
            done.textures_delta.clear();
        }
        x
    }

    /// Dans les calqués, la rangée de boutons n'existe plus, même en disposition large.
    #[test]
    fn calque_presets_always_use_the_actions_menu() {
        assert!(super::actions_in_menu(true, false, false));
        assert!(!super::actions_in_menu(false, false, false));
        assert!(super::actions_in_menu(false, true, false));
        assert!(super::actions_in_menu(false, false, true));
    }

    /// Un membre sans action garde la place de l'icône : sa date est au même bord que les autres.
    #[test]
    fn row_without_action_keeps_dates_aligned() {
        assert!((date_right(true) - date_right(false)).abs() < 0.01);
    }
}
