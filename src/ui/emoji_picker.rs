//! Sélecteur d'expressions (lots T4 et G) : onglets GIF, Autocollants,
//! Emojis et Sons ; recherche ; rail de catégories à gauche (favoris,
//! fréquents, serveurs, catégories de Discord) ; grille d'emojis à sections
//! repliables et en-tête collant ; bandeau de l'emoji survolé ; teinte de
//! peau ; super réaction. Ouvert depuis la saisie (boutons à droite du
//! champ, Ctrl+E, Ctrl+G, Ctrl+S) et depuis « Ajouter une réaction ».
//!
//! La grille est virtualisée : la place de chaque section est calculée,
//! seules les rangées visibles sont mises en page, et seules les images
//! visibles sont demandées. Les sections sont gardées d'une image à l'autre
//! (`Cache`) : elles ne sont refaites que si le salon, la requête, la langue,
//! les emojis du compte, les favoris ou les récents changent.
//!
//! Le sélecteur ne touche pas au magasin : ce qu'il demande (favori,
//! recherche de GIF…) est rangé dans [`EmojiUi::take_acts`], appliqué par
//! `App` après l'affichage.

use super::emoji::{self, Img};
use super::gif_picker;
use crate::i18n::{table::emoji::t as et, table::gifs::t as gt, Lang, Text};
use crate::images::Images;
use crate::state::admin::expressions::Sound;
use crate::state::calls::Loadable;
use crate::state::emoji::{self as table, Category, GuildSticker, StickerFormat, StickerItem, Unicode, CATEGORIES, TONES};
use crate::state::frecency::Frecency;
use crate::state::gifs::{emoji_key, Gifs};
use crate::state::model::{self, ImageRef};
use crate::state::social::Emoji;
use crate::state::Store;
use crate::theme::icons::{self, Icon};
use crate::theme::{Preset, Tokens};
use eframe::egui::{self, Color32, CornerRadius, Margin, Rect, Sense};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Emojis récents gardés en mémoire, au plus (les plus anciens partent).
pub(super) const MAX_RECENTS: usize = 32;
/// Résultats d'une recherche, au plus.
const MAX_RESULTS: usize = 400;
/// Emojis par rangée (comme Discord).
const COLS: usize = 9;
/// Rangées visibles de la grille quand la fenêtre est assez haute.
const GRID_ROWS: f32 = 7.0;
/// Rangées visibles au moins (fenêtre basse).
const MIN_ROWS: f32 = 3.0;
/// Emojis de la section « Fréquents », au plus (trois rangées).
const FREQUENT_SHOWN: usize = 3 * COLS;
/// Les autocollants du sélecteur sont montrés à cette fraction de leur taille dans les messages.
const STICKER_CELL: f32 = 0.5;
/// Proposés tant qu'aucun emoji n'a été choisi et que le compte n'a pas de fréquents.
const DEFAULTS: &[&str] = &["thumbsup", "heart", "joy", "fire", "tada", "eyes", "open_mouth", "cry", "pray", "white_check_mark", "thinking", "100"];

// Mesures du client (valeurs relevées sur le client), pour les préréglages calqués.
/// Largeur du cadre, contour compris.
const CALQUE_WIDTH: f32 = 498.0;
/// Retrait des onglets et de la rangée de recherche.
const CALQUE_PAD: f32 = 16.0;
/// Écart sous chaque section de la grille.
const CALQUE_SECTION_GAP: f32 = 12.0;
/// Décalage des cellules de la grille.
const CALQUE_GRID_INSET: f32 = 8.0;
/// Hauteur d'un onglet.
const CALQUE_TAB: f32 = 30.0;
/// Hauteur du champ de recherche, et côté du bouton de teinte.
const CALQUE_FIELD: f32 = 40.0;
const CALQUE_TONE: f32 = 38.0;
/// Corps du libellé d'un onglet et d'un en-tête de section.
const CALQUE_FONT: f32 = 14.0;
/// Rail : case de la catégorie ou du serveur (carrée), décalée du bord de la colonne.
const CALQUE_RAIL_CELL: f32 = 32.0;
const CALQUE_RAIL_INSET: f32 = 8.0;
/// Rail : pas des catégories et pas des serveurs.
const CALQUE_RAIL_PITCH: f32 = 34.0;
const CALQUE_RAIL_PITCH_GUILD: f32 = 40.0;
/// Rail : pastille de la section choisie (largeur, hauteur).
const CALQUE_RAIL_BAR: (f32, f32) = (4.0, 24.0);

/// Côté d'une cellule de la grille : 48 pour un emoji de 40 (`markdown.picker_emoji` de 32).
pub(super) fn cell(t: &Tokens) -> f32 {
    (t.markdown.picker_emoji * 1.5).round()
}

/// Côté de l'emoji dans sa cellule.
fn emoji_side(t: &Tokens) -> f32 {
    (t.markdown.picker_emoji * 1.25).round()
}

/// Hauteur d'un en-tête de section.
fn head_height(t: &Tokens) -> f32 {
    (cell(t) * 2.0 / 3.0).round()
}

/// Largeur du contenu du sélecteur : dans les préréglages calqués, 498 contour compris ; ailleurs,
/// rail, neuf cellules, barre de défilement.
pub(super) fn width(ctx: &egui::Context, t: &Tokens) -> f32 {
    let full = if t.calque() { CALQUE_WIDTH - 2.0 * t.shapes.border.max(0.0) } else { cell(t) * (COLS as f32 + 1.0) + t.spacing.item_x };
    let room = ctx.content_rect().width() - 2.0 * t.spacing.card_pad;
    if super::mobile::is_active(ctx) { full.min(super::mobile::card_width(ctx, t, 1.0)) } else { full.min(room.max(cell(t) * 4.0)) }
}

/// Hauteur des marges verticales du cadre du sélecteur, contour compris.
pub(super) fn frame_height(t: &Tokens) -> f32 {
    let m = t.picker_frame().inner_margin;
    f32::from(m.top) + f32::from(m.bottom) + 2.0 * t.shapes.border.max(1.0)
}

/// Hauteur de la grille : sept rangées, moins si la fenêtre est basse.
pub(super) fn grid_height(ctx: &egui::Context, t: &Tokens) -> f32 {
    let c = cell(t);
    // Onglets, recherche, bandeau, zone de saisie et marges autour de la grille.
    let chrome = c * 4.5 + 4.0 * t.spacing.card_pad;
    (ctx.content_rect().height() - chrome).clamp(c * MIN_ROWS, c * GRID_ROWS)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    Gifs,
    Stickers,
    #[default]
    Emojis,
    /// En vocal (lot V) : les sons du serveur et ceux par défaut.
    Sounds,
}

/// Section de la grille (clé du repli et de l'entrée du rail).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SecKey {
    Favorites,
    Frequent,
    Guild(u64),
    Cat(Category),
    Results,
}

/// Demande à appliquer au magasin après l'affichage.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Act {
    /// L'onglet vient de s'afficher : ses données sont à charger.
    Opened(Tab),
    /// Emoji à ajouter aux favoris du compte, ou à en retirer.
    FavEmoji(String),
    Gif(gif_picker::Act),
}

/// Emoji survolé, montré dans le bandeau.
#[derive(Clone, Debug, PartialEq)]
struct Hover {
    img: Img,
    name: String,
    origin: String,
    /// `origin` est le nom d'un serveur (montré en demi-gras).
    server: bool,
}

/// Sections et emojis gardés d'une image à l'autre.
#[derive(Default)]
struct Cache {
    /// Salon et empreinte des emojis du compte auxquels `world` répond.
    world_key: Option<(u64, u64)>,
    world: World,
    key: Option<Key>,
    sections: Vec<Section>,
}

/// Tout ce dont dépendent les sections : elles ne sont refaites que si l'un d'eux change.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    world: (u64, u64),
    query: String,
    lang: Lang,
    calque: bool,
    recents: u64,
    frecency: u64,
}

/// État du sélecteur, partagé par la saisie et les réactions (appartient à `App`).
#[derive(Default)]
pub(super) struct EmojiUi {
    recents: VecDeque<Emoji>,
    /// Change quand `recents` change (clé du cache des sections).
    recents_rev: u64,
    /// Teinte de peau choisie (0 : aucune).
    pub tone: u8,
    /// Sélecteur de la saisie ouvert.
    pub composer_open: bool,
    /// Recherche du sélecteur de la saisie.
    pub query: String,
    pub tab: Tab,
    /// Section à faire défiler jusqu'en haut (clic dans le rail).
    jump: Option<usize>,
    collapsed: HashSet<SecKey>,
    /// Section en haut de la grille (entrée active du rail).
    current: usize,
    hover: Option<Hover>,
    /// L'emoji choisi part en super réaction.
    pub super_mode: bool,
    acts: Vec<Act>,
    /// Onglet dont les données ont été demandées (aucun : sélecteur fermé).
    announced: Option<Tab>,
    /// Hauteur libre pour tout le sélecteur à cette image (au-dessus de la
    /// saisie) : la grille s'y tient, pour ne pas recouvrir ce d'où il part.
    pub room: Option<f32>,
    /// Hauteur de tout ce qui entoure la grille, mesurée à l'image d'avant.
    chrome: f32,
    cache: Cache,
    /// Nombre de fois où les sections ont été refaites (essais).
    #[cfg(test)]
    builds: u32,
}

impl EmojiUi {
    /// Changement de compte : récents et emojis des serveurs oubliés.
    pub(super) fn clear(&mut self) {
        *self = EmojiUi::default();
    }

    /// `e` vient d'être choisi : en tête des récents.
    pub(super) fn used(&mut self, e: &Emoji) {
        self.recents.retain(|x| !x.same(e));
        self.recents.push_front(e.clone());
        self.recents.truncate(MAX_RECENTS);
        self.recents_rev = self.recents_rev.wrapping_add(1);
    }

    /// Les derniers emojis choisis, du plus récent au plus ancien (réactions
    /// rapides de la barre de survol, lot M).
    pub(super) fn recent(&self) -> impl Iterator<Item = &Emoji> {
        self.recents.iter()
    }

    /// Le sélecteur n'est plus affiché : à sa réouverture, l'onglet se réannonce.
    pub(super) fn closed(&mut self) {
        self.announced = None;
        self.hover = None;
        // Les sections ne se gardent pas fermées : les emojis du compte ont pu changer entre-temps.
        self.cache = Cache::default();
    }

    pub(super) fn take_acts(&mut self) -> Vec<Act> {
        std::mem::take(&mut self.acts)
    }

    /// Passe à l'onglet `tab`, recherche vidée.
    pub(super) fn show_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.query.clear();
            self.jump = None;
        }
    }
}

/// Ce que l'utilisateur a choisi.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pick {
    Emoji(Emoji),
    Sticker(StickerItem),
    /// GIF à envoyer : son identifiant (vide pour un favori) et son adresse.
    Gif { id: String, url: String },
    /// Son à jouer dans le salon vocal : son identifiant, et son serveur (`None` : son par défaut).
    Sound { id: u64, guild: Option<u64> },
}

/// Choix, s'il faut garder le sélecteur ouvert (Maj+clic), et s'il part en super réaction.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Choice {
    pub pick: Pick,
    pub keep_open: bool,
    pub burst: bool,
}

/// Serveur d'une section : de quoi la titrer et l'illustrer.
#[derive(Debug)]
struct GuildHead {
    id: u64,
    name: String,
    icon: Option<ImageRef>,
}

/// Emojis personnalisés d'un serveur, tels que le sélecteur les propose.
type Listed = Vec<(Arc<GuildHead>, Vec<Arc<model::Emoji>>)>;

/// Emojis des serveurs, copiés une fois pour être gardés d'une image à l'autre.
#[derive(Clone, Default)]
struct World {
    servers: Listed,
    /// Emojis des autres serveurs, réservés à Nitro (F26) : montrés grisés.
    locked: Listed,
    /// Emojis utilisables ici, par identifiant (favoris et fréquents).
    custom: HashMap<u64, (Arc<GuildHead>, Arc<model::Emoji>)>,
}

impl World {
    fn of(store: &Store, channel: u64) -> World {
        World::from_refs(&store.picker_emojis(channel), &store.locked_emojis(channel))
    }

    fn from_refs(servers: &[(&model::Guild, Vec<&model::Emoji>)], locked: &[(&model::Guild, Vec<&model::Emoji>)]) -> World {
        let copy = |lists: &[(&model::Guild, Vec<&model::Emoji>)]| -> Listed {
            lists
                .iter()
                .map(|(g, l)| (Arc::new(GuildHead { id: g.id, name: g.name.clone(), icon: g.icon }), l.iter().map(|e| Arc::new((*e).clone())).collect()))
                .collect()
        };
        let servers = copy(servers);
        let custom = servers.iter().flat_map(|(g, l)| l.iter().map(move |e| (e.id, (g.clone(), e.clone())))).collect();
        World { servers, locked: copy(locked), custom }
    }
}

/// Sons du salon vocal où je suis (onglet « Sons »).
pub(super) struct SoundsView<'a> {
    pub guild: Option<u64>,
    /// Sons du serveur : `None` tant qu'ils ne sont pas là.
    pub guild_list: Option<&'a [Sound]>,
    pub guild_loading: bool,
    pub defaults: &'a Loadable<Vec<Sound>>,
    /// Je peux jouer un son (ni muet, ni sourd, ni réduit au silence).
    pub can: bool,
}

/// Ce que le sélecteur propose dans un salon.
pub(super) struct Sources<'a> {
    store: Option<&'a Store>,
    channel: u64,
    /// Empreinte des emojis du compte pour ce salon ([`Store::picker_stamp`]).
    stamp: u64,
    /// Emojis donnés d'avance (essais, aperçu) quand il n'y a pas de magasin.
    fixed: World,
    /// Autocollants envoyables, par serveur (celui du salon d'abord).
    pub stickers: Vec<(&'a model::Guild, Vec<&'a GuildSticker>)>,
    /// Autocollants des autres serveurs, grisés : Nitro ou permission manquants.
    pub locked_stickers: Vec<(&'a model::Guild, Vec<&'a GuildSticker>)>,
    /// Onglet « Autocollants » : toujours dans la saisie, jamais pour une réaction.
    pub sticker_tab: bool,
    /// Les verrouillés le sont par la permission (Nitro présent), pas par l'abonnement.
    pub sticker_permission: bool,
    /// Favoris et fréquence du compte.
    pub frecency: &'a Frecency,
    /// Onglet GIF (saisie seulement).
    pub gifs: Option<&'a Gifs>,
    /// Interrupteur de super réaction (réactions, avec Nitro).
    pub super_ok: bool,
    /// Onglet « Sons » : saisie seulement, quand je suis dans un salon vocal (lot V).
    pub sounds: Option<SoundsView<'a>>,
}

impl<'a> Sources<'a> {
    /// `composer` : sélecteur de la saisie (onglets GIF et Autocollants) ;
    /// sinon celui d'une réaction (emojis seuls, super réaction avec Nitro).
    pub(super) fn of(store: &'a Store, channel: u64, composer: bool) -> Self {
        Self::build(store, channel, composer, composer)
    }

    /// Comme [`Sources::of`] pour la saisie, mais les autocollants verrouillés
    /// (parcours de tous les serveurs) ne se calculent que si `locked` : seul
    /// l'onglet Autocollants les montre.
    pub(super) fn of_composer(store: &'a Store, channel: u64, locked: bool) -> Self {
        Self::build(store, channel, true, locked)
    }

    fn build(store: &'a Store, channel: u64, composer: bool, locked: bool) -> Self {
        let sounds = store.voice.me.filter(|_| composer).map(|me| {
            let guild = store.voice_room(me.channel_id).map(|r| r.guild_id);
            SoundsView {
                guild,
                guild_list: guild.and_then(|g| store.expressions.sounds(g)),
                guild_loading: guild.is_some_and(|g| store.calls.is_busy(crate::state::calls::CallAction::GuildSounds, g)),
                defaults: store.calls.default_sounds(),
                can: store.can_play_sounds(me.channel_id) && !store.calls.is_busy(crate::state::calls::CallAction::SendSound, me.channel_id),
            }
        });
        Sources {
            store: Some(store),
            channel,
            stamp: store.picker_stamp(channel),
            fixed: World::default(),
            stickers: if composer { store.picker_stickers(channel) } else { Vec::new() },
            locked_stickers: if locked { store.locked_stickers(channel) } else { Vec::new() },
            sticker_tab: composer,
            sticker_permission: store.has_nitro(),
            frecency: &store.gifs.frecency,
            gifs: composer.then_some(&store.gifs),
            super_ok: !composer && store.has_full_nitro(),
            sounds,
        }
    }

    fn world(&self) -> World {
        self.store.map_or_else(|| self.fixed.clone(), |s| World::of(s, self.channel))
    }
}

/// Un emoji d'une section ; possède ce qu'il montre, pour pouvoir être gardé d'une image à l'autre.
#[derive(Clone)]
enum Item {
    Unicode(Unicode),
    Custom(Arc<model::Emoji>),
    Recent(Emoji),
}

impl Item {
    /// Image de l'emoji ; `tone` s'applique aux emojis qui en ont.
    fn img(&self, tone: u8) -> Option<Img> {
        match self {
            Item::Unicode(u) => Some(Img::Unicode(u.with_tone(tone))),
            Item::Custom(e) => Some(Img::custom(e.id, e.animated)),
            Item::Recent(e) => Img::of(e),
        }
    }

    /// Nom court : calculé seulement pour la case survolée ou lue à voix haute.
    fn name(&self, tone: u8) -> Option<String> {
        match self {
            Item::Unicode(u) => Some(u.with_tone(tone).name()),
            Item::Custom(e) => Some(e.name.clone()),
            Item::Recent(Emoji::Unicode(s)) => Some(table::shortcode(s).unwrap_or_else(|| s.clone())),
            Item::Recent(Emoji::Custom { name, .. }) => Some(name.clone()),
        }
    }

    /// Emoji choisi.
    fn emoji(&self, tone: u8) -> Emoji {
        match self {
            Item::Unicode(u) => Emoji::Unicode(u.with_tone(tone).text()),
            Item::Custom(e) => Emoji::Custom { id: e.id, name: e.name.clone(), animated: e.animated },
            Item::Recent(e) => e.clone(),
        }
    }

    /// Image, nom et emoji choisi.
    #[cfg(test)]
    fn resolve(&self, tone: u8) -> Option<(Img, String, Emoji)> {
        Some((self.img(tone)?, self.name(tone)?, self.emoji(tone)))
    }
}

enum Items {
    Table(&'static [u16]),
    List(Vec<Item>),
}

impl Items {
    fn len(&self) -> usize {
        match self {
            Items::Table(t) => t.len(),
            Items::List(l) => l.len(),
        }
    }

    fn get(&self, i: usize) -> Option<Item> {
        match self {
            Items::Table(t) => t.get(i).map(|index| Item::Unicode(Unicode { index: *index, tone: 0 })),
            Items::List(l) => l.get(i).cloned(),
        }
    }
}

struct Section {
    key: SecKey,
    title: String,
    /// Titre montré : le même, en capitales hors des préréglages calqués (fait une fois ici, pas à chaque image).
    head: String,
    /// Serveur de la section (icône du rail et de l'en-tête).
    guild: Option<Arc<GuildHead>>,
    items: Items,
    /// Emojis réservés à Nitro : grisés, non cliquables (F26).
    locked: bool,
}

impl Section {
    fn new(key: SecKey, title: String, guild: Option<Arc<GuildHead>>, items: Items, locked: bool, calque: bool) -> Section {
        let head = if calque { title.clone() } else { title.to_uppercase() };
        Section { key, title, head, guild, items, locked }
    }
}

fn category_name(c: Category) -> Text {
    match c {
        Category::People => et::CAT_PEOPLE,
        Category::Nature => et::CAT_NATURE,
        Category::Food => et::CAT_FOOD,
        Category::Activity => et::CAT_ACTIVITY,
        Category::Travel => et::CAT_TRAVEL,
        Category::Objects => et::CAT_OBJECTS,
        Category::Symbols => et::CAT_SYMBOLS,
        Category::Flags => et::CAT_FLAGS,
    }
}

/// Emoji d'une clé des favoris ou de la fréquence du compte : identifiant
/// d'un emoji personnalisé utilisable ici, ou nom court.
fn item_of_key(key: &str, world: &World) -> Option<Item> {
    match key.parse::<u64>() {
        Ok(id) => world.custom.get(&id).map(|(_, e)| Item::Custom(e.clone())),
        Err(_) => table::by_name(key).map(Item::Unicode),
    }
}

/// Section « Fréquents » : les emojis choisis pendant la session, puis les
/// mieux notés du compte, sans doublon ; à défaut, une sélection de départ.
fn frequent(recents: &VecDeque<Emoji>, world: &World, frecency: &Frecency) -> Vec<Item> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Item> = Vec::new();
    for e in recents {
        if out.len() < FREQUENT_SHOWN && emoji_key(e).is_none_or(|k| seen.insert(k)) {
            out.push(Item::Recent(e.clone()));
        }
    }
    for key in &frecency.frequent {
        if out.len() < FREQUENT_SHOWN
            && !seen.contains(key)
            && let Some(item) = item_of_key(key, world)
        {
            seen.insert(key.clone());
            out.push(item);
        }
    }
    if out.is_empty() {
        out = DEFAULTS.iter().filter_map(|n| table::by_name(n)).map(Item::Unicode).collect();
    }
    out
}

/// Sections montrées pour cette recherche (vide : toutes, dans l'ordre de Discord).
fn sections(lang: Lang, query: &str, recents: &VecDeque<Emoji>, world: &World, frecency: &Frecency, calque: bool) -> Vec<Section> {
    let q = query.trim().trim_matches(':').to_lowercase();
    if !q.is_empty() {
        let mut items: Vec<Item> = world.servers.iter().flat_map(|(_, l)| l.iter()).filter(|e| e.name.to_lowercase().contains(&q)).map(|e| Item::Custom(e.clone())).collect();
        items.extend(table::search(&q, MAX_RESULTS).into_iter().map(Item::Unicode));
        items.truncate(MAX_RESULTS);
        return vec![Section::new(SecKey::Results, et::RESULTS.get(lang).to_string(), None, Items::List(items), false, calque)];
    }
    let mut out = Vec::new();
    let favorites: Vec<Item> = frecency.emojis.iter().filter_map(|k| item_of_key(k, world)).collect();
    if !favorites.is_empty() {
        out.push(Section::new(SecKey::Favorites, gt::EMOJI_FAVORITES.get(lang).to_string(), None, Items::List(favorites), false, calque));
    }
    out.push(Section::new(SecKey::Frequent, et::RECENT.get(lang).to_string(), None, Items::List(frequent(recents, world, frecency)), false, calque));
    for (g, list) in &world.servers {
        out.push(Section::new(SecKey::Guild(g.id), g.name.clone(), Some(g.clone()), Items::List(list.iter().map(|e| Item::Custom(e.clone())).collect()), false, calque));
    }
    for (g, list) in &world.locked {
        out.push(Section::new(SecKey::Guild(g.id), g.name.clone(), Some(g.clone()), Items::List(list.iter().map(|e| Item::Custom(e.clone())).collect()), true, calque));
    }
    for c in CATEGORIES {
        out.push(Section::new(SecKey::Cat(c), category_name(c).get(lang).to_string(), None, Items::Table(table::category(c)), false, calque));
    }
    out
}

/// Place d'une section dans la grille : haut de son en-tête, rangées, dépliée, écart du dessous.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placed {
    top: f32,
    rows: usize,
    open: bool,
    gap: f32,
}

impl Placed {
    /// Bas de la section, écart du dessous compris.
    fn bottom(&self, cell: f32, head: f32) -> f32 {
        self.top + head + if self.open { self.rows as f32 * cell } else { 0.0 } + self.gap
    }
}

/// Place de chaque section, et hauteur totale. Une section repliée ne garde
/// que son en-tête ; les résultats d'une recherche ne se replient pas. `gap` : écart sous chaque section.
fn place(sections: &[Section], cols: usize, cell: f32, head: f32, gap: f32, collapsed: &HashSet<SecKey>) -> (Vec<Placed>, f32) {
    let mut out = Vec::with_capacity(sections.len());
    let mut y = 0.0;
    for s in sections {
        let p = Placed { top: y, rows: s.items.len().div_ceil(cols.max(1)), open: s.key == SecKey::Results || !collapsed.contains(&s.key), gap };
        y = p.bottom(cell, head);
        out.push(p);
    }
    (out, y)
}

/// Fond de la case survolée (emojis et autocollants).
fn paint_cell_hover(painter: &egui::Painter, t: &Tokens, rect: Rect) {
    let (fill, stroke, radius) = t.picker_cell_hover();
    painter.rect_filled(rect, radius, fill);
    if stroke.width > 0.0 {
        painter.rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
    }
}

/// Onglet : texte demi-gras, fond neutre quand il est actif. Calqué : 14, hauteur de 30, repos en texte.
fn tab_button(ui: &mut egui::Ui, t: &Tokens, label: &str, active: bool) -> egui::Response {
    let calque = t.calque();
    let font = super::fonts::demi_font(if calque { CALQUE_FONT } else { t.typography.body });
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, egui::Color32::PLACEHOLDER);
    let pad = if calque { egui::vec2(12.0, ((CALQUE_TAB - galley.size().y) / 2.0).max(0.0)) } else { egui::vec2(t.spacing.control_x, t.spacing.control_y) };
    let (rect, resp) = ui.allocate_exact_size(galley.size() + 2.0 * pad, Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    let radius = if calque { CornerRadius::same(4) } else { t.r_row() };
    if active {
        ui.painter().rect_filled(rect, radius, t.colors.selected);
    } else if hot {
        ui.painter().rect_filled(rect, radius, t.colors.row_hover);
    }
    let rest = if calque { t.colors.text } else { t.colors.muted };
    let color = if active || hot { t.colors.text_strong } else { rest };
    ui.painter().galley(rect.min + pad, galley, color);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, active, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Champ de recherche pleine largeur, loupe à droite (à gauche dans les préréglages calqués, champ de
/// 40) ; `trailing` : boutons à droite du champ (teinte, super réaction) et leur largeur. Renvoie
/// (Entrée pressée, texte changé).
fn search_row(ui: &mut egui::Ui, t: &Tokens, hint: &str, query: &mut String, trailing_width: f32, trailing: impl FnOnce(&mut egui::Ui)) -> (bool, bool) {
    let (mut enter, mut changed) = (false, false);
    let calque = t.calque();
    ui.horizontal(|ui| {
        let icon = Tokens::icon_side(t.typography.body);
        let gap = if trailing_width > 0.0 { t.spacing.item_x } else { 0.0 };
        let width = (ui.available_width() - trailing_width - gap).max(0.0);
        let margin = if calque {
            let line = ui.text_style_height(&egui::TextStyle::Body);
            // Marge du haut arrondie, celle du bas prend le reste (par défaut) : le champ fait 40 de haut.
            let room = (CALQUE_FIELD - line).max(0.0);
            let top = (room / 2.0).round();
            Margin { left: (12.0 + icon + t.spacing.item_x) as i8, right: 12, top: top as i8, bottom: (room - top).floor() as i8 }
        } else {
            Margin { left: t.spacing.control_x as i8, right: (t.spacing.control_x + icon + t.spacing.item_x / 2.0) as i8, top: t.spacing.control_y as i8, bottom: t.spacing.control_y as i8 }
        };
        let min_height = if calque { CALQUE_FIELD } else { 0.0 };
        let edit = ui.add(egui::TextEdit::singleline(query).hint_text(hint).margin(margin).min_size(egui::vec2(0.0, min_height)).desired_width(width));
        if query.is_empty() && !edit.has_focus() && !edit.lost_focus() {
            edit.request_focus();
        }
        enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        changed = edit.changed();
        let x = if calque { edit.rect.left() + 12.0 + icon / 2.0 } else { edit.rect.right() - t.spacing.control_x - icon / 2.0 };
        let at = Rect::from_center_size(egui::pos2(x, edit.rect.center().y), egui::Vec2::splat(icon));
        icons::paint(Icon::Search, ui.painter(), at, t.colors.muted);
        trailing(ui);
    });
    (enter, changed)
}

/// Contenu du sélecteur. `query` : la recherche (gardée par l'appelant).
pub(super) fn body(ui: &mut egui::Ui, t: &Tokens, lang: Lang, st: &mut EmojiUi, query: &mut String, src: &Sources, images: &Images) -> Option<Choice> {
    let calque = t.calque();
    let tabs: Vec<(Tab, Text)> = [
        (Tab::Gifs, gt::TAB_GIFS, src.gifs.is_some()),
        (Tab::Stickers, et::TAB_STICKERS, src.sticker_tab),
        (Tab::Emojis, et::TAB_EMOJIS, true),
        (Tab::Sounds, crate::i18n::table::lotv::t::SOUNDS_TAB, src.sounds.is_some()),
    ]
    .into_iter()
    .filter(|(_, _, shown)| *shown)
    .map(|(tab, label, _)| (tab, label))
    .collect();
    if !tabs.iter().any(|(tab, _)| *tab == st.tab) {
        st.tab = Tab::Emojis;
    }
    if st.announced != Some(st.tab) {
        st.announced = Some(st.tab);
        st.acts.push(Act::Opened(st.tab));
    }
    let top = ui.cursor().top();
    ui.spacing_mut().item_spacing.y = t.spacing.item_x;
    // Calqué : onglets et recherche à 16 des bords, un filet sous la rangée ; le reste va jusqu'aux bords.
    let head_room = ui.available_rect_before_wrap();
    let head_frame = if calque { egui::Frame::new().inner_margin(Margin { left: CALQUE_PAD as i8, right: CALQUE_PAD as i8, top: 0, bottom: 12 }) } else { egui::Frame::NONE };
    let head = head_frame.show(ui, |ui| {
        if tabs.len() > 1 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = if calque { t.spacing.item_x } else { t.spacing.item_x / 2.0 };
                for (tab, label) in &tabs {
                    if tab_button(ui, t, label.get(lang), st.tab == *tab).clicked() && st.tab != *tab {
                        st.tab = *tab;
                        query.clear();
                        st.jump = None;
                    }
                }
            });
        }
        if st.tab == Tab::Sounds {
            return (false, false);
        }
        let hint = match st.tab {
            Tab::Gifs => gt::SEARCH,
            Tab::Stickers => et::SEARCH_STICKER,
            _ => et::SEARCH,
        };
        // À droite du champ : teinte de peau, et super réaction si elle est permise.
        let tone_side = if calque { CALQUE_TONE } else { Tokens::icon_button_side(t.typography.button, ui.spacing().button_padding.y).max(t.markdown.picker_emoji) };
        let super_width = if src.super_ok { super_size(ui, t, lang).x + t.spacing.item_x } else { 0.0 };
        let trailing = if st.tab == Tab::Emojis { tone_side + super_width } else { 0.0 };
        search_row(ui, t, hint.get(lang), query, trailing, |ui| {
            if st.tab != Tab::Emojis {
                return;
            }
            if src.super_ok && super_toggle(ui, t, lang, st.super_mode).clicked() {
                st.super_mode = !st.super_mode;
            }
            if let Some(hand) = table::by_name("raised_hand").or_else(|| table::by_name("wave")) {
                let (rect, r) = ui.allocate_exact_size(egui::Vec2::splat(tone_side), Sense::click());
                if r.hovered() || r.has_focus() {
                    ui.painter().rect_filled(rect, t.r_row(), t.colors.row_hover);
                }
                let side = t.markdown.picker_emoji * 0.75;
                emoji::paint(ui, Rect::from_center_size(rect.center(), egui::Vec2::splat(side)), Img::Unicode(hand.with_tone(st.tone)));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, et::TONE.get(lang)));
                if r.on_hover_text(et::TONE.get(lang)).clicked() {
                    st.tone = (st.tone + 1) % (TONES + 1);
                }
            }
        })
    });
    let (enter, changed) = head.inner;
    if calque {
        let y = head.response.rect.bottom() - 0.5;
        ui.painter().hline(head_room.x_range(), y, egui::Stroke::new(1.0, t.edge_subtle()));
        ui.spacing_mut().item_spacing.y = 0.0;
    }
    let mut height = grid_height(ui.ctx(), t);
    // Fenêtre basse : la grille rend ce qui manque (une rangée au moins reste).
    if let Some(room) = st.room.take() {
        let chrome = if st.chrome > 0.0 { st.chrome } else { cell(t) * 3.0 };
        height = height.min((room - chrome).max(cell(t)));
    }
    // GIF, autocollants et sons : à 16 des bords et du bas dans les préréglages calqués.
    let pad = || if calque { egui::Frame::new().inner_margin(Margin { left: CALQUE_PAD as i8, right: CALQUE_PAD as i8, top: 0, bottom: CALQUE_PAD as i8 }) } else { egui::Frame::NONE };
    let (out, grid) = match st.tab {
        Tab::Emojis => {
            let burst = src.super_ok && st.super_mode;
            (emoji_grid(ui, t, lang, st, query, src, images, enter, height).map(|c| Choice { burst, ..c }), height)
        }
        Tab::Stickers => (pad().show(ui, |ui| sticker_grid(ui, t, lang, query, src, enter, height + cell(t))).inner, height + cell(t)),
        Tab::Gifs => {
            let gifs = src.gifs?;
            let mut acts = Vec::new();
            let picked = pad().show(ui, |ui| gif_picker::body(ui, t, lang, images, gifs, query, changed, enter, height + cell(t), &mut acts)).inner;
            st.acts.extend(acts.into_iter().map(Act::Gif));
            (picked.map(|(id, url)| Choice { pick: Pick::Gif { id, url }, keep_open: false, burst: false }), height + cell(t))
        }
        Tab::Sounds => {
            let picked = src.sounds.as_ref().and_then(|view| pad().show(ui, |ui| sound_tab(ui, t, lang, view, height + cell(t))).inner);
            (picked.map(|(id, guild)| Choice { pick: Pick::Sound { id, guild }, keep_open: true, burst: false }), height + cell(t))
        }
    };
    // Le reste du sélecteur compte la grille pour `height` : les onglets plus hauts d'une cellule aussi.
    st.chrome = (ui.min_rect().bottom() - top - grid).max(0.0) + (grid - height);
    out
}

/// Onglet « Sons » : ceux du serveur puis ceux par défaut, en grille ; un clic joue le son.
fn sound_tab(ui: &mut egui::Ui, t: &Tokens, lang: Lang, view: &SoundsView, height: f32) -> Option<(u64, Option<u64>)> {
    use crate::i18n::table::calls::t as tx;
    let mut pick = None;
    egui::ScrollArea::vertical().id_salt("grille-sons").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show(ui, |ui| {
        if !view.can {
            ui.label(egui::RichText::new(tx::SOUNDS_NEED_VOICE.get(lang)).small().color(t.colors.muted));
        }
        let label = |ui: &mut egui::Ui, text: &str| {
            ui.label(egui::RichText::new(text).small().family(super::fonts::demi()).strong().color(t.colors.muted));
        };
        if let Some(g) = view.guild {
            label(ui, tx::SERVER_SOUNDS.get(lang));
            match view.guild_list {
                Some([]) => {
                    ui.label(egui::RichText::new(tx::NO_SOUNDS.get(lang)).small().color(t.colors.faint));
                }
                Some(list) => super::soundboard::sound_grid(ui, t, list, Some(g), view.can, &mut pick),
                None if view.guild_loading => {
                    ui.label(egui::RichText::new(tx::LOADING.get(lang)).small().color(t.colors.faint));
                }
                None => {
                    ui.label(egui::RichText::new(tx::LOAD_FAILED.get(lang)).small().color(t.colors.danger));
                }
            }
            ui.add_space(t.spacing.item_y);
        }
        label(ui, tx::DEFAULT_SOUNDS.get(lang));
        match view.defaults {
            Loadable::Ready(list) => super::soundboard::sound_grid(ui, t, list, None, view.can, &mut pick),
            Loadable::Failed => {
                ui.label(egui::RichText::new(tx::LOAD_FAILED.get(lang)).small().color(t.colors.danger));
            }
            Loadable::Absent | Loadable::Loading => {
                ui.label(egui::RichText::new(tx::LOADING.get(lang)).small().color(t.colors.faint));
            }
        }
    });
    pick
}

fn super_size(ui: &egui::Ui, t: &Tokens, lang: Lang) -> egui::Vec2 {
    let font = super::fonts::demi_font(t.typography.small);
    let text = ui.painter().layout_no_wrap(gt::SUPER.get(lang).to_string(), font, egui::Color32::PLACEHOLDER).size();
    let height = if t.calque() { CALQUE_TONE } else { Tokens::icon_button_side(t.typography.button, ui.spacing().button_padding.y) };
    egui::vec2(text.x + 2.0 * t.spacing.control_x, height)
}

/// Interrupteur « Super réaction » : pastille au contour de la couleur des super réactions.
fn super_toggle(ui: &mut egui::Ui, t: &Tokens, lang: Lang, on: bool) -> egui::Response {
    let label = gt::SUPER.get(lang);
    let (rect, resp) = ui.allocate_exact_size(super_size(ui, t, lang), Sense::click());
    let fill = if on { t.colors.link.linear_multiply(0.25) } else if resp.hovered() || resp.has_focus() { t.colors.row_hover } else { t.colors.bg3 };
    let stroke = if on { t.colors.link } else { t.colors.border };
    ui.painter().rect(rect, t.r_row(), fill, egui::Stroke::new(t.shapes.border.max(1.0), stroke), egui::StrokeKind::Inside);
    let color = if on { t.colors.text_strong } else { t.colors.muted };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, super::fonts::demi_font(t.typography.small), color);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, label));
    resp.on_hover_text(gt::SUPER_TIP.get(lang))
}

/// Étoile pleine à cinq branches inscrite dans `rect`.
pub(super) fn paint_star(p: &egui::Painter, rect: Rect, fill: egui::Color32, stroke: egui::Stroke) {
    // Pleine : celle du jeu du thème ; le contour seul (« pas encore favori ») reste ici.
    if stroke.width <= 0.0 {
        return icons::paint(Icon::Star, p, rect, fill);
    }
    let c = rect.center();
    let outer = rect.width().min(rect.height()) * 0.48;
    let inner = outer * 0.42;
    let pt = |i: usize| {
        let r = if i.is_multiple_of(2) { outer } else { inner };
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        c + egui::vec2(a.cos(), a.sin()) * r
    };
    if fill != egui::Color32::TRANSPARENT {
        // Un pentagone et cinq pointes : chaque morceau est convexe.
        p.add(egui::Shape::convex_polygon((0..5).map(|k| pt(2 * k + 1)).collect(), fill, egui::Stroke::NONE));
        for k in 0..5 {
            p.add(egui::Shape::convex_polygon(vec![pt(2 * k), pt(2 * k + 1), pt((2 * k + 9) % 10)], fill, egui::Stroke::NONE));
        }
    }
    if stroke.width > 0.0 {
        p.add(egui::Shape::closed_line((0..10).map(pt).collect(), stroke));
    }
}

/// Horloge (emojis fréquents) inscrite dans `rect`.
fn paint_clock(p: &egui::Painter, rect: Rect, color: egui::Color32) {
    icons::paint(Icon::Clock, p, rect, color);
}

/// Chevron d'en-tête : vers le bas (dépliée) ou vers la droite (repliée).
fn paint_chevron(p: &egui::Painter, rect: Rect, open: bool, color: egui::Color32) {
    icons::paint(if open { Icon::ChevronDown } else { Icon::ChevronRight }, p, rect, color);
}

/// Pictogramme d'une section : étoile, horloge, icône du serveur, ou le
/// premier emoji de la catégorie.
fn section_icon(ui: &egui::Ui, t: &Tokens, images: &Images, rect: Rect, s: &Section, color: egui::Color32) {
    match (s.key, s.guild.as_deref()) {
        (SecKey::Favorites, _) => paint_star(ui.painter(), rect, color, egui::Stroke::NONE),
        (SecKey::Frequent, _) => paint_clock(ui.painter(), rect, color),
        (_, Some(g)) => {
            let r = egui::CornerRadius::same((rect.width() / 2.0) as u8);
            if !super::util::paint_image(ui, images, rect, g.icon, r) {
                ui.painter().rect_filled(rect, r, t.colors.bg3);
                let initial: String = g.name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initial, egui::FontId::proportional(Tokens::initials_size(rect.width())), t.colors.text);
            }
        }
        _ => {
            if let Some(img) = s.items.get(0).and_then(|it| it.img(0)) {
                emoji::paint(ui, rect, img);
            }
        }
    }
}

/// Fond de rail du préréglage Sombre.
fn sombre_rail() -> &'static Color32 {
    static RAIL: std::sync::OnceLock<Color32> = std::sync::OnceLock::new();
    RAIL.get_or_init(|| Preset::Sombre.tokens().colors.bg2)
}

/// Fond de la catégorie choisie dans le rail : valeur relevée sur le client en Sombre ; dans les
/// autres calqués il se confond avec le fond du rail.
fn rail_selected_fill(t: &Tokens) -> Option<Color32> {
    // Seulement sur le fond de rail du client : un thème bâti sur Sombre qui change `bg2` n'en hérite pas.
    (t.base == Preset::Sombre && t.colors.bg2 == *sombre_rail()).then_some(Color32::from_rgb(0x20, 0x20, 0x24))
}

/// Rail des sections, à gauche de la grille. Calqué : fond de la base basse, arrondi en bas à gauche,
/// cases de 32 à 8 du bord au pas de 34 (40 pour les serveurs), pastille de 4 × 24 pour la section choisie.
fn rail(ui: &mut egui::Ui, t: &Tokens, st: &mut EmojiUi, sections: &[Section], images: &Images, height: f32) {
    let c = cell(t);
    let calque = t.calque();
    let row = (c * 5.0 / 6.0).round();
    if calque {
        let col = Rect::from_min_size(ui.cursor().min, egui::vec2(c, height));
        ui.painter().rect_filled(col, CornerRadius { nw: 0, ne: 0, sw: 8, se: 0 }, t.colors.bg2);
    }
    egui::ScrollArea::vertical().id_salt("rail-emojis").max_width(c).max_height(height).min_scrolled_height(height).auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
        ui.set_width(c);
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let mut ruled = false;
        for (i, s) in sections.iter().enumerate() {
            // Un filet entre les serveurs et les catégories de Discord.
            if matches!(s.key, SecKey::Cat(_)) && !ruled {
                ruled = true;
                let (line, _) = ui.allocate_exact_size(egui::vec2(c, t.spacing.item_x), Sense::hover());
                ui.painter().hline(line.shrink2(egui::vec2(c * 0.2, 0.0)).x_range(), line.center().y, egui::Stroke::new(t.shapes.border.max(1.0), t.colors.separator));
            }
            let pitch = if !calque { row } else if s.guild.is_some() { CALQUE_RAIL_PITCH_GUILD } else { CALQUE_RAIL_PITCH };
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(c, pitch), Sense::click());
            let active = st.current == i;
            let hot = resp.hovered() || resp.has_focus();
            if calque {
                let pad = Rect::from_min_size(egui::pos2(rect.left() + CALQUE_RAIL_INSET, rect.center().y - CALQUE_RAIL_CELL / 2.0), egui::Vec2::splat(CALQUE_RAIL_CELL));
                if active {
                    if let Some(fill) = rail_selected_fill(t) {
                        ui.painter().rect_filled(pad, 4, fill);
                    }
                    let bar = Rect::from_center_size(egui::pos2(rect.left() + CALQUE_RAIL_BAR.0 / 2.0, rect.center().y), egui::vec2(CALQUE_RAIL_BAR.0, CALQUE_RAIL_BAR.1));
                    ui.painter().rect_filled(bar, CornerRadius { nw: 0, ne: 4, sw: 0, se: 4 }, t.colors.text);
                } else if hot {
                    ui.painter().rect_filled(pad, 4, t.colors.row_hover);
                }
            } else {
                let pad = Rect::from_center_size(rect.center(), egui::Vec2::splat(row));
                if active {
                    ui.painter().rect_filled(pad, t.r_row(), t.colors.selected);
                } else if hot {
                    ui.painter().rect_filled(pad, t.r_row(), t.colors.row_hover);
                }
            }
            let side = if s.guild.is_some() { c * 2.0 / 3.0 } else { c / 2.0 };
            let color = if active || hot { t.colors.text_strong } else { t.colors.muted };
            let centre = if calque { egui::pos2(rect.left() + CALQUE_RAIL_INSET + CALQUE_RAIL_CELL / 2.0, rect.center().y) } else { rect.center() };
            section_icon(ui, t, images, super::util::pixel_square(ui, centre - egui::Vec2::splat(side / 2.0), side), s, color);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &s.title));
            if resp.on_hover_text(&s.title).clicked() {
                st.jump = Some(i);
                st.collapsed.remove(&s.key);
            }
        }
    });
}

/// Bandeau du bas, hors calque : l'emoji survolé, son nom et d'où il vient, sur une ligne, jusqu'aux
/// bords du cadre du sélecteur.
fn banner(ui: &mut egui::Ui, t: &Tokens, lang: Lang, hover: Option<&Hover>) {
    let c = cell(t);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), c), Sense::hover());
    // Le bandeau va jusqu'aux bords du cadre du sélecteur.
    let m = t.embed_margin();
    let full = Rect::from_min_max(rect.min - egui::vec2(f32::from(m.left), 0.0), rect.max + egui::vec2(f32::from(m.right), f32::from(m.bottom)));
    let r = t.r_card();
    ui.painter().rect_filled(full, CornerRadius { nw: 0, ne: 0, sw: r.sw, se: r.se }, t.colors.bg1);
    let mid = full.center().y;
    let Some(h) = hover else {
        ui.painter().text(egui::pos2(rect.left(), mid), egui::Align2::LEFT_CENTER, gt::BANNER_TIP.get(lang), egui::FontId::proportional(t.typography.small), t.colors.faint);
        return;
    };
    let side = (c * 7.0 / 12.0).round();
    let at = super::util::pixel_square(ui, egui::pos2(rect.left(), mid - side / 2.0), side);
    emoji::paint(ui, at, h.img);
    let left = at.right() + t.spacing.item_x;
    let origin = ui.painter().layout_no_wrap(h.origin.clone(), egui::FontId::proportional(t.typography.small), t.colors.muted);
    let origin_w = origin.size().x.min(rect.width() * 0.45);
    let room = (rect.right() - left - origin_w - t.spacing.item_x).max(0.0);
    let name = ui.painter().layout(format!(":{}:", h.name), super::fonts::demi_font(t.typography.body), t.colors.text_strong, f32::INFINITY);
    let clip = Rect::from_min_max(egui::pos2(left, full.top()), egui::pos2(left + room, full.bottom()));
    ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).galley(egui::pos2(left, mid - name.size().y / 2.0), name, t.colors.text_strong);
    let clip = Rect::from_min_max(egui::pos2(rect.right() - origin_w, full.top()), egui::pos2(rect.right(), full.bottom()));
    ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).galley(egui::pos2(rect.right() - origin_w, mid - origin.size().y / 2.0), origin, t.colors.muted);
}

/// Bandeau du bas, calqué : à droite du rail, sur la base basse, un filet ordinaire au-dessus ; l'emoji
/// à 16 du bord, puis deux lignes (le nom en 16 demi-gras, l'origine en 12, le serveur en demi-gras).
/// `rail` : le rail est là, son coin du bas reste droit.
fn banner_calque(ui: &mut egui::Ui, t: &Tokens, lang: Lang, hover: Option<&Hover>, rail: bool) {
    let c = cell(t);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), c), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius { nw: 0, ne: 0, sw: if rail { 0 } else { 8 }, se: 8 }, t.colors.bg2);
    ui.painter().hline(rect.x_range(), rect.top() + 0.5, egui::Stroke::new(1.0, t.edge_normal()));
    let mid = rect.center().y;
    let left = rect.left() + CALQUE_PAD;
    let Some(h) = hover else {
        ui.painter().text(egui::pos2(left, mid), egui::Align2::LEFT_CENTER, gt::BANNER_TIP.get(lang), egui::FontId::proportional(t.typography.small), t.colors.faint);
        return;
    };
    let at = super::util::pixel_square(ui, egui::pos2(left, mid - 14.0), 28.0);
    emoji::paint(ui, at, h.img);
    let text_left = at.right() + CALQUE_PAD;
    let room = (rect.right() - CALQUE_PAD - text_left).max(0.0);
    let name = ui.painter().layout_no_wrap(format!(":{}:", h.name), super::fonts::demi_font(t.typography.body), t.colors.text);
    let origin_font = if h.server { super::fonts::demi_font(12.0) } else { egui::FontId::proportional(12.0) };
    let origin = ui.painter().layout_no_wrap(h.origin.clone(), origin_font, t.colors.muted);
    let total = name.size().y + origin.size().y;
    let clip = Rect::from_min_max(egui::pos2(text_left, rect.top()), egui::pos2(text_left + room, rect.bottom())).intersect(ui.clip_rect());
    let top = mid - total / 2.0;
    let below = top + name.size().y;
    ui.painter().with_clip_rect(clip).galley(egui::pos2(text_left, top), name, t.colors.text);
    ui.painter().with_clip_rect(clip).galley(egui::pos2(text_left, below), origin, t.colors.muted);
}

#[allow(clippy::too_many_arguments)]
fn emoji_grid(ui: &mut egui::Ui, t: &Tokens, lang: Lang, st: &mut EmojiUi, query: &str, src: &Sources, images: &Images, enter: bool, height: f32) -> Option<Choice> {
    let calque = t.calque();
    // Les emojis et les sections ne sont refaits que si ce dont ils dépendent change.
    let mut cache = std::mem::take(&mut st.cache);
    let world_key = (src.channel, src.stamp);
    if cache.world_key != Some(world_key) {
        cache.world = src.world();
        cache.world_key = Some(world_key);
        cache.key = None;
    }
    let key = Key { world: world_key, query: query.to_string(), lang, calque, recents: st.recents_rev, frecency: src.frecency.emoji_rev };
    if cache.key.as_ref() != Some(&key) {
        cache.sections = sections(lang, query, &st.recents, &cache.world, src.frecency, calque);
        cache.key = Some(key);
        #[cfg(test)]
        {
            st.builds += 1;
        }
    }
    let chosen = emoji_sections(ui, t, lang, st, query, src, images, enter, height, &cache);
    st.cache = cache;
    chosen
}

#[allow(clippy::too_many_arguments)]
fn emoji_sections(ui: &mut egui::Ui, t: &Tokens, lang: Lang, st: &mut EmojiUi, query: &str, src: &Sources, images: &Images, enter: bool, height: f32, cache: &Cache) -> Option<Choice> {
    let sections = &cache.sections;
    let tone = st.tone;
    if enter && let Some(first) = sections.iter().filter(|s| !s.locked).find_map(|s| s.items.get(0)) {
        return Some(Choice { pick: Pick::Emoji(first.emoji(tone)), keep_open: false, burst: false });
    }
    let calque = t.calque();
    let c = cell(t);
    let head = head_height(t);
    let side = emoji_side(t);
    let gap = if calque { CALQUE_SECTION_GAP } else { 0.0 };
    let inset = if calque { CALQUE_GRID_INSET } else { 0.0 };
    let searching = !query.trim().is_empty();
    let mut chosen = None;
    let empty = sections.iter().all(|s| s.items.len() == 0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        if !searching {
            // Colonne à part : la zone défilante du rail ne prend que sa largeur. Calqué : elle descend
            // jusqu'en bas, à côté du bandeau.
            let rail_height = if calque { height + c } else { height };
            ui.allocate_ui_with_layout(egui::vec2(c, rail_height), egui::Layout::top_down(egui::Align::Min), |ui| rail(ui, t, st, sections, images, rail_height));
        }
        let mut list = |ui: &mut egui::Ui, st: &mut EmojiUi| -> Option<Hover> {
            let mut hovered: Option<Hover> = None;
            let width = ui.available_width();
            let cols = (((width - t.spacing.item_x) / c).floor() as usize).clamp(1, COLS);
            let (placed, total) = place(sections, cols, c, head, gap, &st.collapsed);
            if empty {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, et::NONE_FOUND.get(lang), egui::FontId::proportional(t.typography.body), t.colors.muted);
                return None;
            }
            let mut scroll = egui::ScrollArea::vertical().id_salt("grille-emojis").max_width(width).max_height(height).min_scrolled_height(height).auto_shrink([false, false]);
            if let Some(i) = st.jump.take()
                && let Some(p) = placed.get(i)
            {
                scroll = scroll.vertical_scroll_offset(p.top);
            }
            let ready = src.frecency.ready();
            scroll.show_viewport(ui, |ui, view| {
                let (full, _) = ui.allocate_exact_size(egui::vec2(width, total.max(height)), Sense::hover());
                let origin = full.min;
                st.current = placed.iter().rposition(|p| p.top <= view.min.y + 1.0).unwrap_or(0);
                for (si, (sec, p)) in sections.iter().zip(&placed).enumerate() {
                    if !p.open || p.bottom(c, head) < view.min.y || p.top > view.max.y {
                        continue;
                    }
                    let rows_top = p.top + head;
                    let first = ((view.min.y - rows_top) / c).floor().max(0.0) as usize;
                    let last = (((view.max.y - rows_top) / c).ceil().max(0.0) as usize).min(p.rows);
                    for r in first..last {
                        for k in 0..cols {
                            let index = r * cols + k;
                            let Some(item) = sec.items.get(index) else { break };
                            let Some(img) = item.img(tone) else { continue };
                            let rect = Rect::from_min_size(origin + egui::vec2(inset + k as f32 * c, rows_top + r as f32 * c), egui::Vec2::splat(c));
                            // Réservé à Nitro (F26) : grisé, expliqué au survol, sans effet au clic.
                            if sec.locked {
                                let resp = ui.interact(rect, ui.scope_id().with((si, index)), Sense::hover());
                                emoji::paint(ui, super::util::pixel_square(ui, rect.center() - egui::Vec2::splat(side / 2.0), side), img);
                                ui.painter().rect_filled(rect, 0.0, t.colors.bg2.gamma_multiply(0.65));
                                if resp.hovered() {
                                    hovered = Some(Hover { img, name: item.name(tone).unwrap_or_default(), origin: crate::i18n::table::ff::t::EMOJI_LOCKED.get(lang).to_string(), server: false });
                                }
                                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, false, format!(":{}:", item.name(tone).unwrap_or_default())));
                                resp.on_hover_text(crate::i18n::table::ff::t::EMOJI_LOCKED_TIP.get(lang));
                                continue;
                            }
                            let resp = ui.interact(rect, ui.scope_id().with((si, index)), Sense::click());
                            if resp.hovered() || resp.has_focus() {
                                paint_cell_hover(ui.painter(), t, rect);
                                // Le nom et l'origine ne se calculent que pour la case survolée.
                                let (origin, server) = match item.emoji(tone) {
                                    Emoji::Custom { id, .. } => (cache.world.custom.get(&id).map_or_else(String::new, |(g, _)| g.name.clone()), true),
                                    Emoji::Unicode(_) => (gt::UNICODE_ORIGIN.get(lang).to_string(), false),
                                };
                                hovered = Some(Hover { img, name: item.name(tone).unwrap_or_default(), origin, server });
                            }
                            emoji::paint(ui, super::util::pixel_square(ui, rect.center() - egui::Vec2::splat(side / 2.0), side), img);
                            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!(":{}:", item.name(tone).unwrap_or_default())));
                            if resp.clicked() {
                                chosen = Some(Choice { pick: Pick::Emoji(item.emoji(tone)), keep_open: ui.input(|i| i.modifiers.shift), burst: false });
                            }
                            // Favoris du compte : seulement une fois reçus.
                            if ready {
                                resp.context_menu(|ui| {
                                    let Some(key) = emoji_key(&item.emoji(tone)) else { return };
                                    let label = if src.frecency.is_fav_emoji(&key) { gt::REMOVE_FAVORITE } else { gt::ADD_FAVORITE };
                                    if crate::ui::menu::item(ui, t, label.get(lang), Some(Icon::Star), false).clicked() {
                                        st.acts.push(Act::FavEmoji(key));
                                        ui.close();
                                    }
                                });
                            }
                        }
                    }
                }
                // En-têtes par-dessus les cellules : celui de la section du haut
                // reste collé au bord tant que sa section est visible.
                for (si, (sec, p)) in sections.iter().zip(&placed).enumerate() {
                    let bottom = p.bottom(c, head);
                    if bottom < view.min.y || p.top > view.max.y {
                        continue;
                    }
                    let y = view.min.y.clamp(p.top, (bottom - p.gap - head).max(p.top));
                    let rect = Rect::from_min_size(origin + egui::vec2(0.0, y), egui::vec2(width, head));
                    let foldable = sec.key != SecKey::Results;
                    let resp = ui.interact(rect, ui.scope_id().with(("en-tête", si)), if foldable { Sense::click() } else { Sense::hover() });
                    ui.painter().rect_filled(rect, 0.0, if calque { t.window_fill() } else { t.colors.bg2 });
                    let color = match (calque, resp.hovered()) {
                        (true, true) => t.colors.text_strong,
                        (true, false) => t.colors.text,
                        (false, true) => t.colors.text,
                        (false, false) => t.colors.muted,
                    };
                    // Calqué : les catégories d'emojis ont aussi leur icône (leur premier emoji), comme dans le rail.
                    let has_icon = matches!(sec.key, SecKey::Favorites | SecKey::Frequent) || sec.guild.is_some() || (calque && matches!(sec.key, SecKey::Cat(_)));
                    let (icon, mut x, text_x) = if calque {
                        (16.0, rect.left() + CALQUE_GRID_INSET, rect.left() + if has_icon { 28.0 } else { CALQUE_GRID_INSET })
                    } else {
                        let icon = t.typography.small * 4.0 / 3.0;
                        let x = rect.left() + t.spacing.item_x / 2.0;
                        (icon, x, x + icon + t.spacing.item_x / 2.0)
                    };
                    if has_icon {
                        section_icon(ui, t, images, super::util::pixel_square(ui, egui::pos2(x, rect.center().y - icon / 2.0), icon), sec, color);
                    }
                    x = if has_icon || calque { text_x } else { x };
                    let font = super::fonts::demi_font(if calque { CALQUE_FONT } else { t.typography.small });
                    let title = ui.painter().layout_no_wrap(sec.head.clone(), font, color);
                    let after = x + title.size().x.min(width * 0.75);
                    let clip = Rect::from_min_max(rect.min, egui::pos2(after, rect.bottom()));
                    ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).galley(egui::pos2(x, rect.center().y - title.size().y / 2.0), title, color);
                    if foldable {
                        let chevron = Rect::from_center_size(egui::pos2(after + head / 2.0, rect.center().y), egui::Vec2::splat(head * 0.6));
                        paint_chevron(ui.painter(), chevron, p.open, color);
                        let tip = if p.open { gt::FOLD } else { gt::UNFOLD };
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &sec.title));
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip.get(lang)).clicked() && !st.collapsed.remove(&sec.key) {
                            st.collapsed.insert(sec.key);
                        }
                    }
                }
            });
            hovered
        };
        if calque {
            // Calqué : le bandeau est dans la colonne de la liste, à droite du rail.
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let shown = list(ui, st);
                if shown.is_some() {
                    st.hover = shown;
                }
                banner_calque(ui, t, lang, st.hover.as_ref(), !searching);
            });
        } else {
            let shown = list(ui, st);
            if shown.is_some() {
                st.hover = shown;
            }
        }
    });
    if !calque {
        banner(ui, t, lang, st.hover.as_ref());
    }
    chosen
}

/// Une ligne de la grille des autocollants : l'en-tête d'un serveur ou une rangée de cases.
#[derive(Clone, Copy)]
enum StickerLine {
    Head(usize),
    /// Section, rang du premier autocollant de la rangée.
    Row(usize, usize),
}

/// Autocollants du sélecteur : une section par serveur (envoyables d'abord, puis
/// ceux des autres serveurs grisés), sans pli. Une case verrouillée explique
/// pourquoi au survol et ne se choisit pas ; Entrée prend le premier envoyable.
fn sticker_grid(ui: &mut egui::Ui, t: &Tokens, lang: Lang, query: &str, src: &Sources, enter: bool, height: f32) -> Option<Choice> {
    let q = query.trim().to_lowercase();
    let keep = |s: &&GuildSticker| q.is_empty() || s.name.to_lowercase().contains(&q);
    let sections: Vec<(&str, Vec<&GuildSticker>, bool)> = src
        .stickers
        .iter()
        .map(|(g, l)| (g.name.as_str(), l.iter().copied().filter(keep).collect::<Vec<_>>(), false))
        .chain(src.locked_stickers.iter().map(|(g, l)| (g.name.as_str(), l.iter().copied().filter(keep).collect::<Vec<_>>(), true)))
        .filter(|(_, l, _)| !l.is_empty())
        .collect();
    if enter && let Some(s) = sections.iter().filter(|(_, _, locked)| !locked).find_map(|(_, l, _)| l.first()) {
        return Some(Choice { pick: Pick::Sticker(s.item()), keep_open: false, burst: false });
    }
    if sections.is_empty() {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, et::NO_STICKERS.get(lang), egui::FontId::proportional(t.typography.body), t.colors.muted);
        return None;
    }
    let width = ui.available_width();
    // Quatre autocollants par rangée au moins, la largeur partagée entre eux.
    let cols = (((width - t.spacing.item_x) / (t.markdown.sticker * STICKER_CELL + t.spacing.item_x)).floor() as usize).max(1);
    let cell = ((width - t.spacing.item_x) / cols as f32).floor();
    let head = head_height(t);
    let calque = t.calque();
    // Mise en page : hauteurs cumulées des en-têtes et des rangées.
    let mut lines: Vec<(f32, StickerLine)> = Vec::new();
    let mut total = 0.0;
    for (si, (_, list, _)) in sections.iter().enumerate() {
        lines.push((total, StickerLine::Head(si)));
        total += head;
        for r in 0..list.len().div_ceil(cols) {
            lines.push((total, StickerLine::Row(si, r * cols)));
            total += cell;
        }
    }
    let mut chosen = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        egui::ScrollArea::vertical().id_salt("grille-autocollants").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            let (full, _) = ui.allocate_exact_size(egui::vec2(width, total.max(height)), Sense::hover());
            let origin = full.min;
            for (top, line) in &lines {
                let h = if matches!(line, StickerLine::Head(_)) { head } else { cell };
                if top + h < view.min.y || *top > view.max.y {
                    continue;
                }
                match *line {
                    StickerLine::Head(si) => {
                        let (name, _, locked) = &sections[si];
                        let rect = Rect::from_min_size(origin + egui::vec2(0.0, *top), egui::vec2(width, head));
                        let color = if *locked { t.colors.muted } else { t.colors.text };
                        let title = if calque { (*name).to_string() } else { name.to_uppercase() };
                        let font = super::fonts::demi_font(if calque { CALQUE_FONT } else { t.typography.small });
                        let galley = ui.painter().layout_no_wrap(title, font, color);
                        let clip = Rect::from_min_max(rect.min, egui::pos2(rect.left() + galley.size().x.min(width * 0.9) + t.spacing.item_x, rect.bottom()));
                        ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).galley(egui::pos2(rect.left() + t.spacing.item_x / 2.0, rect.center().y - galley.size().y / 2.0), galley, color);
                    }
                    StickerLine::Row(si, first) => {
                        let (_, list, locked) = &sections[si];
                        for (k, s) in list.iter().skip(first).take(cols).enumerate() {
                            let rect = Rect::from_min_size(origin + egui::vec2(k as f32 * cell, *top), egui::vec2(cell, cell));
                            let id = ui.scope_id().with((si, first + k));
                            let inner = rect.shrink(t.spacing.item_x / 2.0);
                            if *locked {
                                // Nitro ou permission manquants : grisé, expliqué au survol, sans effet au clic.
                                let resp = ui.interact(rect, id, Sense::focusable_noninteractive());
                                super::stickers::paint(ui, t, inner, &s.item());
                                ui.painter().rect_filled(rect, 0.0, t.colors.bg2.gamma_multiply(0.65));
                                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, false, &s.name));
                                let tip = if src.sticker_permission { crate::i18n::table::ff::t::STICKER_LOCKED_PERM_TIP } else { crate::i18n::table::ff::t::STICKER_LOCKED_TIP };
                                resp.on_hover_text(tip.get(lang));
                                continue;
                            }
                            let resp = ui.interact(rect, id, Sense::click());
                            if resp.hovered() || resp.has_focus() {
                                // Autocollants : la couleur du survol des cases, sans l'arrondi (leur forme est celle de l'image).
                                ui.painter().rect_filled(rect, t.r_row(), t.picker_cell_hover().0);
                            }
                            super::stickers::paint(ui, t, inner, &s.item());
                            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &s.name));
                            if resp.on_hover_text(&s.name).clicked() {
                                chosen = Some(Choice { pick: Pick::Sticker(s.item()), keep_open: false, burst: false });
                            }
                        }
                    }
                }
            }
        });
    });
    chosen
}

/// Texte inséré dans la saisie pour un emoji, et le lien « texte lisible →
/// syntaxe » d'un emoji personnalisé (comme l'autocomplétion).
pub(super) fn insertion(e: &Emoji) -> (String, Option<(String, String)>) {
    match e {
        Emoji::Unicode(s) => match table::shortcode(s) {
            Some(n) => (format!(":{n}:"), None),
            None => (s.clone(), None),
        },
        Emoji::Custom { id, name, animated } => {
            let shown = format!(":{name}:");
            let a = if *animated { "a" } else { "" };
            (shown.clone(), Some((shown, format!("<{a}:{name}:{id}>"))))
        }
    }
}

/// Format d'autocollant affichable en image.
pub(super) fn sticker_img(s: &StickerItem) -> Option<Img> {
    Some(match s.format {
        StickerFormat::Lottie => Img::Lottie { id: s.id },
        f => Img::Sticker { id: s.id, gif: f == StickerFormat::Gif, anim: matches!(f, StickerFormat::Gif | StickerFormat::Apng) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::frecency::synthetic;

    fn sources<'a>(frecency: &'a Frecency, servers: &[(&model::Guild, Vec<&model::Emoji>)]) -> Sources<'a> {
        Sources { store: None, channel: 0, stamp: 0, fixed: World::from_refs(servers, &[]), stickers: Vec::new(), locked_stickers: Vec::new(), sticker_tab: false, sticker_permission: false, frecency, gifs: None, super_ok: false, sounds: None }
    }

    fn world(servers: &[(&model::Guild, Vec<&model::Emoji>)]) -> World {
        World::from_refs(servers, &[])
    }

    #[test]
    fn recents_are_bounded_and_deduplicated() {
        let mut st = EmojiUi::default();
        for i in 0..(MAX_RECENTS as u64 + 5) {
            st.used(&Emoji::Custom { id: i, name: format!("e{i}"), animated: false });
        }
        st.used(&Emoji::Custom { id: 40, name: "renommé".into(), animated: false });
        assert_eq!(st.recents.len(), MAX_RECENTS);
        assert!(matches!(&st.recents[0], Emoji::Custom { id: 40, .. }));
        assert_eq!(st.recents.iter().filter(|e| matches!(e, Emoji::Custom { id: 40, .. })).count(), 1);
    }

    #[test]
    fn sections_and_placement() {
        let recents = VecDeque::new();
        let none = Frecency::default();
        let w = world(&[]);
        let s = sections(Lang::Fr, "", &recents, &w, &none, false);
        assert_eq!(s.len(), 1 + CATEGORIES.len(), "sans favoris : pas de section vide");
        assert_eq!((s[0].key, s[0].items.len()), (SecKey::Frequent, DEFAULTS.len()));
        let (placed, total) = place(&s, 9, 48.0, 32.0, 0.0, &HashSet::new());
        assert_eq!(placed[0], Placed { top: 0.0, rows: 2, open: true, gap: 0.0 });
        assert_eq!(placed[1].top, 32.0 + 2.0 * 48.0);
        assert!(total > 2000.0 / 9.0 * 48.0);
        // Repliée : seul l'en-tête reste, les suivantes remontent.
        let folded: HashSet<SecKey> = [SecKey::Frequent].into();
        let (placed, _) = place(&s, 9, 48.0, 32.0, 0.0, &folded);
        assert_eq!((placed[0].open, placed[1].top), (false, 32.0));
        let r = sections(Lang::Fr, ":thumbs", &recents, &w, &none, false);
        assert_eq!(r.len(), 1);
        let first = r[0].items.get(0).and_then(|i| i.resolve(3)).unwrap_or_else(|| panic!("résultat"));
        assert_eq!(first.1, "thumbsup_tone3");
        assert_eq!(first.2, Emoji::Unicode("👍🏽".into()));
        // Les résultats ne se replient pas.
        let (placed, _) = place(&r, 9, 48.0, 32.0, 0.0, &[SecKey::Results].into());
        assert!(placed[0].open);
    }

    /// Calqué : 12 sous chaque section, repliée ou non.
    #[test]
    fn calque_sections_are_twelve_apart() {
        let recents = VecDeque::new();
        let none = Frecency::default();
        let s = sections(Lang::Fr, "", &recents, &world(&[]), &none, true);
        let (placed, _) = place(&s, 9, 48.0, 32.0, CALQUE_SECTION_GAP, &HashSet::new());
        assert_eq!(placed[1].top, 32.0 + 2.0 * 48.0 + 12.0);
        let (placed, _) = place(&s, 9, 48.0, 32.0, CALQUE_SECTION_GAP, &[SecKey::Frequent].into());
        assert_eq!(placed[1].top, 32.0 + 12.0);
    }

    /// Le titre montré se prépare une fois : capitales hors calque, casse du libellé dans les calqués.
    #[test]
    fn titles_are_cased_once_when_the_sections_are_built() {
        let recents = VecDeque::new();
        let none = Frecency::default();
        let (plain, calque) = (sections(Lang::Fr, "", &recents, &world(&[]), &none, false), sections(Lang::Fr, "", &recents, &world(&[]), &none, true));
        assert_eq!(plain[0].head, plain[0].title.to_uppercase());
        assert_eq!(calque[0].head, calque[0].title);
        assert_ne!(calque[0].head, calque[0].head.to_uppercase());
    }

    #[test]
    fn favorites_and_frequent_come_from_the_account_then_the_session() {
        let mut f = Frecency::default();
        f.open();
        // 501 est un emoji du serveur ; 999 n'est pas utilisable ici : écarté.
        f.received(Some(synthetic(&[], &["fire", "501", "999", "pas_un_emoji"], &[("joy", 50), ("501", 90), ("tada", 10)], 1)), false);
        let guild = model::Guild::new(1, "Alpha".into(), Vec::new());
        let custom = model::Emoji { id: 501, name: "ferris".into(), animated: false, available: true, roles: Vec::new() };
        let w = world(&[(&guild, vec![&custom])]);
        let mut recents = VecDeque::new();
        recents.push_front(Emoji::Unicode("😂".into()));
        let s = sections(Lang::En, "", &recents, &w, &f, false);
        assert_eq!(s.iter().map(|x| x.key).take(3).collect::<Vec<_>>(), [SecKey::Favorites, SecKey::Frequent, SecKey::Guild(1)]);
        let names = |sec: &Section| (0..sec.items.len()).filter_map(|i| sec.items.get(i)?.resolve(0)).map(|r| r.1).collect::<Vec<_>>();
        assert_eq!(names(&s[0]), ["fire", "ferris"]);
        // La session d'abord (joy), sans doublon avec le compte, puis par note.
        assert_eq!(names(&s[1]), ["joy", "ferris", "tada"]);
        assert_eq!(w.custom.get(&501).map(|(g, _)| g.name.as_str()), Some("Alpha"));
    }

    #[test]
    fn insertion_texts() {
        assert_eq!(insertion(&Emoji::Unicode("🔥".into())), (":fire:".to_string(), None));
        let (text, link) = insertion(&Emoji::Custom { id: 7, name: "blob".into(), animated: true });
        assert_eq!(text, ":blob:");
        assert_eq!(link, Some((":blob:".into(), "<a:blob:7>".into())));
    }

    /// Une image du sélecteur, dans le cadre de la saisie ; renvoie le rectangle du cadre.
    fn frame_once(ctx: &egui::Context, t: &Tokens, st: &mut EmojiUi, query: &mut String, src: &Sources, images: &Images) -> Rect {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0))), ..Default::default() };
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            let shown = t.picker_frame().show(ui, |ui| {
                ui.set_width(width(ui.ctx(), t));
                assert!(body(ui, t, Lang::Fr, st, query, src, images).is_none());
            });
            rect = shown.response.rect;
        });
        out.textures_delta.clear();
        rect
    }

    /// Le sélecteur de réaction affiche sa grille, annonce son ouverture une
    /// seule fois, et ne demande que les images visibles.
    #[test]
    fn grid_is_virtualized_and_announces_once() {
        let ctx = egui::Context::default();
        let t = Tokens::default();
        let images = Images::disabled(ctx.clone());
        let none = Frecency::default();
        let mut st = EmojiUi::default();
        let mut query = String::new();
        let mut asked = 0;
        for _ in 0..3 {
            frame_once(&ctx, &t, &mut st, &mut query, &sources(&none, &[]), &images);
            asked = emoji::take_queued(&ctx).len();
        }
        assert_eq!(st.take_acts(), [Act::Opened(Tab::Emojis)]);
        // Sept rangées de neuf au plus, plus le rail et la teinte : bien moins que la table.
        assert!(asked > COLS && asked < 120, "{asked}");
    }

    /// Les sections ne sont refaites que si la clé change : requête, langue, récents, favoris, emojis.
    #[test]
    fn sections_are_rebuilt_only_when_the_key_changes() {
        let ctx = egui::Context::default();
        let t = Tokens::default();
        let images = Images::disabled(ctx.clone());
        let none = Frecency::default();
        let mut st = EmojiUi::default();
        let mut query = String::new();
        let src = sources(&none, &[]);
        frame_once(&ctx, &t, &mut st, &mut query, &src, &images);
        assert_eq!(st.builds, 1);
        // Mêmes salon, requête et données : aucune reconstruction, ni à la seconde image, ni aux suivantes.
        for _ in 0..3 {
            frame_once(&ctx, &t, &mut st, &mut query, &src, &images);
        }
        assert_eq!(st.builds, 1, "requête égale : les sections sont gardées");
        query = "feu".into();
        frame_once(&ctx, &t, &mut st, &mut query, &src, &images);
        assert_eq!(st.builds, 2);
        frame_once(&ctx, &t, &mut st, &mut query, &src, &images);
        assert_eq!(st.builds, 2);
        // Un emoji choisi change les récents : les sections suivent.
        st.used(&Emoji::Unicode("🔥".into()));
        frame_once(&ctx, &t, &mut st, &mut query, &src, &images);
        assert_eq!(st.builds, 3);
        // Un autre salon, ou d'autres emojis du compte (empreinte) : refaites aussi.
        let mut other = sources(&none, &[]);
        other.stamp = 7;
        frame_once(&ctx, &t, &mut st, &mut query, &other, &images);
        assert_eq!(st.builds, 4);
        other.channel = 9;
        frame_once(&ctx, &t, &mut st, &mut query, &other, &images);
        assert_eq!(st.builds, 5);
        // Fermé puis rouvert : plus rien n'est gardé.
        st.closed();
        frame_once(&ctx, &t, &mut st, &mut query, &other, &images);
        assert_eq!(st.builds, 6);
    }

    /// Les favoris refaits (compteur de la fréquence) font refaire les sections, pas l'image suivante.
    #[test]
    fn frecency_changes_rebuild_the_sections() {
        let ctx = egui::Context::default();
        let t = Tokens::default();
        let images = Images::disabled(ctx.clone());
        let mut f = Frecency::default();
        f.open();
        let mut st = EmojiUi::default();
        let mut query = String::new();
        frame_once(&ctx, &t, &mut st, &mut query, &sources(&f, &[]), &images);
        frame_once(&ctx, &t, &mut st, &mut query, &sources(&f, &[]), &images);
        assert_eq!(st.builds, 1);
        f.received(Some(synthetic(&[], &["fire"], &[("joy", 50)], 1)), false);
        frame_once(&ctx, &t, &mut st, &mut query, &sources(&f, &[]), &images);
        assert_eq!(st.builds, 2);
    }

    /// Calqué : le cadre du sélecteur fait 498 de large, au rayon 8 ; ailleurs, la marge des embeds.
    #[test]
    fn the_frame_follows_the_client_in_the_calque_presets() {
        for p in [Preset::Sombre, Preset::Cendre, Preset::Onyx, Preset::Clair] {
            let ctx = egui::Context::default();
            crate::ui::fonts::install_quiet(&ctx);
            let t = p.tokens().scaled();
            t.apply(&ctx);
            let images = Images::disabled(ctx.clone());
            let none = Frecency::default();
            let mut st = EmojiUi::default();
            let mut query = String::new();
            let rect = frame_once(&ctx, &t, &mut st, &mut query, &sources(&none, &[]), &images);
            assert!((rect.width() - 498.0).abs() < 0.01, "{p:?} : {}", rect.width());
            let f = t.picker_frame();
            assert_eq!(f.corner_radius, CornerRadius::same(8), "{p:?}");
            assert_eq!((f.inner_margin.left, f.inner_margin.right, f.inner_margin.top, f.inner_margin.bottom), (0, 0, 16, 0), "{p:?}");
        }
        let t = Preset::Rouille.tokens().scaled();
        assert_eq!(t.picker_frame().inner_margin, t.embed_margin());
        assert_eq!(t.picker_frame().corner_radius, t.r_card());
    }

    /// Le survol d'une case : gris du client à 20 % (24 % en Onyx), rayon 4.
    #[test]
    fn hover_cells_are_grey_at_the_client_opacity() {
        let onyx = Preset::Onyx.tokens().scaled();
        let (fill, stroke, radius) = onyx.picker_cell_hover();
        assert_eq!((fill, stroke, radius), (crate::theme::client_grey_pct(24), egui::Stroke::NONE, CornerRadius::same(4)));
        let sombre = Preset::Sombre.tokens().scaled();
        assert_eq!(sombre.picker_cell_hover().0, crate::theme::client_grey_pct(20));
    }

    /// Fait tourner `f` dans une image et rend les formes peintes et la hauteur occupée.
    fn paint_with(t: &Tokens, f: impl FnOnce(&mut egui::Ui)) -> (Vec<egui::epaint::ClippedShape>, f32) {
        let ctx = egui::Context::default();
        crate::ui::fonts::install_quiet(&ctx);
        t.apply(&ctx);
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0))), ..Default::default() };
        let mut height = 0.0;
        let mut f = Some(f);
        let mut out = ctx.run_ui(input, |ui| {
            if let Some(f) = f.take() {
                f(ui);
            }
            height = ui.min_rect().height();
        });
        out.textures_delta.clear();
        (out.shapes, height)
    }

    /// Une case survolée est peinte au rayon 4, de la couleur du jeton (et du contour en Clair).
    #[test]
    fn a_hovered_cell_is_painted_with_the_client_shape() {
        for preset in [Preset::Onyx, Preset::Clair] {
            let t = preset.tokens().scaled();
            let (fill, stroke, radius) = t.picker_cell_hover();
            let (shapes, _) = paint_with(&t, |ui| paint_cell_hover(ui.painter(), &t, Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(48.0, 48.0))));
            let rects: Vec<_> = shapes.iter().filter_map(|s| if let egui::epaint::Shape::Rect(r) = &s.shape { Some(r) } else { None }).collect();
            assert!(rects.iter().any(|r| r.fill == fill && r.corner_radius == radius && radius == CornerRadius::same(4)), "{preset:?} : fond au rayon 4");
            assert_eq!(rects.iter().any(|r| r.stroke.width > 0.0 && r.stroke.color == stroke.color), stroke.width > 0.0, "{preset:?} : contour");
        }
    }

    /// Le champ de recherche calqué fait 40 de haut, quelle que soit la hauteur de la ligne.
    #[test]
    fn the_calque_search_field_is_forty_high() {
        for preset in [Preset::Sombre, Preset::Clair, Preset::Onyx, Preset::Cendre] {
            let t = preset.tokens().scaled();
            let mut q = String::new();
            let (_, h) = paint_with(&t, |ui| {
                search_row(ui, &t, "Rechercher", &mut q, 0.0, |_| {});
            });
            assert!((h - CALQUE_FIELD).abs() < 0.01, "{preset:?} : {h}");
        }
    }

    /// Le fond de la catégorie choisie ne vaut que pour le fond de rail du client.
    #[test]
    fn the_selected_rail_fill_follows_the_client_rail_colour() {
        let mut t = Preset::Sombre.tokens().scaled();
        assert!(rail_selected_fill(&t).is_some());
        t.colors.bg2 = Color32::from_rgb(1, 2, 3);
        assert!(rail_selected_fill(&t).is_none(), "un thème bâti sur Sombre avec un autre fond");
        assert!(rail_selected_fill(&Preset::Onyx.tokens().scaled()).is_none());
    }
}
