//! Vidéo d'un appel (phase 5, lot M4) : qui a sa caméra ou un direct
//! (d'après `self_video` et `self_stream` de [`super::voice::VoiceStates`]),
//! ma caméra et mon partage, les directs que je regarde, la tuile mise en
//! avant et les tuiles détachées, et le passage des images vers
//! l'interface ([`VideoSink`]).
//!
//! Aucune capture, aucun codec, aucun réseau vidéo ici : le câblage (M5)
//! pousse les images décodées ou capturées dans [`VideoSink::push`] et lit
//! [`VideoSink::wanted_quality`] pour demander la bonne définition.

use super::perms::Permissions;
use super::stream::{parse_key, stream_key};
use super::voice::VoiceState;
use super::{Cmd, Store};
use crate::video::{Frame, FrameData, Quality};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Une tuile de la vue d'appel.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tile {
    /// Une personne : sa caméra, ou son avatar quand elle est éteinte.
    Camera(u64),
    /// Un direct, par sa clé (`state::stream`).
    Stream(String),
}

/// Interface -> réseau (et câblage vidéo, lot M5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoCmd {
    /// Op 4 avec `self_video`.
    SetCamera(bool),
    /// Op 18. `stream_key`, `guild_id`, `channel_id` : calculés par le
    /// magasin (la passerelle s'en sert pour l'op 18 puis l'op 19).
    StartShare { source_id: String, quality: Quality, audio: bool, stream_key: String, guild_id: Option<u64>, channel_id: u64 },
    /// Op 19 sur mon direct.
    StopShare,
    /// Op 20.
    Watch { stream_key: String },
    /// Op 19 sur un direct regardé.
    StopWatching(String),
    /// Purement local (qualité demandée, lot M5) : rien ne part sur le réseau.
    Focus(Option<Tile>),
    PopOut(Tile),
}

/// Ce que je partage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub source_id: String,
    /// Nom montré dans le bandeau (« Écran 1 », titre de la fenêtre).
    pub name: String,
    pub quality: Quality,
    pub audio: bool,
    pub key: String,
    /// Dernière mesure de ce qui est envoyé (`None` : pas encore mesuré).
    pub stats: Option<super::video_link::SendStats>,
    /// Sources que ce partage a montrées avant l'actuelle (identifiant, nom,
    /// qualité), la plus récente en dernier : si le changement de source échoue,
    /// la source restée en service y est retrouvée avec son nom.
    pub earlier: Vec<(String, String, Quality)>,
}

/// Combien de sources passées un partage retient.
const EARLIER_KEPT: usize = 8;

/// Une tuile de la grille, et ce qu'elle montre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileInfo {
    pub tile: Tile,
    pub user_id: u64,
    pub kind: TileKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileKind {
    Person { camera: bool },
    /// `watching` : je le regarde (ou c'est le mien) : des images arrivent.
    Stream { watching: bool, mine: bool },
}

#[derive(Default)]
pub struct VideoStates {
    /// Ma caméra demandée (op 4 envoyée).
    pub camera: bool,
    /// Caméra choisie dans le sélecteur (`None` : la première de Windows).
    pub camera_source: Option<String>,
    pub share: Option<Share>,
    /// Directs regardés (op 20 envoyée).
    watching: Vec<String>,
    /// Directs abandonnés faute d'image (`GAVE_UP_KEPT` au plus) : la tuile
    /// propose « Réessayer ». Retirés quand je regarde de nouveau ou que le
    /// direct se termine.
    gave_up: Vec<String>,
    /// Tuile mise en avant ; les autres passent dans la bande.
    pub focus: Option<Tile>,
    /// Tuiles détachées dans leur propre fenêtre.
    pub popped: Vec<Tile>,
    /// Images vers l'interface (partagé avec le câblage).
    pub sink: VideoSink,
}

impl VideoStates {
    /// Nouvelle session ou appel quitté : tout s'arrête (la file d'images reste).
    pub fn clear(&mut self) {
        let sink = self.sink.clone();
        sink.forget_all();
        *self = VideoStates { sink, ..Default::default() };
    }

    pub fn watching(&self, key: &str) -> bool {
        self.watching.iter().any(|k| k == key)
    }

    pub fn watched(&self) -> &[String] {
        &self.watching
    }

    /// Ce direct a été abandonné faute d'image (il propose « Réessayer »).
    pub fn gave_up(&self, key: &str) -> bool {
        self.gave_up.iter().any(|k| k == key)
    }

    /// Caméra ou partage actifs : l'indicateur reste affiché.
    pub fn sending(&self) -> bool {
        self.camera || self.share.is_some()
    }
}

/// Taille au plus de l'image d'aperçu envoyée, en octets.
pub const MAX_PREVIEW_JPEG: usize = 256 * 1024;

/// Directs abandonnés retenus au plus.
const GAVE_UP_KEPT: usize = 16;

impl Store {
    /// Tuiles d'un salon vocal ou d'un appel : une par personne, puis une par
    /// direct, dans l'ordre d'arrivée.
    pub fn call_tiles(&self, channel_id: u64) -> Vec<TileInfo> {
        let me = self.me.as_ref().map(|m| m.id);
        let v = &self.video;
        let members: Vec<&VoiceState> = self.voice.members(channel_id).collect();
        let mut out: Vec<TileInfo> = members
            .iter()
            .map(|s| {
                let camera = s.self_video || (Some(s.user_id) == me && v.camera);
                TileInfo { tile: Tile::Camera(s.user_id), user_id: s.user_id, kind: TileKind::Person { camera } }
            })
            .collect();
        for s in &members {
            let mine = Some(s.user_id) == me;
            let key = stream_key(s.guild_id, channel_id, s.user_id);
            let live = if mine { v.share.as_ref().is_some_and(|sh| sh.key == key) } else { s.self_stream };
            if live {
                let watching = mine || v.watching(&key);
                out.push(TileInfo { tile: Tile::Stream(key), user_id: s.user_id, kind: TileKind::Stream { watching, mine } });
            }
        }
        out
    }

    /// Allume ou éteint ma caméra (dans un salon vocal ou un appel seulement).
    pub fn video_set_camera(&mut self, on: bool) -> bool {
        if self.voice.me.is_none() || self.video.camera == on {
            return false;
        }
        self.video.camera = on;
        self.push_command(Cmd::Video(VideoCmd::SetCamera(on)));
        true
    }

    /// Démarre un partage choisi dans le sélecteur (lot M3). Un partage en
    /// cours dans le même salon change de source, de qualité ou de son sans
    /// s'arrêter (F23) : le direct reste ouvert, rien ne part sur la passerelle.
    pub fn video_start_share(&mut self, source_id: &str, name: &str, quality: Quality, audio: bool) -> bool {
        let (Some(my), Some(me)) = (self.voice.me, self.me.as_ref().map(|m| m.id)) else { return false };
        let key = stream_key(my.guild_id, my.channel_id, me);
        if let Some(sh) = self.video.share.as_mut().filter(|sh| sh.key == key) {
            if (sh.source_id.as_str(), sh.quality) != (source_id, quality) {
                let left = (sh.source_id.clone(), sh.name.clone(), sh.quality);
                sh.earlier.retain(|e| (e.0.as_str(), e.2) != (left.0.as_str(), left.2));
                sh.earlier.push(left);
                if sh.earlier.len() > EARLIER_KEPT {
                    sh.earlier.remove(0);
                }
            }
            (sh.source_id, sh.name, sh.quality, sh.audio) = (source_id.to_string(), name.to_string(), quality, audio);
            sh.stats = None;
            return true;
        }
        if self.video.share.is_some() {
            self.video_stop_share();
        }
        self.video.share = Some(Share { source_id: source_id.to_string(), name: name.to_string(), quality, audio, key: key.clone(), stats: None, earlier: Vec::new() });
        self.stream.request(&key, true);
        self.push_command(Cmd::Video(VideoCmd::StartShare { source_id: source_id.to_string(), quality, audio, stream_key: key, guild_id: my.guild_id, channel_id: my.channel_id }));
        true
    }

    /// Le changement de source de mon partage a échoué : la capture d'avant sert
    /// toujours. Le partage revient à `kept` (source et qualité restées en
    /// service), nom compris, pour que le bandeau dise vrai et que choisir de
    /// nouveau la source refusée relance un essai. Sans effet si on demande déjà
    /// autre chose que `wanted` : un choix plus récent reste le bon.
    pub fn video_revert_share(&mut self, wanted: (&str, Quality), kept: (&str, Quality)) {
        let Some(sh) = self.video.share.as_mut() else { return };
        if (sh.source_id.as_str(), sh.quality) != wanted || wanted == kept {
            return;
        }
        let name = sh.earlier.iter().rev().find(|e| (e.0.as_str(), e.2) == kept).map(|e| e.1.clone()).unwrap_or_else(|| kept.0.to_string());
        let failed = (std::mem::replace(&mut sh.source_id, kept.0.to_string()), std::mem::replace(&mut sh.name, name), std::mem::replace(&mut sh.quality, kept.1));
        sh.earlier.retain(|e| (e.0.as_str(), e.2) != kept);
        sh.earlier.push(failed);
        sh.earlier.truncate(EARLIER_KEPT);
        sh.stats = None;
    }

    pub fn video_stop_share(&mut self) {
        let Some(sh) = self.video.share.take() else { return };
        self.stream.forget(&sh.key);
        self.video_untile(&Tile::Stream(sh.key));
        self.push_command(Cmd::Video(VideoCmd::StopShare));
    }

    /// « Regarder » un direct de mon salon.
    pub fn video_watch(&mut self, key: &str) -> bool {
        let Some(parts) = parse_key(key) else { return false };
        let in_my_call = self.voice.me.is_some_and(|m| m.channel_id == parts.channel_id);
        let live = self.voice.state(parts.owner).is_some_and(|s| s.self_stream && s.channel_id == parts.channel_id);
        if !in_my_call || !live || self.video.watching(key) || self.me.as_ref().is_some_and(|m| m.id == parts.owner) {
            return false;
        }
        self.video.gave_up.retain(|k| k != key);
        self.video.watching.push(key.to_string());
        self.stream.request(key, false);
        self.push_command(Cmd::Video(VideoCmd::Watch { stream_key: key.to_string() }));
        true
    }

    /// Un aperçu peut être demandé pour `key` : direct de serveur, salon vu et
    /// joignable, compte chargé et pas d'historique hors ligne affiché.
    pub fn stream_preview_possible(&self, key: &str) -> bool {
        let Some(parts) = parse_key(key).filter(|p| p.guild_id.is_some()) else { return false };
        let seen = self.voice.can(parts.channel_id, Permissions::VIEW_CHANNEL) && self.voice.can(parts.channel_id, Permissions::CONNECT);
        seen && self.me.is_some() && self.offline_shown().is_none()
    }

    /// Demande l'image d'aperçu du direct `key` (carte ouverte au survol). Rien
    /// ne part pour un appel privé (pas d'aperçu public), hors ligne, sans
    /// VIEW_CHANNEL et CONNECT connus sur le salon, ni quand une demande est déjà
    /// en vol ou que la dernière date de moins de 60 s. Rend vrai si la requête part.
    pub fn stream_preview_ask(&mut self, key: &str) -> bool {
        if !self.stream_preview_possible(key) || !self.stream.want_preview(key, self.now()) {
            return false;
        }
        self.push_command(Cmd::Stream(super::stream::StreamCmd::Preview { key: key.to_string() }));
        true
    }

    /// Envoie l'image d'aperçu de mon propre direct (JPEG tiré de la dernière image
    /// encodée, voir `voice::video`). Rien ne part sans partage en cours, pour un
    /// appel privé (pas d'aperçu public), hors ligne, ni pour une image vide ou
    /// plus grosse que [`MAX_PREVIEW_JPEG`]. Rend vrai si la requête part.
    pub fn video_upload_preview(&mut self, jpeg: Vec<u8>) -> bool {
        let Some(key) = self.video.share.as_ref().map(|s| s.key.clone()) else { return false };
        let guild = parse_key(&key).is_some_and(|p| p.guild_id.is_some());
        if !guild || jpeg.is_empty() || jpeg.len() > MAX_PREVIEW_JPEG || self.me.is_none() || self.offline_shown().is_some() {
            return false;
        }
        self.push_command(Cmd::Stream(super::stream::StreamCmd::UploadPreview { key, jpeg }));
        true
    }

    pub fn video_stop_watching(&mut self, key: &str) {
        if !self.video.watching(key) {
            return;
        }
        self.video.watching.retain(|k| k != key);
        self.stream.forget(key);
        self.video_untile(&Tile::Stream(key.to_string()));
        self.push_command(Cmd::Video(VideoCmd::StopWatching(key.to_string())));
    }

    /// Met une tuile en avant (`None` : retour à la grille).
    pub fn video_focus(&mut self, tile: Option<Tile>) {
        if self.video.focus == tile {
            return;
        }
        self.video.focus = tile.clone();
        self.push_command(Cmd::Video(VideoCmd::Focus(tile)));
    }

    /// Détache une tuile dans sa propre fenêtre.
    pub fn video_pop_out(&mut self, tile: Tile) {
        if self.video.popped.contains(&tile) {
            return;
        }
        self.video.popped.push(tile.clone());
        self.push_command(Cmd::Video(VideoCmd::PopOut(tile)));
    }

    /// Fenêtre détachée fermée : la tuile revient dans la vue.
    pub fn video_pop_in(&mut self, tile: &Tile) {
        self.video.popped.retain(|t| t != tile);
    }

    fn video_untile(&mut self, tile: &Tile) {
        if self.video.focus.as_ref() == Some(tile) {
            self.video.focus = None;
        }
        self.video.popped.retain(|t| t != tile);
    }

    /// Après chaque événement vocal : hors appel, tout s'arrête ; un direct
    /// dont le propriétaire n'est plus en direct n'est plus regardé.
    pub(super) fn video_follow_voice(&mut self) {
        let Some(my) = self.voice.me else {
            if self.video.sending() || !self.video.watching.is_empty() || self.video.focus.is_some() || !self.video.popped.is_empty() {
                self.video.clear();
                self.stream.clear();
            }
            return;
        };
        let gone: Vec<String> = self
            .video
            .watching
            .iter()
            .filter(|k| parse_key(k).is_none_or(|p| p.channel_id != my.channel_id || !self.voice.state(p.owner).is_some_and(|s| s.self_stream && s.channel_id == p.channel_id)))
            .cloned()
            .collect();
        for k in gone {
            self.video.watching.retain(|x| *x != k);
            self.stream.forget(&k);
            self.video_untile(&Tile::Stream(k));
        }
        // Mon partage était dans un autre salon : Discord l'a fermé avec mon départ.
        if self.video.share.as_ref().and_then(|s| parse_key(&s.key)).is_some_and(|p| p.channel_id != my.channel_id)
            && let Some(sh) = self.video.share.take()
        {
            self.stream.forget(&sh.key);
            self.video_untile(&Tile::Stream(sh.key));
        }
        // Tuile d'une personne partie.
        if let Some(Tile::Camera(u)) = self.video.focus
            && !self.voice.in_channel(u, my.channel_id)
        {
            self.video.focus = None;
        }
    }

    /// Direct fermé par Discord (STREAM_DELETE).
    pub(super) fn video_stream_ended(&mut self, key: &str, mine: bool) {
        if mine {
            if self.video.share.as_ref().is_some_and(|s| s.key == key) {
                self.video.share = None;
            }
        } else {
            self.video.watching.retain(|k| k != key);
        }
        self.video.gave_up.retain(|k| k != key);
        self.video_untile(&Tile::Stream(key.to_string()));
    }

    /// Directs regardés qui n'ont montré aucune image depuis
    /// `FIRST_PICTURE_WAIT` (jamais en pause, jamais le mien).
    pub fn stream_overdue(&self, now: Instant) -> Vec<String> {
        self.stream.overdue(now).into_iter().filter(|k| self.video.watching(k)).collect()
    }

    /// Temps avant la prochaine échéance d'attente d'image (pour un réveil
    /// unique) ; `None` quand rien n'attend.
    pub fn stream_deadline(&self, now: Instant) -> Option<Duration> {
        self.stream.deadline(now, |k| self.video.watching(k))
    }

    /// Abandonne les directs dont l'attente est échue : l'écoute s'arrête (op 19,
    /// donc plus de demandes d'image clé) et la clé est retenue pour proposer
    /// « Réessayer ». Rend les clés abandonnées.
    pub fn stream_give_up_overdue(&mut self, now: Instant) -> Vec<String> {
        let keys = self.stream_overdue(now);
        for k in &keys {
            self.video_stop_watching(k);
            self.video.gave_up.retain(|g| g != k);
            self.video.gave_up.push(k.clone());
            if self.video.gave_up.len() > GAVE_UP_KEPT {
                self.video.gave_up.remove(0);
            }
        }
        keys
    }

    pub(super) fn apply_stream(&mut self, e: super::stream::StreamEvent) {
        // STREAM_DELETE d'un direct abandonné : plus rien à réessayer.
        if let super::stream::StreamEvent::Delete { key, .. } = &e {
            self.video.gave_up.retain(|k| k != key);
        }
        if let Some((key, mine)) = self.stream.apply(e) {
            self.video_stream_ended(&key, mine);
        }
    }
}

/// Réveil de l'interface, appelable depuis n'importe quel fil.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Réveil de l'interface dans un délai (`request_repaint_after`).
pub type WakeAfter = Arc<dyn Fn(Duration) + Send + Sync>;

/// Plus petit intervalle entre deux réveils de la vidéo : 60 passes par seconde au plus.
const WAKE_FLOOR: Duration = Duration::from_micros(16_667);
/// Intervalle entre deux images d'une même source au-delà duquel la mesure repart de zéro.
const PERIOD_RESET: Duration = Duration::from_millis(250);

/// Image prête pour une texture : RGBA, alpha opaque, sans bourrage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    /// Un mot par pixel, soit ses quatre octets dans l'ordre rouge, vert,
    /// bleu, alpha : l'interface en fait une image d'egui sans le recopier
    /// (voir `convert::pixel_bytes`).
    pub pixels: Vec<u32>,
}

impl Rgba {
    /// Les octets de l'image, quatre par pixel.
    pub fn bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.pixels)
    }
}

/// Image YUV recopiée telle quelle, pour la conversion par la carte graphique
/// (`ui::video::gpu`) : 1,5 octet par pixel à téléverser au lieu de 4, et
/// aucun calcul de couleur sur le processeur.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Planes {
    /// Taille de la source.
    pub width: u32,
    pub height: u32,
    /// Taille de l'image rendue (la source, réduite pour tenir dans la tuile).
    pub out: (u32, u32),
    pub color: crate::video::convert::Color,
    /// Chrominance entrelacée (NV12) plutôt qu'en deux plans (I420).
    pub nv12: bool,
    /// Plan Y, `width * height`.
    pub y: Vec<u8>,
    /// NV12 : le plan UV entrelacé ; I420 : le plan U puis le plan V.
    pub c: Vec<u8>,
}

impl Planes {
    /// Recopie les plans de `f` dans les tampons déjà là (aucune allocation à
    /// une image de même taille que la précédente). `false` si `f` est en BGRA
    /// ou incohérente.
    pub fn fill(&mut self, f: &Frame, out: (u32, u32)) -> bool {
        if !f.is_consistent() || f.width == 0 || f.height == 0 {
            return false;
        }
        self.c.clear();
        let (y, nv12) = match &f.data {
            FrameData::I420 { y, u, v } => {
                self.c.extend_from_slice(u);
                self.c.extend_from_slice(v);
                (y, false)
            }
            FrameData::Nv12 { y, uv } => {
                self.c.extend_from_slice(uv);
                (y, true)
            }
            FrameData::Bgra(_) => return false,
        };
        self.y.clear();
        self.y.extend_from_slice(y);
        (self.width, self.height, self.out, self.nv12) = (f.width, f.height, out, nv12);
        // BT.601 à plage limitée, comme `to_rgba` : le même rendu sur les deux chemins.
        self.color = crate::video::convert::Color::default();
        true
    }
}

/// Ce qu'une tuile reçoit : une image RGBA prête, ou les plans YUV à convertir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Image {
    Rgba(Rgba),
    Planes(Planes),
}

/// Part de la source en dessous de laquelle la conversion reste sur le
/// processeur : la réduction y envoie moins d'octets que les plans entiers.
const GPU_MIN_SHARE_PERCENT: u32 = 70;

/// Chemin d'une image : vrai pour la conversion par la carte graphique. Il faut
/// que la carte soit disponible (rendu glow, programme créé), que l'image soit
/// YUV, qu'aucune moyenne 2 × 2 ne soit faite et que la taille rendue vaille au
/// moins 70 % de la source sur chaque axe. Grilles et petites tuiles restent sur
/// le processeur, qui y est meilleur.
pub fn gpu_route(src: (u32, u32), shown: (u32, u32), yuv: bool, gpu: bool) -> bool {
    if !gpu || !yuv || src.0 == 0 || src.1 == 0 {
        return false;
    }
    let (w, h) = fit(src, shown);
    crate::video::convert::halvings(src.0, src.1, w, h) == 0 && w * 100 >= src.0 * GPU_MIN_SHARE_PERCENT && h * 100 >= src.1 * GPU_MIN_SHARE_PERCENT
}

/// Le chemin carte est-il permis d'après l'environnement ? `FERROCORD_VIDEO_GPU` :
/// `1` l'impose, `0` l'interdit ; sans valeur, [`GPU_BY_DEFAULT`]. Pur : reçoit la valeur.
pub fn gpu_allowed(var: Option<&str>) -> bool {
    match var.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => GPU_BY_DEFAULT,
    }
}

/// Le chemin carte n'est pas actif par défaut : sa bascule dépend d'une mesure
/// (`docs/mesures.md`) qui reste à faire sur un direct de 1080p et de 1440p.
pub const GPU_BY_DEFAULT: bool = false;

#[derive(Default)]
struct Slot {
    /// Dessinée à la dernière image de l'interface.
    visible: bool,
    /// Taille affichée, en pixels physiques.
    shown: (u32, u32),
    generation: u64,
    image: Option<Image>,
    /// Tampon rendu par l'interface, réutilisé pour l'image suivante.
    spare: Vec<u32>,
    /// Plans rendus par l'interface, réutilisés pour l'image suivante.
    spare_planes: Planes,
    /// La carte n'a pas de case libre pour cette tuile : elle reste sur le
    /// processeur jusqu'à ce qu'une case se libère ou qu'elle quitte l'écran.
    no_gpu: bool,
    /// Arrivée de la dernière image, et intervalle moyen entre deux images
    /// (`None` tant que la cadence de la source n'est pas connue).
    last_push: Option<Instant>,
    period: Option<Duration>,
}

impl Slot {
    /// Une image arrive à `now` : la cadence de la source suit.
    fn note_arrival(&mut self, now: Instant) {
        self.period = match self.last_push.map(|t| now.saturating_duration_since(t)) {
            Some(dt) if dt >= Duration::from_millis(2) && dt < PERIOD_RESET => Some(self.period.map_or(dt, |p| (p * 3 + dt) / 4)),
            Some(dt) if dt >= PERIOD_RESET => None,
            _ => self.period,
        };
        self.last_push = Some(now);
    }
}

/// Ce que `push` fait du réveil de l'interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakePlan {
    /// Tout de suite.
    Now,
    /// À la fin de la fenêtre en cours.
    After(Duration),
}

/// Regroupe les réveils : le premier suit l'image sans attendre, les autres
/// attendent la fin d'une fenêtre (les 7/8 de la période de la source la plus
/// rapide, jamais sous 1/60 s), pour que quatre caméras déphasées ne fassent
/// pas quatre passes. Aucune image ne reste sans demande de réveil : une image
/// qui arrive pendant la fenêtre redemande la passe déjà prévue (l'interface
/// ne garde que la plus proche, la demande ne coûte presque rien), car une
/// passe plus précoce peut avoir servi la demande d'origine.
#[derive(Default)]
struct Pacer {
    /// Plus tôt qu'un nouveau réveil immédiat est permis.
    due: Option<Instant>,
    /// Passe déjà demandée, pas encore faite.
    scheduled: Option<Instant>,
}

impl Pacer {
    fn plan(&mut self, now: Instant, window: Duration) -> WakePlan {
        if self.scheduled.is_some_and(|s| now >= s) {
            self.scheduled = None;
        }
        if let Some(s) = self.scheduled {
            return WakePlan::After(s - now);
        }
        match self.due {
            Some(due) if now < due => {
                // La passe demandée à `due` compte comme un réveil : la fenêtre suivante court depuis elle.
                self.scheduled = Some(due);
                self.due = Some(due + window);
                WakePlan::After(due - now)
            }
            _ => {
                self.due = Some(now + window);
                WakePlan::Now
            }
        }
    }
}

#[derive(Default)]
struct SinkInner {
    slots: HashMap<Tile, Slot>,
    wake: Option<Wake>,
    wake_after: Option<WakeAfter>,
    pacer: Pacer,
    /// La carte graphique sait convertir (programme créé par l'interface).
    gpu: bool,
}

impl SinkInner {
    /// Aucune autre tuile affichée n'a reçu d'image récemment : une source
    /// seule n'est jamais retardée, l'arrivée en retard d'une image ne
    /// décale pas celles qui suivent.
    fn alone(&self, tile: &Tile, now: Instant) -> bool {
        self.slots.iter().all(|(t, s)| t == tile || !s.visible || s.last_push.is_none_or(|l| now.saturating_duration_since(l) >= PERIOD_RESET))
    }

    /// Fenêtre de regroupement : la période de la source la plus rapide parmi
    /// les tuiles affichées, jamais sous 1/60 s.
    fn window(&self) -> Duration {
        let fastest = self.slots.values().filter(|s| s.visible).filter_map(|s| s.period).min();
        fastest.map_or(WAKE_FLOOR, |p| (p / 8 * 7).max(WAKE_FLOOR))
    }
}

/// File d'images vers l'interface : une seule image en attente par tuile
/// (la plus récente), seulement pour les tuiles affichées. Une image d'une
/// tuile hors champ est jetée sans être convertie ; la conversion et la
/// réduction à la taille affichée se font sur le fil qui pousse (jamais
/// sur celui de l'interface).
#[derive(Clone, Default)]
pub struct VideoSink {
    inner: Arc<Mutex<SinkInner>>,
}

/// Définitions demandées aux autres selon la taille d'une tuile (16:9).
const LADDER: [(u32, u32); 6] = [(320, 180), (480, 270), (640, 360), (960, 540), (1280, 720), (1920, 1080)];

impl VideoSink {
    fn lock(&self) -> MutexGuard<'_, SinkInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_wake(&self, wake: Wake) {
        self.lock().wake = Some(wake);
    }

    /// Réveil différé : avec lui, les réveils des images sont regroupés
    /// (au plus un par période de la source la plus rapide, 60 par seconde
    /// au plus) ; sans lui, chaque image réveille.
    pub fn set_wake_after(&self, wake: WakeAfter) {
        self.lock().wake_after = Some(wake);
    }

    /// Nouvelle image pour cette tuile (fil du décodeur ou de la capture).
    pub fn push(&self, tile: Tile, frame: &Frame) {
        self.push_at(tile, frame, Instant::now());
    }

    fn push_at(&self, tile: Tile, frame: &Frame, now: Instant) {
        let (shown, mut buf, gpu) = {
            let mut g = self.lock();
            let gpu = g.gpu;
            let Some(slot) = g.slots.get_mut(&tile).filter(|s| s.visible) else { return };
            (slot.shown, std::mem::take(&mut slot.spare), gpu && !slot.no_gpu)
        };
        let (w, h) = fit((frame.width, frame.height), shown);
        let yuv = !matches!(frame.data, FrameData::Bgra(_));
        if gpu_route((frame.width, frame.height), shown, yuv, gpu) {
            // Grande tuile : les plans partent tels quels, la carte fait la conversion.
            let mut planes = {
                let mut g = self.lock();
                let Some(slot) = g.slots.get_mut(&tile).filter(|s| s.visible) else { return };
                slot.spare = buf;
                std::mem::take(&mut slot.spare_planes)
            };
            if !planes.fill(frame, (w, h)) {
                return;
            }
            self.deliver(&tile, Image::Planes(planes), now);
            return;
        }
        // Rapport ≤ ½ (grilles) : moyenne 2 × 2 des plans, répétée tant que la
        // taille affichée tient dans la moitié de l'image réduite ; cela garde les
        // traits fins (le texte d'un partage). Sinon la taille affichée, au plus
        // proche voisin (seuil provisoire, voir `convert::HALVE_AT`).
        let halved = crate::video::convert::halvings(frame.width, frame.height, w, h);
        let (w, h) = if halved > 0 {
            let (hw, hh) = crate::video::convert::halved_size(frame.width as usize, frame.height as usize, halved);
            (hw as u32, hh as u32)
        } else {
            (w, h)
        };
        if !to_rgba(frame, w, h, halved, &mut buf) {
            return;
        }
        self.deliver(&tile, Image::Rgba(Rgba { width: w, height: h, pixels: buf }), now);
    }

    /// Met l'image prête dans la case de la tuile (l'ancienne rend ses tampons) et réveille l'interface.
    fn deliver(&self, tile: &Tile, image: Image, now: Instant) {
        let tile = tile.clone();
        let (wake, after, plan) = {
            let mut g = self.lock();
            let Some(slot) = g.slots.get_mut(&tile).filter(|s| s.visible) else { return };
            match slot.image.replace(image) {
                Some(Image::Rgba(old)) => slot.spare = old.pixels,
                Some(Image::Planes(old)) => slot.spare_planes = old,
                None => {}
            }
            // Première image de la tuile : l'écran n'attend pas la fin d'une fenêtre.
            let first = slot.generation == 0;
            slot.generation += 1;
            slot.note_arrival(now);
            let (wake, after) = (g.wake.clone(), g.wake_after.clone());
            let plan = if after.is_none() || first || g.alone(&tile, now) {
                WakePlan::Now
            } else {
                let window = g.window();
                g.pacer.plan(now, window)
            };
            (wake, after, plan)
        };
        match (plan, wake, after) {
            (WakePlan::Now, Some(w), _) => w(),
            (WakePlan::After(d), _, Some(a)) => a(d),
            _ => {}
        }
    }

    /// Image plus récente que `seen` (génération), sortie de la file.
    pub fn take(&self, tile: &Tile, seen: u64) -> Option<(u64, Rgba)> {
        match self.take_image(tile, seen)? {
            (generation, Image::Rgba(img)) => Some((generation, img)),
            // Des plans ne passent pas par ici : ils restent en file.
            (_, planes) => {
                if let Some(slot) = self.lock().slots.get_mut(tile) {
                    slot.image = Some(planes);
                }
                None
            }
        }
    }

    /// Comme [`Self::take`], mais rend aussi les plans YUV de la conversion par la carte.
    pub fn take_image(&self, tile: &Tile, seen: u64) -> Option<(u64, Image)> {
        let mut g = self.lock();
        let slot = g.slots.get_mut(tile)?;
        if slot.generation <= seen {
            return None;
        }
        Some((slot.generation, slot.image.take()?))
    }

    /// Tampon d'une image téléversée, réutilisé pour la suivante.
    pub fn give_back(&self, tile: &Tile, pixels: Vec<u32>) {
        if let Some(slot) = self.lock().slots.get_mut(tile).filter(|s| s.visible) {
            slot.spare = pixels;
        }
    }

    /// Plans d'une image passée à la carte, réutilisés pour la suivante.
    pub fn give_back_planes(&self, tile: &Tile, planes: Planes) {
        if let Some(slot) = self.lock().slots.get_mut(tile).filter(|s| s.visible) {
            slot.spare_planes = planes;
        }
    }

    /// La réserve de la carte est pleine pour cette tuile : ses images repassent
    /// par le processeur jusqu'à [`Self::allow_gpu_again`] ou sa sortie de l'écran.
    pub fn deny_gpu(&self, tile: &Tile) {
        if let Some(slot) = self.lock().slots.get_mut(tile) {
            slot.no_gpu = true;
        }
    }

    /// Une case de la carte s'est libérée : les tuiles refusées peuvent réessayer.
    pub fn allow_gpu_again(&self) {
        for slot in self.lock().slots.values_mut() {
            slot.no_gpu = false;
        }
    }

    /// La carte graphique sait convertir : les grandes tuiles YUV envoient leurs plans.
    pub fn set_gpu(&self, on: bool) {
        self.lock().gpu = on;
    }

    /// Pixels du tampon en réserve pour la prochaine conversion de cette tuile.
    #[cfg(test)]
    pub fn spare_capacity(&self, tile: &Tile) -> usize {
        self.lock().slots.get(tile).map_or(0, |s| s.spare.capacity())
    }

    /// Tuiles dessinées à cette image et leur taille en pixels physiques ;
    /// les autres ne reçoivent plus rien et leur mémoire est rendue.
    pub fn show(&self, tiles: &[(Tile, (u32, u32))]) {
        let mut g = self.lock();
        g.slots.retain(|t, _| tiles.iter().any(|(x, _)| x == t));
        for (t, size) in tiles {
            let slot = g.slots.entry(t.clone()).or_default();
            slot.visible = true;
            slot.shown = *size;
        }
    }

    pub fn forget_all(&self) {
        self.lock().slots.clear();
    }

    /// Définition à demander pour cette tuile (flux reçus, lot M5) : la plus
    /// petite de l'échelle qui couvre la taille affichée ; `(0, 0)` pour une
    /// tuile hors champ (ne rien demander).
    pub fn wanted_quality(&self, tile: &Tile) -> (u32, u32) {
        let g = self.lock();
        match g.slots.get(tile).filter(|s| s.visible) {
            Some(s) => ladder(s.shown),
            None => (0, 0),
        }
    }

    /// Tuile affichée en ce moment.
    pub fn is_visible(&self, tile: &Tile) -> bool {
        self.lock().slots.get(tile).is_some_and(|s| s.visible)
    }
}

pub fn ladder((w, h): (u32, u32)) -> (u32, u32) {
    LADDER.iter().copied().find(|(lw, lh)| *lw >= w && *lh >= h).unwrap_or(LADDER[LADDER.len() - 1])
}

/// Taille de sortie : la source, réduite (jamais agrandie) pour tenir dans
/// `shown` en gardant ses proportions.
fn fit((sw, sh): (u32, u32), (mw, mh): (u32, u32)) -> (u32, u32) {
    if sw == 0 || sh == 0 || mw == 0 || mh == 0 || (sw <= mw && sh <= mh) {
        return (sw, sh);
    }
    let s = (f64::from(mw) / f64::from(sw)).min(f64::from(mh) / f64::from(sh));
    (((f64::from(sw) * s).round() as u32).max(1), ((f64::from(sh) * s).round() as u32).max(1))
}

/// Convertit `f` en RGBA `w`×`h` (plus proche voisin) dans `out` ; `false`
/// si l'image est incohérente (plans trop courts).
///
/// C'est le coût d'un direct regardé : une fois par image reçue. La boucle
/// d'origine, pixel par pixel avec une division et un `extend_from_slice`
/// chacun, prenait 22 ms pour une image de 1080p (57 % d'un cœur mesurés à
/// 30 images par seconde) ; celles de `convert`, vectorisées, 0,3 ms.
fn to_rgba(f: &Frame, w: u32, h: u32, halved: u32, out: &mut Vec<u32>) -> bool {
    use crate::video::convert::{Halved, I420, Nv12, bgra_to_rgba_into, frame_to_rgba_halved_into, i420_to_rgba_into, nv12_to_rgba_into, pixel_bytes};
    thread_local! {
        /// Plans réduits de moitié, gardés par fil : rien n'est alloué d'une image à l'autre.
        static HALVED: std::cell::RefCell<Halved> = std::cell::RefCell::default();
    }
    let (sw, sh) = (f.width as usize, f.height as usize);
    let (w, h) = (w as usize, h as usize);
    let bytes = pixel_bytes(out, w * h);
    if halved > 0 {
        return HALVED.with_borrow_mut(|work| frame_to_rgba_halved_into(f, halved, work, bytes).is_ok());
    }
    match &f.data {
        FrameData::Bgra(b) => bgra_to_rgba_into(sw, sh, b, w, h, bytes).is_ok(),
        // BT.601, plage réduite (ce que donnent les décodeurs H.264 courants).
        FrameData::I420 { y, u, v } => i420_to_rgba_into(I420 { width: sw, height: sh, y, u, v }, w, h, bytes).is_ok(),
        // Aperçu d'une caméra : lu tel quel, sans repasser par l'I420.
        FrameData::Nv12 { y, uv } => nv12_to_rgba_into(Nv12 { width: sw, height: sh, y, uv }, w, h, bytes).is_ok(),
    }
}

/// Mire animée (aperçu et tests) : bandes de couleur qui défilent avec
/// `step`, et un carré qui se déplace ; `seed` change les teintes.
pub fn test_pattern(width: u32, height: u32, step: u32, seed: u64) -> Frame {
    let (w, h) = (width.max(2) as usize, height.max(2) as usize);
    let mut px = Vec::with_capacity(w * h * 4);
    let bars: [[u8; 3]; 7] = [[192, 192, 192], [192, 192, 0], [0, 192, 192], [0, 192, 0], [192, 0, 192], [192, 0, 0], [0, 0, 192]];
    let shift = (seed % 7) as usize;
    let side = (h / 4).max(1);
    let bx = (step as usize * 3) % w.saturating_sub(side).max(1);
    let by = h / 2 - side / 2;
    for y in 0..h {
        for x in 0..w {
            let bar = ((x + step as usize * 2) * 7 / w + shift) % 7;
            let [r, g, b] = if (bx..bx + side).contains(&x) && (by..by + side).contains(&y) { [240, 240, 240] } else { bars[bar] };
            px.extend_from_slice(&[b, g, r, 255]);
        }
    }
    Frame { width: w as u32, height: h as u32, pts_us: u64::from(step) * 33_333, data: FrameData::Bgra(px) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::model::{Avatar, User};
    use crate::state::stream::{EndReason, StreamConnState, StreamEvent};
    use crate::state::voice::{VoiceCmd, VoiceEvent};
    use crate::state::Event;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ME: u64 = 1;
    const BOB: u64 = 2;
    const CAROL: u64 = 3;
    const G: u64 = 100;
    const VOC: u64 = 501;
    const OTHER: u64 = 502;

    fn state(user_id: u64, channel_id: u64, video: bool, stream: bool) -> VoiceState {
        VoiceState { user_id, guild_id: Some(G), channel_id, self_video: video, self_stream: stream, ..Default::default() }
    }

    fn upd(s: &mut Store, st: VoiceState) {
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: st.user_id, state: Some(st), session_id: None }));
    }

    fn store() -> Store {
        let mut s = Store::new();
        s.apply(Event::Ready { me: User { id: ME, name: "moi".into(), avatar: Avatar::default_for(ME) }, guilds: vec![], dms: vec![] });
        s.apply(Event::Voice(VoiceEvent::States(vec![state(BOB, VOC, true, false), state(CAROL, VOC, false, true)])));
        s.take_commands();
        s
    }

    fn in_call() -> Store {
        let mut s = store();
        // Dans le salon du serveur, appel établi (session et serveur vocal connus).
        s.voice.me = Some(crate::state::voice::MyVoice { guild_id: Some(G), channel_id: VOC });
        s.voice.conn = crate::state::voice::VoiceConnState::Joining;
        s.apply(Event::Voice(VoiceEvent::Server { guild_id: Some(G), endpoint: Some("v.example.invalid".into()), token: crate::state::voice::Secret::new("t".into()) }));
        s.apply(Event::Voice(VoiceEvent::StateUpdate { guild_id: Some(G), user_id: ME, state: Some(state(ME, VOC, false, false)), session_id: Some("sess".into()) }));
        s.take_commands();
        s
    }

    fn video_cmds(s: &mut Store) -> Vec<VideoCmd> {
        s.take_commands().into_iter().filter_map(|c| if let Cmd::Video(v) = c { Some(v) } else { None }).collect()
    }

    #[test]
    fn tiles_follow_voice_states() {
        let s = in_call();
        let tiles = s.call_tiles(VOC);
        let carol_key = stream_key(Some(G), VOC, CAROL);
        assert_eq!(
            tiles,
            vec![
                TileInfo { tile: Tile::Camera(BOB), user_id: BOB, kind: TileKind::Person { camera: true } },
                TileInfo { tile: Tile::Camera(CAROL), user_id: CAROL, kind: TileKind::Person { camera: false } },
                TileInfo { tile: Tile::Camera(ME), user_id: ME, kind: TileKind::Person { camera: false } },
                TileInfo { tile: Tile::Stream(carol_key), user_id: CAROL, kind: TileKind::Stream { watching: false, mine: false } },
            ]
        );
    }

    #[test]
    fn camera_needs_a_call_and_is_sent_once() {
        let mut s = store();
        assert!(!s.video_set_camera(true), "hors appel");
        let mut s = in_call();
        assert!(s.video_set_camera(true));
        assert!(!s.video_set_camera(true));
        assert_eq!(video_cmds(&mut s), vec![VideoCmd::SetCamera(true)]);
        assert!(s.call_tiles(VOC).iter().any(|t| t.tile == Tile::Camera(ME) && t.kind == TileKind::Person { camera: true }));
        assert!(s.video.sending());
        // Quitter l'appel éteint tout.
        s.voice_leave();
        assert!(!s.video.camera && !s.video.sending());
        assert_eq!(s.take_commands(), vec![Cmd::Voice(VoiceCmd::Leave)]);
    }

    #[test]
    fn share_creates_my_stream_and_stop_deletes_it() {
        let mut s = in_call();
        let q = Quality { width: 1280, height: 720, fps: 30 };
        assert!(s.video_start_share("ecran-1", "Écran 1", q, true));
        let key = stream_key(Some(G), VOC, ME);
        assert_eq!(video_cmds(&mut s), vec![VideoCmd::StartShare { source_id: "ecran-1".into(), quality: q, audio: true, stream_key: key.clone(), guild_id: Some(G), channel_id: VOC }]);
        assert_eq!(s.stream.get(&key).map(|c| (c.mine, &c.state)), Some((true, &StreamConnState::Requested)));
        assert!(s.call_tiles(VOC).iter().any(|t| t.tile == Tile::Stream(key.clone()) && t.kind == TileKind::Stream { watching: true, mine: true }));
        s.video_focus(Some(Tile::Stream(key.clone())));
        s.video_stop_share();
        assert_eq!(video_cmds(&mut s), vec![VideoCmd::Focus(Some(Tile::Stream(key.clone()))), VideoCmd::StopShare]);
        assert!(s.video.share.is_none() && s.video.focus.is_none() && s.stream.get(&key).is_none());
        // Discord ferme mon direct : le bandeau disparaît.
        s.video_start_share("ecran-1", "Écran 1", q, false);
        s.apply(Event::Stream(StreamEvent::Delete { key: key.clone(), reason: EndReason::StreamEnded }));
        assert!(s.video.share.is_none());
    }

    /// Autre source pendant un partage : le direct reste, rien ne part sur la passerelle (F23).
    #[test]
    fn changing_source_keeps_the_stream_open() {
        let mut s = in_call();
        let q = Quality { width: 1280, height: 720, fps: 30 };
        assert!(s.video_start_share("ecran-1", "Écran 1", q, true));
        let key = stream_key(Some(G), VOC, ME);
        video_cmds(&mut s);
        assert!(s.video_start_share("fenetre-7", "Bloc-notes", Quality::SOURCE_60, false));
        assert!(video_cmds(&mut s).is_empty(), "ni arrêt ni nouveau départ");
        let sh = s.video.share.clone().unwrap();
        assert_eq!((sh.source_id.as_str(), sh.name.as_str(), sh.quality, sh.audio, &sh.key), ("fenetre-7", "Bloc-notes", Quality::SOURCE_60, false, &key));
        assert_eq!(s.stream.get(&key).map(|c| c.mine), Some(true));
    }

    /// Changement de source refusé par la capture : le magasin revient à la source
    /// restée en service (nom compris), et la choisir de nouveau relance un essai.
    #[test]
    fn a_failed_source_change_brings_the_share_back_to_the_running_source() {
        use crate::state::video_link::VideoUp;
        let mut s = in_call();
        let q = Quality { width: 1280, height: 720, fps: 30 };
        assert!(s.video_start_share("screen:1", "Écran 1", q, true));
        assert!(s.video_start_share("window:7", "Bloc-notes", Quality::SOURCE_60, true));
        let fail = |s: &mut Store, wanted: (&str, Quality)| s.apply_video_up(VideoUp::SwitchFailed { why: "raté".into(), wanted: (wanted.0.into(), wanted.1), kept: ("screen:1".into(), q) });
        // Un choix plus récent que celui qui a échoué reste le bon.
        assert!(s.video_start_share("window:9", "Autre", q, true));
        assert_eq!(fail(&mut s, ("window:7", Quality::SOURCE_60)).as_deref(), Some("raté"));
        assert_eq!(s.video.share.as_ref().map(|x| x.source_id.as_str()), Some("window:9"));
        // La demande qui a échoué : retour à l'écran, avec son nom.
        assert!(s.video_start_share("window:7", "Bloc-notes", Quality::SOURCE_60, true));
        assert_eq!(fail(&mut s, ("window:7", Quality::SOURCE_60)).as_deref(), Some("raté"));
        let sh = s.video.share.clone().unwrap();
        assert_eq!((sh.source_id.as_str(), sh.name.as_str(), sh.quality), ("screen:1", "Écran 1", q));
        assert!(video_cmds(&mut s).iter().all(|c| !matches!(c, VideoCmd::StopShare)), "le direct reste ouvert");
        // Choisir de nouveau la source refusée : le magasin la redemande.
        assert!(s.video_start_share("window:7", "Bloc-notes", Quality::SOURCE_60, true));
        assert_eq!(s.video.share.as_ref().map(|x| x.source_id.as_str()), Some("window:7"));
    }

    #[test]
    fn watching_needs_a_live_stream_in_my_call() {
        let mut s = in_call();
        let carol = stream_key(Some(G), VOC, CAROL);
        assert!(!s.video_watch(&stream_key(Some(G), VOC, BOB)), "Bob n'est pas en direct");
        assert!(!s.video_watch("n'importe quoi"));
        assert!(s.video_watch(&carol));
        assert!(!s.video_watch(&carol), "déjà regardé");
        assert_eq!(video_cmds(&mut s), vec![VideoCmd::Watch { stream_key: carol.clone() }]);
        assert!(s.call_tiles(VOC).iter().any(|t| t.kind == TileKind::Stream { watching: true, mine: false }));
        // Carol arrête son direct : on ne le regarde plus.
        upd(&mut s, state(CAROL, VOC, false, false));
        assert!(!s.video.watching(&carol) && s.stream.get(&carol).is_none());
        upd(&mut s, state(CAROL, VOC, false, true));
        assert!(s.video_watch(&carol));
        s.video_stop_watching(&carol);
        assert_eq!(video_cmds(&mut s), vec![VideoCmd::Watch { stream_key: carol.clone() }, VideoCmd::StopWatching(carol.clone())]);
        // Direct plein : la fin est annoncée une fois.
        s.video_watch(&carol);
        s.apply(Event::Stream(StreamEvent::Delete { key: carol.clone(), reason: EndReason::Full }));
        assert!(!s.video.watching(&carol));
        assert_eq!(s.stream.take_ended(), Some((carol, EndReason::Full)));
    }

    #[test]
    fn moving_away_drops_focus_and_streams() {
        let mut s = in_call();
        let carol = stream_key(Some(G), VOC, CAROL);
        s.video_watch(&carol);
        s.video_focus(Some(Tile::Camera(BOB)));
        s.video_pop_out(Tile::Camera(CAROL));
        s.video_pop_out(Tile::Camera(CAROL));
        assert_eq!(s.video.popped, vec![Tile::Camera(CAROL)]);
        upd(&mut s, VoiceState { guild_id: Some(G), ..state(ME, OTHER, false, false) });
        assert!(s.video.focus.is_none() && s.video.watched().is_empty());
        s.video_pop_in(&Tile::Camera(CAROL));
        assert!(s.video.popped.is_empty());
    }

    #[test]
    fn sink_only_converts_visible_tiles_and_wakes_once_per_image() {
        let sink = VideoSink::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        sink.set_wake(Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        }));
        let bob = Tile::Camera(BOB);
        // Hors champ : rien n'est gardé, aucun réveil.
        sink.push(bob.clone(), &test_pattern(64, 36, 0, 1));
        assert!(sink.take(&bob, 0).is_none());
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
        assert_eq!(sink.wanted_quality(&bob), (0, 0));
        // Affichée à 32×18 : réduite à cette taille.
        sink.show(&[(bob.clone(), (32, 18))]);
        assert_eq!(sink.wanted_quality(&bob), (320, 180));
        sink.push(bob.clone(), &test_pattern(64, 36, 1, 1));
        sink.push(bob.clone(), &test_pattern(64, 36, 2, 1));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        let (generation, img) = sink.take(&bob, 0).unwrap_or_else(|| panic!("image"));
        assert_eq!((generation, img.width, img.height, img.pixels.len(), img.bytes().len()), (2, 32, 18, 32 * 18, 32 * 18 * 4));
        assert!(sink.take(&bob, generation).is_none(), "rien de neuf");
        sink.give_back(&bob, img.pixels);
        // Plus affichée : mémoire rendue.
        sink.show(&[]);
        assert!(!sink.is_visible(&bob));
        sink.show(&[(bob.clone(), (1000, 1000))]);
        assert_eq!(sink.wanted_quality(&bob), (1920, 1080));
        assert_eq!(ladder((641, 300)), (960, 540));
    }

    #[test]
    fn tile_at_half_or_less_averages_instead_of_dropping_lines() {
        let sink = VideoSink::default();
        let bob = Tile::Camera(BOB);
        // Lignes d'un point, une sur deux claire (comme le texte d'un partage).
        let (w, h) = (64usize, 36usize);
        let y: Vec<u8> = (0..h).flat_map(|r| vec![if r % 2 == 0 { 235 } else { 16 }; w]).collect();
        let frame = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y, u: vec![128; w * h / 4], v: vec![128; w * h / 4] } };
        // Tuile de 20 × 11 : rapport sous ½, moyenne 2 × 2 (moitié de la source).
        sink.show(&[(bob.clone(), (20, 11))]);
        sink.push(bob.clone(), &frame);
        let (_, img) = sink.take(&bob, 0).unwrap_or_else(|| panic!("image"));
        assert_eq!((img.width, img.height), (32, 18));
        assert!(img.bytes().chunks(4).all(|p| (100..160).contains(&p[0])), "un gris, pas une ligne sur deux");
        // Tuile de 48 × 27 : rapport entre ½ et 1, taille affichée gardée.
        sink.give_back(&bob, img.pixels);
        sink.show(&[(bob.clone(), (48, 27))]);
        sink.push(bob.clone(), &frame);
        let (_, img) = sink.take(&bob, 1).unwrap_or_else(|| panic!("image"));
        assert_eq!((img.width, img.height), (48, 27));
    }

    #[test]
    fn tile_under_a_quarter_averages_twice_so_the_card_never_skips_lines() {
        let sink = VideoSink::default();
        let bob = Tile::Camera(BOB);
        let (w, h) = (64usize, 36usize);
        let y: Vec<u8> = (0..h).flat_map(|r| vec![if r % 2 == 0 { 235 } else { 16 }; w]).collect();
        let frame = Frame { width: w as u32, height: h as u32, pts_us: 0, data: FrameData::I420 { y, u: vec![128; w * h / 4], v: vec![128; w * h / 4] } };
        // Tuile de 12 × 7 : rapport sous ¼, deux moyennes (16 × 9) ; avec une seule,
        // la carte réduirait 32 × 18 en 12 × 7 (plus de 2 : 1) et sauterait des lignes.
        sink.show(&[(bob.clone(), (12, 7))]);
        sink.push(bob.clone(), &frame);
        let (_, img) = sink.take(&bob, 0).unwrap_or_else(|| panic!("image"));
        assert_eq!((img.width, img.height), (16, 9));
        assert!(img.bytes().chunks(4).all(|p| (100..160).contains(&p[0])), "un gris, pas une ligne sur deux");
    }

    /// Passes demandées (instants distincts, en secondes) quand des images sont
    /// poussées aux instants donnés (ms) ; les tuiles de `tiles` sont affichées.
    /// Chaque image doit avoir demandé un réveil, au plus tard à la fin de la
    /// fenêtre en cours : aucune ne reste sans passe prévue.
    fn passes_of(pushes: &[(u64, Tile)], tiles: &[Tile]) -> Vec<f64> {
        let base = Instant::now();
        let sink = VideoSink::default();
        let log = Arc::new(Mutex::new(Vec::<Option<Duration>>::new()));
        let (now, later) = (log.clone(), log.clone());
        sink.set_wake(Arc::new(move || now.lock().unwrap_or_else(PoisonError::into_inner).push(None)));
        sink.set_wake_after(Arc::new(move |d| later.lock().unwrap_or_else(PoisonError::into_inner).push(Some(d))));
        sink.show(&tiles.iter().map(|t| (t.clone(), (32, 18))).collect::<Vec<_>>());
        let mut out = Vec::new();
        for (ms, tile) in pushes {
            sink.push_at(tile.clone(), &test_pattern(64, 36, 1, 1), base + Duration::from_millis(*ms));
            let asked: Vec<Option<Duration>> = log.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
            assert!(!asked.is_empty(), "l'image de {ms} ms n'a demandé aucun réveil");
            for delay in asked {
                let at = *ms as f64 / 1000.0 + delay.map_or(0.0, |d| d.as_secs_f64());
                // L'interface ne garde qu'un instant de passe : les demandes au même instant n'en font qu'une.
                if !out.iter().any(|p: &f64| (p - at).abs() < 1e-6) {
                    out.push(at);
                }
            }
        }
        out.sort_by(f64::total_cmp);
        out
    }

    #[test]
    fn staggered_sources_wake_the_interface_at_most_once_per_period() {
        let (bob, carol) = (Tile::Camera(BOB), Tile::Camera(CAROL));
        // Deux sources à 60 images par seconde, déphasées de 8 ms, pendant 2 s.
        let mut pushes = Vec::new();
        for i in 0..120u64 {
            pushes.push((i * 1000 / 60, bob.clone()));
            pushes.push((i * 1000 / 60 + 8, carol.clone()));
        }
        let passes = passes_of(&pushes, &[bob.clone(), carol.clone()]);
        assert!(passes.len() <= 2 * 60 + 4, "{} passes en 2 s (240 sans regroupement)", passes.len());
        assert!(passes.len() >= 60, "la vidéo continue d'avancer : {}", passes.len());
        // Chaque image a sa passe dans la période qui suit.
        for (ms, _) in &pushes {
            let t = *ms as f64 / 1000.0;
            assert!(passes.iter().any(|p| *p >= t - 1e-9 && *p <= t + 0.0170), "image de {ms} ms sans passe");
        }
        // Quatre caméras à 30 images par seconde, déphasées : au plus 30 passes par seconde et par période.
        let cams: Vec<Tile> = (10..14).map(Tile::Camera).collect();
        let mut pushes = Vec::new();
        for i in 0..60u64 {
            for (k, t) in cams.iter().enumerate() {
                pushes.push((i * 1000 / 30 + k as u64 * 8, t.clone()));
            }
        }
        let passes = passes_of(&pushes, &cams);
        assert!(passes.len() <= 2 * 37, "quatre sources, {} passes en 2 s", passes.len());
    }

    #[test]
    fn one_source_alone_is_never_delayed() {
        let bob = Tile::Camera(BOB);
        let pushes: Vec<(u64, Tile)> = (0..90u64).map(|i| (i * 1000 / 30, bob.clone())).collect();
        let passes = passes_of(&pushes, std::slice::from_ref(&bob));
        assert_eq!(passes.len(), pushes.len(), "une passe par image");
        for (p, (ms, _)) in passes.iter().zip(&pushes) {
            assert!((p - *ms as f64 / 1000.0).abs() < 1e-9, "réveil immédiat");
        }
    }

    /// Une source seule à 60 images par seconde, dont une image arrive en retard :
    /// chaque image a sa passe à l'instant même, la grille n'est pas décalée.
    #[test]
    fn a_late_image_of_a_lone_source_delays_none_after_it() {
        let bob = Tile::Camera(BOB);
        let mut pushes: Vec<(u64, Tile)> = (0..120u64).map(|i| (i * 1000 / 60, bob.clone())).collect();
        pushes[40].0 += 9;
        pushes[41].0 += 9;
        let passes = passes_of(&pushes, std::slice::from_ref(&bob));
        assert_eq!(passes.len(), pushes.len());
        for (p, (ms, _)) in passes.iter().zip(&pushes) {
            assert!((p - *ms as f64 / 1000.0).abs() < 1e-9, "image de {ms} ms retardée");
        }
    }

    /// Le premier cliché d'une tuile apparaît tout de suite, même quand d'autres
    /// sources tournent ; ensuite, quatre images dans une fenêtre font une passe
    /// immédiate et une passe différée.
    #[test]
    fn a_new_tile_shows_at_once_then_four_images_share_two_passes() {
        let tiles: Vec<Tile> = (10..14).map(Tile::Camera).collect();
        let mut pushes: Vec<(u64, Tile)> = tiles.iter().enumerate().map(|(k, t)| (k as u64, t.clone())).collect();
        let first = passes_of(&pushes, &tiles);
        assert_eq!(first.len(), 4, "première image de chaque tuile : aucune attente, {first:?}");
        pushes.extend(tiles.iter().enumerate().map(|(k, t)| (33 + k as u64 * 3, t.clone())));
        let passes = passes_of(&pushes, &tiles);
        assert_eq!(passes.len(), 4 + 2, "{passes:?}");
        assert!((passes[4] - 0.033).abs() < 1e-9);
        assert!(passes[5] > 0.033 && passes[5] <= 0.033 + 0.0290, "la dernière image attend la fin de la fenêtre : {passes:?}");
    }

    #[test]
    fn without_a_deferred_wake_every_image_wakes() {
        let sink = VideoSink::default();
        let n = Arc::new(AtomicUsize::new(0));
        let c = n.clone();
        sink.set_wake(Arc::new(move || {
            c.fetch_add(1, Ordering::Relaxed);
        }));
        let bob = Tile::Camera(BOB);
        sink.show(&[(bob.clone(), (32, 18))]);
        let base = Instant::now();
        for i in 0..4 {
            sink.push_at(bob.clone(), &test_pattern(64, 36, 1, 1), base + Duration::from_millis(i));
        }
        assert_eq!(n.load(Ordering::Relaxed), 4);
    }


    fn i420_4x4(seed: u8) -> Frame {
        Frame { width: 4, height: 4, pts_us: 0, data: FrameData::I420 { y: (0..16).map(|i| i + seed).collect(), u: (0..4).map(|i| 100 + i + seed).collect(), v: (0..4).map(|i| 200 + i + seed).collect() } }
    }

    fn nv12_4x4(seed: u8) -> Frame {
        Frame { width: 4, height: 4, pts_us: 0, data: FrameData::Nv12 { y: (0..16).map(|i| i + seed).collect(), uv: (0..8).map(|i| 50 + i + seed).collect() } }
    }

    #[test]
    fn gpu_route_only_for_large_yuv_tiles() {
        // 1080p affiché en 1080p : la carte.
        assert!(gpu_route((1920, 1080), (1920, 1080), true, true));
        // Affiché plus grand que la source : jamais agrandie, donc la source entière.
        assert!(gpu_route((1920, 1080), (3840, 2160), true, true));
        // Affiché en 640 × 360 : réduit, le processeur est meilleur.
        assert!(!gpu_route((1920, 1080), (640, 360), true, true));
        // Juste au-dessus et au-dessous de 70 % de la source.
        assert!(gpu_route((1920, 1080), (1400, 788), true, true));
        assert!(!gpu_route((1920, 1080), (1300, 731), true, true));
        // BGRA : le processeur ; carte absente (`rendu-wgpu`, programme refusé) : le processeur.
        assert!(!gpu_route((1920, 1080), (1920, 1080), false, true));
        assert!(!gpu_route((1920, 1080), (1920, 1080), true, false));
        assert!(!gpu_route((0, 0), (1920, 1080), true, true));
    }

    #[test]
    fn gpu_switch_follows_the_environment() {
        assert!(gpu_allowed(Some("1")));
        assert!(!gpu_allowed(Some("0")));
        assert_eq!(gpu_allowed(None), GPU_BY_DEFAULT);
        assert_eq!(gpu_allowed(Some("peut-être")), GPU_BY_DEFAULT);
    }

    #[test]
    fn planes_copy_i420_and_nv12_without_loss_and_reuse_their_buffers() {
        let mut p = Planes::default();
        let f = i420_4x4(0);
        assert!(p.fill(&f, (4, 4)));
        let FrameData::I420 { y, u, v } = &f.data else { unreachable!() };
        assert!(!p.nv12);
        assert_eq!((&p.y, &p.c[..4], &p.c[4..]), (y, &u[..], &v[..]));
        assert_eq!((p.width, p.height, p.out), (4, 4, (4, 4)));
        // Deuxième image de même taille : mêmes tampons, rien d'alloué.
        let (py, pc) = (p.y.as_ptr(), p.c.as_ptr());
        assert!(p.fill(&i420_4x4(7), (4, 4)));
        assert_eq!((p.y.as_ptr(), p.c.as_ptr()), (py, pc));
        assert_eq!(p.y[0], 7);
        // NV12 : le plan UV entrelacé est gardé tel quel.
        let f = nv12_4x4(3);
        assert!(p.fill(&f, (4, 4)));
        let FrameData::Nv12 { y, uv } = &f.data else { unreachable!() };
        assert!(p.nv12);
        assert_eq!((&p.y, &p.c), (y, uv));
        // BGRA ou plans trop courts : refusés, rien ne part à la carte.
        assert!(!p.fill(&Frame { width: 1, height: 1, pts_us: 0, data: FrameData::Bgra(vec![0; 4]) }, (1, 1)));
        assert!(!p.fill(&Frame { width: 4, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 4], u: vec![], v: vec![] } }, (4, 4)));
    }

    #[test]
    fn sink_sends_planes_to_the_card_only_where_it_wins() {
        let sink = VideoSink::default();
        let tile = Tile::Camera(BOB);
        sink.show(&[(tile.clone(), (4, 4))]);
        // Carte pas prête : le processeur convertit.
        sink.push(tile.clone(), &i420_4x4(0));
        assert!(matches!(sink.take_image(&tile, 0), Some((1, Image::Rgba(_)))));
        // Carte prête, grande tuile YUV : les plans partent tels quels.
        sink.set_gpu(true);
        sink.push(tile.clone(), &nv12_4x4(1));
        let Some((2, Image::Planes(p))) = sink.take_image(&tile, 1) else { panic!("des plans étaient attendus") };
        assert!(p.nv12 && p.out == (4, 4));
        // `take` (images RGBA) ne vole pas des plans en attente.
        sink.give_back_planes(&tile, p);
        sink.push(tile.clone(), &i420_4x4(2));
        assert!(sink.take(&tile, 2).is_none());
        assert!(matches!(sink.take_image(&tile, 2), Some((3, Image::Planes(_)))));
        // Tuile réduite : retour au processeur, même carte prête.
        sink.show(&[(tile.clone(), (1, 1))]);
        sink.push(tile.clone(), &i420_4x4(3));
        assert!(matches!(sink.take_image(&tile, 3), Some((4, Image::Rgba(_)))));
        // BGRA : le processeur.
        sink.show(&[(tile.clone(), (4, 4))]);
        sink.push(tile.clone(), &Frame { width: 4, height: 4, pts_us: 0, data: FrameData::Bgra(vec![9; 64]) });
        assert!(matches!(sink.take_image(&tile, 4), Some((5, Image::Rgba(_)))));
        // Carte coupée (échec du shader ou du rendu) : le processeur.
        sink.set_gpu(false);
        sink.push(tile.clone(), &nv12_4x4(4));
        assert!(matches!(sink.take_image(&tile, 5), Some((6, Image::Rgba(_)))));
    }

    #[test]
    fn tile_denied_a_card_slot_falls_back_to_the_cpu() {
        let sink = VideoSink::default();
        sink.set_gpu(true);
        let tile = Tile::Camera(BOB);
        sink.show(&[(tile.clone(), (4, 4))]);
        sink.push(tile.clone(), &i420_4x4(0));
        let Some((1, Image::Planes(p))) = sink.take_image(&tile, 0) else { panic!("des plans étaient attendus") };
        sink.give_back_planes(&tile, p);
        sink.deny_gpu(&tile);
        sink.push(tile.clone(), &i420_4x4(1));
        assert!(matches!(sink.take_image(&tile, 1), Some((2, Image::Rgba(_)))));
        // Une case se libère : la tuile réessaie la carte.
        sink.allow_gpu_again();
        sink.push(tile.clone(), &i420_4x4(2));
        assert!(matches!(sink.take_image(&tile, 2), Some((3, Image::Planes(_)))));
        // Refusée puis sortie de l'écran : le refus est oublié.
        sink.deny_gpu(&tile);
        sink.show(&[]);
        sink.show(&[(tile.clone(), (4, 4))]);
        sink.push(tile.clone(), &i420_4x4(3));
        assert!(matches!(sink.take_image(&tile, 0), Some((_, Image::Planes(_)))));
    }

    #[test]
    fn planes_returned_by_the_card_serve_the_next_image() {
        let sink = VideoSink::default();
        sink.set_gpu(true);
        let tile = Tile::Camera(BOB);
        sink.show(&[(tile.clone(), (4, 4))]);
        sink.push(tile.clone(), &i420_4x4(0));
        let Some((_, Image::Planes(p))) = sink.take_image(&tile, 0) else { panic!() };
        let ptr = p.y.as_ptr();
        sink.give_back_planes(&tile, p);
        sink.push(tile.clone(), &i420_4x4(1));
        let Some((_, Image::Planes(p))) = sink.take_image(&tile, 1) else { panic!() };
        assert_eq!(p.y.as_ptr(), ptr, "les mêmes tampons : aucune allocation par image");
    }
    #[test]
    fn conversions_are_correct_and_reject_short_planes() {
        let mut out = Vec::new();
        // I420 2×2 : blanc (Y 235), noir (Y 16), U = V = 128.
        let f = Frame { width: 2, height: 2, pts_us: 0, data: FrameData::I420 { y: vec![235, 16, 235, 16], u: vec![128], v: vec![128] } };
        let bytes = |out: &Vec<u32>| bytemuck::cast_slice::<u32, u8>(out).to_vec();
        assert!(to_rgba(&f, 2, 2, 0, &mut out));
        assert_eq!(&bytes(&out)[..8], &[255, 255, 255, 255, 0, 0, 0, 255]);
        // Rouge pur BT.601 : Y 81, U 90, V 240.
        let red = Frame { width: 2, height: 2, pts_us: 0, data: FrameData::I420 { y: vec![81; 4], u: vec![90], v: vec![240] } };
        assert!(to_rgba(&red, 1, 1, 0, &mut out));
        let px = bytes(&out);
        assert!(px[0] > 250 && px[1] < 5 && px[2] < 5, "{px:?}");
        let short = Frame { width: 4, height: 4, pts_us: 0, data: FrameData::I420 { y: vec![0; 4], u: vec![], v: vec![] } };
        assert!(!to_rgba(&short, 4, 4, 0, &mut out));
        let bgra = Frame { width: 1, height: 1, pts_us: 0, data: FrameData::Bgra(vec![1, 2, 3, 4]) };
        assert!(to_rgba(&bgra, 1, 1, 0, &mut out));
        assert_eq!(bytes(&out), vec![3, 2, 1, 255]);
        assert!(!to_rgba(&bgra, 0, 1, 0, &mut out), "taille nulle");
        assert_eq!(fit((1920, 1080), (480, 480)), (480, 270));
        assert_eq!(fit((320, 180), (1920, 1080)), (320, 180), "jamais agrandie");
    }
}
