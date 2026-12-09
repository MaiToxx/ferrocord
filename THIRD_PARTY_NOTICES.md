# Éléments repris de projets tiers

Ferrocord est publié sous sa propre licence ; les passages ci-dessous sont
adaptés de projets sous licence libre, avec leur attribution. Ce fichier est
aussi montré dans Paramètres > À propos.

## Tableau des passages repris

| Fichier de Ferrocord | Fichier source | Modifications |
|---|---|---|
| `src/video/capture/screen.rs` (`request_access`) | Serein, `crates/discord-voice/src/screen/capture_windows.rs` | Demande d'autorisation de capture de Windows 11 : attente bornée par un délai, refus net classé en `CaptureError::ScreenDenied`, interface absente ou réponse indécise laissées à l'ouverture de la capture. |
| `src/ui/voice/ping.rs` | Serein, `crates/ui/src/voice_latency.rs` | Dernières mesures de latence et graphique (axe à la centaine supérieure, au moins 100 ms) adaptés au thème de Ferrocord ; l'historique vit dans `state::voice` (`PingHistory`), libellés réécrits. |
| `src/net/stream_preview.rs` | Serein, `crates/discord-api/src/lib.rs` (`stream_preview_url`) | Validation de l'adresse d'aperçu d'un direct (hôtes du CDN, clé du direct, empreinte hexadécimale, taille, caractères de contrôle) reprise, avec des essais réécrits. |
| `src/net/restrictions.rs` | Serein, `crates/discord-api/src/restrictions.rs` | Freins sur les codes 40002, 40003, 40004 et 50007 repris et adaptés à `reqwest::Method`, `std::time::Instant` et aux problèmes de Ferrocord ; arrêt du compte levé par une reconnexion demandée, tables bornées, essais réécrits. |
| `src/video/capture/cursor.rs` | RustCord, `crates/voice/src/screen/cursor_windows.rs` | Pointeur système composé dans les images après la réduction, sur le tampon de sortie ; poignées gardées en entiers (sans `unsafe impl Send`) ; forme rastérisée une fois par poignée puis remise à l'échelle de la réduction ; position rapportée à l'écran ou à la fenêtre partagés. |
| `src/voice/sante.rs` | RustCord, `crates/voice/src/health.rs` | Compteurs atomiques à libellés français, rapporteur appelé depuis la boucle de connexion existante (une ligne au journal toutes les 30 s si un compteur a bougé, une en fin d'appel) ; compteurs propres à Ferrocord. |
| `src/state/voice.rs` (`volume_gain`) | Serein, `crates/discord-voice/src/limiter.rs` | Courbe du curseur de volume (-50 dB à 0 dB, puis jusqu'à +6 dB) reprise seule ; 100 % rendu exact, essais réécrits. |
| `src/net/voice/video/pacer.rs` | Serein, `crates/discord-voice/src/video.rs` (`Pacer`) | File d'étalement des paquets vidéo : échéance sans blocage, crédit initial, rattrapage borné à 100 ms, crédit de réparation pour les renvois, abandon après 500 ms sans progrès ; adaptée aux paquets de Ferrocord, débit d'étalement en octets par seconde fourni par la connexion, file d'images successives et abandon au-delà d'une seconde d'envoi en attente. |
| `src/platform/badge.rs` | Serein, `crates/platform/src/badge.rs` | Pastille du bouton de la barre des tâches : `ITaskbarList3` initialisée puis `SetOverlayIcon`, icône nulle pour un compte nul, icône détruite après la pose ; l'image 16 × 16 et ses chiffres sont dessinés par Ferrocord (`desk::icon`). |
| `src/net/voice/video/feedback.rs`, `src/net/voice/video/transport_feedback.rs`, `src/net/voice/rtp.rs` (`transport_sequence`) | Serein, `crates/discord-voice/src/video_feedback.rs`, `transport_feedback.rs` et `crypto.rs` | Rapports de réception (RFC 3550 : pertes, gigue, LSR, DLSR), retour de transport (RTPFB, FMT 15, historique borné) et lecture du numéro de l'extension 5 ; adaptés au suivi des flux de Ferrocord (paquets RTCP rendus en clair, envoi par la minuterie vidéo, aucune source pour un flux non regardé), compteur d'abandons retiré, essais réécrits. |
| `src/ui/bidi.rs` | Serein, `crates/ui/src/rtl.rs` | Idée seule : découpe des passages aux frontières d'écriture forte, ordre visuel ligne par ligne après la coupure dans l'ordre logique, côté du curseur selon la direction du glyphe, bornes de taille. Code propre à Ferrocord, sur `unicode-bidi` ; aucune fonction reprise. |
| `src/state/offline.rs` | Serein, `crates/client-core/src/startup_cache.rs` et `crates/local-store/src/lib.rs` | Idée seule : parties gardées au démarrage (relations, présences sans activités, réglages de notification), bornes par message. Code propre à Ferrocord. |
| `src/voice/video.rs` (fil d'envoi) | Serein, `crates/discord-voice/src/screen.rs` | Idée seule : pas d'encodage quand la file vers la connexion est pleine. |
| `src/net/voice/conn.rs` (`bind_udp`, `ws_send`) | RustCord, `crates/voice/src/stream.rs` et `transport.rs` | Tailles des tampons de la socket UDP (réécrites avec `socket2`) et délai de 5 s sur l'envoi WebSocket, dépassement traité comme une perte de connexion. |
| `src/voice/teardown.rs` | Serein, `crates/discord-voice/src/teardown.rs` | Compteur des fils médias et attente bornée de leur fin avant la sortie, repris tel quel (noms de fonctions, essai) ; commentaires réécrits en français, décompte protégé contre un retrait en trop. |
| `src/audio/engine/mix.rs` (`Ramp`) | Serein, `crates/discord-voice/src/limiter.rs` | Gain glissé sur une trame de 20 ms au lieu d'une marche, réécrit pour le moteur de Ferrocord : rampe tenue d'une tranche à l'autre (le périphérique rend des tranches de longueur quelconque), départ à zéro pour une voix réentendue, volume de sortie compris. Le limiteur de Ferrocord est conservé, remonte désormais selon le temps et place les valeurs non finies à zéro. |
| `src/audio/engine/jitter.rs` (rattrapage), `src/voice/sante.rs` (compteurs du son) | RustCord, `crates/voice/src/audio.rs` et `health.rs` | Retard de lecture rattrapé sur des trames silencieuses d'abord, parole rognée seulement au-delà d'un second seuil ou si elle est presque muette une fois décodée ; trames rognées, masquées et manques de lecture comptés. Code propre à Ferrocord, idées et libellés repris. |
| `src/net/captcha.rs` | Serein, `crates/client-core/src/captcha.rs` et `crates/discord-api/src/lib.rs` (`invite_captcha`) | Défi hCaptcha lu dans le refus de Discord, valeurs bornées et effacées à la libération, `Debug` masqué, durée de vie de 300 s comptée dès l'arrivée, en-têtes de rejeu posés une seule fois ; autres services refusés. |
| `src/net/login.rs`, `src/state/login.rs` | Serein, `crates/discord-api/src/login.rs` | Connexion par identifiant et mot de passe puis A2F (application, SMS, code de secours) : empreinte lue dans `/experiments` et envoyée une fois, corps et réponses dans des tampons effacés, tailles bornées, refus réduits à des cas fixes (jamais le texte de Discord), aucune nouvelle tentative sur un 429. |
| `src/platform/captcha.rs`, `captcha.html`, `captcha.js` | Serein, `crates/platform/src/captcha.rs`, `captcha.html`, `captcha.js` | Vue WebView2 temporaire pour le défi : page et protocole propres à Ferrocord, capacité aléatoire par vue, une seule origine admise, couleurs et textes de Ferrocord, vue lâchée dès le résultat. |
| `src/ui/captcha.rs`, `src/ui/login_form.rs` | Serein, `apps/desktop/src/captcha.rs` et `native_login.rs` | Fenêtre de vérification partagée (connexion, QR code, serveur rejoint, demande d'ami, message privé) et formulaire de connexion de Ferrocord : mot de passe dans un tampon effacé, historique d'annulation vidé, une tentative à la fois. |
| `src/platform/idle.rs` (`session_locked`) | Serein, `crates/platform/src/idle.rs` | Lecture du verrouillage de la session par `WTSQuerySessionInformationW` (`WTSSessionInfoEx`, drapeau de verrouillage) ; la tâche d'inactivité de Ferrocord (`src/net/idle.rs`) en tire deux seuils (absent, inactif) et ne passe jamais inactif pendant un appel. |
| `src/platform/media_timer.rs` | Serein, `crates/platform/src/media_timer.rs` | Résolution de minuterie à 1 ms et sortie de l'économie d'énergie du processus, comptées par référence ; comptage séparé des appels système (trait) pour être essayé sans Windows. Pas encore branché sur l'appel : voir `docs/mesures.md`. |
| `src/desk/system.rs` (`blocked_by`) | Serein, `crates/platform/src/notifications.rs` | Lecture du réglage de Windows sur les notifications de l'application (`ToastNotifier::Setting`) ; toute erreur, dont `0x80070490` (entrée absente), compte comme « non bloqué ». |
| `src/net/idle.rs`, `src/state/usersettings/schema.rs` (`Key::AfkTimeout`) | RustCord, `apps/rustcord/src/presence.rs` | Idée seule : l'indicateur `afk` de l'op 3 suit le délai d'inactivité des notifications push du compte, distinct du passage à « inactif ». Aucun code, aucun délai par défaut repris ; le numéro du champ (`voice_and_video.afk_timeout`) vient des définitions publiques nommées en tête de `schema.rs`. |
| `src/net/external_assets.rs`, `src/state/rpc.rs` (`valid_external_url`, cache des images par adresse) | Serein, `crates/discord-api/src/external_assets.rs` et `apps/desktop/src/game_activity.rs` | Règles de l'adresse d'image (`https://`, 1 024 octets, ni contrôle, ni espace, ni `@`, chemin non vide), `POST /applications/{id}/external-assets` et petit cache de huit entrées (application, adresse → chemin `mp:`) ; réponse bornée à 8 Kio, résultat rangé dans le magasin, essais réécrits. |
| `src/state/chat_link.rs` (`parse`) | Serein, `crates/ui/src/markdown.rs` (`discord_chat_link`) | Reconnaissance des adresses de salon et de message du client web : https seulement, huit hôtes sans tenir compte de la casse, `:443` toléré, route lue avant tout décodage, `%xx` mal formés et identifiants avec zéro initial refusés, une seule barre finale ; hôtes, refus et essais repris, noms et commentaires réécrits. Les règles de la pastille (`channel_pill.rs`) et le cache du tag (`client-core/src/profile.rs`) sont des idées seules, réécrites. |
| `src/game_pick.rs` (`proposable`) | Serein, `apps/desktop/src/registered_games.rs` | Idée seule : programmes en cours sans doublon, sans assistants du système, triés par nom ; liste d'exclusion et code réécrits. |
| `src/rpc/proto.rs` (`SUBSCRIBE`, `UNSUBSCRIBE`) | RustCord | Idée seule : accusé de réception sans effet pour les abonnements aux événements d'activité. Aucun code ni valeur repris. |
| `src/audio/dsp/dfn/` (`mod.rs`, `net.rs`, `dsp.rs`, `weights.rs`, `dfn3.f16`, `tests/fixtures/dfn_reference.f32`), `src/audio/dsp/dfn/stage.rs` (`Budget`) | Serein, `crates/deepfilternet` (réseau DeepFilterNet3 en Rust pur, poids, essai de référence) et `crates/discord-voice/src/audio/echo.rs` (`Budget`) | Portage repris : passe avant, trames et gains spectraux, essai de la sortie de référence. Poids arrondis en demi-précision (4,27 Mo au lieu de 8,5 Mo) et convertis en `f32` à l'activation du plugin ; réseau qui possède ses poids au lieu de les lire dans l'exécutable ; `Budget` repris tel quel, branché sur un fil de traitement propre à Ferrocord (file bornée, repli sur RNNoise sans trou). Commentaires et essais réécrits. |
| `src/video/capture/dshow.rs`, `src/video/capture/mod.rs` (`merge_cameras`) | Serein, `crates/discord-voice/src/camera/windows/directshow.rs` et `camera/windows.rs` | Caméras virtuelles déclarées seulement auprès de DirectShow : graphe SampleGrabber et NullRenderer, entrée bornée à 1080p, RGB24 vérifié avant toute lecture ; adapté à la capture de Ferrocord (fil à part qui possède son COM, images BGRA réduites par `pixels.rs`, mode choisi par `closest_format`, cadence propre) ; listes Media Foundation et DirectShow fusionnées par nom, identifiants préfixés `mf:` et `dshow:`, essais réécrits. |
| `src/state/notify.rs` (`PttCues`, `open_channel_cue`), `src/audio/sons/discord.rs` (table des adresses et empreintes) | Serein, `apps/desktop/src/notification_runtime.rs` (`PttCues`, choix de `current-channel`) et `assets/sounds/README.md` | Portions © 2026 Serein contributors, MIT. États de début et de fin d'appuyer-pour-parler (aucun son quand l'appel finit ou que le mode change pendant l'appui, aucune répétition tant que la touche est tenue), son du salon ouvert au lieu de celui de message, adaptés aux types et aux règles de notification de Ferrocord, essais réécrits. Seuls les noms, adresses et empreintes SHA-256 de la notice des sons sont repris : aucun fichier de son, ni octet de son, n'est dans Ferrocord (les sons de Discord sont téléchargés sur le PC de l'utilisateur, à l'usage). |
| `src/voice/video.rs` (`Sending::switch`) | Serein, `crates/discord-voice/src/screen.rs` (`prepare_live_change`) | Idée seule : la nouvelle capture est prête avant la bascule, même horloge, image clé, repli sur l'ancienne source en cas d'échec ; réécrit sur le chemin de réouverture de Ferrocord. |
| `src/video/codec/dxva.rs`, `src/video/codec/mf.rs` (`MfDecoder::h264`), `src/video/codec/mf_reader.rs`, `src/voice/video.rs` (`fall_back_to_software`) | Serein, `crates/platform/src/video/media_foundation.rs` (`dxgi_manager`), `crates/platform/src/video/live_windows.rs` (`hardware`), `crates/discord-voice/src/video_receive.rs` | Décodage H.264 par la carte graphique (DXVA) : périphérique Direct3D 11 matériel rendu multifil et enveloppé dans un gestionnaire DXGI, repris et adapté aux types de `windows` 0.62.2 ; transformée qui refuse le gestionnaire : décodage sur le processeur ; lecteur des fichiers joints rouvert sans gestionnaire si l'ouverture échoue. Repli par participant sur une image clé en échec : idée seule, réécrite. Même gestionnaire donné aux décodeurs VP9 et AV1 des extensions (`MfDecoder::vpx`), avec repli silencieux sur le processeur. |
| `src/state/stream.rs`, `src/net/voice/video/recv.rs` | Serein, `apps/desktop/src/watch.rs` (`FIRST_PICTURE_TIMEOUT`), `crates/discord-voice/src/video_reorder.rs` (`observe_repair`) | Idée seule : abandon d'un direct regardé sans image au bout de 30 s, et mesure du délai des réparations pour régler la relance des NACK. Code et règles propres à Ferrocord (RTX seuls comptés, bornes de 30 à 160 ms). |
| `src/voice/sync.rs`, `src/net/voice/video/rtcp.rs` (`SrFilter`) | Serein, `crates/discord-voice/src/stream_sync.rs`, `presentation.rs` et `video_playout.rs` | Idée seule : le son mène, les rapports d'émetteur relient les horodatages du son (48 kHz) et de l'image (90 kHz) à une même heure NTP ; validation des rapports (SSRC vue, NTP croissant, écart RTP de 10 s, âge de 30 s), bornes de présentation (500 ms d'avance, 250 ms de retard, phase de 100 ms par rapport), enveloppe de gigue de 60 à 240 ms (+100 ms/s, -2 ms/s). Code écrit à neuf sur les types de Ferrocord, aucune fonction reprise. |
| `src/audio/io/mic.rs` (`Downmix`, `Resampler`) | RustCord, `crates/voice/src/mic.rs` | Mono des canaux qui portent la voix (décision toutes les 100 ms, canal 30 dB plus bas ou en opposition de phase écarté) et rééchantillonneur polyphasé en sinus cardinal fenêtré de Kaiser, pour la capture seulement (aucun à 48 kHz) : commentaires en français, tampon de sortie dimensionné par `max_output`, traitement d'un bloc (`process_block`), essais adaptés (images à 55 dB au moins sous la voix). |
| `src/net/raw.rs` (`Patch`) | Serein, `crates/model/src/lib.rs` | Désérialisation propre à `edited_timestamp`, où une forme inattendue vaut « absent », au lieu de l'impl Deserialize générique. |
| `src/audio/engine/codec.rs` (`VoiceEncoder::set_bitrate`) | Serein, `crates/discord-voice/src/microphone.rs` | Idée et réglages : débit de l'encodeur changé entre deux trames sans le recréer, débit variable contraint, bornes du débit du salon ; réécrit pour `opus` 0.4 et le moteur de Ferrocord, essais réécrits. |
| `src/audio/dsp/webrtc.rs` (écho) | RustCord, `crates/voice/src/echo.rs` | Enveloppe de l'annulation d'écho AEC3 de WebRTC par la crate `sonora` (mono 48 kHz, blocs de 10 ms, tampon de travail préalloué) et appel d'essai ; ajouts propres à Ferrocord : appels contenus (panique ou erreur rendue en panne), repli sur la chaîne maison, micro à zéro gardé à zéro, mesures pour la ligne de santé, essais refaits sur l'anneau de référence. |
| `src/audio/dsp/webrtc.rs` (bruit, gain) | Serein, `crates/discord-voice/src/audio/echo.rs` | Suppression de bruit de WebRTC dans l'instance de l'AEC3 et gain automatique AGC2 (plafonné à 20 dB, gain initial 0 dB) dans une seconde instance, valeurs non finies ramenées à zéro et signal borné ; ni DeepFilterNet ni sélection automatique, niveau de bruit fixe, instance de gain créée à la demande. |
| `src/images/thumbhash.rs` | Serein, `crates/ui/src/thumbhash.rs` (format et algorithme : ThumbHash d'Evan Wallace) | Décodeur d'empreinte ThumbHash en image floue d'au plus 32 × 32 pixels, adapté à `egui::ColorImage` : longueur bornée à 64 octets, commentaires et essais en français. |
| `src/images/palette.rs` | RustCord (idée seule, aucun code repris) | Couleur dominante d'un avatar par coupe médiane (algorithme public, MMCQ), code écrit pour Ferrocord. |
| `src/state/markdown/highlight.rs` | Serein, `crates/ui/src/highlight.rs` | Coloration syntaxique bornée (24 langages, 13 classes, un seul balayage, sans expressions rationnelles) ; indentation en espaces, en-tête et une partie des commentaires en français (le reste est resté en anglais), jonction avec les morceaux du document dans `syntax.rs`, couleurs déduites des jetons de thème existants ; `ps1`, `powershell`, `ps` et `conf` ajoutés aux alias. |
| `src/ui/search_dates.rs` | Serein, `crates/ui/src/search_date_picker.rs` | Grille mensuelle (jours de la semaine, mois précédent et suivant) ; réécrite avec `chrono` et les jetons de Ferrocord, navigation au clavier et insertion du jour dans le champ de recherche. |
| `src/ui/scroll.rs` (défilement au clic du milieu) | Serein, `crates/ui/src/scroll.rs` | Zone morte de 15 points qui ne fait que bloquer, vitesse `0,11 · d^2,2` plafonnée à 48 000 points par seconde, machine de session (clic simple continu, appui glissé arrêté au relâchement, arrêt sur Échap, molette, autre clic ou perte du focus) ; démarrage refusé sous une autre couche et sur un passage cliquable, aucune image demandée au repos, poussée de la liste comme une molette. |
| `src/ui/emoji_card.rs` | Serein, `crates/ui/src/emoji_details.rs` | Idée seule : nom court `:nom:` et source de l'emoji cherchée dans les serveurs rejoints déjà chargés ; carte, textes et dessin propres à Ferrocord. |
| `src/state/emoticons.rs` | Serein, `crates/ui/src/emoticons.rs` | Conversion des émoticônes isolées à l'envoi (jetons entiers séparés par des blancs ; code en ligne et blocs, même non fermés, adresses, `<:nom:id>` et `:)` épargnés ; suites de backticks indexées en un passage) reprise avec sa table et ses essais, adaptée au style de Ferrocord, essais ajoutés (temps linéaire, mention). |
| `src/platform/clipboard_files.rs` (`files_on_clipboard`) | Serein, `apps/desktop/src/clipboard.rs` | Idée et bornes : liste de fichiers du presse-papiers lue avant le texte et l'image, dix fichiers au plus, chemins absolus de 4096 octets au plus ; code propre à Ferrocord. |
| `src/platform/save.rs` (`safe_file_name`) | Serein, `crates/platform/src/save.rs` (`safe_filename`) | Portions © 2026 Serein contributors, MIT. Nom de fichier sûr (caractères interdits, 120 caractères, points et blancs de bord, noms réservés de Windows `CON`, `PRN`, `AUX`, `NUL`, `COM0` à `COM9`, `LPT0` à `LPT9` et leurs exposants préfixés de `_`) repris et adapté (dernier segment de chemin, fin d'adresse retirée, texte de repli au choix), essais réécrits ; écriture par fichier voisin renommé : idée de `publish_new`, réécrite (Ferrocord remplace le fichier, l'utilisateur ayant accepté dans la boîte). |
| `src/net/cdn.rs` (`fetch_to`), `src/ui/attachments.rs`, `src/net/gateway.rs` (fermetures de protocole), `src/install/update/manifest.rs` (historique des notes) | Serein, `apps/desktop/src/downloads.rs`, `crates/discord-gateway/src/lib.rs` (`close_action`), `apps/desktop/src/updater.rs` (`release_log`) | Idées seules : téléchargement explicite des pièces jointes dans un fichier partiel plafonné, arrêt de la connexion sur les fermetures 4001 à 4005 (Ferrocord garde deux reprises et s'arrête à la troisième de suite), liste des versions entre celle qui tourne et la plus récente (ici dans le manifeste signé). Code propre à Ferrocord. |
| `src/net/upload.rs` (`attempt_staged`, `parse_reservation`), `src/net/cdn.rs` (`CdnHosts::check_upload`) | Serein, `crates/discord-api/src/upload.rs` | Déroulé réservation, dépôt et message, contrôles de la réponse et de l'hôte de dépôt, plafonds ; réécrits pour la file d'envoi, le limiteur, le corps en flux et les issues de Ferrocord, repli sur l'envoi en un bloc ajouté. |
| `src/state/orthographe.rs`, `src/ui/composer_ortho.rs` | Serein, `crates/ui/src/spelling.rs` | Idée : découpage des mots, zones jamais vérifiées (code, liens, mentions, `:nom:`, `@nom`, `#nom`), vague en zigzag, mot visé au clic droit, forme du menu. Code réécrit pour Ferrocord ; le dictionnaire est celui de Windows (`ISpellChecker`) à la place de Hunspell. |

Ces projets sont sous licence MIT OR Apache-2.0 pour les parties reprises ;
elles le sont ici sous la licence MIT, dont le texte suit.

## Serein

Copyright (c) 2026 Serein contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## DeepFilterNet (modèle DeepFilterNet3)

Copyright (c) 2021 Hendrik Schröter (DeepFilterNet, https://github.com/Rikorose/DeepFilterNet,
commit d375b2d8309e0935d165700c91da9de862a99c31, licence MIT OR Apache-2.0, reprise sous MIT)

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

Les poids de `src/audio/dsp/dfn/dfn3.f16` (4 267 742 octets, SHA-256
`a40de27692a3fb372f9cf895d26dcedcdef2c59e6f7c09293baffbc940ff0ce7`) sont l'arrondi en
demi-précision (IEEE 754, au plus proche) du fichier de poids `f32` de Serein
(`crates/deepfilternet/src/dfn3.weights`, 8 535 484 octets, SHA-256
`7a66ac8f2dc465839070037cc2487bcad1854c974188df4a3046cd0940dcfc22`), lui-même tiré du modèle
DeepFilterNet3 de ce commit ; l'essai `regenerate_the_half_precision_weights` le vérifie. Le
texte Apache-2.0 de la double licence est dans le dépôt de DeepFilterNet, au même commit.

## RustCord, crates/voice

Copyright (c) 2026 Serein contributors
Copyright (c) 2026 VRonGitHub (RustCord)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## ThumbHash

Format et algorithme d'empreinte d'image ThumbHash (licence MIT), dont le décodeur de `src/images/thumbhash.rs` est une adaptation :

Copyright (c) 2023 Evan Wallace

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Chargeur WebView2 (Microsoft.Web.WebView2, paquet NuGet)

Chargeur du composant WebView2, lié à l'exécutable pour la fenêtre de vérification (licence BSD à trois clauses) :

Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

* Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
* Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
* The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
