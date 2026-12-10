//! Rendu d'un message et de son texte.

use super::attachments::Hot;
use super::msg_actions::{self, Acts};
use super::reactions;
use super::util::{paint_avatar, pixel_square};
use crate::images::Images;
use crate::i18n::{f, time, Lang};
use crate::state::model::Message;
use crate::theme::{Clock, MessageMode, Tokens};
use super::markdown::{self, Zones};
use crate::state::markdown::Doc;
use eframe::egui::{self, Id, RichText};

/// `images` : avatars ; rien n'est demandé quand ils sont masqués ou hors de l'écran.
/// `doc` : texte du message mis en forme (analysé une fois, gardé par la liste).
/// `acts` : réactions, réponse, modification et actions (lots T5/T6).
#[allow(clippy::too_many_arguments)]
pub(super) fn message_ui_acts(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: &Images, m: &Message, doc: &Doc, grouped: bool, ts: i64, acts: &mut Acts) {
    message_inner(ui, t, lang, Some(images), m, doc, grouped, ts, acts, false);
}

/// Message en attente d'envoi (`pending.rs`) : dessiné comme les autres, à
/// l'opacité `opacity`, mais sans rien d'interactif (ni barre d'actions, ni
/// menu, ni réaction, ni carte de profil, ni lien cliquable). `images` absent :
/// mesure seule.
#[allow(clippy::too_many_arguments)]
pub(super) fn pending_message(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, m: &Message, doc: &Doc, grouped: bool, ts: i64, acts: &mut Acts, opacity: f32) {
    ui.scope(|ui| {
        ui.multiply_opacity(opacity);
        message_inner(ui, t, lang, images, m, doc, grouped, ts, acts, true);
    });
}

/// Comme `message_ui_acts`, avec un magasin vide (tests).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn message_ui(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: &Images, m: &Message, doc: &Doc, grouped: bool, ts: i64) {
    let store = crate::state::Store::new();
    let mut st = msg_actions::ActionsUi::default();
    let mut acts = Acts::new(&mut st, &store, m.channel_id, ui.ctx().clone());
    message_ui_acts(ui, t, lang, images, m, doc, grouped, ts, &mut acts);
}

/// Même mise en page que `message_ui`, pour en connaître la hauteur : ni
/// avatar demandé, ni survol, ni menu (à appeler dans un `Ui` invisible).
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_message(ui: &mut egui::Ui, t: &Tokens, lang: Lang, m: &Message, doc: &Doc, grouped: bool, ts: i64, acts: &mut Acts) {
    message_inner(ui, t, lang, None, m, doc, grouped, ts, acts, false);
}

/// Comme `measure_message`, avec un magasin vide (tests).
#[cfg(test)]
pub(super) fn measure_ui(ui: &mut egui::Ui, t: &Tokens, lang: Lang, m: &Message, doc: &Doc, grouped: bool, ts: i64) {
    let store = crate::state::Store::new();
    let mut st = msg_actions::ActionsUi::default();
    let mut acts = Acts::new(&mut st, &store, m.channel_id, ui.ctx().clone());
    measure_message(ui, t, lang, m, doc, grouped, ts, &mut acts);
}

/// Message survolé (son identifiant), pour le nom de son auteur.
fn lit_id() -> Id {
    Id::unique("ferrocord.messages.nom-survole")
}

/// Rectangles cliquables d'un message (liens, spoilers masqués).
type Links = Zones;

/// `images` absent : mesure seule.
#[allow(clippy::too_many_arguments)]
fn message_inner<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, m: &'a Message, doc: &Doc, grouped: bool, ts: i64, acts: &mut Acts, inert: bool) {
    let compact = t.layout.messages == MessageMode::Compact;
    let avatars = t.message_avatars();
    let h24 = t.layout.clock == Clock::H24;
    let live = images.is_some();
    acts.begin();
    let editing = acts.st.editing(m.id);
    // Parures de l'auteur : celles du serveur affiché, ou du serveur du message (`Acts::home`).
    let home = acts.home;
    let worn_of = move |ctx: &egui::Context| if home { super::cosmetics::worn(ctx, m.guild_id, m.author_id) } else { super::cosmetics::author(ctx, m.author_id) };
    // Message survolé à l'image précédente : le nom de son auteur montre les couleurs de son style.
    let was_lit = live && ui.ctx().data(|d| d.get_temp::<u64>(lit_id())) == Some(m.id);
    // Voile de survol : sa place est prise avant le contenu, il est donc peint derrière le texte.
    let veil = images.map(|_| ui.painter().add(egui::Shape::Noop));
    let mut links = Links::new();
    let mut hot = Hot::default();
    // Avatar et nom de l'auteur, rendus cliquables (carte de profil) après le message.
    let (avatar_at, name_at) = (std::cell::Cell::new(None), std::cell::Cell::new(None));
    // En mode compact chaque ligne porte son auteur, et les lignes sont serrées comme dans un groupe.
    let frame = egui::Frame::new().inner_margin(t.message_margin(grouped || compact));
    let resp = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Message supprimé gardé par le journal (lot E1) : atténué.
            super::journal::dim(ui, m);
            if m.system.is_some() {
                super::system_msgs::system_line(ui, t, lang, m, ts, acts);
                return;
            }
            if compact {
                msg_actions::reply_header(ui, t, lang, images, m, doc, acts, false);
                super::components::header(ui, t, lang, m);
                super::system_msgs::command_header(ui, t, lang, m);
                // L'auteur ouvre sa carte (clic) ou son menu (clic droit).
                let author = Some(markdown::Hot::User { id: m.author_id, name: m.author.clone() });
                // En cours de modification, le texte est dans la zone d'édition.
                let empty = Doc::default();
                let shown = if editing { &empty } else { doc };
                let (edited, versions) = (m.edited && !editing, super::journal::has_versions(m));
                // Pièces jointes, réactions, embeds : au retrait des lignes renvoyées.
                let rest = |ui: &mut egui::Ui, links: &mut Links, hot: &mut Hot<'a>, acts: &mut Acts| {
                    super::journal::trace_ui(ui, t, lang, m);
                    super::translate::under_ui(ui, t, lang, m, hot);
                    msg_actions::edit_box(ui, t, lang, m, acts, live);
                    msg_actions::forward_ui(ui, t, lang, images, m, doc, links, hot, acts);
                    extras_ui(ui, t, lang, images, m, doc, links, hot);
                    super::components::body(ui, t, lang, images, m, doc, links, hot, acts);
                    super::polls::extras(ui, t, lang, images, m, acts);
                    reactions::pills(ui, t, m, acts);
                    super::threads::thread_link(ui, t, lang, m, acts, grouped || compact);
                };
                if t.compact_hang().is_some() {
                    // Retrait suspendu comme dans le client : l'heure (boîte fixe, alignée à droite) et le
                    // nom partent du bord, la première ligne du texte les suit, les lignes renvoyées et tout
                    // ce qui suit sont au retrait.
                    let (stamp_size, box_w, gap) = t.compact_stamp(h24);
                    let worn = worn_of(ui.ctx());
                    let hang = markdown::Hang {
                        stamp: time::clock(lang, ts, false, h24),
                        stamp_color: t.message_time_ink(),
                        stamp_size,
                        name: f::compact_author(lang, &m.author),
                        name_font: super::cosmetics::message_name_font(ui.ctx(), t, egui::TextStyle::Body.resolve(ui.style()).size, worn.look.name_style()),
                        name_color: super::cosmetics::author_color(ui.ctx(), t, m.author_id, &worn),
                        name_hot: author,
                        box_w,
                        gap,
                        off: f32::from(t.compact_indent().left),
                    };
                    let look = markdown::Look { embed: None, compact: true, hang: Some(&hang), fit: false };
                    egui::Frame::new().inner_margin(t.compact_indent()).show(ui, |ui| {
                        markdown::doc_ui_look(ui, t, lang, m.id, shown, &[], edited, versions, look, &mut links);
                        rest(ui, &mut links, &mut hot, acts);
                    });
                    return;
                }
                // Heure, auteur et texte dans une seule mise en page : les lignes
                // renvoyées repartent toutes du bord gauche, quelle que soit la
                // largeur de l'heure ou du nom.
                let mut lead = vec![
                    (time::clock(lang, ts, false, h24), t.message_time_ink(), None),
                    (" ".to_string(), t.colors.text, None),
                    (f::compact_author(lang, &m.author), super::cosmetics::author_color(ui.ctx(), t, m.author_id, &worn_of(ui.ctx())), author),
                ];
                if !shown.is_empty() {
                    lead.push((" ".to_string(), t.colors.text, None));
                }
                markdown::doc_ui_versions(ui, t, lang, m.id, shown, &lead, edited, versions, &mut links);
                egui::Frame::new().inner_margin(t.compact_indent()).show(ui, |ui| rest(ui, &mut links, &mut hot, acts));
                return;
            }
            // Réponse d'un message à avatar : la ligne citée passe au-dessus de
            // l'avatar, reliée à lui par un trait coudé (comme dans Discord).
            let spine = avatars && !grouped && m.meta.reply.is_some();
            if spine {
                egui::Frame::new().inner_margin(t.avatar_indent()).show(ui, |ui| msg_actions::reply_header(ui, t, lang, images, m, doc, acts, true));
            }
            let mut body = |ui: &mut egui::Ui, links: &mut Links, hot: &mut Hot<'a>| {
                if !spine {
                    msg_actions::reply_header(ui, t, lang, images, m, doc, acts, false);
                }
                super::components::header(ui, t, lang, m);
                super::system_msgs::command_header(ui, t, lang, m);
                if !grouped {
                    ui.horizontal(|ui| {
                        // Écart de 4 entre le nom et l'heure dans le client.
                        if let Some(gap) = t.header_gap() {
                            ui.spacing_mut().item_spacing.x = gap;
                        }
                        // Couleur ou dégradé du rôle, tag de serveur (lot P).
                        // Police du style de nom, couleur ou dégradé du rôle, tag de serveur (lot P) ;
                        // les couleurs du style ne se montrent que sur le message survolé.
                        let worn = worn_of(ui.ctx());
                        name_at.set(Some(super::cosmetics::author_name(ui, t, images, &m.author, m.author_id, &worn, was_lit)));
                        crate::sonde!(ui, "msg.nom", name_at.get().unwrap_or(egui::Rect::NOTHING));
                        // Compte système de Discord : « ✓ OFFICIEL » après le nom.
                        if super::official::is_peer(ui.ctx(), m.author_id) {
                            super::official::tag(ui, t, lang, t.typography.body);
                        } else if worn.bot || m.meta.app.is_some() {
                            super::cosmetics::app_tag(ui, t, lang);
                        }
                        // Comme dans le client : l'heure seule pour aujourd'hui ; la date complète en infobulle.
                        let stamp_text = RichText::new(time::message(lang, ts, h24)).color(t.message_time_ink());
                        // Heure en graisse 500 dans le client.
                        let stamp_text = if t.stamp_weight() == crate::theme::Weight::Regular { stamp_text.small() } else { stamp_text.size(t.typography.small).family(super::fonts::weighted(t.stamp_weight())) };
                        let stamp = ui.label(stamp_text);
                        crate::sonde!(ui, "msg.heure", stamp.rect);
                        if live {
                            stamp.on_hover_ui(|ui| {
                                ui.label(time::stamp(lang, ts, 0, 'F', h24));
                            });
                        }
                        // Message `@silent` (F9) : cloche barrée après l'heure.
                        if m.meta.flags & crate::state::builtin::SUPPRESS_NOTIFICATIONS != 0 {
                            let side = crate::theme::Tokens::icon_side(t.typography.small);
                            let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
                            crate::theme::icons::paint(crate::theme::icons::Icon::BellOff, ui.painter(), rect, t.colors.faint);
                            if live {
                                resp.on_hover_text(crate::i18n::table::ff::t::SILENT_TIP.get(lang));
                            }
                        }
                    });
                }
                if editing {
                    msg_actions::edit_box(ui, t, lang, m, acts, live);
                } else if !doc.is_empty() || m.edited {
                    markdown::doc_ui_versions(ui, t, lang, m.id, doc, &[], m.edited, super::journal::has_versions(m), links);
                }
                // Versions dépliées et mention « supprimé » du journal (lot E1).
                super::journal::trace_ui(ui, t, lang, m);
                // Traduction demandée d'un clic droit (lot E3).
                super::translate::under_ui(ui, t, lang, m, hot);
                msg_actions::forward_ui(ui, t, lang, images, m, doc, links, hot, acts);
                extras_ui(ui, t, lang, images, m, doc, links, hot);
                super::components::body(ui, t, lang, images, m, doc, links, hot, acts);
                super::polls::extras(ui, t, lang, images, m, acts);
                reactions::pills(ui, t, m, acts);
                super::threads::thread_link(ui, t, lang, m, acts, grouped || compact);
            };
            if !avatars {
                body(ui, &mut links, &mut hot);
                return;
            }
            // Avatar en haut à gauche du premier message d'un groupe, aligné sur le
            // haut du nom ; le texte de tout le groupe est décalé de la même largeur.
            if !grouped {
                let side = t.layout.avatar_size;
                let rect = pixel_square(ui, ui.cursor().min, side);
                if let Some(images) = images {
                    // Avatar du serveur et décoration fixe (lot P).
                    let worn = worn_of(ui.ctx());
                    paint_avatar(ui, images, t, rect, &worn.avatar(m.author_id, &m.author_avatar), &m.author);
                    super::cosmetics::row_decoration(ui, images, rect, &worn);
                    super::profile::message_dot(ui, t, rect, m.author_id);
                    avatar_at.set(Some(rect));
                }
                ui.set_min_height(side);
            }
            egui::Frame::new().inner_margin(t.avatar_indent()).show(ui, |ui| body(ui, &mut links, &mut hot));
        })
        .response;
    // Message en attente : rien de ce qui suit (survol, barre, menu, zones cliquables) ne lui est offert.
    let Some(veil) = veil.filter(|_| !inert) else { return };
    let resp = ui.interact(resp.rect, Id::unique(("msg", m.id)), msg_actions::sense(acts, m));
    // Nom lu par les lecteurs d'écran, sélection au clavier (lot C5).
    let selected = super::msg_select::row(ui, t, lang, m, doc, ts, &resp, !acts.browse);
    // Zones cliquables, barre d'actions et menu contextuel (lots T5/T6).
    // Message supprimé gardé par le journal : plus aucune action chez Discord (lot E1).
    let lit = if super::journal::is_ghost(m) && !acts.browse {
        acts.hits.clear();
        super::journal::ghost_after(t, lang, m, &resp) || selected
    } else {
        acts.grouped = grouped || compact;
        msg_actions::after(ui, t, lang, m, acts, &resp) || selected
    };
    // Repères de la ligne : survolée aussi quand le pointeur est sur le nom de l'auteur ou sur la barre
    // d'actions de ce message (`lit`), pas seulement sur la ligne elle-même.
    crate::sonde!(ui, "msg.ligne", resp.rect, survol = lit);
    if !grouped {
        crate::sonde!(ui, "msg.groupe", resp.rect, survol = lit);
    }
    // Survol commencé ou fini : retenu pour l'image suivante, qui est demandée (une seule ;
    // rien au repos).
    if lit != was_lit && !grouped && name_at.get().is_some() {
        ui.ctx().data_mut(|d| {
            if lit {
                d.insert_temp(lit_id(), m.id);
            } else {
                d.remove::<u64>(lit_id());
            }
        });
        ui.ctx().request_repaint();
    }
    // Le voile arrive et repart en fondu ; seules la ligne survolée et les dernières quittées sont suivies.
    let k = super::motion::trail(ui.ctx(), Id::unique("ferrocord.messages.survol"), m.id, lit);
    // Dans la boîte de réception, toutes les mentions le seraient : pas de fond.
    if !acts.home && crate::state::notify::mentioned(acts.store, m) {
        // Message qui me mentionne, comme dans le client : fond ambre translucide sur tout le
        // bloc (ligne de réponse comprise), allégé au survol (dans le client ; plus marqué ailleurs),
        // et barre pleine à gauche.
        let row = t.markdown.mention_row;
        let (base, extra) = t.mention_row_fills(k);
        let corners = if t.calque() { t.message_veil_radius() } else { egui::CornerRadius::ZERO };
        let [r, g, b, _] = row.to_srgba_unmultiplied();
        let bar = egui::Rect::from_min_max(resp.rect.min, egui::pos2(resp.rect.left() + 2.0, resp.rect.bottom()));
        ui.painter().set(
            veil,
            egui::Shape::Vec(vec![
                egui::epaint::RectShape::filled(resp.rect, corners, base).into(),
                egui::epaint::RectShape::filled(resp.rect, corners, extra).into(),
                egui::epaint::RectShape::filled(bar, 0.0, egui::Color32::from_rgb(r, g, b)).into(),
            ]),
        );
    } else if k > 0.0 {
        // Voile : 2 au-dessus du contenu et à 16 du bord de la colonne dans le client (`message_veil`).
        ui.painter().set(veil, egui::epaint::RectShape::filled(t.message_veil(resp.rect, grouped || compact), t.message_veil_radius(), t.colors.hover.gamma_multiply(k)));
    }
    // Message groupé : son heure dans la marge, à la place de l'avatar, tant qu'il est survolé (V9).
    // Graisse moyenne dans le client (valeur relevée), normale ailleurs.
    if grouped && avatars && !compact && m.system.is_none() && resp.contains_pointer() {
        let margin = t.message_margin(true);
        let g = ui.painter().layout_no_wrap(time::clock(lang, ts, false, h24), { let size = (t.typography.small - 1.0).max(8.0); if t.grouped_stamp_medium() { super::fonts::medium_font(size) } else { egui::FontId::proportional(size) } }, t.message_time_ink());
        let left = resp.rect.left() + f32::from(margin.left);
        let line = ui.text_style_height(&egui::TextStyle::Body);
        // Alignée à droite, à 4 du texte dans le client ; centrée dans le retrait ailleurs.
        let x = t.grouped_stamp_x(left, g.size().x).max(resp.rect.left());
        let y = resp.rect.top() + f32::from(margin.top) + (line - g.size().y) / 2.0;
        ui.painter().galley(egui::pos2(x.round(), y.round()), g, t.message_time_ink());
    }
    // Les liens et spoilers viennent après le message : ce sont eux qui reçoivent le clic.
    // (Le menu contextuel, avec « Copier le texte » et « Copier l'identifiant », est dans `msg_actions::after`.)
    markdown::zones_ui(ui, t, m.id, super::profile::Seen::Message { channel: m.channel_id, guild: m.guild_id }, links);
    hot.interact(ui, t, m.id);
    for (i, rect) in [avatar_at.get(), name_at.get()].into_iter().enumerate() {
        // Message reconstitué sans auteur connu (boîte de réception) : pas de carte de profil.
        if let Some(rect) = rect.filter(|_| m.author_id != 0) {
            super::profile::hotspot(ui, lang, rect, (m.id, i), m.author_id, m.channel_id, m.guild_id, &m.author, m.author_avatar);
        }
    }
}

/// Pièces jointes et embeds (`attachments.rs`, `embeds.rs`).
#[allow(clippy::too_many_arguments)]
fn extras_ui<'a>(ui: &mut egui::Ui, t: &Tokens, lang: Lang, images: Option<&Images>, m: &'a Message, doc: &Doc, links: &mut Links, hot: &mut Hot<'a>) {
    super::attachments::attachments_ui(ui, t, lang, images, m, hot);
    super::embeds::embeds_ui(ui, t, lang, images, m, doc, links, hot);
    super::stickers::stickers_ui(ui, t, lang, m);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::Avatar;

    struct NoNames;
    impl crate::state::markdown::Resolve for NoNames {
        fn user(&self, id: u64) -> String {
            id.to_string()
        }
        fn role(&self, id: u64) -> (String, u32) {
            (id.to_string(), 0)
        }
        fn channel(&self, id: u64) -> String {
            id.to_string()
        }
        fn time(&self, _: i64, _: crate::state::markdown::TimeStyle) -> Option<String> {
            None
        }
    }

    /// Deux passes d'egui sans fenêtre, sur `width` points de large ; renvoie
    /// les formes peintes à la seconde.
    fn pass(width: f32, pointer: Option<egui::Pos2>, mut f: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
                events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, &mut f);
            // Les textures produites sont jetées (aucun moteur de rendu).
            out.textures_delta.clear();
            shapes = std::mem::take(&mut out.shapes);
        }
        shapes
    }

    fn bob(content: &str) -> Message {
        Message {
            id: 5 << 22,
            channel_id: 1,
            guild_id: None,
            author_id: 3,
            author: "Bob".into(),
            author_avatar: Avatar::default_for(3),
            content: content.into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        }
    }

    /// Rangées de texte peintes : (rectangle, texte).
    fn text_rows(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, String)> {
        let mut out = Vec::new();
        for s in shapes {
            if let egui::Shape::Text(x) = &s.shape {
                for r in &x.galley.rows {
                    let left = r.glyphs.first().map_or(r.pos.x, |g| g.pos.x);
                    out.push((egui::Rect::from_min_size(x.pos + egui::vec2(left, r.pos.y), egui::vec2(r.size.x - (left - r.pos.x), r.size.y)), r.glyphs.iter().map(|g| g.chr).collect::<String>()));
                }
            }
        }
        out
    }

    fn themed_pass(t: &Tokens, width: f32, pointer: Option<egui::Pos2>, mut f: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        let ctx = egui::Context::default();
        t.apply(&ctx);
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
                events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, &mut f);
            out.textures_delta.clear();
            shapes = std::mem::take(&mut out.shapes);
        }
        shapes
    }

    /// Mode compact : la première ligne part du bord (heure, nom, texte), les lignes renvoyées sont à 80
    /// du bord ; l'heure est alignée à droite dans une boîte de largeur fixe ; l'émoji seul n'est pas en grand.
    #[test]
    fn compact_mode_hangs_wrapped_lines_at_80() {
        let mut t = Tokens::default();
        t.layout.messages = MessageMode::Compact;
        let images = Images::disabled(egui::Context::default());
        let words = "mot ".repeat(40);
        let m = bob(&words);
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let shapes = themed_pass(&t, 420.0, None, |ui| message_ui(ui, &t, Lang::Fr, &images, &m, &doc, false, 3600 * 5));
        let rows = text_rows(&shapes);
        let body: Vec<_> = rows.iter().filter(|(_, s)| s.contains("mot")).collect();
        assert!(body.len() >= 3, "{rows:?}");
        // Lignes renvoyées : toutes à 80 du bord (la marge de 16 plus le retrait de 64).
        assert!(body.iter().skip(1).all(|(r, _)| (r.left() - 80.0).abs() < 0.6), "{body:?}");
        // Première ligne : après l'heure et le nom, donc plus loin que le retrait.
        assert!(body[0].0.left() > 80.0, "{body:?}");
        // Heure et nom partent du bord (marge de 16), dans la marge à gauche du texte.
        let stamp = rows.iter().find(|(_, s)| s.contains(':') && s.len() <= 5).map(|(r, _)| *r);
        let name = rows.iter().find(|(_, s)| s.contains("Bob")).map(|(r, _)| *r);
        let (stamp, name) = (stamp.unwrap_or_else(|| panic!("heure {rows:?}")), name.unwrap_or_else(|| panic!("nom {rows:?}")));
        assert!(stamp.left() < 80.0 && name.left() < 80.0 && stamp.right() <= name.left(), "{stamp:?} {name:?}");
        // La boîte de l'heure a une largeur fixe : deux heures de largeurs différentes finissent au même endroit.
        let (a, b) = (3600 * 5, 3600 * 5 + 11 * 60);
        let right_of = |ts: i64| {
            let shapes = themed_pass(&t, 420.0, None, |ui| message_ui(ui, &t, Lang::Fr, &images, &m, &doc, false, ts));
            text_rows(&shapes).into_iter().find(|(_, s)| s.contains(':') && s.len() <= 5).map(|(r, _)| r.right())
        };
        assert_eq!(right_of(a).map(f32::round), right_of(b).map(f32::round));
        // Un préréglage non calqué : lignes renvoyées au bord (ancien rendu).
        let old = crate::theme::Preset::Rouille.tokens();
        let mut old = old;
        old.layout.messages = MessageMode::Compact;
        let shapes = themed_pass(&old, 420.0, None, |ui| message_ui(ui, &old, Lang::Fr, &images, &m, &doc, false, 3600 * 5));
        let body: Vec<_> = text_rows(&shapes).into_iter().filter(|(_, s)| s.contains("mot")).collect();
        assert!(body.len() >= 3 && body.iter().skip(1).all(|(r, _)| (r.left() - f32::from(old.message_margin(true).left)).abs() < 0.6), "{body:?}");
    }

    /// En-tête : 4 entre le nom et l'heure (8 ailleurs) ; heure de survol d'un message groupé alignée à droite.
    #[test]
    fn header_gap_and_grouped_stamp_follow_the_client() {
        let images = Images::disabled(egui::Context::default());
        let m = bob("bonjour");
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let gap = |t: &Tokens| {
            let shapes = themed_pass(t, 600.0, None, |ui| message_ui(ui, t, Lang::Fr, &images, &m, &doc, false, 3600 * 5));
            let rows = text_rows(&shapes);
            let name = rows.iter().find(|(_, s)| s.starts_with("Bob")).map(|(r, _)| r.right());
            let stamp = rows.iter().find(|(_, s)| s.contains(':')).map(|(r, _)| r.left());
            stamp.zip(name).map(|(s, n)| s - n)
        };
        assert_eq!(gap(&Tokens::default()).map(|g| g.round()), Some(4.0));
        let old = crate::theme::Preset::Rouille.tokens();
        assert_eq!(gap(&old).map(|g| g.round()), Some(old.spacing.item_x.max(8.0)));
        // Suite d'un groupe survolée : l'heure finit à 4 avant le texte.
        let t = Tokens::default();
        let shapes = themed_pass(&t, 600.0, Some(egui::pos2(100.0, 12.0)), |ui| message_ui(ui, &t, Lang::Fr, &images, &m, &doc, true, 3600 * 5));
        let rows = text_rows(&shapes);
        let stamp = rows.iter().find(|(_, s)| s.contains(':') && s.len() <= 5).map(|(r, _)| r.right());
        let text = rows.iter().find(|(_, s)| s == "bonjour").map(|(r, _)| r.left());
        let (stamp, text) = (stamp.unwrap_or_else(|| panic!("{rows:?}")), text.unwrap_or_else(|| panic!("{rows:?}")));
        assert!((text - stamp - 4.0).abs() < 0.6, "{} {}", stamp, text);
        // Voile de survol : coins de droite arrondis de 4.
        let veil = shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.fill == t.colors.hover => Some(r.corner_radius),
            _ => None,
        });
        assert_eq!(veil, Some(egui::CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 }));
    }

    /// Voile de survol peint derrière le texte du message.
    #[test]
    fn hover_veil_is_behind_text() {
        let t = Tokens::default();
        let m = Message {
            id: 5 << 22,
            channel_id: 1,
            guild_id: None,
            author_id: 3,
            author: "Bob".into(),
            author_avatar: Avatar::default_for(3),
            content: "bonjour".into(),
            attachments: Vec::new(),
            embeds: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            edited: false,
            system: None,
            meta: Default::default(),
        };
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let images = Images::disabled(egui::Context::default());
        let shapes = pass(600.0, Some(egui::pos2(100.0, 20.0)), |ui| message_ui(ui, &t, Lang::Fr, &images, &m, &doc, false, 0));
        let veil = shapes.iter().position(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == t.colors.hover));
        let text = shapes.iter().position(|s| matches!(&s.shape, egui::Shape::Text(_)));
        assert!(veil.is_some() && text.is_some(), "{veil:?} {text:?}");
        assert!(veil < text, "voile {veil:?} après le texte {text:?}");
    }

    /// Sections de texte peintes : (texte, format).
    fn text_sections(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::TextFormat)> {
        shapes
            .iter()
            .filter_map(|s| if let egui::Shape::Text(x) = &s.shape { Some(x) } else { None })
            .flat_map(|x| x.galley.job.sections.iter().map(|s| (x.galley.job.text[s.byte_range.start.0..s.byte_range.end.0].to_string(), s.format.clone())))
            .collect()
    }

    /// Message système : le nom de l'auteur est une section à part (couleur et graisse de l'auteur,
    /// le reste de la phrase en `muted`), et l'heure est celle de l'en-tête d'un message ordinaire.
    #[test]
    fn system_line_names_the_author_and_uses_the_message_time() {
        let images = Images::disabled(egui::Context::default());
        let mut m = bob("Bienvenue Bob, content de te voir.");
        m.system = Some(crate::state::SystemKind::Joined);
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let ts = 3600 * 5;
        for preset in [crate::theme::Preset::Sombre, crate::theme::Preset::Onyx, crate::theme::Preset::Clair] {
            let t = preset.tokens();
            let h24 = t.layout.clock == crate::theme::Clock::H24;
            let shapes = themed_pass(&t, 600.0, None, |ui| message_ui(ui, &t, Lang::Fr, &images, &m, &doc, false, ts));
            let sections = text_sections(&shapes);
            let name = sections.iter().find(|(s, _)| s == "Bob").map(|(_, f)| f.clone()).unwrap_or_else(|| panic!("section du nom {sections:?}"));
            assert_eq!(name.color, t.colors.text_strong, "{}", preset.key());
            assert_eq!(name.font_id.family, crate::ui::fonts::weighted(t.author_weight()), "{}", preset.key());
            let before = sections.iter().find(|(s, _)| s.starts_with("Bienvenue")).map(|(_, f)| f.color);
            assert_eq!(before, Some(t.colors.muted), "{}", preset.key());
            let stamp = crate::i18n::time::message(Lang::Fr, ts, h24);
            assert!(sections.iter().any(|(s, _)| *s == stamp), "{} : {stamp} dans {sections:?}", preset.key());
        }
    }

    /// Zone cliquable du nom dans un message système (`Hit::Author`) : elle recouvre le nom peint, ni
    /// plus à gauche (début de la phrase), ni plus à droite (suite de la phrase), dans les calqués.
    #[test]
    fn system_line_author_hit_covers_the_name() {
        let images = Images::disabled(egui::Context::default());
        let mut m = bob("Bienvenue Bob, content de te voir.");
        m.system = Some(crate::state::SystemKind::Joined);
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let store = crate::state::Store::new();
        for preset in [crate::theme::Preset::Sombre, crate::theme::Preset::Onyx, crate::theme::Preset::Clair] {
            let t = preset.tokens();
            let ctx = egui::Context::default();
            t.apply(&ctx);
            let mut hits = Vec::new();
            let mut shapes = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 800.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let mut st = msg_actions::ActionsUi::default();
                    let mut acts = Acts::new(&mut st, &store, m.channel_id, ui.ctx().clone());
                    message_ui_acts(ui, &t, Lang::Fr, &images, &m, &doc, false, 0, &mut acts);
                });
                out.textures_delta.clear();
                shapes = std::mem::take(&mut out.shapes);
            }
            // Les zones, à la mesure (le dessin les consomme) : même place que le dessin, au même départ.
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 800.0))), ..Default::default() };
                let _ = ctx.run_ui(input, |ui| {
                    let mut st = msg_actions::ActionsUi::default();
                    let mut acts = Acts::new(&mut st, &store, m.channel_id, ui.ctx().clone());
                    measure_message(ui, &t, Lang::Fr, &m, &doc, false, 0, &mut acts);
                    hits = acts.hits.iter().filter(|(_, h)| matches!(h, msg_actions::Hit::Author)).map(|(r, _)| *r).collect();
                });
            }
            assert_eq!(hits.len(), 1, "{} : une zone pour le nom", preset.key());
            let zone = hits[0];
            // Où le nom est peint : ses glyphes, dans la section « Bob ».
            let painted = shapes.iter().find_map(|s| {
                let egui::Shape::Text(x) = &s.shape else { return None };
                let sec = x.galley.job.sections.iter().find(|s| x.galley.job.text[s.byte_range.start.0..s.byte_range.end.0] == *"Bob")?;
                let first = x.galley.job.text[..sec.byte_range.start.0].chars().count();
                let glyphs: Vec<_> = x.galley.rows.iter().flat_map(|r| r.glyphs.iter()).skip(first).take(3).collect();
                let (a, b) = (glyphs.first()?, glyphs.last()?);
                Some((x.pos.x + a.pos.x, x.pos.x + b.pos.x + b.advance_width))
            });
            let (left, right) = painted.unwrap_or_else(|| panic!("{} : nom peint", preset.key()));
            assert!(zone.left() <= left + 1.0 && zone.right() >= right - 1.0, "{} : {zone:?} ne couvre pas {left}..{right}", preset.key());
            assert!(zone.width() <= (right - left) + 12.0, "{} : zone trop large {zone:?} pour {left}..{right}", preset.key());
        }
    }

    /// Fil né d'un message, dans un préréglage calqué : carte sur la surface des embeds, de rayon 4, à
    /// 480 au plus ; ailleurs, l'ancienne carte (fond bg1, rayon des embeds).
    #[test]
    fn thread_summary_is_the_client_card() {
        let images = Images::disabled(egui::Context::default());
        let mut m = bob("un sujet");
        m.meta.thread = Some(Box::new(crate::state::threads::ThreadStub { id: 77, name: "discussion".into(), messages: 3, archived: false }));
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let card = |t: &Tokens, fill: egui::Color32| {
            let shapes = themed_pass(t, 900.0, None, |ui| message_ui(ui, t, Lang::Fr, &images, &m, &doc, false, 0));
            shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == fill => Some((r.rect, r.corner_radius)),
                _ => None,
            })
        };
        let t = Tokens::default();
        let (rect, radius) = card(&t, t.embed_fill()).unwrap_or_else(|| panic!("carte du fil"));
        assert_eq!(radius, egui::CornerRadius::same(4));
        assert!(rect.width() <= 480.5, "{rect:?}");
        let old = crate::theme::Preset::Rouille.tokens();
        let (_, radius) = card(&old, old.colors.bg1).unwrap_or_else(|| panic!("ancienne carte"));
        assert_eq!(radius, old.r_embed());
    }

    /// Mesure == dessin pour un message transféré (salon et serveur connus, donc avec pied) et pour
    /// un message portant un fil (carte et sa ligne d'heure), dans un préréglage calqué (Sombre).
    #[test]
    fn measure_matches_drawing_for_forward_footer_and_thread_card() {
        use crate::state::model::{Channel, ChannelKind, Guild};
        let mut store = crate::state::Store::new();
        let channel = Channel { id: 20, name: "général".into(), kind: ChannelKind::Text, position: 0, parent: None, overwrites: None, slowmode: 0 };
        store.guilds.push(Guild::new(9, "Atelier".into(), vec![channel]));
        store.refresh_permissions();
        let mut th = crate::state::threads::tests::thread(77, 20);
        th.last_message_id = Some(8 << 22);
        th.message_count = 3;
        store.threads.upsert(th, None, None);
        let images = Images::disabled(egui::Context::default());
        let t = crate::theme::Preset::Sombre.tokens();
        assert!(t.calque());
        let height = |m: &Message, measure: bool| {
            let doc = crate::state::markdown::parse(&m.content, &NoNames);
            let ctx = egui::Context::default();
            t.apply(&ctx);
            let mut h = 0.0;
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 2000.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let mut st = msg_actions::ActionsUi::default();
                    let mut acts = Acts::new(&mut st, &store, m.channel_id, ui.ctx().clone());
                    h = ui
                        .scope(|ui| {
                            if measure {
                                measure_message(ui, &t, Lang::Fr, m, &doc, false, 0, &mut acts)
                            } else {
                                message_ui_acts(ui, &t, Lang::Fr, &images, m, &doc, false, 0, &mut acts)
                            }
                        })
                        .response
                        .rect
                        .height();
                });
                out.textures_delta.clear();
            }
            h
        };
        let mut forwarded = bob("");
        forwarded.channel_id = 20;
        forwarded.meta.forward = Some(Box::new(crate::state::social::Forward { content: "Texte transféré".into(), channel_id: Some(20), guild_id: Some(9), message_id: Some(6 << 22), ..Default::default() }));
        let mut threaded = bob("un sujet");
        threaded.channel_id = 20;
        threaded.meta.thread = Some(Box::new(crate::state::threads::ThreadStub { id: 77, name: "discussion".into(), messages: 3, archived: false }));
        let mut bare_forward = forwarded.clone();
        if let Some(f) = bare_forward.meta.forward.as_mut() {
            f.channel_id = None;
            f.guild_id = None;
            f.message_id = None;
        }
        let mut bare_thread = threaded.clone();
        bare_thread.meta.thread = None;
        for (name, m) in [("transfert avec pied", &forwarded), ("fil avec heure", &threaded)] {
            assert_eq!(height(m, false), height(m, true), "{name} : mesure == dessin");
        }
        // Le pied et la carte prennent bien une place : sans eux, le message est plus court.
        assert!(height(&forwarded, true) > height(&bare_forward, true), "pied du transfert");
        assert!(height(&threaded, true) > height(&bare_thread, true), "carte du fil");
    }

    /// Message de concours : embed puis rangée avec un bouton Primary « Participer » avec emoji. Un clic sur
    /// le bouton doit produire `AppAction::Press` (et non le clic de la ligne du message).
    #[test]
    fn app_button_click_sends_press() {
        use crate::state::interactions::{AppMeta, Button, ButtonStyle, Component};
        use crate::state::model::Embed;
        use crate::state::social::Emoji;
        use super::super::components::AppAction;
        use super::super::msg_actions::{Action, ActionsUi};
        let images = Images::disabled(egui::Context::default());
        let mut m = bob("");
        m.channel_id = 20;
        m.author = "GiveawayBot".into();
        m.embeds = vec![Embed { title: Some("VPN 1 - 3 mois | Concours de Noël 2/?".into()), color: Some(0x5865F2), description: Some("Cliquez pour participer".into()), ..Default::default() }];
        m.meta.app = Some(Box::new(AppMeta {
            flags: 0,
            components: vec![Component::Row(vec![Component::Button(Button {
                style: ButtonStyle::Primary,
                label: "Participer".into(),
                emoji: Some(Emoji::Unicode("\u{1f389}".into())),
                custom_id: Some("enter-giveaway".into()),
                url: None,
                disabled: false,
            })])],
            interaction: None,
            application_id: None,
        }));
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let store = crate::state::Store::new();
        let t = Tokens::default();
        let ctx = egui::Context::default();
        t.apply(&ctx);
        let mut st = ActionsUi::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 800.0));
        let frame = |events: Vec<egui::Event>, st: &mut ActionsUi| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut acts = Acts::new(st, &store, m.channel_id, ui.ctx().clone());
                message_ui_acts(ui, &t, Lang::Fr, &images, &m, &doc, false, 0, &mut acts);
            });
            out.textures_delta.clear();
            std::mem::take(&mut out.shapes)
        };
        frame(Vec::new(), &mut st);
        let shapes = frame(Vec::new(), &mut st);
        let rows = text_rows(&shapes);
        let label = rows.iter().find(|(_, s)| s.contains("Participer")).map(|(r, _)| *r).unwrap_or_else(|| panic!("bouton {rows:?}"));
        let p = label.center();
        eprintln!("bouton : {label:?}");
        let _ = st.take_out();
        frame(vec![egui::Event::PointerMoved(p)], &mut st);
        frame(vec![egui::Event::PointerMoved(p)], &mut st);
        frame(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], &mut st);
        frame(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }], &mut st);
        let out = st.take_out();
        eprintln!("gestes : {out:?}");
        assert!(out.iter().any(|a| matches!(a, Action::App(AppAction::Press { custom_id, component_type: 2, .. }) if custom_id == "enter-giveaway")), "aucun Press : {out:?}");
    }

    /// Menu de sélection d'un bot : un clic l'ouvre, un clic sur une option envoie `AppAction::Press` avec la valeur.
    #[test]
    fn app_select_click_opens_and_sends_press() {
        use crate::state::interactions::{AppMeta, Component, Select, SelectKind, SelectOption};
        use super::super::components::AppAction;
        use super::super::msg_actions::{Action, ActionsUi};
        let images = Images::disabled(egui::Context::default());
        let mut m = bob("");
        m.channel_id = 20;
        m.author = "RoleBot".into();
        let opt = |label: &str, value: &str| SelectOption { label: label.into(), value: value.into(), description: None, emoji: None, default: false };
        m.meta.app = Some(Box::new(AppMeta {
            flags: 0,
            components: vec![Component::Row(vec![Component::Select(Select {
                kind: SelectKind::String,
                custom_id: "pick-colour".into(),
                placeholder: Some("Choisir une couleur".into()),
                min_values: 1,
                max_values: 1,
                options: vec![opt("Rouge", "red"), opt("Bleu", "blue")],
                disabled: false,
                required: false,
                channel_types: Vec::new(),
            })])],
            interaction: None,
            application_id: None,
        }));
        let doc = crate::state::markdown::parse(&m.content, &NoNames);
        let store = crate::state::Store::new();
        let t = Tokens::default();
        let ctx = egui::Context::default();
        t.apply(&ctx);
        let mut st = ActionsUi::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 800.0));
        let frame = |events: Vec<egui::Event>, st: &mut ActionsUi| {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let mut acts = Acts::new(st, &store, m.channel_id, ui.ctx().clone());
                message_ui_acts(ui, &t, Lang::Fr, &images, &m, &doc, false, 0, &mut acts);
            });
            out.textures_delta.clear();
            std::mem::take(&mut out.shapes)
        };
        let click = |p: egui::Pos2, st: &mut ActionsUi| {
            frame(vec![egui::Event::PointerMoved(p)], st);
            frame(vec![egui::Event::PointerMoved(p)], st);
            frame(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], st);
            frame(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }], st);
            frame(Vec::new(), st);
            frame(Vec::new(), st)
        };
        frame(Vec::new(), &mut st);
        let shapes = frame(Vec::new(), &mut st);
        let rows = text_rows(&shapes);
        let label = rows.iter().find(|(_, s)| s.contains("Choisir une couleur")).map(|(r, _)| *r).unwrap_or_else(|| panic!("menu {rows:?}"));
        let _ = st.take_out();
        // Premier clic : la liste s'ouvre.
        let shapes = click(label.center(), &mut st);
        let rows = text_rows(&shapes);
        let option = rows.iter().find(|(_, s)| s.contains("Bleu")).map(|(r, _)| *r).unwrap_or_else(|| panic!("menu fermé : {rows:?}"));
        assert!(st.take_out().iter().all(|a| !matches!(a, Action::App(AppAction::Press { .. }))), "rien n'est envoyé à l'ouverture");
        // Second clic, sur une option : l'action part.
        click(option.center(), &mut st);
        let out = st.take_out();
        assert!(out.iter().any(|a| matches!(a, Action::App(AppAction::Press { custom_id, component_type: 3, values: Some(v), .. }) if custom_id == "pick-colour" && v == &["blue".to_string()])), "aucun Press : {out:?}");
    }
}
