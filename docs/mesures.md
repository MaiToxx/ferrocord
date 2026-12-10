# Mesures : Ferrocord face au client Discord officiel

Ce document compare, chiffres à l'appui, la rapidité, la réactivité et la
consommation de ressources de Ferrocord et du client Discord officiel. Il a
trois parties :

1. ce qui a été mesuré sans compte ni connexion (aperçu hors ligne, disque) ;
2. le script `tools/mesures.ps1`, que vous lancez vous-même sur vos deux
   applications connectées ;
3. les limites de ces mesures.

## 1. Mesures hors ligne (13 novembre 2026)

Machine : Windows 11 Pro 10.0.26300, AMD Ryzen 7 4800H (16 cœurs logiques),
15,4 Go de mémoire. Machine au repos pendant la mesure (charge ≈ 3 %, aucune
compilation en cours). Ferrocord : branche `lot/mesures` (base `81449aa`),
profil `release`.

### Aperçu hors ligne : banc `preview --bench`

Commande :

```
cargo run --release --example preview -- --bench --bench-out banc.json
```

Le banc dessine la vraie interface (`ui::App`, rendu OpenGL d'eframe) sur un
magasin synthétique : 100 serveurs, 5 000 salons, 4 salons de 500 messages
variés (texte mis en forme, liens, embeds, pièces jointes) et un salon de
2 000 messages servis page par page. La fenêtre se ferme seule. « Image » :
temps qu'eframe mesure pour une image (entrées, mise en page, tessellation,
envoi des commandes OpenGL ; sans l'attente de la synchro verticale).

| Mesure | Médiane | 95e centile | Maximum |
|---|---:|---:|---:|
| Image au repos, salon de 500 messages | 1,49 ms | 2,00 ms | 3,28 ms |
| Image pendant le défilement (molette, 60 points par image) | 1,58 ms | 2,13 ms | 2,54 ms |
| Image pendant l'arrivée de 50 messages par seconde | 1,73 ms | 2,27 ms | 2,75 ms |
| Image d'un changement de salon (500 messages chacun) | 3,70 ms | 4,31 ms | 4,79 ms |
| Image pendant le parcours de l'historique (2 000 messages, 71 pages) | 1,60 ms | 2,31 ms | 10,09 ms |

| Mesure | Résultat |
|---|---|
| Redessins au repos (10 s, après 1 s de stabilisation), avec 1 000 présences par seconde injectées | **0 image** ; 0 présence sur 9 993 n'a réveillé l'interface |
| Démarrage de l'aperçu jusqu'à la fenêtre créée | 163 ms |
| Démarrage jusqu'à la première image construite | 182 ms (dont 45 ms pour cette image) |
| Démarrage du processus jusqu'à la première fenêtre visible (mesure extérieure, `mesures.ps1 -Essai`) | 0,76 s au premier lancement, 0,40 s au second |
| Démarrage jusqu'au processeur au calme (« prêt », même mesure) | 1,04 s, puis 0,67 s |
| Historique : remontée puis redescente des 2 000 messages | 39,4 s puis 31,6 s à 400 points par image ; capture finale identique à l'initiale ; jamais plus de 500 messages en mémoire |
| Mémoire après chargement (5 000 salons, 2 500 messages, avatars) | privée 123 Mo, de travail 126 Mo |
| Mémoire à la fin du banc (après 71 pages d'historique et les captures) | privée 234 Mo, de travail 137 Mo |
| Aperçu par défaut au repos (mesure extérieure, `-Essai`) | privée 113 Mo, de travail 106 Mo, 1 processus, 25 fils, 323 handles, 0 % de processeur |

Deux verdicts du banc n'étaient **pas** tenus ce jour-là (changement de
salon au-dessus de 4 ms, défilement bloqué au demi-tour) ; le lot C8
ci-dessous les corrige.

### Lot C8 : optimisation (14 novembre 2026)

Même machine, au calme, même commande ; « avant » = aperçu compilé depuis la
base du lot (`preview-avant.exe`), « après » = branche `lot/optimisation`,
passés l'un après l'autre. Valeurs : 95e centile (maximum).

| Mesure | Avant | Après |
|---|---:|---:|
| Image d'un changement de salon | 4,15 ms (4,46) | **2,12 ms** (2,64) |
| Mise en page du changement de salon (médiane) | 2,96 ms | **1,15 ms** |
| Image au repos | 2,16 ms (3,39) | 2,04 ms (2,38) |
| Image pendant le défilement | 2,12 ms (2,56) | 2,07 ms (2,65) |
| Image pendant l'arrivée de 50 messages par seconde | 2,41 ms (4,29) | 2,15 ms (2,51) |
| Image pendant le parcours de l'historique | 2,33 ms (7,87) | 2,12 ms (5,38) |
| Paires « image du changement = image suivante » | 0 sur 8 | **8 sur 8** |
| Images de la seconde de stabilisation (`area.rs:708`) | 23 | **1** (celle qu'egui accorde après la dernière demande du banc) |
| Défilement effectif (la vue redescend au demi-tour) | non | **oui** |
| Redessins au repos (10 s, 1 000 présences par seconde) | 0 | 0 |
| Première image, temps mesuré par eframe | 95 à 99 ms | **45 à 48 ms** |
| Fenêtre visible (mesure extérieure, médiane de 8 lancements, deux séries) | 450 et 452 ms | 435 et 441 ms |
| Mémoire après chargement (privée / de travail) | 122,6 / 125,3 Mo | 122,4 / 125,6 Mo |
| Mémoire à la fin du banc (privée / de travail) | 226,3 / 137,1 Mo | 255,4 / 162,5 Mo |

Ce qui a changé :

- **Changement de salon.** Les mises en page des messages sont gardées d'une
  image à l'autre (`src/ui/text_cache.rs`, 1 000 au plus, vidé si l'atlas
  des glyphes ou les polices changent) : le cache d'egui ne garde que celles
  de l'image précédente. La liste de messages ne mesure tout de suite que
  l'écran visible (plus un quart d'écran) ; les marges d'un écran au-dessus
  et au-dessous ont un budget de 1,5 ms par image, le reste suit aux images
  suivantes. Attention : environ 0,9 ms du gain vient du banc lui-même, dont
  le faux serveur fabriquait et décodait la liste des membres sur le fil
  d'interface à chaque changement ; il le fait maintenant dans un fil à part,
  comme le fil réseau de l'application.
- **Zone qui s'animait (`egui/containers/area.rs:708`).** C'était le fondu
  d'apparition de la barre d'actions d'un message, refait à chaque
  changement de salon sous la souris (une dizaine d'images) et visible dans
  les captures. La barre a maintenant un seul identifiant et apparaît sans
  fondu, comme dans Discord.
- **Défilement bloqué au demi-tour.** Le pointeur immobile du banc tombait
  sur la barre d'actions, une zone egui au premier plan : la molette allait
  à la barre, pas à la liste. Elle est maintenant rendue à la liste.
  Test : `ui::chat::tests::wheel_over_the_action_bar_still_scrolls`.
- **Démarrage.** Cinq bibliothèques Windows dont la première image n'a pas
  besoin (`d3d11`, `mfplat`, `uiautomationcore`, `mmdevapi`,
  `coremessaging`) sont chargées à la première utilisation (`build.rs`,
  `/DELAYLOAD`). Les étapes de `run` sont écrites dans le journal
  `FERROCORD_PERF` (`etape.*`). Hors ligne, l'aperçu devient visible en
  0,44 s ; le 1,29 s mesuré sur le compte réel reste à revérifier.
- **Redessins au repos.** Chaque événement de la passerelle réveillait
  l'interface (deux images par réveil, d'après egui). Un filtre
  (`src/state/interest.rs`) décide maintenant pour chaque événement :
  réveil ; mis en file sans réveil (message ordinaire dans un salon déjà non
  lu, ou muet ; modification, réaction ou média hors du salon ouvert ; file
  vidée au prochain réveil ou au-delà de 512) ; ou ignoré (« … écrit » hors
  du salon ouvert). Test : `ui::chat::tests::idle_app_asks_for_no_frame`
  (aucune image demandée après 240 images sans événement).

Mémoire à la fin du banc : +29 Mo privés, +25 Mo de travail. La cause n'est
pas vérifiée. Le plafond du cache de mises en page (3 000 puis 1 000) ne
l'a presque pas changée. Le banc défile maintenant vraiment au demi-tour et
parcourt donc plus de contenu. La mémoire après chargement ne change pas.

### Lot M : mémoire (14 novembre 2026)

Le rapport du banc donne maintenant aussi la mémoire après les changements
de salon et après l'historique (`memoire.phases`, mesurées pendant les
captures d'écran : elles comptent les captures gardées) et ce que tiennent
les caches à la fin (`memoire.caches_a_la_fin` : mises en page, textures des
images, textures d'egui et atlas des polices).

Ce que tient la mémoire :

- **Fenêtre OpenGL vide** (`--bench-mem vide`) : 91 Mo privés dès la
  création du contexte, presque tout dans le pilote OpenGL d'AMD
  (`atio6axx.dll`, processeur graphique dédié sur cette machine). L'application
  elle-même ajoute environ 25 Mo après chargement (magasin, polices, images).
- **Textures des images** : le pilote en garde une copie dans la mémoire du
  processus. Plafond du cache 48 → 16 Mo : environ 64 Mo privés de moins en fin
  de banc. Un écran plein d'images tient environ 6 Mo ; l'image en cours
  n'est jamais évincée ; la visionneuse garde ses 12 Mo par image.
- **Mises en page de messages** (`ui/text_cache.rs`) : 1 000 mises en page
  tenaient 20 Mo (environ 170 octets par caractère : glyphe, sommets,
  indices). C'était la cause des +29 Mo après C8. Le plafond est maintenant de
  12 Mo (environ 430). À 6 Mo, le changement de salon refaisait des mises en
  page (médiane 1,2 → 2,5 ms) : écarté.
- **Écartés** : le tas segmenté de Windows (manifeste `heapType`) : pas de gain
  net en fin de banc (171 contre 182 Mo dans une paire, 180 contre 169 dans
  une autre), images 0,2 à 0,4 ms plus lentes. Membres et présences : tous bornés (5 000
  entrées), quelques centaines de Ko. Atlas des polices : 2 Mo.

Banc, séries alternées avant / après (même machine, chargée par d'autres
compilations : les temps se comparent seulement deux à deux).

| Mesure | Avant (2 séries) | Après (2 séries) |
|---|---:|---:|
| Mémoire après chargement (privée) | 123,0 et 121,4 Mo | 139,1¹ et 122,4 Mo |
| Mémoire à la fin du banc (privée) | 265,4 et 251,1 Mo | **194,7 et 185,3 Mo** |
| Mémoire à la fin du banc (de travail) | 163,7 et 157,8 Mo | 171,2 et 148,0 Mo |
| Mises en page gardées à la fin | 811 (19,9 Mo) | 425 (10,9 Mo) |
| Textures des images à la fin | 43,4 et 45,7 Mo | 14,7 et 15,8 Mo |
| Mise en page du changement de salon (médiane) | 2,62 et 1,78 ms | 2,06 et 1,20 ms |
| Image d'un changement de salon (p95) | 4,28 et 4,38 ms | 3,65 et 2,09 ms |

¹ La mémoire après chargement varie d'une série à l'autre (122 ou 139 Mo,
avant comme après, pour le même exécutable) : c'est le pilote, pas le code.

Ce qui reste : la mémoire au repos est d'abord celle du pilote OpenGL. La
réduire demanderait un autre moteur de rendu (wgpu avec Direct3D, à mesurer :
plusieurs Mo d'exécutable en plus), hors de ce lot.

### Lot C9 : reculs mesurés sur le vrai compte (14 novembre 2026)

Point de départ : `mesures/resultats-2026-11-14_1450.md` et son journal
`FERROCORD_PERF` (215 891 lignes, lu en flux). Ce qu'il montre, et ce qui
a été fait :

- **« Prêt » 1,56 → 5,17 s.** La fenêtre est visible à 0,19 s (0,10 s vue
  de l'extérieur, 1,29 s avant C8) : le calme est donc cherché beaucoup plus
  tôt, pendant la connexion, alors qu'avant il commençait après. Le journal
  montre trois choses entre 0,2 et 5,2 s : (1) l'indicateur de chargement
  de la liste de messages, de 0,23 à 0,66 s puis de 1,6 à 2,0 s, qui
  demandait une image à chaque image (120 par seconde, 88 images,
  soit plus que les 100 ms permises par la règle de 5 % sur 2 s) ; (2) le
  READY à 1,58 s (525 événements, lus en une image de 4,6 ms) ; (3) de 3,25
  à 5,25 s, 156 images : 68 dues à des entrées (`cause.entree`), les autres aux
  animations de survol des barres de défilement et à l'attente d'arrêt du
  pointeur des info-bulles (`tooltip.rs_424`) : très probablement la souris sur la
  fenêtre (le journal ne le disait pas encore). Ce troisième point est la fin du « prêt » mesuré ; il ne vient
  pas du programme. Corrigé : l'indicateur est redessiné 30 fois par
  seconde au plus (`src/ui/spinner.rs`, même dessin). Pour le prouver la
  prochaine fois, le journal note la sorte d'entrée (`entree.souris`…) et le
  temps processeur de chaque fil (`fil.*`), et le script en fait deux
  tableaux du démarrage.
- **Pic du « changement de salon » 9,4 → 14 ms.** Les 14 ms ne sont pas un
  changement : c'est l'image où le premier salon s'affiche au démarrage
  (historique hors ligne, à 231 ms), écran entier froid. Les cinq vrais
  changements font 0,8 à 4,8 ms. Le journal la note maintenant à part
  (`premier_salon`). Reproduite dans l'aperçu (`--view connexion --scene
  hors-ligne`, qui l'écrit) : 11,7 à 13,0 ms. Corrigé : l'instantané est
  converti en modèles dans le fil de l'historique (`Snapshot::prepare`), les
  glyphes courants sont préparés une police par image pendant l'attente
  (`src/ui/warm.rs`), et la toute première liste de messages est dessinée à
  l'image suivante. Résultat : 5,2 à 8,1 ms, puis 9,7 ms (la liste et la
  liste des membres, qui arrivait déjà à cette image-là). Moins de 4 ms
  n'est pas atteint pour cette image froide.
- **Réveils au repos : 54 images en 60 s.** `cause.ui_mod.rs_406` est le
  réveil de la passerelle (`backend.set_wake`) : un par événement réveillant,
  donc les 66 `passerelle.reveil.message_update`, 5 `channel_update`, 2
  messages et 1 état vocal. Les MESSAGE_UPDATE du salon ouvert réveillaient
  tous. Maintenant, une modification, un média ou une réaction sur un
  message du salon ouvert **hors de la partie affichée** attend l'image
  suivante (`Interest::show_messages`, publié à chaque image par la liste).
  Test : `state::interest::tests::open_channel_updates_wake_only_when_shown`.
  Banc : 20 MESSAGE_UPDATE par seconde sur des messages hors de l'écran
  pendant l'observation au repos : 0 image.
- **Mémoire au repos 122 → 130 Mo.** Rien n'était gardé deux fois (la police
  est partagée par egui, l'instantané hors ligne est rendu après usage). Les
  cinq fichiers de Segoe UI (4,8 Mo, la demi-grasse `seguisb.ttf` venue avec
  la refonte comprise) étaient copiés dans le tas : ils sont maintenant
  projetés en mémoire (`src/platform/mapped.rs`), pages du cache du système.

Banc (`--bench`, machine chargée par d'autres compilations : les temps se
comparent deux à deux ; « avant » = `e8ccfb4`, la première série « avant »,
froide et sous charge, est écartée). Image : médiane / 95e centile /
maximum (ms).

| Mesure | Avant | Après (2 séries) |
|---|---:|---:|
| Image au repos | 1,69 / 2,00 / 2,18 | 1,63 / 2,00 / 2,30 ; 1,61 / 1,96 / 2,48 |
| Image pendant le défilement | 1,59 / 2,03 / 2,48 | 1,80 / 2,15 / 2,76 ; 1,79 / 2,07 / 2,79 |
| Image pendant l'arrivée de 50 messages par seconde | 1,86 / 2,28 / 2,48 | 1,92 / 2,43 / 3,06 ; 1,83 / 2,39 / 2,67 |
| Image d'un changement de salon | 1,81 / 2,25 / 2,49 | 2,26 / 2,87 / 4,02 ; 1,77 / 2,27 / 2,45 |
| Redessins au repos (10 s, 1 000 présences par seconde) | 0 | 0 ; 0 |
| MESSAGE_UPDATE hors de l'écran ayant réveillé (20 par seconde, 10 s) | 199 sur 199¹ | **0 sur 199** ; **0 sur 199** |
| Mémoire après chargement (privée / de travail) | 123,9 / 124,4 Mo | **119,7 / 118,9 ; 118,7 / 119,8 Mo** |
| Image du premier salon, scène `hors-ligne` (3 lancements) | 11,7 ; 13,0 ; 11,7 | 8,1 puis 16,0² ; 5,4 puis 9,7 ; 5,2 puis 9,7 |

¹ Le banc d'avant n'injecte pas ces événements ; avant C9, le filtre
réveillait pour toute modification du salon ouvert (test
`only_invisible_events_wait`), donc toutes.
² Premier lancement, disque et polices froids.

À vérifier sur le vrai compte : « prêt » sans toucher la souris (le
tableau des entrées du démarrage le dira), temps par fil au démarrage,
`premier_salon`, images au repos.

### Lot « perf » : « prêt » et repos sur le vrai compte (15 novembre 2026)

Point de départ : `mesures/resultats-2026-11-15_1540.md` et son journal
(214 793 lignes). Ferrocord y perd sur deux lignes : « prêt » à 19,68 s
contre 7,22 s, et un repos pas silencieux (83 images en 60 s, processeur
maximal sur 1 s de 6,16 % contre 4,67 %).

- **« Prêt » à 19,68 s : c'était l'instrument de mesure.** Le relevé des
  fils (`fil.*`, lot C9) refaisait à chaque relevé la liste de tous les fils
  du système (`CreateToolhelp32Snapshot`), quatre fois par seconde pendant
  20 s. Le journal le dit lui-même : `fil.ferrocord_perf_fils` consomme 62 à
  94 ms par seconde de la 1re à la 20e seconde (1 719 ms en tout, premier
  poste du tableau), même pendant les secondes où rien d'autre ne tourne
  (entre 12 et 13 s, entre 19 et 20 s, par exemple). À lui seul il dépasse le seuil de calme
  (5 % d'un cœur sur 2 s), et le calme arrive quand le rythme serré s'arrête.
  Recalculé sur le journal avec la règle du script (première fenêtre de 2 s
  sous 100 ms, relevés de 250 ms) : 19,25 s avec le relevé (19,68 s
  mesurés), **2,75 s sans lui**. Entre 3 et 20 s, le reste est la souris
  sur la fenêtre (95 des 337 images, entre 2 et 3 s, 6 et 8 s, 11 et 12 s) et les
  réveils de la passerelle traités plus bas.
  Corrigé (`src/perf/threads.rs`) : les fils connus restent ouverts et un
  relevé ne lit que leurs compteurs ; la liste n'est refaite que si du temps
  processeur du processus n'est attribué à aucun fil connu (au plus toutes
  les 2 s), et sinon une fois par minute. Sur cette machine : liste 30,9 ms,
  relevé des fils connus 3 µs. Test de bout en bout
  (`the_sampler_stays_far_below_the_calm_threshold`) : le relevé tourne 3 s
  au rythme du démarrage et doit avoir consommé moins de 5 % d'un cœur
  (plus de 10 % avant).
- **`sans_nom` (469 ms).** Aucun fil de Ferrocord n'est sans nom : ce sont
  ceux que créent le pilote OpenGL et la réserve de fils de Windows. Leur
  temps suit les images (109 ms à la 1re seconde, 125 à la 3e, 94 à la 8e,
  62 à la 12e : les secondes où l'on dessine). Ils portent maintenant le nom
  du module où ils démarrent (`fil.sans_nom.atio6axx`, `fil.sans_nom.ntdll`…) :
  la prochaine mesure dira lequel.
- **83 images au repos : trois réveils par MESSAGE_UPDATE.** Les 114
  `cause.ui_mod.rs_540` sont exactement les 114 événements « réveil » (96 +
  9 + 4 + 3 + 1 + 1). Un MESSAGE_UPDATE complet (Discord en envoie un quand
  il ajoute l'aperçu d'un lien) donne cinq événements : texte et médias, qui
  attendaient déjà hors de l'écran, mais aussi épinglage, drapeaux d'annonce
  et composants d'application, qui réveillaient toujours. Le journal montre
  ce motif 32 fois : « 2 réveils, 2 différés, 1 réveil ». Maintenant ces
  trois-là attendent aussi quand le message n'est pas à l'écran (autre salon,
  ou salon ouvert hors de la partie affichée), comme les votes de sondage ;
  une suppression attend dans un salon qui n'est pas à l'écran ; un
  CHANNEL_UPDATE attend en entier (jusqu'à huit événements par paquet) quand
  son serveur n'est pas à l'écran (colonne des salons, panneau vocal, salons
  secondaires) et que ni le type, ni la catégorie, ni les permissions du
  salon ne changent : le premier paquet d'un salon et tout changement de
  visibilité réveillent, parce qu'ils peuvent changer une pastille du rail.
  Restent des réveils, à dessein : un nouveau message qui fait apparaître un
  non-lu ou une mention, les états vocaux, et tout ce qui touche un message,
  un salon ou un serveur affiché. La réponse à « Publier » réveille toujours.
  Code : `src/state/interest.rs`, `src/net/mod.rs` (`Out::calm`),
  `src/net/gateway.rs`, `src/ui/interest.rs`.
- **Compteurs et notifications.** Aucun événement mis en attente ne change
  un compteur de non-lus ou de mentions ni ne produit de notification ou de
  son : ceux qui le font réveillent toujours (test
  `state::interest::tests::deferred_events_change_no_counter`, qui applique
  au magasin chaque événement différé et compare les compteurs).
- **Banc : phase « trafic ».** Ce recul ne se voyait que sur un vrai
  compte. Le banc rejoue maintenant des paquets de la passerelle en JSON par
  le décodage et le filtre de la connexion (`net::Replay`, sans réseau) : une
  rafale de démarrage (122 paquets), puis `--bench-quiet` secondes à 3 paquets
  par seconde dans des salons qui ne sont pas à l'écran (MESSAGE_UPDATE
  complet et partiel, MESSAGE_DELETE, CHANNEL_UPDATE, MESSAGE_CREATE d'un
  salon déjà non lu), puis cinq paquets qui changent l'écran. Deux verdicts :
  `zero_image_au_repos_sous_trafic` et `paquets_visibles_reveillent`.

Banc (`--bench`, même exécutable à la règle près ; « avant » : la phase
« trafic » avec l'ancienne règle ; deux séries chacune, machine occupée par
ailleurs à 1 à 40 %).

| Mesure | Avant (2 séries) | Après (2 séries) |
|---|---:|---:|
| Repos sous trafic (10 s, 29 paquets, 84 événements) : événements ayant réveillé | 55 ; 55 | **0 ; 0** |
| Repos sous trafic : images dessinées | 40 ; 40 | **0 ; 0** |
| Rafale de démarrage (122 paquets, 402 événements) : événements ayant réveillé | 322 ; 322 | 202 ; 202 |
| Rafale de démarrage : images dessinées (2 s) | 23 ; 24 | 23 ; 23 |
| Paquets qui changent l'écran : réveillés | 5 sur 5 | 5 sur 5 |
| Redessins au repos (10 s, 1 000 présences par seconde) | 0 ; 0 | 0 ; 0 |
| Image au repos (médiane / p95, ms) | 1,56 / 1,97 ; 1,56 / 1,94 | 1,58 / 2,19 ; 1,49 / 1,86 |
| Image d'un changement de salon (médiane / p95, ms) | 1,81 / 2,27 ; 1,92 / 2,44 | 1,89 / 2,42 ; 1,88 / 2,35 |

La rafale donne le même nombre d'images avant et après : egui regroupe déjà
les réveils rapprochés (une image pour tout ce qui est arrivé depuis la
précédente) ; ses 23 images sont les animations des pastilles qui
apparaissent. Les 202 réveils qui restent sont dus : premier message non lu
de 40 serveurs et premier CHANNEL_UPDATE de 40 salons.

La seconde de stabilisation avant le repos compte maintenant une vingtaine
d'images (animations de survol et de barre de défilement à la sortie de la
phase « historique », `motion.rs` et `scroll_area.rs`), avant comme après ce
lot : elles viennent de la base du lot, pas de lui, et s'arrêtent seules.

À confirmer par une nouvelle passe de `tools\mesures.ps1` sur le vrai compte
(rien de ceci n'a pu y être mesuré) : « prêt » vers 3 s si la souris reste
hors de la fenêtre ; `fil.ferrocord_perf_fils` de l'ordre de 100 ms sur le
démarrage au lieu de 1 719 ; images au repos : de l'ordre de 10 à 20 au lieu de 83
pour le même trafic, par estimation (les 32 MESSAGE_UPDATE ne réveillent plus ; restent les
nouveaux non-lus, les états vocaux, et les CHANNEL_UPDATE du serveur affiché
ou vus pour la première fois) ; processeur maximal sur 1 s au repos.

### Lot « ram » : mémoire juste après le démarrage (16 novembre 2026)

Demande : 160 Mo « à peine lancé », c'est trop. Le banc rejoue maintenant le
démarrage d'un compte **simulé** (`preview --bench-mem demarrage` : READY de
100 serveurs de 50 salons, 30 rôles et 80 emojis par serveur, 150 MP, 300
relations, 10 000 jeux détectables, un salon affiché) et dit où va la
mémoire. Trois compteurs, à ne pas confondre :

- **privée** : mémoire engagée par le processus, touchée ou non (ce que
  `tools\mesures.ps1` relève) ;
- **de travail privée** : la part réellement en mémoire vive, la colonne
  « Mémoire » du Gestionnaire des tâches ;
- **tas vivant** : les octets que le programme tient lui-même (allocateur
  compteur de l'aperçu, `examples/bench/alloc.rs`). C'est la seule mesure
  exacte au Mo près : les deux autres bougent de ± 5 Mo d'un lancement à
  l'autre à cause du pilote graphique.

Répartition de la mémoire privée 3 s après la première image (Mo, machine
calme : charge de 2 à 7 %, 4 passes alternées avant / après, exécutable
optimisé ; premier lancement de chaque exécutable écarté, il coûte 17 Mo de
plus) :

| Poste | Avant | Après |
|---|---:|---:|
| Fenêtre OpenGL vide (`--bench-mem vide`) : pilote `atio6axx.dll` | 99,2 à 99,3 | 98,3 à 98,9 |
| – dont tas du pilote (il passe par le tas du processus) | 56 à 59 | 56 à 59 |
| – dont réservations directes du pilote | 32 | 32 |
| READY décodé et magasin (tas vivant) | 8,06 | **5,03** |
| Jeux détectables (tas vivant) | 6,33 en 60 006 blocs | **1,17 en 6 blocs** |
| Première image : polices, atlas, mises en page (tas vivant) | 3,57 | 2,97 |
| 3 s d'images suivantes (tas vivant) | 1,12 | 0,71 |
| **Tas vivant, total** | **20,3** (109 000 blocs) | **11,1** (49 000 blocs) |
| Pointe du tas pendant le READY | 19,7 | 16,7 |
| **Mémoire privée** | **131,4 à 132,2** | **121,2 à 121,8** |
| Mémoire de travail | 126,3 à 129,4 | 116,1 à 117,4 |
| Mémoire de travail privée (Gestionnaire des tâches) | 86,9 à 94,4¹ | 74,0 à 75,3 |

¹ Relevée sur l'exécutable d'itération (sans optimisation à l'édition de
liens) : l'exécutable « avant » optimisé n'avait pas encore ce compteur.

Gain : **10,3 Mo privés** (dispersion ± 0,4 de chaque côté), environ 13 Mo
de travail privé, tas vivant presque divisé par deux. L'objectif « moins de
100 Mo privés » n'est **pas** atteint et ne peut pas l'être sans changer de
moteur de rendu : la fenêtre vide en tient déjà 98, tout dans le pilote
OpenGL. En mémoire de travail privée (ce que montre le Gestionnaire des
tâches), on est à 75 Mo.

Corrections gardées, dans l'ordre (chacune remesurée, 3 passes) :

| Correction | Tas vivant | Mémoire privée | De travail privée |
|---|---:|---:|---:|
| Départ | 20,3 | 131,7 à 131,9 | 86,9 à 94,4 |
| Jeux détectables en index compact (`state/activity.rs`, `net/games.rs`) : un texte unique et des tables triées au lieu d'une `String` par texte et de deux tables de hachage ; décodage au fil de l'eau | 15,1 | 124,7 à 125,3 | ≈ 81 |
| Atlas des polices borné à 8 192 pixels de large (`ui/fonts.rs`) : egui l'ouvrait à 16 384 × 32 | 14,1 | 123,7 à 124,4 | 77,6 à 78,3 |
| Listes des serveurs ramenées à leur taille après le READY (`Guild::shrink_to_fit`) : la collecte gardait la capacité de la forme brute | 11,1 | 121,1 à 121,7 | 73,9 à 74,5 |

Essayé puis retiré (aucun gain mesuré) :

- `HeapCompact` après le READY : tas engagé 68,6 → 68,6 Mo ;
- recopie des serveurs dans des blocs neufs après le READY (contre la
  fragmentation) : rien ;
- atlas à 4 096 : identique à 8 192 ; à 2 048 : 0,5 Mo de mieux, mais sous
  la taille maximale des images (egui le refuse en débogage) : écarté.

Vitesse (banc complet, 3 séries alternées avant / après, médianes) :

| Mesure | Avant | Après |
|---|---:|---:|
| Première image construite | 198,5 / 181,7 / 194,5 ms | 185,9 / 195,8 / 199,3 ms |
| Image d'un changement de salon, médiane | 2,01 / 1,77 / 1,70 ms | 2,03 / 2,02 / 1,98 ms |
| Image d'un changement de salon, p95 | 2,39 / 2,22 / 2,20 ms | 2,48 / 2,37 / 2,45 ms |
| Image du défilement, médiane | 1,89 / 1,64 / 1,58 ms | 1,80 / 1,78 / 1,82 ms |
| Image du défilement, p95 | 2,70 / 2,24 / 2,14 ms | 2,43 / 2,28 / 2,37 ms |
| Redessins en 10 s de repos | 0 / 0 / 0 | 0 / 0 / 0 |
| Images au repos sous trafic | 0 | 0 |

Deux séries « avant » sur trois sont plus rapides de 0,2 ms par image ; la
troisième est égale. Les mêmes étapes compilées sans optimisation à l'édition
de liens donnent l'inverse (1,98 ms par image au repos avant, 1,65 après,
deux séries chacune) : l'écart suit la compilation, pas les corrections, dont
aucune ne touche au chemin d'une image. Tous les budgets restent tenus avec
la même marge (4 ms). Captures d'écran avant / après identiques à l'octet
près (vues `guild`, `amis`, Paramètres ; la vue `dm` diffère d'un lancement
à l'autre du même exécutable, avant comme après).

Après un long usage : le banc à 300 puis à 1 500 images par phase finit avec
le même tas vivant (23,7 Mo dans les deux cas, 42 900 et 43 500 blocs), les
mêmes caches (mises en page 10 Mo, textures des images 15 Mo, tous deux
plafonnés) et la même mémoire privée (176 à 188 Mo selon la série, avant
comme après) : pas de croissance lente. La différence entre le démarrage
(121 Mo) et la fin du banc vient des caches d'images et de mises en page
(plafonds du lot M, inchangés : la qualité des images n'est pas touchée) et
de la copie que le pilote garde de chaque texture.

Ce qui dépend de la taille du compte (compte simulé, tas vivant) : moitié
moins de serveurs, 8,6 Mo (privée 117,5 à 117,8) ; le double, 16,2 Mo
(privée 127,8 à 134,8). Soit environ 5 Mo par centaine de serveurs de cette
taille ; les jeux détectables (1,2 Mo) et le socle (polices, atlas, première
image : 5 Mo) n'en dépendent pas. **Le vrai compte n'a pas été mesuré** (les
agents ne s'y connectent pas) : ses serveurs n'ont ni le même nombre de
salons, ni de rôles, ni d'emojis que ceux du banc, et les 160 Mo relevés
comprennent sans doute des images déjà chargées. À confirmer par
`tools\mesures.ps1`, qui donne maintenant la mémoire à chaque étape du
démarrage et sa répartition (voir le journal, plus bas).

Garde-fous ajoutés :

- `--bench` imprime « mémoire au repos après démarrage » (privée, de
  travail, de travail privée, tas vivant) et sa répartition (tas, tas alloué,
  réservations directes, modules, piles), et un verdict
  `memoire_au_repos_apres_demarrage` : le tas vivant (11,1 Mo mesurés) doit
  rester sous 16 Mo ;
- `--bench-mem demarrage` sort en code 1 si le tas vivant du compte simulé
  (11,1 Mo) dépasse 16 Mo ; `demarrage-parties` pèse chaque partie du
  magasin, `FERROCORD_BANC_TRACE=<octets>` nomme les blocs survivants par
  pile d'appels ;
- tests : `index_stays_compact_and_keeps_the_list`,
  `ready_guilds_keep_no_spare_capacity`, `atlas_width_is_capped_not_raised`,
  `perf::memory::tests`.

Ce qui reste, non fait :

- **Le pilote OpenGL : 98 Mo sur 121.** Seul un autre moteur de rendu le
  retirerait (wgpu sur Direct3D 12 : à mesurer, plusieurs Mo d'exécutable et
  des jours de travail ; le contexte OpenGL d'eframe ne se règle pas plus
  bas). **Fait au lot « gl », plus bas** : ANGLE (Direct3D 11) à la place
  du pilote OpenGL.
- Un autre allocateur (mimalloc) : notre tas ne pèse que 11 Mo vivants et
  environ 4 Mo de fragmentation après le READY ; le pilote garderait le tas
  de Windows. Gain estimé : 0 à 4 Mo, contre une dépendance et une arène
  réservée d'avance. Non essayé (aucun téléchargement dans ce lot).
- Décoder le READY serveur par serveur au lieu d'un arbre entier, et ne le
  relire qu'une fois (plusieurs décodeurs le reparcourent : communauté,
  social, fils, relations) : pointe de 16,7 Mo et fragmentation en moins,
  2 à 4 Mo privés estimés, et du temps processeur au démarrage.
- Emojis tenus deux fois (serveur et social), table des rôles (0,5 Mo),
  index des emojis intégrés (0,5 Mo), icône par défaut d'eframe décodée au
  démarrage (1 Mo ; la remplacer changerait l'icône) : 2 à 3 Mo en tout.

### Lot « cpu » : processeur et démarrage (16 novembre 2026)

Demande : réduire l'impact sur le processeur et le temps de démarrage, sans
changer un pixel. Méthode : mesurer d'abord, ne garder que ce qui gagne.

**Nouveau banc : `preview --bench-cpu <secondes>`** (`examples/bench/cpu.rs`).
Il rejoue le démarrage d'un compte **simulé** comme le fait la connexion : la
fenêtre s'ouvre sur un magasin vide, un fil joue la passerelle (READY de 100
serveurs, 4,76 Mo, décodé par le vrai décodage), le salon s'ouvre, sa
dernière page arrive. Il mesure, pour tout le processus (`GetProcessTimes` :
interface, pilote graphique, décodage) : le processeur consommé du lancement
jusqu'au calme et le délai jusqu'au calme (règle de `tools\mesures.ps1` :
première fenêtre de 2 s sous 5 % d'un cœur), le READY (durée, allocations,
image qui l'applique), les jeux détectables, le repos sans trafic puis sous
trafic simulé (3 paquets par seconde hors de l'écran : moyenne, pointe sur
1 s, images, fils qui ont travaillé), le coût d'un paquet de chaque sorte
courante, et le coût d'un relevé de la surveillance des fichiers. L'horloge
du système compte par pas de 15,6 ms : un écart de moins de 30 ms sur une
seule passe ne veut rien dire, d'où les six passes.

**Profil avant** (banc, machine calme : charge de 2 à 8 %, aucun `rustc`) :

| Poste | Mesure |
|---|---:|
| Du lancement à la première image | 212 à 228 ms, 203 à 312 ms de processeur |
| – dont fenêtre et contexte OpenGL (pilote) | ≈ 160 ms (journal du vrai compte) |
| READY (4,76 Mo) : décodage, hors du fil d'interface | 138 à 150 ms, 605 000 à 611 000 allocations, 1 207 événements |
| READY : image qui l'applique au magasin | 7,4 à 10 ms |
| Jeux détectables (2,55 Mo), hors du fil d'interface | 34 à 36 ms, 300 531 allocations |
| Processeur du lancement au calme | 562 à 672 ms |
| – fil d'interface | 360 à 390 ms |
| – décodage du READY (fil de la passerelle) | 156 à 172 ms |
| – pilote OpenGL (`sans_nom.atio6axx`) | 62 à 109 ms |
| – tokio (images) | 16 à 47 ms |
| Repos sans trafic, 10 s | 0 image, 0 à 16 ms de processeur (un pas d'horloge) |
| Repos sous trafic (29 paquets en 10 s) | 0 image, 0 à 31 ms, aucun réveil |
| Un paquet : MESSAGE_CREATE / MESSAGE_UPDATE complet / MESSAGE_DELETE | 2,7 / 6,5 / 0,5 µs ; 15 / 32 / 3 allocations |
| Un paquet : TYPING_START / PRESENCE_UPDATE / MESSAGE_REACTION_ADD | 1,7 / 1,1 / 3,1 µs ; 13 / 8 / 28 allocations |

(La répartition par fil et le repos viennent des passes « après », dont le
banc est plus fin ; aucune correction ne touche ces postes.)

Ce que le profil dit : au repos, le banc ne trouve plus rien à retirer dans
le traitement des paquets (trois paquets par seconde coûtent 20 µs par
seconde). Ce qui restait au repos était ailleurs, et se lit dans le journal
du vrai compte du 15 novembre (`fil.*` entre 30 et 95 s, 65 s de repos) :
relevé lui-même 328 ms (corrigé par le lot « perf »), fil d'interface 203 ms
et pilote 109 ms (les 83 images, corrigées par le lot « perf »), puis
**`theme` 78 ms et `settings` 31 ms** : les deux fils qui surveillent
`theme.toml` et `settings.toml`, soit 0,17 % d'un cœur en permanence, le
premier poste une fois les images retirées.

**Corrections gardées**

1. **Surveillance de `theme.toml` et `settings.toml` par signal du système**
   (`src/platform/dirwatch.rs`, `src/theme/watch.rs`). La date du fichier
   était relevée quatre fois par seconde (thème) et une fois par seconde
   (réglages). Windows prévient maintenant d'un changement dans le dossier
   (`FindFirstChangeNotificationW`) : interroger ce signal ne touche pas au
   système de fichiers, et le fichier n'est relevé que lorsqu'il est levé
   (plus un relevé de sûreté toutes les 5 s pour le thème, 20 s pour les
   réglages, au cas où le système n'aurait pas prévenu). Le délai de prise
   en compte d'une modification ne change pas (même rythme d'interrogation).
   Sans signal (dossier absent, autre système), l'ancien relevé reste.
   Coût d'une interrogation, mesuré par le banc : 31 µs pour le relevé du
   fichier (dossier temporaire ; environ 300 µs sur le vrai compte d'après le
   journal), **0,2 µs** pour le signal. Sur le vrai compte, attendu : 109 ms
   de processeur par minute de repos → moins de 5 ms.
2. **Icône de la fenêtre réduite d'avance** (`src/platform/app_icon.rs`,
   `assets/icone/`). Sans icône fournie, eframe décodait la sienne (PNG de
   512 × 512) avant la fenêtre, en donnait une copie d'un Mo à winit, puis la
   réduisait deux fois (filtre de Lanczos) et recodait chaque réduction en
   PNG, sur le fil d'interface, juste après la première image (5 à 6 ms par
   réduction, mesuré à part). Les réductions sont maintenant dans
   l'exécutable (onze tailles : grande et petite icône de 100 à 300 %
   d'échelle, 28 Ko en tout) et posées par le même appel de Windows ; une
   taille imprévue est réduite au vol, comme avant. **L'icône est la même** :
   un test refait chaque réduction avec la chaîne d'eframe et compare les
   pixels.
   *Depuis le lot « icône »* : l'icône est le logo de Ferrocord, plus le
   « e » d'eframe. Elle est rangée une seule fois, dans les ressources de
   l'exécutable (`assets/icone/ferrocord.ico`, produit par le code et lié
   par `build.rs`), et la fenêtre la prend là (`LoadImageW`) ; une taille
   absente du fichier est dessinée au vol (quelques microsecondes). Plus
   rien n'est décodé ni réduit au lancement, et les réductions PNG ont
   quitté le dépôt.

**Avant / après** (banc `--bench-cpu 10`, six passes alternées avant / après,
première passe de chaque exécutable écartée, charge de 2 à 8 %) :

| Mesure | Avant (min – médiane – max) | Après (min – médiane – max) |
|---|---:|---:|
| Processeur du lancement à la première image (ms) | 203 – 250 – 312 | 219 – 234 – 250 |
| Délai de la première image (ms) | 212 – 216 – 228 | 216 – 220 – 229 |
| Processeur du lancement au calme (ms) | 562 – 617 – 672 | 406 – 508 – 578 |
| Délai jusqu'au calme (ms) | 614 – 620 – 635 | 367 – 618 – 623 |
| Images jusqu'au calme | 36 à 38 | 37 (9 et 10 quand le calme arrive plus tôt) |
| Décodage du READY (ms) | 138 – 140 – 150 | 133 – 137 – 140 |
| Images au repos, sans et sous trafic | 0 | 0 |
| Un relevé de la surveillance des fichiers (µs) | 31 | 0,2 |

Le processeur au repos ne se compare pas entre les deux exécutables : celui
d'« avant » porte la première version du banc, dont la boucle d'observation
se réveillait 200 fois par seconde (0,6 à 0,9 % d'un cœur à elle seule).
Avec le banc corrigé : 0 à 0,16 % sans trafic, 0 à 0,31 % sous trafic, pointe
sur 1 s de 0 à 1,6 % (un pas d'horloge), et le seul fil qui travaille est
celui du banc.

Lecture honnête : le processeur jusqu'au calme baisse d'environ 70 à 110 ms
sur 620 (les quatre passes « après » au même point de calme : 469 à 578 ms,
médiane 547). C'est plus que les 12 ms de réductions mesurées à part : le
reste est la copie d'un Mo, l'icône de 512 × 512 que winit créait, et du
bruit (pas d'horloge de 15,6 ms). Le délai de la première image ne bouge pas
(eframe posait l'icône après elle). Le calme arrive plus tôt dans deux passes
sur six seulement : le travail restant frôle le seuil de 5 %.

**Examiné, puis laissé** (aucun gain à attendre d'après le profil) :

- décodage partiel des paquets ignorés, regroupement des minuteries, nombre
  de fils tokio : un paquet coûte 0,5 à 6,5 µs ; tokio a déjà deux fils ;
  aucun fil ne se réveille en boucle hors des deux surveillances de fichiers
  corrigées ;
- fenêtre réduite ou masquée : eframe 0.37 ne dessine plus la fenêtre réduite
  et endort sa boucle (`sleep_if_invisible_or_minimized`), mais la fenêtre
  cachée dans la zone de notification est redessinée à 10 Hz (winit ne signale
  pas l'occultation sous Windows). Depuis, les tuiles vidéo de la fenêtre
  principale sortent alors du décodage (les fenêtres détachées continuent) et
  le lecteur du fil se met en pause ; non mesuré ici (le banc ne réduit pas la
  fenêtre) ;
- envoi des textures par lots, cache des mises en page : déjà en place
  (lots C8 et M), le banc `--bench` reste sous 4 ms par image.

**Non fait, par gain estimé** :

- **READY décodé en une passe** : c'est le premier poste du démarrage
  (140 ms sur 620, 610 000 allocations). Le texte est relu en entier par cinq
  décodeurs (principal, relations et états de lecture, communauté, vocal,
  appels), et chaque champ « tolérant » (`Item`, `de_lenient`, très nombreux
  dans `src/net`) recopie son texte avant de le relire. Une structure commune
  par serveur, décodée une fois, et un `Item` sans copie : 60 à 80 ms et
  300 000 allocations de moins, estimés ; plusieurs heures et un risque sur
  la tolérance aux formes inattendues, d'où le report. Ce temps est hors du
  fil d'interface : il retarde l'affichage des serveurs, pas la fenêtre.
- Jeux détectables : 300 000 allocations transitoires (35 ms, une fois, 60 à
  90 s après la connexion, hors du fil d'interface). Décodeur au fil de l'eau
  sans `String` par champ : 20 ms estimés.
- Fenêtre et contexte OpenGL : 160 ms sur les 216 de la première image, dans
  le pilote. Hors de ce lot (rendu).
- Profil de compilation : rien à proposer (`lto = "fat"`, une unité de
  compilation : déjà le plus rapide à l'exécution).

**Garde-fous** : captures de l'aperçu identiques à l'octet près avant / après
(`salon`, `amis`, Paramètres : `pu-compte`, `pu-apparence`,
`pu-notifications`) ; `--bench-mem demarrage` : 11,1 Mo vivants avant comme
après (seuil 16 Mo, tenu) ; 0 image au repos, sans et sous trafic ; tests :
`platform::dirwatch::tests`, `platform::app_icon::tests`, et ceux de
`theme::watch` et `settings`, qui passent maintenant par le signal.

**À confirmer sur le vrai compte** (`tools\mesures.ps1`, les agents ne s'y
connectent pas) : dans « temps processeur par fil », `fil.theme` et
`fil.settings` proches de zéro au repos (78 et 31 ms en 65 s avant) ;
processeur moyen au repos ; qu'une modification de `theme.toml` dans un
éditeur s'applique toujours en moins d'une seconde ; l'icône de la fenêtre et
de la barre des tâches inchangée ; la durée réelle du décodage du READY
(taille du vrai READY inconnue : le banc en simule un de 4,76 Mo).
### Lot « gl » : le pilote graphique (16 novembre 2026)

Demande : réduire les 98 Mo que la fenêtre OpenGL vide prend sur les 121 du
démarrage, sans changer un pixel. Résultat : **le contexte OpenGL est demandé
à ANGLE** (la traduction OpenGL ES → Direct3D 11 de Chromium) au lieu du
pilote OpenGL du fabricant de la carte. egui dessine par le même `glow` ;
seul le pilote chargé change.

| `preview --bench-mem`, 3 s après la première image (Mo, 3 passes) | Avant (pilote OpenGL, carte dédiée¹) | ANGLE, carte dédiée | ANGLE, carte intégrée² |
|---|---:|---:|---:|
| Fenêtre vide : privée | 98,1 à 98,6 | 52,3 à 52,8 | **27,3 à 28,0** |
| Fenêtre vide : de travail privée (Gestionnaire des tâches) | 46,3 à 46,7 | 26,9 à 27,0 | **11,0 à 11,3** |
| Démarrage du compte simulé (`demarrage`) : privée | 120,4 à 121,7 | 86,5 à 86,6 | **61,0 à 61,7** |
| Démarrage du compte simulé : de travail privée | 74,2 à 74,7 | 48,2 à 48,6 | **30,5 à 31,1** |
| Démarrage du compte simulé : tas vivant | 11,1 | 11,1 | 11,1 |

Soit, au démarrage du compte simulé, **60 Mo privés de moins** (121,5 → 61,5)
et **44 Mo de moins dans le Gestionnaire des tâches** (74,4 → 30,6). Le nouvel
exécutable **sans** ANGLE à côté de lui (le repli) mesure comme l'ancien :
98,2 à 99,4 Mo privés fenêtre vide, 113,9 à 121,8 au démarrage. Charge de la
machine pendant ces passes : 2 à 9 %.

¹ Ce que fait la machine aujourd'hui, branchée au secteur : le pilote AMD
envoie un programme inconnu sur la carte **dédiée** (RX 5600M), bien que
l'écran soit branché sur l'intégrée. Sur l'intégrée, le pilote OpenGL est
pire encore : 167 Mo privés et 145 Mo de travail privé pour une fenêtre vide,
611 ms avant la première image (c'est sans doute ce que montre le
Gestionnaire des tâches sur batterie : les « 160 Mo » de départ).
² Ce que fera l'application installée : elle demande à Windows la carte
économe (voir plus bas). L'aperçu, lui, ne touche pas au registre : cette
colonne est mesurée avec une préférence posée pour le seul exécutable
d'essai, puis retirée.

#### Méthode : une fenêtre d'essai minimale

Un petit programme hors dépôt (egui seul sur un contexte `glutin`, 1100 × 720,
200 images forcées puis 3 s de repos, médiane de 3 passes) a isolé chaque
réglage. La machine compilait par moments : les temps sont indicatifs
(± 15 ms sur la première image), la mémoire est stable à ± 1 Mo.

| Piste | Privée (Mo) | De travail privée (Mo) | Première image (ms) | Image médiane / p95 (ms) | Processeur par image (ms) | Pixels |
|---|---:|---:|---:|---:|---:|---|
| Pilote OpenGL, réglages d'eframe (référence) | 99,7 | 68,2 | 207 | 2,17 / 2,74 | 3,1 | référence |
| Tampon de profondeur 24 bits + stencil 8 bits | 107,3 | 68,3 | 221 | 2,23 / 2,80 | 3,1 | – |
| MSAA × 4 | 145,2 | 69,1 | 215 | 2,21 / 2,68 | 3,0 | – |
| Sans synchronisation verticale | 107,4 | 68,7 | 223 | 1,59 / 2,05 | 2,6 | – |
| Fenêtre transparente (Mica, incrustation) | 100,1 | 68,3 | 210 | 1,98 / 2,64 | 2,8 | – |
| Profil de compatibilité, OpenGL 2.1, 4.6 | 99,7 à 100,5 | 68,1 à 68,6 | 203 à 220 | 2,02 à 2,24 | 2,9 à 3,3 | – |
| Simple tampon | 100,2 | 68,2 | 226 | 2,22 / 2,81 | 3,5 | – |
| Rendu logiciel (`hardware_acceleration: Off`) | – | – | – | – | – | pas de contexte : l'OpenGL 1.1 de Windows ne suffit pas à egui |
| Pilote OpenGL sur la carte intégrée | 167,5 | 145,4 | 611 | 2,10 / 2,63 | 4,6 | – |
| **ANGLE (Direct3D 11), carte dédiée** | **60,5** | **29,9** | 207 | 2,22 / 2,76 | 3,1 | 1/255 sur < 0,01 % |
| ANGLE, OpenGL ES 2 au lieu de 3 | 59,8 | 29,4 | 203 | 2,03 / 2,66 | 3,3 | – |
| **ANGLE, carte intégrée** | **39,1** | **18,0** | **157** | 2,15 / 2,81 | 2,5 | 1/255 sur < 0,01 % |
| wgpu : Direct3D 12, Vulkan, OpenGL | 91 à 277 | 62 à 182 | 299 à 708 | 1,87 à 2,38 | 3,5 à 11,3 | voir `docs/mesures-d3d.md` |

« – » : pixels non comparés (piste écartée avant). Ce que disent les premières lignes : **eframe demande déjà le contexte le
plus léger** (ni profondeur, ni stencil, ni MSAA ; l'anticrénelage d'egui est
fait par dégradé des bords, pas par le GPU). Aucun réglage du contexte ne
gagne quoi que ce soit ; la transparence est gratuite ; la synchronisation
verticale ne coûte pas de mémoire et sa suppression ferait dessiner pour
rien. Le poids est dans le pilote lui-même.

Bibliothèques chargées par la fenêtre vide (58 modules) : `atio6axx.dll`
(62 Mo d'image, le pilote OpenGL) et rien d'autre de lourd ; ni Media
Foundation, ni audio, ni capture, ni codec avant leur premier usage. Sous
ANGLE : `atidxx64.dll` (31 Mo, le pilote Direct3D 11), `libGLESv2.dll`
(7,8 Mo), `d3dcompiler_47.dll` (4,5 Mo, celui de Windows).

#### Ce qui est fait

- **ANGLE, par défaut sous Windows x64**, quand ses deux bibliothèques sont à
  côté de l'exécutable (`src/rendu/angle.rs`). Elles sont embarquées
  compressées dans l'exécutable (`assets/angle`, + 3,45 Mo) et posées dans le
  dossier d'installation au lancement de l'exécutable **installé** (8,5 Mo
  sur disque) ; jamais à côté d'un exécutable téléchargé ou de compilation.
  Reconnues par leur taille et leur en-tête : une mise à jour qui en change
  la version les repose.
- **Repli sur le pilote OpenGL, sans rien d'autre de changé**, si les
  bibliothèques manquent, si EGL refuse de s'initialiser (c'est `glutin` qui
  retombe sur WGL), si `FERROCORD_RENDU=opengl`, ou si le démarrage précédent
  sous ANGLE n'a pas atteint l'affichage : un témoin `angle.essai` est posé
  avant la fenêtre et retiré à la troisième image ; s'il est encore là au
  lancement suivant, c'est OpenGL (jusqu'à ce qu'on efface ce fichier ou
  qu'une mise à jour repose les bibliothèques).
- eframe 0.37 impose WGL sous Windows : `vendor/glutin-winit` est une copie
  de `glutin-winit` 0.5.0 avec une seule ligne de plus (« EGL d'abord » quand
  l'application le demande), branchée par `[patch.crates-io]`.
- **Carte économe** : l'exécutable installé écrit pour lui-même
  `GpuPreference=1;` dans les préférences graphiques de Windows (celles de
  Paramètres › Système › Écran › Graphiques), seulement s'il sert ANGLE et
  seulement si rien n'y est déjà : un choix fait par l'utilisateur n'est
  jamais remplacé, et la désinstallation ne retire que notre valeur. Pas de
  réglage dans les Paramètres de Ferrocord : celui de Windows existe déjà.
  Sur une machine à une seule carte, cela ne change rien.
- L'aperçu : `--angle` pose les bibliothèques à côté de lui ; les rapports
  des bancs nomment le rendu (`rendu`) et les bibliothèques graphiques
  réellement chargées (`pilotes`).

#### Pixels

Captures de l'aperçu (image dessinée, `--screenshot`), huit scènes (`guild`,
`amis`, Paramètres › Apparence, `mp-chat`, `emojis`, `galerie`,
`theme-degrade`, `parures`), 1375 × 900 :

- nouvel exécutable **sans** ANGLE contre l'ancien : identiques pixel pour
  pixel, les huit ;
- ANGLE contre pilote OpenGL : 23 à 88 pixels sur 1 237 500 (moins de
  0,01 %) diffèrent, **de 1/255 sur un canal**, jamais plus. C'est l'arrondi
  du mélange des couleurs par le GPU, qui n'est pas le même en Direct3D 11
  et en OpenGL (entre les deux cartes, sous ANGLE : 2 à 14 pixels, de 1/255
  aussi). Texte, coins, ombres, dégradés, emojis : mêmes pixels.

Ces comparaisons ont été faites sur un exécutable compilé sans optimisation
à l'édition de liens, les trois variantes capturées dans le même ordre.
Refaites sur l'exécutable final : `guild`, `mp-chat`, `galerie` et `parures`
donnent les mêmes chiffres (0 pixel sans ANGLE ; 23 à 95 pixels à 1/255 avec) ;
les quatre autres scènes diffèrent d'un lancement à l'autre **du même rendu**
(heure affichée, état de l'aperçu), autant sans ANGLE qu'avec : elles ne
disent rien du rendu, et la série précédente vaut pour elles.

À l'écran (capture de l'écran lui-même, fenêtre à barre de titre intégrée,
affichage à 125 %), fond Mica et acrylique compris : la moitié haute est
identique, et la moitié basse l'est aussi **décalée d'une ligne de pixels**.
C'est le pilote OpenGL qui **supprime des lignes** de l'image (un trait d'un
pixel peut disparaître : le « barré » d'un message n'était pas visible à cet
endroit), alors que la chaîne d'échange d'ANGLE montre l'image pixel pour
pixel. C'est la seule différence visible, et c'est un défaut d'avant qui
disparaît. La transparence (fenêtre vue à travers, incrustation vocale,
matière Mica) est la même. L'explication donnée d'abord ici (« winit retire
une ligne à la zone cliente ») était fausse : la zone cliente et la surface de
rendu ont la même taille ; la cause est mesurée au lot « gl2 », plus bas.

#### Vitesse (banc complet, 3 passes alternées, médianes)

`preview --bench` par défaut, exécutables optimisés, les trois configurations
à tour de rôle. **La machine n'était pas calme** (un autre lot compilait par
moments : charge relevée avant chaque passe de 2 à 15 %, un `rustc` actif
avant la deuxième passe « avant ») : les passes sont données une par une.

| Mesure (3 passes) | Avant (pilote OpenGL, dédiée) | ANGLE, dédiée | ANGLE, intégrée |
|---|---:|---:|---:|
| Fenêtre créée (ms) | 198 / 279 / 223 | 296 / 154 / 141 | 203 / 210 / 120 |
| Première image construite (ms) | 203 / 286 / 271 | 344 / 160 / 147 | 251 / 261 / 126 |
| Début de l'image suivante, première présentée (ms) | 231 / 324 / 299 | 441 / 242 / 233 | 300 / 307 / 173 |
| Image au repos, redessin forcé : médiane (ms) | 1,44 / 1,72 / 1,42 | 1,81 / 1,98 / 1,79 | 1,82 / 1,96 / 2,00 |
| Image au repos : p95 | 1,88 / 2,10 / 1,85 | 2,10 / 2,29 / 2,15 | 2,27 / 2,32 / 2,31 |
| Défilement : médiane | 1,59 / 1,99 / 1,63 | 2,02 / 2,15 / 1,89 | 2,06 / 2,19 / 2,14 |
| Défilement : p95 | 2,14 / 2,45 / 2,04 | 2,50 / 2,50 / 2,38 | 2,56 / 2,70 / 2,57 |
| Arrivée de 50 messages/s : médiane | 1,77 / 2,12 / 1,82 | 2,13 / 2,19 / 2,18 | 2,23 / 2,39 / 2,36 |
| Changement de salon : médiane | 1,69 / 2,23 / 1,96 | 2,34 / 2,22 / 2,25 | 2,55 / 2,50 / 2,35 |
| Changement de salon : p95 | 2,13 / 2,76 / 2,32 | 2,90 / 2,72 / 2,63 | 3,22 / 2,95 / 2,66 |
| Historique : médiane | 1,67 / 1,68 / 1,68 | 1,95 / 1,99 / 1,92 | 2,33 / 2,17 / 2,10 |
| Trafic : médiane | 1,62 / 1,59 / 1,79 | 1,95 / 2,18 / 1,88 | 2,26 / 2,19 / 2,10 |
| Processeur par image au repos : fil d'interface + autres fils (ms) | 1,77 + 1,72 / 2,03 + 1,77 / 1,88 + 1,41 | 2,60 + 0,57 / 2,45 + 0,00 / 2,45 + 0,21 | 2,34 + 0,16 / 2,50 + 0,21 / 2,92 + 0,21 |
| Processeur par image au défilement : fil d'interface + autres fils | 1,82 + 1,51 / 2,45 + 1,67 / 1,93 + 1,62 | 3,02 + 0,73 / 2,71 + 0,31 / 2,60 + 0,78 | 2,71 + 0,73 / 2,87 + 0,47 / 3,02 + 0,37 |
| Mémoire après chargement : privée (Mo) | 125,8 / 125,7 / 125,2 | 90,1 / 89,7 / 90,9 | 61,4 / 62,3 / 61,5 |
| Mémoire après chargement : de travail privée | 80,3 / 81,2 / 79,8 | 46,8 / 46,7 / 47,4 | 29,1 / 29,6 / 29,6 |
| Mémoire en fin de banc : privée | 176,9 / 176,5 / 177,2 | 140,2 / 140,3 / 138,9 | 130,1 / 130,0 / 129,8 |
| Redessins en 10 s de repos, images au repos sous trafic | 0 / 0 / 0 | 0 / 0 / 0 | 0 / 0 / 0 |
| Verdicts du banc (11) | tous tenus | tous tenus | tous tenus |

Ce qu'il faut en retenir, sans l'enjoliver :

- **Une image dure 0,3 à 0,5 ms de plus sur le fil d'interface** (médiane
  1,8 à 2,0 ms au repos au lieu de 1,4 à 1,7 ; p95 de 2,1 à 3,2 ms selon la
  phase au lieu de 1,9 à 2,8). C'est au-delà du bruit et c'est le prix
  d'ANGLE : le pilote OpenGL d'AMD fait une partie de son travail sur un fil
  à lui, la traduction vers Direct3D 11 se fait sur le nôtre. Tous les
  budgets (4 ms) restent tenus, avec 1 ms de marge au pire.
- **Le processeur consommé par image baisse** : 3,3 à 4,1 ms (fil d'interface
  + fils du pilote) avant, 2,5 à 3,8 ms sous ANGLE, soit en moyenne 0,7 ms de moins au
  repos et 0,3 au défilement. L'image est un peu plus longue, mais coûte moins.
- **Démarrage** : la fenêtre est créée aussi vite ou plus vite (120 à 210 ms
  contre 198 à 279, hors première passe perturbée) et la première image est
  présentée dans les mêmes temps (173 à 307 ms contre 231 à 324). Aucun
  recul mesurable dans le bruit de cette série ; à refaire machine calme.
  Contre le pilote OpenGL sur la carte intégrée (611 ms dans la fenêtre
  d'essai), le démarrage est deux fois plus court.
- Au repos, rien ne change : 0 image dessinée.

Si ces 0,3 à 0,5 ms par image devaient compter davantage que 60 Mo, le défaut
se renverse en une ligne (`Rendu::default` dans `src/rendu.rs`) ; ANGLE reste
alors disponible par `FERROCORD_RENDU=angle`.

#### Écarté, et pourquoi

- **Réglages du contexte OpenGL** (profondeur, stencil, MSAA, profil,
  version, simple tampon, sRGB, transparence) : déjà au plus bas, voir le
  tableau.
- **wgpu** (Direct3D 12, Vulkan, OpenGL) : remesuré, toujours plus lourd et
  plus lent (`docs/mesures-d3d.md`).
- **Forcer la carte dédiée ou intégrée avec le pilote OpenGL** : l'intégrée
  coûte 68 Mo de plus et triple le démarrage ; la dédiée est déjà le choix
  du pilote AMD.
- **Libérer le contexte quand la fenêtre est réduite dans la zone de
  notification** : eframe ne sait pas détruire puis recréer le contexte sans
  recréer la fenêtre ; aucune image n'est déjà dessinée fenêtre masquée
  (0 redessin au repos). Avec ANGLE il reste une vingtaine de Mo à y gagner :
  non fait.
- **Profil de compilation** : il est déjà au plus serré (`opt-level = 3`,
  LTO « fat », une unité de génération, symboles retirés). `panic = "abort"`
  casserait le rapport de plantage et le rattrapage des décodeurs ;
  `opt-level = "s"` ne toucherait que des pages de code, partagées et non
  comptées dans la mémoire privée. PGO : l'outil (`llvm-profdata`) n'est pas
  installé ; à proposer plus tard, gain attendu sur le temps par image, pas
  sur la mémoire.
- **mimalloc** : non essayé. Le tas de Ferrocord ne pèse que 11 Mo vivants ;
  le gain estimé (0 à 4 Mo) est vingt fois plus petit que celui du pilote, et
  chaque essai coûte une compilation complète.

#### Ce qui dépend de la machine, et ce qui reste à confirmer

- Les chiffres sont ceux d'**un** ordinateur : pilotes AMD 31.0.21925 (carte
  intégrée) et 32.0.21045 (RX 5600M). Le sens du gain est général (le pilote
  Direct3D 11 est plus léger que le pilote OpenGL chez tous les fabricants,
  c'est pourquoi Chromium et Firefox font de même), pas son ampleur : avec un
  pilote Intel ou NVIDIA, le pilote OpenGL part de moins haut. Rien dans le
  code n'est propre à AMD.
- **Le vrai `ferrocord.exe` installé n'a pas été lancé** (les agents ne le
  lancent pas) : la pose des bibliothèques dans le dossier d'installation, la
  préférence de carte et le témoin de démarrage sont couverts par des tests
  (dossier temporaire, registre simulé), pas par un essai réel. À vérifier
  après installation : `libEGL.dll` et `libGLESv2.dll` à côté de
  `ferrocord.exe`, la colonne « Mémoire » du Gestionnaire des tâches, et
  « Moteur GPU » qui doit nommer la carte intégrée.
- À regarder une fois à l'œil : l'incrustation vocale, le fond Mica, la
  lecture d'une vidéo, un partage d'écran (la préférence de carte vaut aussi
  pour l'encodeur vidéo matériel de Windows), la sortie de veille et le
  bureau à distance (perte du périphérique Direct3D).
- Les mentions de licence des bibliothèques qu'ANGLE lie lui-même : recopiées
  dans Paramètres › À propos au lot « gl2 » (`assets/angle/tiers`).
- Retour en arrière sans recompiler : la variable d'environnement
  `FERROCORD_RENDU=opengl` (supprimer les deux bibliothèques ne suffit pas :
  l'exécutable installé les repose au lancement suivant).

Taille : `preview.exe` passe de 39 333 376 à 42 805 760 octets
(+ 3 472 384, soit + 8,8 % : les deux bibliothèques compressées et 2 Kio de
code). `ferrocord.exe` contient le même ajout et n'a pas été recompilé dans
ce lot : + 3,5 Mo attendus. Sur disque, l'installation gagne en plus les deux
bibliothèques posées (8,5 Mo). Compilation : inchangée (12 min 51 s pour
l'aperçu en release, LTO « fat », machine occupée).

Téléchargement fait pour ce lot : l'archive officielle
`electron-v43.8.10-win32-x64.zip` (GitHub d'Electron, sha256 vérifié contre
`SHASUMS256.txt`), dont seuls `libEGL.dll` et `libGLESv2.dll` ont été gardés
(`assets/angle/LISEZMOI.md` : source, version, sommes de contrôle, licence).
Aucun exécutable de l'archive n'a été lancé.

### Lot « long » : usage prolongé, coût par image, READY (16 novembre 2026)

Demande : réduire la mémoire et le processeur là où les lots « ram » et
« cpu » n'avaient pas regardé (après des heures d'usage, par image en
activité, décodage du READY), sans changer un pixel. Méthode inchangée :
mesurer d'abord, ne garder que ce qui gagne, passes alternées avant / après.

**Nouveaux outils**

- `preview --bench-long <visites>` (`examples/bench/long.rs`) : usage
  prolongé rejoué en accéléré sur le compte **simulé** (READY de 100 serveurs
  par le vrai décodage). Cinq tours identiques de : `visites` salons ouverts à
  la suite, tous différents (500 pour la référence ; pages servies à la
  demande par `Cmd::History`, une remontée dans l'historique par salon,
  messages avec images et embeds), deux heures d'événements de la passerelle
  au rythme d'un vrai compte (21 600 paquets : messages dans le salon affiché,
  dans des salons déjà visités et jamais ouverts, modifications, suppressions,
  réactions, « écrit… », présences de 20 000 personnes, salons renommés),
  25 reconnexions (RESUMED, et un READY complet une fois sur cinq). Après
  chaque tour : tas vivant (exact), mémoire privée, tas engagé, caches,
  handles, fils. Les trois premiers tours remplissent les caches ; verdicts
  entre le troisième et le dernier : tas vivant + 3 Mo au plus, mémoire privée
  + 16 Mo, handles + 24, fils + 2, tas vivant final sous 40 Mo (code de
  sortie 1 sinon). La synchronisation verticale est coupée : le banc dure
  moins d'une minute.
- `--bench` donne les **allocations par image** de chaque phase, et
  `FERROCORD_BANC_PROFIL=<phase>` les attribue à leur site d'appel
  (exécutable `dev`, pour les symboles) : c'est le profil du travail refait à
  chaque image. `FERROCORD_BANC_TRACE=<octets>` sait ne rendre que les blocs
  demandés après le premier tour du banc long : ce qu'un tour de plus laisse.
- `--bench-atlas-libre` : le banc sans la borne de l'atlas des polices, dans
  le même exécutable.

**Chantier 1 : usage prolongé.** Inventaire d'abord : tout ce qui grossit
avec l'usage est déjà plafonné (20 salons de 500 messages en LRU, 5 000
personnes, 16 Mo de textures, 12 Mo et 1 000 entrées de mises en page, etc.).
Restent sans plafond de petits états seulement : réponses en cours par salon
(`ui/drafts.rs`), spoilers dévoilés, vues de salon périmées, restes d'un
serveur quitté. Puis le banc (`--bench-long 500`, exécutable de ce lot,
relevés après chaque tour) :

| Relevé | Départ | Tour 1 | Tour 2 | Tour 3 | Tour 4 | Tour 5 |
|---|---:|---:|---:|---:|---:|---:|
| Tas vivant (Mo) | 13,0 | 24,1 | 25,5 | 27,4 | 27,9 | 28,1 |
| Mémoire privée (Mo) | 136,6 | 169,1 | 179,7 | 178,6 | 180,8 | 181,8 |
| Tas engagé (Mo) | 85,7 | 116,4 | 120,2 | 121,0 | 123,2 | 124,4 |
| Textures des images (Mo, plafond 16) | 0,9 | 14,8 | 15,3 | 15,2 | 15,8 | 15,1 |
| Mises en page (Mo) | 0,1 | 3,9 | 3,9 | 3,9 | 3,9 | 3,9 |
| Handles | 364 | 365 | 365 | 365 | 365 | 366 |
| Fils | 24 | 25 | 25 | 23 | 23 | 23 |

Cinq passes en tout (deux sur la base, trois sur ce lot, exécutables
d'itération compris) : tas vivant final de 27,3 à 28,4 Mo, mémoire privée
finale de 180,0 à 182,6 Mo ; entre le troisième et le dernier tour, tas
vivant de − 0,8 à + 1,3 Mo, mémoire privée de + 1 à + 12 Mo (les textures
n'atteignent leur plafond de 16 Mo qu'au deuxième, troisième ou quatrième tour
selon la passe). Tous les verdicts sont tenus à chaque passe, avant comme
après : ce lot ne change pas la mémoire d'usage prolongé, il la mesure.
Images pendant les visites de salons : médiane 2,3 ms, p95 4,2 ms ; maximum
de 8,4 à 9,2 ms sur quatre passes et 18,4 ms sur la cinquième (une image sur
10 005, à l'ouverture d'un salon).

Lecture : pas de fuite. Le tas vivant se remplit pendant les trois premiers
tours puis ne bouge plus (les tables atteignent leur plafond : la trace des
blocs demandés après le premier tour et encore vivants à la fin ne montre que
elles, la plus grosse étant la table des membres, 1,26 Mo, et les
remplacements dus aux READY complets). Aucun pixel n'est gardé côté Rust. La
mémoire privée dépasse le tas vivant de la copie des textures par le pilote
graphique et du tas engagé après les pointes (121 à 124 Mo engagés pour 28
vivants) : ce sont les postes déjà décrits par le lot « ram ». Handles et fils
stables sur 125 reconnexions (25 par tour). Aucune correction mémoire n'était
donc à faire ; le banc reste comme garde-fou (verdicts ci-dessus).

À noter : `App::logic` d'eframe 0.37 tourne même fenêtre masquée ou réduite ;
la file des événements de la passerelle est donc vidée, elle ne grossit pas
pendant des heures de fenêtre réduite (vérifié dans le code d'eframe, pas au
banc, qui ne réduit pas la fenêtre).

**Chantier 2 : coût par image.** Profil des allocations
(`FERROCORD_BANC_PROFIL`) : 1 320 allocations par image au repos, 2 455 au
défilement. Par site :

- `Popup::style` par `context_menu` : environ 254 par image, une par ligne du
  rail et de la liste des salons, visible ou non ;
- tessellation d'egui : les mailles de texte, environ 430 Ko copiés par image ;
- `emoji::truncated`, `job` et `split` pour les noms de salons et de membres,
  `guild_acronym` (59) : refaits à chaque image ;
- le rail construit ses 100 serveurs et la liste ses 50 salons à chaque image.

Les 17 225 allocations par image du changement de salon viennent du faux
serveur du banc (liste des membres fabriquée dans un fil), pas de
l'application.

**L'écart de 0,2 ms du lot « ram » : tranché, ce n'est pas le code.** Six
passes alternées de cinq séries (`--bench --bench-frames 400 --bench-deep 300
--bench-quiet 3`, charge de 1 à 9 % avant chaque mesure, aucun `rustc`) :
`avant` (main), `après` (ce lot), `libre` (l'exécutable d'après avec
`--bench-atlas-libre`), et les deux exécutables du lot « ram », `base` et
`fin`, où l'écart avait été vu. Passes 1 à 3 dans l'ordre avant, après,
libre, base, fin ; passes 4 à 6 dans l'ordre inverse. Médiane du temps
d'image au repos, par passe (ms) :

| Série | 1 | 2 | 3 | 4 | 5 | 6 | min – médiane – max |
|---|---:|---:|---:|---:|---:|---:|---:|
| avant | 1,69 | 1,48 | 1,79 | 1,79 | 1,68 | 1,81 | 1,48 – 1,74 – 1,81 |
| après | 1,77 | 1,73 | 1,68 | 1,61 | 1,71 | 1,57 | 1,57 – 1,69 – 1,77 |
| libre | 1,81 | 1,61 | 1,61 | 1,79 | 1,78 | 1,74 | 1,61 – 1,76 – 1,81 |
| base (ram) | 1,81 | 1,87 | 1,71 | 1,81 | 1,71 | 1,81 | 1,71 – 1,81 – 1,87 |
| fin (ram) | 1,75 | 1,89 | 1,82 | 1,58 | 1,46 | 1,80 | 1,46 – 1,78 – 1,89 |

- Un même exécutable varie de 0,3 à 0,4 ms d'une passe à l'autre (avant :
  1,48 à 1,81 ; fin : 1,46 à 1,89) : plus que l'écart à expliquer.
- `après` et `libre` sont le même exécutable, avec et sans la borne de
  l'atlas : 1,69 contre 1,76, dans le bruit. La borne de l'atlas ne coûte rien.
- `base` et `fin` du lot « ram » : 1,81 contre 1,78. L'écart ne se reproduit
  pas.
- La place dans la passe compte : la série mesurée en premier après une pause
  est la plus rapide (avant en tête : 1,69 1,48 1,79 ; en queue : 1,79 1,68
  1,81 ; fin en queue : 1,75 1,89 1,82 ; en tête : 1,58 1,46 1,80), sans doute
  la fréquence du processeur. C'est l'ordre fixe des passes du lot « ram »
  qui avait fabriqué l'écart.

Avant / après sur les autres phases (min – médiane – max des six passes, ms) :

| Phase | Médiane avant | Médiane après | Maximum avant | Maximum après |
|---|---:|---:|---:|---:|
| Repos | 1,48 – 1,74 – 1,81 | 1,57 – 1,69 – 1,77 | 2,25 – 2,49 – 2,73 | 2,34 – 2,44 – 2,76 |
| Défilement | 1,73 – 1,88 – 2,04 | 1,82 – 1,89 – 2,03 | 2,74 – 2,90 – 3,29 | 2,61 – 3,09 – 4,54 |
| Arrivée de 50 messages par seconde | 1,86 – 2,03 – 2,20 | 1,94 – 2,03 – 2,15 | 2,94 – 3,08 – 3,40 | 2,98 – 3,12 – 3,30 |
| Changement de salon | 1,86 – 2,15 – 2,26 | 1,89 – 2,13 – 2,24 | 2,72 – 2,90 – 3,16 | 2,75 – 2,97 – 3,46 |
| Historique | 1,87 – 1,90 – 1,95 | 1,67 – 1,80 – 1,92 | 4,43 – 4,66 – 5,13 | 4,74 – 5,03 – 5,48 |

Aucune différence au-delà du bruit, et c'est attendu : ce lot ne change rien
de ce qui tourne à chaque image. L'objectif « maximum sous 8 ms » est tenu au
banc principal avant comme après (5,5 ms au plus) ; il ne l'est pas au banc
long (voir plus haut : 8,4 à 18,4 ms à l'ouverture d'un salon). Mémoire
privée à la fin du banc : 160,6 – 161,3 – 161,7 Mo avant, 157,5 – 159,3 –
162,7 Mo après.

**Essayé pour écrêter les maximums, puis retiré** : une borne en octets sur
les textures envoyées au processeur graphique par image (2 Mo, en plus des
32 textures). Maximum d'image pendant les visites du banc long : 8,4 et
8,8 ms sans la borne, 9,2 et 8,6 ms avec ; phase « historique » du banc
principal : 4,7 ms sans, 5,0 ms avec. Aucun gain : retirée. Les exécutables
« après » mesurés ici la contenaient encore ; le code livré est le même sans
elle (les mesures du READY et des paquets n'en dépendent pas).

**Chantier 3 : READY en une passe.** Deux causes, deux corrections
(`src/net/raw.rs`) :

1. *Tolérance sans copie.* `Item<T>`, `de_lenient` (580 sites), les
   identifiants et permissions « chaîne ou nombre » recopiaient le texte de
   chaque champ dans un `Box<RawValue>` avant de le relire. Le texte brut est
   maintenant prêté par serde_json (`with_raw`) : même relecture, sur le
   texte d'origine. Les anciens `untagged` (qui passaient par un arbre
   `Content`) sont lus par un visiteur direct (`Loose`).
2. *Serveurs découpés une fois.* Le READY et chaque GUILD_CREATE étaient
   relus en entier par cinq décodeurs (principal, relations, communauté,
   vocal, appels). Le tableau des serveurs est découpé une seule fois en
   champs bruts (`Parts`, `Shared`), et chaque décodeur ne lit que les champs
   qu'il déclare. Le READY principal reste lu d'un bloc (son message d'erreur
   est inchangé).

La tolérance est la même, et c'est vérifié : chaque lecteur réécrit est
comparé à l'ancien (gardé dans les tests, module `old`) sur toutes les formes
(absent, `null`, mauvais type, nombre pour chaîne, objet à la place d'un
tableau, clés en double, échappements dans les clés) ; chaque décodeur
partagé est comparé à sa lecture du texte entier
(`shared_split_reads_like_the_whole_text` dans `community`, `voicegw`,
`calls` ; `parts_read_like_the_whole_text`,
`lenient_readers_match_the_copying_ones_on_every_shape`).

**Avant / après** (`--bench-cpu 3`, six passes alternées, charge de 5 à 9 %,
compte simulé : READY de 4,76 Mo, 100 serveurs) :

| Mesure | Avant (min – médiane – max) | Après (min – médiane – max) |
|---|---:|---:|
| Décodage du READY (ms) | 134,9 – 136,3 – 137,0 | 89,0 – 89,8 – 91,4 |
| Allocations du READY | 603 884 – 605 749 – 606 647 | 173 125 – 173 864 – 179 121 |
| Image qui applique le READY (ms) | 7,6 – 8,3 – 9,3 | 8,3 – 9,0 – 9,9 |
| Décodage des jeux détectables (ms) | 34,0 – 34,4 – 35,9 | 27,0 – 27,7 – 29,1 |
| Allocations des jeux détectables | 300 531 | 185 763 |
| Processeur du lancement au calme (ms) | 469 – 570 – 609 | 406 – 508 – 625 |
| Délai jusqu'au calme (ms) | 394 – 636 – 650 | 338 – 587 – 594 |
| MESSAGE_CREATE (µs ; allocations) | 2,75 ; 15 | 2,23 ; 6 |
| MESSAGE_UPDATE | 6,68 ; 32 | 5,47 ; 13 |
| MESSAGE_DELETE | 0,55 ; 3 | 0,34 ; 0 |
| TYPING_START | 1,77 ; 13 | 1,43 ; 7 |
| PRESENCE_UPDATE | 1,12 ; 8 | 0,83 ; 2 |
| MESSAGE_REACTION_ADD | 3,09 ; 28 | 2,30 ; 14 |

Lecture honnête : le READY gagne 46 ms (34 %) et 432 000 allocations, moins
en temps que les 60 à 80 ms estimés (le READY principal est encore relu d'un
bloc), plus en allocations. Les paquets courants gagnent 19 à 38 % et la
moitié de leurs allocations ou plus. Le processeur jusqu'au calme baisse de
60 ms en médiane, dans un bruit de 150 ms (pas d'horloge de 15,6 ms).
L'image qui applique le READY ne change pas (0,7 ms d'écart, dans le bruit).
Mémoire du démarrage (`--bench-mem demarrage`, trois passes alternées) :
pointe du tas pendant le READY 16,7 → 14,3 Mo, mémoire privée après 3 s
122,1 à 122,7 → 119,0 à 119,5 Mo, tas vivant 11,1 Mo avant comme après.

**Essayé puis retiré ou laissé**

- Virtualiser le rail et la liste des salons (ne construire que les lignes
  visibles) : c'est le premier poste par image, mais le glisser-déposer, les
  menus contextuels, le focus clavier et les identifiants d'egui en dépendent ;
  risque de changement visible, non fait dans ce lot.
- 16,5 Mo de `egui::id::id_source` vus dans le profil : table de débogage
  d'egui, absente de l'exécutable optimisé. Rien à corriger.
- Plafonds de caches plus bas : aucun gain au banc long (le tas vivant tient
  sous 29 Mo), et un plafond plus bas referait des requêtes.

**Garde-fous** : captures de l'aperçu identiques à l'octet près avant / après
(`salon`, `amis`, `pu-compte`, `pu-apparence`, `pu-notifications`) ;
`cargo clippy --all-targets` sans avertissement ; `cargo test -- --skip
state_table` : aucun échec ; `--bench-long 500` :
tous les verdicts tenus ; aucun changement de ce que Discord voit (mêmes
paquets, mêmes requêtes : seul le décodage change).

**À confirmer sur le vrai compte** (le banc joue un compte simulé, READY de
4,76 Mo et 100 serveurs) : la durée réelle du décodage du READY
(`FERROCORD_PERF`) ; qu'aucun serveur, salon, rôle, état vocal ou appel ne
manque après connexion (la tolérance est testée sur des formes fabriquées, pas
sur celles du vrai compte) ; la mémoire privée après plusieurs heures
(`tools\mesures.ps1`), que le banc long ne fait que rejouer en accéléré.

**Non fait, par gain estimé**

- Rail et liste des salons ne construisant que les lignes visibles : 300 à
  500 allocations et 0,2 à 0,4 ms de moins par image, estimés.
- Jeux détectables sans `String` par champ : environ 100 000 allocations de
  moins, une fois par session, hors du fil d'interface.
- READY principal lu par `Parts` lui aussi : une relecture du texte de moins
  (10 à 15 ms estimés), au prix d'un message d'erreur différent.
- Tables de personnes : environ 5 Mo quand les plafonds sont atteints ; des
  chaînes partagées en gagneraient 1 à 2.
- Plafonner les petits états sans borne (réponses en cours, spoilers
  dévoilés, vues périmées) : quelques Ko par heure au pire.
- Copie des textures gardée par le pilote graphique : hors de ce lot (rendu).

#### Travail par image et par événement (état et réseau)

- Le bouton « Suivre » d'un salon d'annonces lit un cache des salons cibles,
  refait seulement quand les permissions changent.
- Les recherches de salon (nom, type, existence) passent par la table salon
  vers serveur, au lieu de parcourir tous les serveurs.
- Une rafale de créations ou de mises à jour de salons ne recalcule le
  serveur et le compte des non-lus qu'une fois par passe ; les listes de
  membres ne sont refaites que pour un changement de rôles ou de langue,
  et seulement pour le serveur concerné.
- L'heure de Discord (en-tête `Date`) n'éveille plus l'interface ; la
  présence voulue n'est recalculée qu'une fois par passe.
- Le READY n'est plus relu pour les relations, états de lecture et MP :
  ils viennent du même décodage que le reste.

### Lot « gl2 » : suites du rendu ANGLE (16 novembre 2026)

Le lot « gl » avait laissé cinq écarts. Ce qui suit dit, pour chacun, ce qui a
été mesuré, ce qui est corrigé et ce qui ne l'est pas. Mesures brutes hors
dépôt ; la machine n'était pas seule (un autre lot compilait par moments) :
la charge relevée avant chaque passe est donnée.

#### 1. La « ligne de pixels » : ce n'est pas la fenêtre, c'est le pilote OpenGL

Méthode : la fenêtre de l'aperçu est capturée par Windows (`PrintWindow`,
contenu composé par le bureau, zone cliente seule) et comparée ligne à ligne à
l'image dessinée (`--screenshot`, lue dans le tampon de rendu). Affichage à
125 %, barre de titre intégrée sauf mention.

| Fenêtre (zone cliente) | ANGLE | Pilote OpenGL, carte dédiée (choix du pilote AMD) | Pilote OpenGL, carte intégrée |
|---|---|---|---|
| 1375 × 900 (taille par défaut) | identique : 900 lignes sur 900 | **3 lignes supprimées** (vers 150, 453 et 756), image tassée sur 897 lignes | identique |
| 1375 × 900, barre de titre de Windows | – | **1 ligne supprimée** (au milieu) | – |
| 1375 × 901, 1375 × 902, 1282 × 841 | identique (841 sur 841 mesuré) | lignes supprimées | identique (1282 × 841) |
| 1182 × 791 | – | identique | – |
| Agrandie (1920 × 1080) | identique | identique | – |
| Réduite puis restaurée ; 60 redimensionnements en rafale puis retour à 1375 × 900 | identique (0 pixel d'écart avec la fenêtre d'avant) | – | – |

« Identique » : même image ligne pour ligne, aux quelques dizaines de pixels
à 1/255 près qui séparent déjà les deux rendus (7 à 47 pixels).

Ce que cela établit :

- **La surface de rendu et la zone cliente ont la même taille** (1375 × 900
  dans les deux cas, `GetClientRect` et tampon lu), avec la barre intégrée
  comme avec celle de Windows. Le traitement de `WM_NCCALCSIZE`
  (`src/platform/caption.rs`) n'y est pour rien : il ne retire rien à la
  hauteur, et le défaut existe aussi avec la barre de titre de Windows.
  L'explication du lot « gl » était fausse.
- **Le défaut est dans la présentation du pilote OpenGL d'AMD quand il
  dessine sur la carte dédiée pour un écran branché sur l'intégrée** : selon
  la taille de la fenêtre, l'image est tassée d'une à trois lignes. Le même
  pilote sur la carte intégrée (préférence posée pour le seul exécutable
  d'essai, puis retirée) montre l'image exacte, et la fenêtre agrandie aussi.
- **Sous ANGLE, le rendu par défaut, l'image est exacte dans tous les états
  essayés** : il n'y avait rien à corriger dans Ferrocord, et rien n'a été
  changé dans la fenêtre. Ce que l'on voyait « décalé » après le lot « gl »,
  c'est l'image enfin entière.
- **Le repli OpenGL garde donc ce défaut sur cette machine** (c'est l'affichage
  d'avant le lot « gl », ni pire ni meilleur). Le seul moyen de l'ôter serait
  de forcer la carte intégrée pour le repli, ce qui coûte 68 Mo et triple le
  démarrage (tableau du lot « gl ») : non fait, le repli est un cas rare.

Non vérifié : les échelles 100 % et 150 % et le passage d'un écran à l'autre
(il faudrait changer un réglage du système), l'ancrage à gauche et à droite
(non essayé à part : c'est un simple changement de taille de la fenêtre, et
les changements de taille sont exacts), et le plein écran. `PrintWindow`
donne trois lignes là où la capture d'écran du lot « gl » en voyait une : le
nombre dépend de la taille de la fenêtre, le sens est le même.

#### 2. Le coût par image sous ANGLE : mesuré, situé, pas réduit

Cinq passes alternées du banc (tableau de la mesure finale, plus bas) :

- **l'image reste plus longue de 0,1 à 0,3 ms sur le fil d'interface**
  (médiane au repos 2,04 ms contre 1,75 ; défilement 2,15 contre 1,90 ;
  changement de salon 2,28 contre 2,18), les plages des deux rendus se
  recouvrant en partie ;
- **l'écart est tout entier dans l'envoi à la carte** : la mise en page dure
  autant (1,02 à 1,25 ms dans les deux cas), le reste de l'image (découpage en
  triangles et appels OpenGL) dure 0,61 à 0,64 ms avec le pilote OpenGL et
  0,77 à 0,92 ms avec ANGLE, soit + 0,25 ms : ANGLE traduit chaque appel sur
  notre fil, le pilote OpenGL les met en file pour un fil à lui ;
- **le processeur total par image reste plus bas sous ANGLE** : 2,50 + 0,26 ms
  (fil d'interface + autres fils) contre 2,24 + 1,30 au repos ; 2,81 + 0,52
  contre 2,34 + 1,25 au défilement ; 2,81 + 0,89 contre 2,50 + 2,03 à
  l'arrivée de messages.

Essai fait et retiré : **un seul envoi de sommets et d'indices par image**
(copie modifiée d'`egui_glow`, tous les maillages mis bout à bout, découpe et
texture redonnées seulement quand elles changent), au lieu de deux envois par
maillage. Image identique au pixel près (13 scènes × 2 rendus : 0 pixel
d'écart), mais **aucun gain sous ANGLE** (médiane au repos 1,82 contre 1,80
dans la passe la plus calme) et **une perte avec le pilote OpenGL**
(1,77 à 1,79 ms contre 1,53 à 1,70 sans). Le code n'a pas été gardé.

Ce qui reste à essayer, et pourquoi ce n'est pas fait ici : le chemin de
présentation direct d'ANGLE (`EGL_EXPERIMENTAL_PRESENT_PATH_FAST_ANGLE`, qui
évite une copie de l'image entière à chaque échange) et les autres attributs
EGL se règlent à la création de l'affichage, dans `glutin`, qu'il faudrait
copier dans `vendor/` comme `glutin-winit`. Ils jouent sur l'échange de
tampons, que la mesure « image » ne compte pas : le gain attendu est sur le
processeur du fil d'interface (les 0,3 à 0,5 ms qu'il consomme de plus), pas
sur la durée d'une image. Pour celle-ci, il faudrait un profil appel par
appel de la traduction d'ANGLE, non fait. Tous les budgets (4 ms) restent
tenus, 11 verdicts sur 11 à chaque passe.

#### 3. Vérifications visuelles (aperçu, image dessinée, 1375 × 900)

Chaque scène capturée sous le pilote OpenGL puis sous ANGLE :

| Scènes | Pixels différents |
|---|---|
| `guild`, `incrustation` (incrustation vocale), `mica`, `mica-acrylique`, `lecteur`, `lecteur-plein`, `videos`, `parures`, `parures-animees`, `polices-nom`, `theme-degrade`, `gifs`, `galerie`, `zoom`, `emojis`, `appel-partage`, `glyphes`, `fond-image`, `partage`, `partage-ecrans` | 3 à 102 sur 1 237 500, **tous de 1/255** |
| `effet-fixe` (effet de profil, image fixe) | 65 à 123 de plus de 2/255, tous dans l'heure affichée (lignes 729 à 738) : autant entre deux lancements du même rendu |
| `effet`, `profil-carte` (effet de profil animé) | 5 500 à 10 200 à l'instant « image stable », qui n'est pas le même d'un rendu à l'autre ; **à instant fixe (`--at 3000`) : 165, dont 71 dans l'heure affichée**, comme entre deux lancements du même rendu |

Aucune différence de rendu : textures vidéo, plaques animées avec alpha,
effets de profil, dégradés et halos des noms, vignettes du sélecteur de
partage (sources factices de l'aperçu), GIF, grandes images au zoom, atlas des
polices. La taille maximale de texture de Direct3D 11 (16 384) dépasse la
borne de l'atlas (8 192) ; les scènes `glyphes`, `zoom` et `galerie` le
confirment.

**Perte du rendu** (pilote réinitialisé ou mis à jour, carte retirée) : un
contexte perdu ne se répare pas dans le processus (toutes les textures
seraient à refaire, et eframe ferme la fenêtre sur la première erreur
d'échange, sans rendre l'erreur). Ferrocord reconnaît maintenant cette sortie
(`src/rendu.rs`, `finish`) et **se relance**, comme après une mise à jour ;
moins de vingt secondes après le lancement, la relance se fait sur le pilote
OpenGL et ANGLE attend la version suivante. Direct3D n'offre aucun moyen de
retirer un périphérique sans toucher au pilote : le chemin est essayé en
détruisant la surface EGL dans le dos d'eframe (`FERROCORD_RENDU_PERTE=40`
dans l'aperçu), ce qui fait échouer l'échange suivant au même endroit. Vu :
la fenêtre se ferme, le témoin reste avec la version, les deux lancements
suivants passent par le pilote OpenGL. Non essayé : une vraie perte (sortie de
veille, bureau à distance, changement de carte) et la relance de
l'application elle-même (l'aperçu ne se relance pas).

À regarder une fois à l'œil, parce qu'une capture ne le montre pas : le
redimensionnement continu à la souris (scintillement, bande noire), la
matière Mica réellement vue à travers la fenêtre, une vraie vidéo, un vrai
partage d'écran.

#### 4. Robustesse de la pose

Tout est décrit dans `docs/distribution.md` (début) et couvert par les tests
de `src/rendu/angle.rs`. Essayé aussi sur l'aperçu : une bibliothèque altérée
d'un octet au-delà de son en-tête n'est pas chargée (rendu OpenGL, fichier
effacé) ; deux exemplaires lancés ensemble démarrent tous deux sous ANGLE et
ne laissent pas de témoin. Coût de la vérification : les deux fichiers
(8,5 Mo) sont lus et hachés à chaque lancement ; la fenêtre est pourtant créée
aussi vite qu'avant (145 à 169 ms ici, 120 à 210 au lot « gl »).

Mentions légales : `assets/angle/tiers` (20 textes), montrés dans Paramètres ›
À propos. Android : `tools\android.ps1 -Check` (`cargo ndk check`, arm64) passe ; la copie
de `glutin-winit` et le nouveau code ne concernent que Windows.

#### 5. Mesure finale (5 passes alternées, 16 novembre 2026)

`preview --bench` et `preview --bench-mem`, exécutable optimisé (LTO), les
deux rendus à tour de rôle ; charge de la machine avant chaque passe : 2 à
15 % (une passe mémoire à 26 %), aucun `rustc` actif. L'exécutable mesuré est
celui de l'essai d'envoi groupé, celui-ci coupé par sa variable
d'environnement : le chemin exécuté est le code d'`egui_glow` d'origine,
c'est-à-dire le code livré. « ANGLE » est mesuré comme le fera l'application
installée, sur la carte économe (préférence posée pour le seul exécutable
d'essai, puis retirée). Médiane des cinq passes (minimum à maximum).

| Mesure | Pilote OpenGL (carte dédiée) | ANGLE (carte économe) |
|---|---:|---:|
| Fenêtre vide : mémoire privée (Mo) | 98,2 (98,1 à 99,4) | **27,2 (27,0 à 27,8)** |
| Fenêtre vide : de travail privée | 46,3 (46,1 à 47,0) | **11,0 (10,9 à 11,3)** |
| Démarrage simulé : privée | 120,9 (114,2 à 121,4) | **61,4 (60,9 à 62,1)** |
| Démarrage simulé : de travail privée | 74,6 (73,4 à 75,3) | **30,8 (30,6 à 31,0)** |
| Démarrage simulé : tas vivant | 11,1 | 11,1 |
| Banc, après chargement : privée | 125,9 (124,0 à 126,2) | **61,1 (60,6 à 62,0)** |
| Banc, après chargement : de travail privée | 80,7 (79,8 à 81,0) | **29,3 (28,6 à 29,4)** |
| Fin de banc : privée | 175,9 (175,6 à 181,6) | **127,7 (127,3 à 129,1)** |
| Fenêtre créée (ms) | 211 (204 à 226) | **156 (145 à 169)** |
| Première image construite (ms) | 217 (210 à 232) | **162 (151 à 175)** |
| Début de l'image suivante, première présentée (ms) | 255 (241 à 265) | **214 (201 à 227)** |
| Image au repos, redessin forcé : médiane (ms) | **1,75 (1,70 à 1,89)** | 2,04 (1,80 à 2,11) |
| Image au repos : p95 | **2,17 (2,13 à 2,29)** | 2,36 (2,15 à 2,58) |
| Image au repos : maximum | 2,58 (2,37 à 2,62) | 2,73 (2,36 à 2,97) |
| Défilement : médiane / p95 / maximum | **1,90 / 2,38 / 2,87** | 2,15 / 2,56 / 3,05 |
| Changement de salon : médiane / p95 / maximum | **2,18 / 2,56 / 2,89** | 2,28 / 2,75 / 3,27 |
| Arrivée de 50 messages/s : médiane / p95 | **1,98 / 2,58** | 2,19 / 2,79 |
| Historique : médiane / maximum | **1,86 / 5,41** | 1,99 / 6,11 |
| Trafic : médiane / p95 | **1,86 / 2,40** | 2,16 / 2,67 |
| Processeur par image au repos : fil d'interface + autres fils (ms) | 2,24 + 1,30 | 2,50 + **0,26** |
| Processeur par image au défilement | 2,34 + 1,25 | 2,81 + **0,52** |
| Processeur par image au changement de salon | 2,66 + 1,04 | 2,97 + **0,36** |
| Images dessinées en 10 s de repos | 0 | 0 |
| Verdicts du banc (11) | tous tenus, 5 passes | tous tenus, 5 passes |

En clair : **60 Mo privés de moins au démarrage** (120,9 → 61,4) et 44 Mo de
moins dans le Gestionnaire des tâches (74,6 → 30,8), **une fenêtre ouverte
50 ms plus tôt**, un processeur total par image plus bas, et une image
**0,1 à 0,3 ms plus longue** sur le fil d'interface, très loin des 16 ms d'un
écran à 60 Hz. Le compromis du lot « gl » tient ; la mémoire, priorité de la
demande, n'a pas bougé.

### Lot « vidéo » : conversions d'images (28 novembre 2026)

Point de départ : en regardant un direct en 1080p, le fil du décodeur prenait
57 % d'un cœur, presque tout dans la conversion des images pour l'affichage
(`state::video::to_rgba`). Au repos, l'application reste à 0 % (trois relevés
de dix secondes sur la 0.1.47 installée) : il n'y avait rien à gagner là.

Les conversions ont été chronométrées hors de l'application, sur des images de
bruit, meilleure de huit passes, i9 à 32 cœurs logiques, exécutable optimisé.
Les anciennes boucles calculaient un indice (et souvent une division) par
pixel ; les nouvelles avancent ligne par ligne sur des tranches de même
longueur, en entiers de 16 bits, ce que le compilateur traite par 16 octets,
ou par 32 avec AVX2 (choisi à l'exécution, `std::is_x86_feature_detected!`).
Aucune instruction écrite à la main : un seul `unsafe` par appel d'une
fonction compilée pour AVX2, après constat que le processeur le sait.

| Opération, par image | Avant | Après |
|---|---:|---:|
| Direct affiché, I420 1080p → RGBA à la même taille | 22,1 ms | 0,27 ms |
| Direct affiché, I420 1080p → RGBA réduit aux deux tiers | 10,2 ms | 0,61 ms |
| Direct affiché, I420 4K → RGBA à la même taille | 88,8 ms | 1,9 ms |
| Aperçu de son propre partage, BGRA 1080p → RGBA | 2,2 ms | 0,29 ms |
| Lecteur vidéo, `i420_to_rgba` 1080p / 4K | 9,0 / 36 ms | 0,27 / 1,7 ms |
| Écran 4K réduit à la capture vers 1080p (`scale_bgra`) | 13,6 ms | 2,0 ms |
| Écran 4K réduit à la capture vers 1440p | 21,8 ms | 9,4 ms |
| Écran 4K réduit à la capture vers 720p | 7,5 ms | 3,8 ms |
| `Scaler::scale_rgba` 4K → 1080p / → 1440p | 7,5 / 13,2 ms | 1,7 / 7,9 ms |
| `bgra_to_nv12` 4K (entrée de l'encodeur matériel) | 5,8 ms | 4,9 ms |
| Plans d'une image décodée 1080p (trois allocations par image → plans gardés) | 0,42 ms | 0,10 ms |

Valeurs produites : identiques pour la réduction à la capture (essai
`every_path_gives_the_plain_average`), la mise à l'échelle bilinéaire
(`mise_a_l_echelle_identique_a_la_reference`) et la conversion vers l'encodeur
(`even_fast_path_matches`, `nv12_written_directly_matches_the_planes`). La
conversion I420 → RGBA passe d'une virgule fixe ×256 sur 32 bits à ×64 sur
16 bits : un niveau sur 255 d'écart au plus avec l'ancienne, un niveau et demi
au plus avec le calcul exact (`i420_a_la_taille_affichee`, sur du bruit et sur
les couleurs extrêmes).

Essayé et écarté : la chrominance de l'encodeur sur 16 bits (plus rapide avec
AVX2 mais un niveau d'écart, pour une image que le spectateur reçoit) ; la
conversion vers l'encodeur sur plusieurs fils (2,4 ms sur deux bandes, 1,6 ms
sur trois, mais le même processeur au total et des fils créés à chaque
image) ; AVX2 pour les mises à l'échelle (plus lent : 3,7 ms contre 1,8 ms).

Non mesuré : le gain dans l'application elle-même, en regardant un direct
(il faut un direct en cours) ; attendu d'après le banc, de 57 % d'un cœur à
quelques pour cent.

**Suite du 28 novembre (0.1.49).**

- Réduction d'écran de moins de moitié (un écran 1440p partagé en 1080p, un
  4K en 1440p, un 1080p en 720p) : les blocs y font un ou deux pixels de
  côté, la division devient un décalage et les quatre canaux se calculent
  dans un mot de 64 bits (`average_small`). 4K → 1440p : 9,4 ms → 5,8 ms
  (21,8 ms avant le lot) ; 1080p → 720p : 1,15 ms. Mêmes valeurs (même essai).
- Vocal, jamais chronométré jusque-là. Sur 20 s de son, la chaîne du micro
  coûte : passe-haut et gain automatique 0,01 % d'un cœur ; annulation
  d'écho 1,3 % dès que quelqu'un parle, presque tout dans le produit scalaire
  des 512 coefficients, que le compilateur calculait terme après terme
  (l'addition des nombres à virgule n'est pas associative). Écrit en seize
  sommes menées de front (`dsp::echo::dot`) : 0,3 %. L'écho retranché ne
  change qu'à l'arrondi près (mêmes essais d'atténuation et de double
  parole). Le rééchantillonnage de la lecture (périphérique qui n'est pas à
  48 kHz) est une interpolation cubique : rien à y gagner. Celui de la
  capture est polyphasé (voir le lot L89 plus bas).
- Vocal, chaîne du micro (lot L08). La porte de voix et le vumètre décident
  sur le niveau d'avant le gain automatique (`Processor::process` le rend) ;
  le gain ne monte que sur une trame qui dépasse de 12 dB le bruit de fond
  appris, et ne revient vers 0 dB que très lentement (0,5 dB/s) dans le
  silence et le bruit constant : une voix faible qui alterne parole et
  écoute garde son gain. La référence d'écho garde un âge borné (une trame
  plus 0 à 480 échantillons après la prise ;
  `Ring::pop_frame`, une trame jamais prise à moitié) et un changement de
  retard décale les coefficients du filtre au lieu de les effacer. Un bloc de
  micro à zéro exact ne fait qu'avancer l'historique du son joué (ni suivi du
  retard, ni filtrage) ; le passe-haut rend nul un bloc de 1 ms nul et remet
  son état à zéro (sa traîne de 180 ms ne fait pas effacer le filtre d'écho),
  et lui comme les moyennes de l'écho ramènent à zéro les valeurs sous 1e-30
  (plus de nombres sous-normaux). Micro coupé, ou trames brutes entièrement
  nulles avec la porte de voix : la chaîne ne tourne plus, seul l'historique
  du son joué avance (`Processor::idle`), la porte n'apprend aucun bruit de
  fond. Sourdine ou personne rendue muette : le tampon de
  gigue avance sans décoder (`Peer::skip`), le décodeur repart à neuf à la
  reprise. Tampon de gigue : une pause ne remet plus à zéro le compteur de
  stabilité, le délai redescend entre deux phrases.
- Vocal, chemin du micro (lot L89). Le volume d'entrée passe après l'écho et
  le bruit (l'écho voit le signal réel du micro) ; sans gain automatique, un
  écrêtage doux termine la trame avant l'encodeur (plus de saturation de
  libopus à 200 %). La porte ferme 3 dB plus bas qu'elle ne s'ouvre et
  s'ouvre comme se ferme en fondu de 5 ms (240 échantillons) : une dernière
  trame qui s'éteint part avant les silences de fin. Chaque ouverture ou
  réouverture d'un flux de capture ou de lecture, et chaque surplus de plus
  de 100 ms jeté d'un coup par la référence d'écho, remet à zéro l'écho, le
  gain automatique et le passe-haut (la porte aussi, à la réouverture).
  Mono de la capture : les canaux qui portent la voix seulement (un canal 30 dB
  sous le plus fort ou en opposition de phase est écarté, décision toutes les
  100 ms). Rééchantillonnage de la capture (hors 48 kHz) : sinus cardinal
  fenêtré de Kaiser polyphasé, 32 passages par zéro de chaque côté, images
  et repliements à plus de 55 dB sous la voix (essai sur 16, 44,1 et 96 kHz) ;
  coût de calcul : 64 multiplications-additions par échantillon de sortie à
  16 et 44,1 kHz (128 à 96 kHz), soit de l'ordre de 3 à 6 millions par
  seconde, estimé et non chronométré en cycles sur cette machine ; filtres
  construits à l'ouverture du flux, rien d'alloué par échantillon. Traitement
  et encodage restent dans le rappel de capture : les rappels longs sont
  comptés (`rappels_capture_longs`) ; aucun relevé n'a encore justifié un
  fil à part.

**Lot « textures » (0.1.50) : l'image vidéo n'est plus recopiée sur le fil
d'interface.** Une fois la conversion ramenée à 0,3 ms, le poste le plus
lourd d'une image vidéo était sur le fil d'interface :
`ColorImage::from_rgba_premultiplied` alloue un tampon et y recopie l'image,
qu'egui rend au système après l'avoir passée à la carte graphique. Mesuré à
part (allouer, recopier, rendre) : 1,1 ms par image en 1080p, 2,0 ms en
1440p, 4,8 ms en 4K, soit 7 % d'un cœur pour un direct en 1080p à 60 images
par seconde, pris sur le fil qui dessine.

- Les tampons d'image sont des mots de 32 bits (`Vec<u32>`, un par pixel,
  octets rouge, vert, bleu, alpha) : ils deviennent une image d'egui sans
  copie (`ui::util::rgba_image`, par `bytemuck`, sans `unsafe`). Un `Vec<u8>`
  ne le peut pas : les pixels d'egui sont alignés sur quatre octets.
- Vue d'appel : la tuile garde l'image téléversée ; à l'image suivante, egui
  l'a lâchée, et son tampon retourne au convertisseur
  (`VideoSink::give_back`). Deux tampons tournent par tuile, plus rien n'est
  alloué ni recopié par image (essai `call_view_uploads_only_visible_tiles`).
- Lecteur vidéo : l'image convertie part vers l'interface, puis son tampon
  revient au lecteur (voir « Lot L17 » plus bas) ; à la taille de la source,
  elle est convertie droit dans le tampon qui part, sans tampon intermédiaire.

Contrôle à l'œil : scènes `appel-direct` et `lecteur` de l'aperçu, mêmes
couleurs qu'avant.

**Lot « cadence » (0.1.51) : démarrage réel, coût du pointeur, limite
d'images par seconde.**

Démarrage réel, journal `FERROCORD_PERF` sur le compte de l'utilisateur
(0.1.50, 28 novembre) : fenêtre visible à 0,13 s, historique affiché à
0,135 s, 128 images en 75 s dont 103 dans les deux premières secondes,
0,35 s d'images sur le fil d'interface (durées d'horloge : 123 ms pour
l'application, 223 ms vus par eframe). Le démarrage n'est donc pas ce qui
avait occupé le fil d'interface une dizaine de secondes pendant la première
minute d'un lancement précédent.

Ce qui coûte est l'usage : egui redessine toute la fenêtre à chaque image,
une par rafraîchissement de l'écran tant que le pointeur bouge ou qu'une
animation tourne. Mesuré sur l'aperçu (`--angle`, pointeur simulé par 1 000
`WM_MOUSEMOVE` postés par seconde pendant 8 s, cycles lus par
`QueryThreadCycleTime` et `QueryProcessCycleTime`), en parts d'un cœur :

| Écran | Limite | Fil d'interface | Processus |
|---|---|---:|---:|
| 1080p à 239 Hz (Intel), fenêtre agrandie, deux passes | aucune | 22,7 et 22,8 % | 29,9 et 29,9 % |
| | 120 | 12,9 et 13,2 % | 16,8 et 17,2 % |
| | 60 | 7,1 et 8,0 % | 9,3 et 10,2 % |
| 4K à 143 Hz (NVIDIA), fenêtre de 1100 × 720 | aucune | 15,9 % | 22,4 % |
| | 120 (sans effet à cette cadence) | 16,1 % | 22,6 % |
| | 60 | 10,1 % | 13,8 % |

- Réglage « Limite d'images par seconde » (Avancés > Affichage ;
  `local.toml`, `images_par_seconde` : `ecran`, `120` par défaut, `60`). La
  limite est posée par l'intervalle d'échange d'EGL (`eglSwapInterval`,
  `rendu::cadence`) : ANGLE présente une image tous les deux, trois ou
  quatre rafraîchissements. Rien n'est minuté de notre côté : la cadence est
  une fraction entière de celle de l'écran, sans battement contre lui. Elle
  ne descend pas sous la limite, à 10 % près : 120 ne change rien à un écran
  à 144 ou 165 Hz, et donne 119,5 sur un écran à 239 Hz.
- La cadence de l'écran de la fenêtre est relue deux fois par seconde au
  plus (changement d'écran ou de mode d'affichage) ; sans changement, il en
  coûte une lecture d'horloge par image.
- Sous ANGLE seulement. Avec le pilote OpenGL ou Direct3D 12, la cadence
  reste celle de l'écran, et la page le dit. Une fenêtre détachée ou
  l'incrustation gardent la cadence de leur écran (l'intervalle se règle par
  surface, seule celle de la fenêtre principale est réglée).

**Rendu : pointeur, horloge commune, fenêtre recouverte ou inactive (audit 2,
lot L12).** Ce qui suit est écrit, pas encore mesuré au banc : la mesure par
cycles (pointeur seul en mouvement, quatre emojis animés pointeur immobile, jeu
plein écran par-dessus) reste à faire après publication ; les cibles sont
données ci-dessous.

- Déplacements du pointeur : sans bouton enfoncé, et seulement avec la limite
  de 120 images par seconde ou de l'écran, `WithMonitors` (`lib.rs`) n'en
  transmet qu'un par 1/30 s et par fenêtre. egui redemande une image tout de
  suite après toute image qui a reçu un déplacement (on ne peut pas la
  supprimer) : chaque déplacement transmis coûte donc deux images, la sienne et
  la relance, soit environ 60 images par seconde en tout. À 1/60 s on obtenait
  120 images, autant que sans brideur. Le dernier retenu part avant tout autre
  événement de la fenêtre (clic, molette, touche, sortie du pointeur) et à son
  échéance (le réveil de la boucle d'événements est avancé au besoin) ; la
  demande de dessin ne le libère pas. Un glisser n'est jamais bridé. Cible à
  vérifier au banc : 1 000 `WM_MOUSEMOVE` par seconde pendant 8 s donnent au
  plus 61 images par seconde en tout et des cycles du fil proches de la ligne
  « 60 » du tableau ci-dessus ; les animations, elles, restent à 120. Le banc
  n'a pas encore été lancé sur cette période.
- Horloge commune : les réveils des animations décoratives (GIF et emojis
  animés, effets de profil, points d'écriture, squelettes, indicateur de
  chargement) sont arrondis au multiple suivant de 20 ms d'une origine propre au
  processus (`rendu::cadence::wake_after`). Chaque lecteur garde son cumul de
  délais : la cadence de chaque animation est inchangée, à moins de 20 ms près,
  et les échéances voisines se réunissent en un seul réveil. Quatre lecteurs de
  phases différentes à 30 ms donnent au plus 50 réveils par seconde (environ 130
  sans la grille). Points d'écriture, squelettes et indicateur battent à 25
  images par seconde (40 ms). Le lecteur vidéo garde son propre réveil.
- Fenêtre inactive (aucune fenêtre de Ferrocord au premier plan) : l'intervalle
  d'échange est porté à 60 images par seconde au plus, et points d'écriture et
  squelettes battent à 12 images par seconde (80 ms).
- Fenêtre recouverte : au début de chaque image de la fenêtre principale,
  `platform::couverture` regarde la fenêtre au premier plan. Elle recouvre si
  elle est d'un autre processus, sur le même écran, qu'elle en couvre tout le
  rectangle, et qu'elle n'est ni le bureau, ni une incrustation (à couches,
  transparente aux clics ou fenêtre d'outil), ni masquée par le système ; une
  fenêtre de Ferrocord toujours au premier plan n'est jamais recouverte.
  Alors : niveau d'animation « aucune », intervalle d'échange au plus haut, images
  animées au survol seulement ; le relevé est refait chaque seconde tant que la
  fenêtre est recouverte, et tout est rétabli dès que le premier plan change.
- La barre d'actions d'un message apparaît et disparaît sans fondu ni fantôme
  (`motion::steady`). Les formes d'une zone flottante ouverte ne sont recopiées
  pour son fantôme de fermeture qu'une passe sur quatre, et à toute passe qui
  porte un clic ou une touche. La couleur du texte d'une mention n'a que deux
  états au survol (bascule à mi-fondu), la pastille garde son fondu continu :
  les deux mises en page restent dans le cache.

**Lot « partage régulier » (0.1.52) : à-coups chez ceux qui regardent un
partage.**

Signalé par l'utilisateur : ses amis voient des micro-gels sur ses partages
d'écran. Lu dans `partage.log` (0.1.50, 28 novembre, trois partages d'une
fenêtre en 1080p à 60 images/s, encodeur Quick Sync, 612 s en tout) :

| | Relevé | Attendu |
|---|---:|---:|
| Images parties par seconde (médiane) | 77 | 60 |
| Débit moyen | 9 439 kb/s | 7 492 kb/s visés |
| Images clés | 101, soit une toutes les 6 s | 7 demandées par le serveur |
| Poids d'une image clé | 56 à 293 Ko | 16 Ko par image ordinaire |
| Encodeur ouvert | 15 fois | 3 fois (une par partage) |

Trois causes, toutes du côté de l'envoi :

- **Images en double.** La dernière image était redonnée à l'encodeur une
  période (16,67 ms) après la précédente, pour affiner un écran immobile.
  Or la capture livre l'image suivante à peine plus tard (16,74 ms sur un
  écran à 239 Hz, 14 ou 21 ms à 143 Hz) : la minuterie gagnait la course une
  fois sur quatre. D'où 17 doublons par seconde, un débit dépassé d'un quart
  (l'encodeur compte son débit par image), et l'image suivante de la
  capture retardée du temps d'encoder le doublon. Maintenant la première
  redite attend que la source se soit tue un dixième de seconde
  (`voice::video::repeat_wait`).
- **Image clé forcée toutes les dix secondes.** Posée en 0.1.23 comme filet
  de sécurité contre une demande d'image clé perdue (toutes les 3 s, puis 10). Chacune pèse jusqu'à un
  tiers de seconde de débit et arrive en retard chez ceux qui regardent.
  Le client officiel n'en envoie que sur demande. Maintenant : une à
  l'arrivée de quelqu'un, puis deux de rattrapage (2 s et 6 s après), celles
  que le serveur demande, et celle que l'encodeur place chaque minute.
- **Encodeur rouvert pour deux pixels.** La fenêtre partagée alternait entre
  1920×1078 et 1920×1080 ; chaque changement rouvrait l'encodeur (image
  clé, définition réannoncée, 55 à 67 images parties au lieu de 77 sur les
  deux secondes). Maintenant un écart de 8 pixels au plus par côté garde
  l'encodeur : l'image est recadrée ou bordée, pas remise à l'échelle.

Non mesuré après correction sur un vrai partage : les essais couvrent la
minuterie, le recadrage et un encodeur unique pour une fenêtre qui alterne
entre deux hauteurs. À relire dans `partage.log` au prochain partage : 60
images par seconde, le débit visé, et des images clés seulement aux arrivées.

Vidéo qui n'est pas vue. Quatre cas où la vidéo n'a plus de raison de tourner,
tous couverts par des essais mais pas encore mesurés par cycles :

- fenêtre principale réduite ou cachée dans la zone de notification : ses
  tuiles sortent d'un coup de la file d'images (définition 0 demandée, plus
  aucune conversion), les textures restent pour le retour, les fenêtres
  détachées gardent les leurs ; le lecteur du fil met en pause un GIF ou une
  vidéo muette (relancés au retour s'ils l'ont été par la fenêtre) et, pour
  une vidéo avec son, garde le son sans convertir ni publier d'image ;
- page opaque ouverte (Paramètres, Paramètres du serveur, Modifier le salon) :
  une fois l'ouverture finie (0,15 s), les panneaux de l'interface dessous ne
  sont plus dessinés, donc ni tuiles vidéo, ni animations du fil, ni réveil ;
- tuile en plein écran : les panneaux ne sont plus refaits à chaque image ;
- réveils des images regroupés : la première image d'une tuile, et toute image
  d'une source seule, réveillent tout de suite ; pour plusieurs sources, le
  premier réveil suit l'image et les suivants attendent la fin d'une fenêtre
  (les 7/8 de la période de la source la plus rapide, jamais sous 1/60 s, soit
  au plus 60 passes par seconde), au lieu d'une passe par image de chaque
  source. Aucune image ne reste sans demande de réveil : elle redemande la
  passe déjà prévue, que l'interface ne garde qu'une fois.

Le fil (GIF, vidéo muette) cesse d'être dessiné sous une page opaque ou une
tuile en plein écran comme sous une fenêtre cachée : une seule cause pour le
lecteur, qui met en pause ce qui est muet et ne touche ni le son ni une vidéo
agrandie. Si la page se ferme pendant la passe qui sautait les panneaux, la
passe est refaite pour ne pas montrer une fenêtre vide.

Mesure hors ligne (aperçu `--view guild --scene appel-direct --compte-passes`,
version de débogage, machine chargée, cinq mires poussées à 30 images par
seconde) : 8 à 13 passes d'interface par seconde. En débogage sur une machine
chargée, ce chiffre est borné par la durée d'une passe, pas par le regroupement
(on attendrait 30 à 35 passes par seconde) : il ne prouve que la borne haute, sous
les 60 permises. La mesure d'avant le lot, et celle en version optimisée, sont à
refaire quand elles seront permises.

À mesurer sur la machine : cycles des fils de décodage fenêtre réduite 60 s
pendant un direct et page Paramètres ouverte sur un appel, sur un vrai appel,
et les passes par seconde en version optimisée.

Méthode : le temps processeur par fil de Windows (`GetThreadTimes`,
`TotalProcessorTime`) est échantillonné toutes les 15,6 ms. Pour un travail
court et répété à la cadence de l'écran, il s'est trompé d'un facteur 4 sur
ce même scénario (375 ms contre 1 436 ms par cycles). Les lignes `fil.*` du
journal et `processeur_par_image` du banc s'en servent encore : à lire avec
prudence dès que la charge suit l'écran. Les durées d'image (`image`,
`image_eframe`) sont des durées d'horloge et restent justes.

Non vérifié : la fluidité à l'œil sur l'écran à 239 Hz, l'application réelle
(mesures faites sur l'aperçu), le cas de plusieurs fenêtres.

### Lot « copies » : la capture, l'encodeur et le décodeur (décembre 2026)

Ce que fait la chaîne vidéo depuis ce lot, sans mesure chiffrée encore (les
essais vérifient les valeurs produites et l'absence d'allocation en régime ;
le gain en cycles reste à mesurer sur la machine) :

- **Une seule réduction.** Le fil d'envoi dit à la capture la boîte de son
  palier d'encodage (`CaptureHandle::fit_to`, un mot atomique lu à chaque
  image) : un écran partagé à un palier abaissé, ou un écran large en
  « Source » ramené dans 3840 × 2160, est réduit une fois, par moyenne de
  zone, à la source. Le fil d'envoi ne réduit plus que l'image de la
  transition. Les tampons de réduction viennent de la réserve de la capture
  (`capture::spare`, six places, le plus juste d'abord) et y retournent.
- **Cadence de la capture.** Quand la cadence voulue est un multiple entier
  (à 2 % près) de la période de l'écran, Windows reçoit un intervalle minimal
  de `k − ½` périodes : 14,6 ms pour 60 images par seconde sur un écran à
  239 Hz, 31,4 ms pour 30, 12,5 ms à 120 Hz. Sinon (143 ou 144 Hz pour 60),
  l'intervalle de Windows reste le sien et `keep` trie, ce qui garde une
  cadence régulière.
  Rien changé de plus (audit 2, src-video-12). Limite du journal : `partage.log`
  compte les images envoyées (29 à 55 images par seconde pour 60 demandées en
  1080p), pas celles que livre Windows ; il ne sépare donc pas un écran
  immobile d'une cadence plafonnée par Windows. Le plafond n'est ni prouvé ni
  écarté ; l'intervalle ne change que si un relevé des images livrées le
  montre, un intervalle de 1 ms ne faisant sinon que livrer des images en trop.
- **Pointeur dans les jeux (audit 2, src-video-11).** Windows Graphics
  Capture ne dessine pas le pointeur des jeux en présentation indépendante.
  Quand « montrer le pointeur » est actif, le pointeur de Windows est coupé et
  Ferrocord compose le pointeur système dans chaque image gardée, après la
  réduction (`capture/cursor.rs`) : position lue par `GetCursorInfo`, rapportée
  à l'écran ou à la fenêtre partagés et à la taille réduite, forme rastérisée
  une fois par poignée (et remise à l'échelle une fois par taille), rien quand
  le jeu le cache. Les vignettes gardent le pointeur de Windows. Le coût par
  image (une lecture de position, un mélange de quelques centaines de pixels)
  est à mesurer en cycles sur le fil de capture en 1440p60.
- **Autorisation de capture de Windows 11 (audit 2, src-video-10).** À
  l'ouverture d'un partage (pas aux vignettes), Ferrocord demande à Windows
  l'autorisation de capture programmatique ; un refus, ou une erreur
  `E_ACCESSDENIED` au départ, donne un message qui indique les réglages
  « Captures d'écran et enregistrement » de Windows. Windows sans cette
  interface : la capture part comme avant.
- **Caméra.** Les pixels sont lus droit dans le tampon verrouillé de l'image
  (`IMemoryBufferByteAccess`), recopiés une fois dans des plans de la
  réserve, et restent en NV12 jusqu'à l'encodeur matériel (`FrameData::Nv12`) :
  plus de `CopyToBuffer`, de `DataReader`, de passage par l'I420 ni
  d'entrelacement refait. L'aperçu local convertit depuis le NV12
  (`nv12_to_rgba_into`) ; OpenH264 et VP8, qui veulent de l'I420, séparent
  les plans à l'entrée. Une caméra hors du palier est réduite au plus proche
  voisin par des tables d'indices gardées, dans des tampons recyclés.
- **Entrée de l'encodeur matériel.** Trois échantillons d'entrée sont gardés
  d'une image à l'autre (`SampleRing`) ; l'un n'est repris que si plus aucune
  référence COM que la nôtre ne le tient (la transformée l'a rendu). Même
  schéma pour l'entrée VP8. L'attente des événements de l'encodeur se fait par
  pas d'une milliseconde au lieu de 250 µs.
- **Décodeur.** L'échantillon de sortie est gardé tant que le type de sortie
  ne change pas (remis à longueur nulle avant de resservir : sans cela la
  transformée refuse avec 0x80004005), et les plans sont lus droit dans le
  tampon verrouillé.
- **VP8 et VP9.** Le verrou global n'est tenu que pendant les appels à la
  transformée, pas pendant l'attente d'une image en retard (jusqu'à 100 ms).

### Taille sur disque

| | Ferrocord | Discord | Discord / Ferrocord |
|---|---:|---:|---:|
| Programme | 25,8 Mo¹ (un seul fichier) | 661,7 Mo (`%LOCALAPPDATA%\Discord`, 1 673 fichiers) | ≈ 26 × |
| Données et cache | 6,1 Mo (`%LOCALAPPDATA%\ferrocord`, cache d'images) + moins de 0,1 Mo (`%APPDATA%\ferrocord`, réglages) | 172,2 Mo (`%APPDATA%\discord`, dont 137,8 Mo de cache web) | ≈ 28 × |
| Total | ≈ 32 Mo | ≈ 834 Mo | ≈ 26 × |

¹ Exécutable de release compilé sur cette branche (27 076 608 octets,
soit 25,8 Mio ; « Mo » vaut ici 2²⁰ octets partout). `target\release\ferrocord.exe`
n'existait pas dans le dépôt principal au moment de la mesure ; sa dernière
version de release y est `ferrocord.old.exe`, 24,75 Mo.

**Mise à jour du 18 novembre 2026** : l'exécutable publié en 0.1.2
(`Ferrocord-0.1.2-x64.exe`) pèse 48 616 448 octets, soit 46,4 Mo : 30,5 Mo de
code, 14,0 Mo de données (dont ANGLE et les polices embarqués, environ
7 Mo). Le rapport avec Discord tombe donc à ≈ 14 × pour le programme. Ce qui
a fait grossir le code depuis la mesure ci-dessus n'a pas été recherché.

**Optimiser pour la taille (`opt-level = "s"`), mesuré le 18 novembre 2026 et
non retenu.** L'exécutable passe de 48,4 à 38,8 Mo (20 % de moins), mais le
banc `preview --bench`, passé deux fois par variante sur la même machine
(i9-14900K), donne une image plus lente d'environ 14 % :

| Image, médiane | `opt-level = 3` | `opt-level = "s"` |
|---|---:|---:|
| Au repos | 0,43 ms | 0,50 ms |
| Défilement | 0,48 ms | 0,56 ms |
| Arrivée de 50 messages par seconde | 0,47 ms | 0,54 ms |
| Changement de salon | 1,65 ms | 1,77 ms |
| Mémoire privée en fin de banc | 205 Mo | 198 Mo |

Le banc ne mesure ni le vocal ni la vidéo. Le profil de release garde
`opt-level = 3`.

Détail de Discord 1.0.9268 : `app-1.0.9268` 506,9 Mo (dont `Discord.exe`
224,7 Mo et `modules` 153,3 Mo), `packages` 152,2 Mo (paquet de mise à
jour). Les dossiers ont été seulement parcourus, rien n'a été ouvert ni modifié.

### Processus déjà ouverts

Au moment de la mesure, ni Discord ni Ferrocord ne tournaient : aucune
mesure de processus en cours d'usage n'a pu être faite. C'est le rôle du
script de la partie 2.

### Retours RTCP du serveur vocal (audit 2, stab-video-09)

`partage.log` (`%LOCALAPPDATA%\ferrocord`) reçoit, pour chaque connexion
vocale (étiquette « connexion (appel) » ou « connexion (direct) »), au plus
une ligne par minute commençant par « rtcp reçu en N s », plus une à la fin
de la session quand quelque chose est arrivé ou parti. Elle compte les
retours du serveur : rapports sur mes flux (pertes, gigue, aller-retour),
REMB, battement de la passerelle, comparés aux NACK et aux paquets partis.
Rien n'en est branché sur l'envoi : le relevé observe seulement. Aucune
SSRC, adresse ni identifiant n'y est écrit. Au-delà de 2 Mio, le journal
passe à `partage.1.log` au lancement suivant (un seul ancien est gardé) :
lire les deux fichiers.

Règle de lecture, au prochain audit. L'utilisateur n'a rien à faire hors de
son usage ordinaire (appels avec caméra, directs). Une session regroupe les
lignes d'une même étiquette jusqu'à sa ligne « coupée » ou « arrêt ». Seules
comptent les lignes « rtcp reçu ». Une ligne est « avec vidéo » si « partis :
vidéo » y dépasse 0. On décide quand les lignes avec vidéo totalisent au
moins 30 min sur au moins 3 sessions ; sinon on attend l'audit suivant, et
le relevé reste en place. Ordre de lecture :

a) Des refusés SR ou RR dans une session où des NACK ou des PLI se
   déchiffrent : ouvrir un constat sur le déchiffrement des rapports du
   serveur, à régler avant tout le reste.
b) Aucun bloc sur ma vidéo dans les lignes avec vidéo : clore l'étape 2 pour
   les RR. Si des blocs « autres » y sont nombreux, vérifier d'abord la
   correspondance des SSRC. S'il n'arrive de blocs que sur mon son, examiner
   cela à part.
c) Pertes : ne retenir que les lignes avec vidéo de 30 s ou plus, avec au
   moins 500 paquets vidéo partis et au moins un bloc sur ma vidéo. Dans
   chacune, RR = pertes moy et NACK = redemandés / partis × 100. Ne pas
   prendre le % de la ligne « envoi », qui estime les paquets par
   octets / 1100.
   - Écart |RR − NACK| d'au plus 1 point dans au moins 90 % des lignes
     retenues : clore l'étape 2.
   - RR au-dessus de 2 % et NACK à 2 % ou moins, dans au moins 10 % des
     lignes et au moins 3 lignes : passer à `Pace.step(max(NACK, RR))`, dans
     un lot à part.
   - NACK au-dessus de 2 % et RR à 1 % ou moins, dans au moins 10 % des
     lignes et au moins 3 lignes : si ces lignes n'ont qu'un émetteur, régler
     Pace sur les pertes RR et ne garder les NACK que pour les renvois ;
     sinon, max(NACK, RR) au plus.
   - Les deux motifs à 10 % ou plus : max(NACK, RR) seulement.
   - Tout autre cas : clore l'étape 2.
d) Délai : par session, la base est le plus petit minimum de ligne, pris sur
   les lignes d'au moins 2 mesures ; lire l'aller-retour des RR si la session
   en a, sinon le battement. Dans au moins 2 sessions, un minimum de ligne au
   moins 100 ms au-dessus de la base, sur au moins 2 lignes avec vidéo de
   suite, que des pertes suivent ou non : spécifier une baisse sur la hausse
   du délai, dans un lot à part. Le maximum de ligne ne compte pas (biais
   jusqu'à environ 250 ms : le SR est horodaté avant l'envoi étalé de
   l'image). Sinon, rien.
e) REMB visant ma vidéo : au moins un en 30 min de vidéo, plafonner
   l'encodeur au REMB, avec l'hystérésis de la mise en attente du débit de l'encodeur (écart de plus
   de 20 %, un changement au plus toutes les 6 s). Aucun : clore la partie REMB.
f) Un TWCC reçu se note seulement : l'étape 4 reste un chantier à part.
g) L'étape 3 (envoyer des RR) ne se décide pas ici : elle reste écartée faute
   de fait public.

#### op 15 reçue (audit 2, stab-video-03)

Chaque op 15 reçue du serveur (ce qu'il demande à l'émetteur) écrit une ligne
« op 15 reçue (n° K) » faite de nombres : valeur visant notre vidéo, `any`,
valeur visant notre son, groupes d'autres clés, valeurs hors plage, pixels,
vidéo annoncée, autres connectés. 60 lignes au plus par identification, puis
une ligne « op 15 reçues sans ligne (plafond) » à la fin de la connexion. Elle
n'a aucun effet. Relever ces lignes (les deux fichiers du journal) sur au
moins 5 partages, puis trancher :

a) Obéir à 0 seulement si deux conditions sont réunies : chaque 0 visant
   notre vidéo (ou `any`, quand notre vidéo est absente) arrive sans pixels
   pour notre vidéo (absents ou à 0), et la valeur remonte ensuite à 50 ou
   100, avec des pixels, quand le spectateur regarde de nouveau. Coder alors
   `Sending::set_want(q)` sur la mise en attente : 0, l'encodeur n'est plus
   nourri (aperçu local et op 12 gardés, image clé à la reprise) ; 100,
   qualité pleine. Un seul 0 accompagné de pixels > 0 pour notre vidéo
   interdit d'obéir à 0 : chez un émetteur à une seule couche, la tuile
   affichée se figerait.
b) 50 : passer au palier inférieur seulement si 50 arrive avec des pixels,
   pour notre vidéo, nettement sous la surface encodée. Sinon, ignorer 50.
c) Notre vidéo toujours à 100, ou absente avec `any` à 100, sans valeur
   « > 100 », « ≈ » ni illisible, sur au moins 5 partages avec vidéo annoncée :
   clore et le noter dans `docs/passerelle-utilisateur.md`.
d) Forme inattendue (pas un objet, champs inconnus seulement, valeurs au-delà
   de 100 ou non entières) : la noter dans la documentation, puis clore.

Portée : le journal ne contient aucune session caméra, la règle ne vaut pour
elle que si des appels caméra y apparaissent ; sinon elle se limite au
partage. Le nombre d'autres connectés ne dit pas si quelqu'un regarde. Après
un éventuel `set_want(0)`, vérifier qu'aucune ligne « coupée » ou « arrêt » du
direct ne suit une longue pause, et mesurer par cycles le fil d'envoi vidéo
pendant un partage de 2 min sans spectateur, avant et après.

### Lot L17 : conversion et réduction des images vidéo (lecteur et tuiles)

- Seuil provisoire `convert::HALVE_AT` (½, à ajuster après la mesure des
  textures). Taille affichée au-dessus de la moitié de la source : l'image est
  convertie à la taille de la source et la carte graphique réduit seule
  (texture en filtrage linéaire). Au plus la moitié : moyenne 2 × 2 des plans
  (I420, NV12, BGRA), répétée tant que la taille affichée tient encore dans la
  moitié de l'image réduite (`convert::halvings`), puis conversion ; la carte
  ne réduit alors jamais de plus de 2 : 1 et ne saute aucune ligne.
- Le tampon RGBA du lecteur revient par `Handle::give_back` après le
  téléversement ; celui d'une image publiée mais non prise sert aussi. Les
  plans décodés reviennent par `Source::recycle` (lecteur de fichier, WebM,
  et images en retard remplacées), sans allocation par image en régime. Le
  lecteur de fichier lit les plans dans le tampon verrouillé de Media
  Foundation, sans recopie intermédiaire.
- Banc : `cargo test --release --lib banc_conversion_du_lecteur -- --ignored
  --nocapture` (1080p dans 1835 × 1032, puis 4K dans 1920 × 1080). Non lancé
  dans ce lot : pas de compilation `--release` ; aucun chiffre n'est donc
  donné ici, à relever à la main avant et après.

### Lot L98 : icônes reposées et brouillon de la saisie gardé

- Icônes (`theme/icons.rs`) : la clé du maillage gardé ne porte plus la
  position exacte mais la fraction de pixel physique de l'angle haut-gauche
  (au 64e). Le maillage est tracé près de l'origine, puis translaté d'un
  nombre entier de pixels physiques : une liste qui défile d'un pixel entier
  reprend ses icônes au lieu de les re-trianguler. Une translation entière
  commute avec l'accroche aux pixels d'epaint ; seuls quelques tracés qui
  tombent pile entre deux pixels (engrenage, écrans) changent d'un pixel de
  frange au gré de l'arrondi, comme le tracé direct lui-même d'une position à
  l'autre. Essais : `cached_mesh_matches_direct_drawing`,
  `scrolling_by_whole_pixels_reuses_the_mesh`. Le maillage déjà translaté est
  aussi gardé par position entière (borné comme le premier) : une image
  immobile repose le même `Arc`, sans copie (`still_icon_reuses_the_placed_mesh`).
  Les icônes dont le tracé direct varie d'un pixel de frange sont listées dans
  l'essai ; toutes les autres sont identiques au tracé direct.
- Saisie (`ui/composer_emoji.rs`, `ui/composer.rs`) : la mise en page du
  brouillon (balayage de mise en forme, repérage des emojis, `LayoutJob`,
  galerie) est gardée d'une image à l'autre et rendue tant que le texte, les
  liens, la largeur, la police, l'échelle, le thème et les polices installées
  sont les mêmes ; jetée quand l'atlas des glyphes repart de zéro. Essai :
  `input_layout_is_kept_until_something_changes`.
- Mesure : non faite dans ce lot (pas de compilation `--release`). À relever
  à la main, en cycles du fil d'interface : 8 s de défilement de la liste des
  salons, puis un brouillon de 4 000 caractères et un curseur qui clignote
  pendant 30 s, avant et après.

### Lot L102 : mise à jour compressée et décodeurs secoués

- Mise à jour compressée : le manifeste signé propose, en plus de
  l'exécutable brut, le même exécutable en deflate brut (niveau 9). Les
  octets téléchargés sont ceux du fichier compressé, décompressés au fil de
  l'arrivée ; l'empreinte SHA-256 porte sur le résultat décompressé.
- Mesure faite sans compilation `--release` : sur le seul gros exécutable
  disponible, un exemple en profil de débogage de 97 203 712 octets
  (`preview.exe`), `tools/signer` écrit un fichier compressé de
  30 872 541 octets (31,8 % de l'original) ; la décompression en flux de ce
  fichier prend environ 0,4 s sur cette machine (lecture par
  `DeflateStream` de .NET, comparable à celle de `flate2`), sous la seconde
  visée. L'exécutable de la version publiée (profil `release`, environ
  52 Mo) n'a pas été mesuré ici : le gain réel, taille brute et taille
  compressée, est à relever à la fabrication de la prochaine version
  (`tools\publier.ps1` affiche les deux).
- Essais de décodeurs (`tests/e2e/mutations.rs`) : 98 paquets de passerelle,
  2 000 déformations chacune (196 000 au total), soit environ 17 à 22 s en
  profil de débogage sur une machine chargée, dans le budget de 60 s. Aucune
  panique trouvée dans les décodeurs actuels.

### Lot L81 : mémoire des messages bornée en octets, dernier salon, démarrage avec pastilles

- Mémoire : chaque salon garde au plus `MAX_CHAN_BYTES` (4 Mio) de messages et
  tous les salons ensemble au plus `MAX_CACHED_BYTES` (24 Mio), en plus des
  500 messages et des 20 salons d'avant. Le compteur d'octets par salon
  (`ChanState::bytes`, fenêtre et file du retour au présent) additionne
  `Message::heap_bytes()` (capacités du texte, des pièces jointes, des embeds,
  des mentions, des réactions, de la réponse et du transfert ; les parties
  rares comptent leur taille de base) : calculé une fois à l'entrée d'un
  message et une fois à sa sortie, jamais à l'image. `trim` évince aussi tant
  que le salon dépasse, sans toucher la partie affichée ; la file du retour au
  présent cède d'abord (la page fraîche la contient déjà) ; les salons les
  moins récemment consultés partent tant que la somme dépasse, jamais le
  salon affiché.
- `Store::check_bounds()` recalcule les octets de chaque salon, les compare au
  compteur et vérifie nombre de salons, de messages, d'octets, `live`,
  `stamped`, `missed` ; seuls les messages affichés et la page qui vient
  d'arriver peuvent dépasser les bornes. Le banc long l'appelle toutes les huit
  images, vérifie à la fin qu'une déconnexion rend tout (aucun octet compté,
  aucun salon, bornes tenues) et ajoute une passe
  « gros messages » (1 200 messages de 16 Kio avec dix embeds, dans le salon
  affiché, un salon visité et des salons jamais ouverts) ; trois verdicts
  s'ajoutent (`bornes_du_magasin`, `octets_comptes_plafonnes`,
  `tout_rendu_a_la_deconnexion`) et le relevé
  porte `magasin_compte_mo`.
- Dernier salon : le clic sur un serveur rouvre le dernier salon consulté
  dans ce serveur (1 024 serveurs au plus, le moins récent oublié), à
  condition qu'il existe, ne soit pas caché, ni catégorie, ni forum ; sinon
  le premier salon visible, comme avant. Un fil retient son salon parent.
  Rien n'est préchargé : le salon n'est
  chargé qu'au clic.
- Démarrage : l'instantané hors ligne passe en version 2 (l'ancien est
  ignoré) et garde les salons non lus avec leurs mentions, les dossiers du rail
  et le dernier salon de chaque serveur. Le rail s'affiche avec ses pastilles
  et ses dossiers avant READY, sans se réorganiser ; READY remplace les
  pastilles par celles de Discord. Aucun accusé de lecture ne part tant que
  l'instantané est affiché ; aucun dossier n'est écrit (aucun réglage n'est
  encore lu).
- Mesure (9 décembre 2026, `preview --bench-long 500` en `--release`, avant
  42ef827 et après 12312ba, même machine, une passe chacun) :
  - mémoire privée au dernier tour : 191,9 Mo avant, 190,3 Mo après (pointe
    du banc : 191,9 et 190,3 Mo) ; tas vivant final : 27,9 Mo avant, 29,0 Mo
    après (seuil 40) ; croissance du tas entre le troisième et le dernier
    tour : 1,7 Mo après (seuil 3) ; handles 417 → 416, fils 24 → 23, stables ;
  - octets comptés du magasin (`octets_comptes_plafonnes`, nouveau verdict) :
    pointe de 19,3 Mo dans la passe ordinaire et dans la passe « gros
    messages », pour un plafond de 28 Mo ; `magasin_compte_mo` vaut 0 aux
    relevés de fin de tour (un seul salon gardé) ;
  - verdicts `bornes_du_magasin`, `octets_comptes_plafonnes` et
    `tout_rendu_a_la_deconnexion` : tenus, comme les cinq autres ;
  - durée d'une image pendant les visites : médiane 1,52 ms avant et après,
    p95 2,33 puis 2,26 ms.
### Lot L103 : annulation d'écho, bruit et gain de WebRTC (sonora)

La chaîne du micro passe par défaut à WebRTC (crate `sonora`, Rust pur,
BSD-3-Clause) : AEC3, suppression de bruit légère et gain automatique AGC2
(`audio/dsp/webrtc.rs`). L'ancienne chaîne (passe-haut, filtre NLMS, gain
maison) reste en repli quand WebRTC ne peut pas être créé ou tombe en panne en
cours d'appel ; RNNoise (plugin) remplace la suppression de bruit de WebRTC.

- Mesures des essais (`cargo test --lib audio::dsp -- --nocapture`, profil de
  débogage ; `sonora` est compilée avec `opt-level = 3` même en débogage) :
  - écho à 80 ms puis à 300 ms : plus de 25 dB retirés sur la quatrième
    seconde, voix seule gardée à 1 dB près (mesuré : -0,4 dB) ; retard
    estimé de 300 ms retrouvé à 50 ms près ;
  - même essai à travers l'anneau de référence (rappels de 480 échantillons
    gigués de ±5 ms, 100 ppm d'écart d'horloge, âge visé `FAR_KEEP`) : 33 dB
    retirés en moyenne sur les trois dernières secondes ;
  - coupure du micro au matériel : sortie nulle, 27 dB d'écho retirés à la
    reprise (le repli : 48 dB) ;
  - micro coupé par `idle` (2 s de coupure après 8 s d'appel) : le rendu seul
    remplit la file de rendu de `sonora` (100 trames, vidée à la capture
    seulement), qui déborde ; à la reprise l'AEC3 se réaligne et repart de zéro
    (ERLE de 39,1 dB avant la coupure, 0,2 dB après les cinq trames de reprise).
    L'écho d'essai étant un bruit blanc pur, le gain retiré (59,6 dB) ne le
    montrait pas : l'essai exige donc que l'ERLE ne perde pas plus de 3 dB et
    que le retard estimé ne bouge pas de plus de 10 ms. Solution retenue :
    `idle` apparie chaque rendu à une capture nulle (sortie jetée), comme la
    coupure matérielle : pas de remise à zéro de l'AEC3 ; le filtre continue de
    s'adapter sur la capture nulle, comme à la coupure matérielle. Mesuré avec
    ce code : atténuation à la reprise de 26,8 dB (le repli : 46,7 dB ; 59,6 dB
    avec l'ancien code, sans valeur puisque l'écho d'essai est un bruit blanc
    pur). L'ERLE (39,1 dB) et le retard (76 ms) relevés sont identiques avant
    et après, mais l'ERLE est figé sur une capture nulle (il ne se met à jour
    que lorsque le filtre est jugé convergé) : il ne prouve que l'absence de
    remise à zéro. Coût du micro coupé : 25,5 M de cycles par seconde
    de son (0,85 % d'un cœur à 3 GHz), celui de la capture de l'AEC3 ;
  - retard ajouté au micro : 9,0 ms (voix seule, corrélation entrée-sortie) ;
  - bruit de ventilateur : 6,8 dB de moins au niveau « faible » (13 dB au
    niveau « moyen »).
- Arbitrage de la suppression de bruit : le niveau « moyen » (défaut de
  WebRTC) retirait près de 6 dB à la voix synthétique d'essai ; le niveau
  « faible » (retenu, `NOISE_LEVEL`) lui retire 2,5 dB sur une voix à syllabes
  changeantes (5 dB sur la voix à syllabes régulières de l'essai du plugin RNNoise). Le critère de 1 dB ne peut
  pas être tenu sur une voix synthétique : le modèle de parole de WebRTC la
  prend en partie pour du bruit. Écoute réelle à faire.
- Arbitrage du gain automatique : l'AGC2 remplace le gain maison, les deux
  essais passent avec lui sur une parole synthétique (bruit stationnaire à
  -45 dBFS pendant 10 s : +0,0 dB ; parole à -40 dBFS : +15,1 dB à la
  quatrième seconde). Plafond 20 dB, départ à 0 dB. Le gain maison sert quand
  l'instance de gain manque, et en repli.
- Processeur, en cycles du fil (`QueryThreadCycleTime`), 10 s d'un appel
  d'essai, profil de débogage, à 3 GHz supposés : AEC3 seul 22 M de cycles par
  seconde de son (0,7 % d'un cœur), AEC3 et bruit 24 M (0,8 %), avec l'AGC2
  33 M (1,1 %, pire trame 1,3 M) ; budget : 3 %. La chaîne maison coûte
  697 M par seconde en débogage non optimisé : sans mesure de sa version
  optimisée, aucun rapport n'est tiré de ce chiffre.
- Reste à mesurer à la main : en appel réel, jeu lancé (`FERROCORD_PERF`,
  lignes `audio.mcycles.echo`, `bruit` et `gain`), la part d'un cœur du fil de
  capture, moyenne et pire trame ; le poids de l'exécutable de release (voir
  le rapport du lot).

### Lot L96 : traits du texte, coloration du code, recherche et carte d'emoji

Mesure (9 décembre 2026, aperçu en `--release`, avant d334a70 et après
e4b3d8a, salon par défaut de l'aperçu, riche en code, mentions et liens,
fenêtre de 1000 × 900 sur l'écran secondaire, thème Sombre) : 1 000
`WM_MOUSEMOVE` postés par seconde pendant 8 s après 6 s de stabilisation,
cycles du fil d'interface lus par `QueryThreadCycleTime`, convertis à la
fréquence nominale ; trois passes alternées, en parts d'un cœur :

| | Passe 1 | Passe 2 | Passe 3 | Moyenne |
|---|---:|---:|---:|---:|
| Avant | 3,49 % | 3,80 % | 3,56 % | 3,62 % |
| Après | 3,64 % | 3,58 % | 3,70 % | 3,64 % |

L'écart moyen est de 0,6 %, sous les 2 % permis et dans le bruit d'une passe
à l'autre (8 % entre deux passes d'avant). L'interruption du souligné autour
des jambages ne coûte que deux comparaisons par glyphe d'un passage souligné.

## 2. Le script `tools/mesures.ps1`

### Commande

Fermez Discord et Ferrocord complètement (zone de notification comprise),
puis, à la racine du dépôt :

```
cargo build --release
powershell -ExecutionPolicy Bypass -File tools\mesures.ps1
```

Avec un appel vocal : ajoutez `-Vocal`. Autres options :
`-Ferrocord <chemin>`, `-Discord <chemin de Discord.exe>`,
`-Applications Ferrocord` (une seule), `-Repos 60`, `-Activite 30`,
`-Stabilisation 30`, `-SeuilCalme 5`, `-Sortie <dossier>`.

### Durée et ce qu'il faut faire

Environ 3 minutes par application (4 avec `-Vocal`), Ferrocord puis Discord :

1. **Démarrage** : le script lance l'application et mesure le temps jusqu'à
   la première fenêtre visible, puis jusqu'à ce que le processeur retombe
   sous 5 % d'un cœur pendant 2 s (« prêt »). Ne touchez à rien. Pour
   Discord, attendez la fin d'une éventuelle mise à jour, puis Entrée.
2. **Stabilisation** (30 s) puis **repos** (60 s) : ne touchez à rien,
   souris hors de la fenêtre. Mesures : mémoire privée et de travail
   (somme de tous les processus : Discord en a plusieurs), processeur moyen
   et maximal, processus, fils, handles, GPU.
3. **Activité** (30 s) : après Entrée, changez de salon et faites défiler
   sans arrêt ; un bip annonce la fin.
4. **Appel vocal** (`-Vocal`, 60 s) : rejoignez un salon vocal, Entrée,
   restez jusqu'au message de fin.
5. **Fermeture** : le script demande avant de fermer, et ne ferme que le
   processus qu'il a lancé et ses descendants. Si Discord s'est relancé
   lui-même (mise à jour), il vous le dit et vous le fermez.

Si une application est déjà ouverte, le script ne la mesure pas (il ne
pourrait ni mesurer son démarrage ni la fermer) ; il relève seulement sa
taille sur disque.

### Résultat

`mesures\resultats-<date>.md` : un tableau Markdown avec une ligne par
mesure, la valeur pour Ferrocord, pour Discord, et le rapport
Discord / Ferrocord (« 5,0 × » : Discord en consomme cinq fois plus). Le
dossier `mesures\` est ignoré par git. Le script n'envoie rien sur le
réseau, ne lit aucun jeton et ne modifie aucune donnée des applications.

Unités : processeur en % **d'un cœur** (100 % = un cœur entier ; le
Gestionnaire des tâches divise par le nombre de cœurs logiques). GPU : le
moteur le plus occupé, comme le Gestionnaire des tâches, d'après la classe
`Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine` (« n/d » si elle
manque).

### Journal interne de Ferrocord : `FERROCORD_PERF`

La latence de l'interface ne se mesure pas de l'extérieur. Ferrocord peut
donc l'écrire lui-même :

- `FERROCORD_PERF=1` dans l'environnement au lancement active le journal ;
  toute autre valeur, ou son absence, le laisse désactivé (par défaut) ;
- fichier : `%LOCALAPPDATA%\ferrocord\perf.csv`, ou le chemin donné par
  `FERROCORD_PERF_FICHIER` (le script en donne un dans `mesures\`) ;
- contenu : `t_ms,type,ms`, une ligne par image (`image` : construction par
  l'application ; `image_eframe` : temps mesuré par eframe), par changement
  de salon (`changement_de_salon` : l'image où le salon a changé) et une
  pour la première image (`premiere_image` : depuis le lancement). Depuis
  le lot C8, aussi : `etape.<nom>` (étapes du démarrage, en ms depuis le
  début de `run` ; `etape.processus_avant_run` : âge du processus à ce
  moment), `cause.<fichier>_<ligne>` (code qui a demandé une image, d'après
  egui), `cause.entree` (image due à la souris, au clavier ou à la fenêtre)
  et `passerelle.<reveil|differe|ignore>.<paquet>` (sort de chaque
  événement de la passerelle, par type de paquet : `message_create`…) ;
  ces lignes valent 1 dans la colonne `ms` (un compte). Depuis le lot C9 :
  `entree.<souris|clic|molette|clavier|fenetre|autre>` (sorte d'entrée de
  l'image, un compte), `fil.<nom>` (temps processeur de chaque fil depuis le
  relevé précédent, en ms ; toutes les 250 ms pendant 20 s, puis toutes les
  5 s ; `principal` = fil d'interface) et `premier_salon` (image où le
  premier salon s'affiche au démarrage, à part des changements de salon).
  Depuis le lot « perf » : un fil sans nom s'appelle `fil.sans_nom.<module>`,
  d'après le module où il démarre (`ntdll` : réserve de fils de Windows ;
  `atio6axx`, `nvoglv64`… : pilote OpenGL), et le relevé des fils ne refait
  plus la liste des fils du système à chaque fois (voir ce lot : il
  faussait « prêt ») ; le temps d'un fil né entre deux listes est compté à
  la liste suivante, au plus 2 s plus tard.
  Depuis le lot « ram » (Windows) : `mem.etape.<nom>` (mémoire privée du
  processus à chaque étape du démarrage, en Mo dans la colonne `ms`),
  `mem.privee`, `mem.travail` et `mem.travail_privee` (relevés quand ils
  ont bougé d'au moins 1 Mo) et `mem.carte.<poste>` (répartition de la
  mémoire privée à 10, 30 et 60 s puis toutes les 5 minutes : `tas`,
  `tas_alloue`, `autre`, `piles`, `module.<dll>`).
  Depuis le lot « son reçu » : `audio.mcycles.<étage>` (`echo`, `bruit`,
  `gain`, `encodage`, `mixage`, `decodage`) : millions de cycles du
  processeur dépensés par l'étage depuis le relevé précédent, sur le fil
  audio qui l'exécute (`QueryThreadCycleTime`, pas le temps de fil de Windows,
  qui sous-estime le travail calé sur l'horloge de l'écran). Les mêmes
  cycles, avec le pire passage de chaque étage, sont dits dans la ligne de
  santé de l'appel (journal technique, toutes les 30 s), à côté des
  compteurs du son : pertes masquées, réinitialisations de gigue, trames
  rognées, manques et débordements de lecture, trames de micro perdues, pire
  écart entre deux rappels du périphérique et rappels de capture dépassant la
  moitié de leur période. `mixage` couvre la somme des voix, l'égaliseur, le
  volume de sortie et le limiteur, sans le décodage, compté à part.
  Pour comparer avant et après un changement du chemin de lecture : quatre
  voix et un son court, `FERROCORD_PERF=1`, puis la médiane de
  `audio.mcycles.mixage` par relevé.
  Rien d'autre : ni nom de personne, ni identifiant, ni texte, ni jeton ;
- désactivé, l'application tourne sans l'enveloppe de mesure : la seule
  dépense est la lecture de la variable au démarrage. Activé, l'écriture se
  fait dans un fil à part, jamais sur le fil d'interface.

Le script en tire une section à part : première image, images dessinées au
repos (attendu : 0), temps d'image pendant l'activité (médiane, 95e
centile, maximum) et temps des changements de salon. Il ajoute deux
petits tableaux : les étapes du démarrage, et les causes d'images pendant la
fenêtre de repos (les 15 plus fréquentes) : ce qui réveille encore
l'interface sur votre compte. Depuis le lot C9, deux de plus pour le
démarrage (du lancement à la fin des 2 s de calme) : temps processeur par
fil, et images et entrées reçues (`entree.souris` dit si la souris a bougé
sur la fenêtre). Depuis le lot « ram », deux encore : la mémoire
privée à chaque étape du démarrage, et les derniers compteurs et la dernière
répartition relevés. Discord n'a pas
d'équivalent : ces lignes ne se comparent pas.

Code : `src/perf.rs`, branché dans `src/lib.rs` (`run`). Tests :
`perf::tests` (désactivé : aucun fichier ; activé : seulement des durées).

### Rendu du texte : gamma et hinting

Deux réglages d'epaint, sans coût par image (ils règlent l'atlas de glyphes) :
`TEXT_GAMMA_LIGHT` (`src/theme/mod.rs`) pour les thèmes clairs, et
`fonts::instructed` (`src/ui/fonts.rs`) pour les polices du système.

Méthode de calibration (encre) : même phrase, même couleur, même taille, rendue
dans l'aperçu hors ligne puis dans un navigateur ; somme des alphas par ligne de
pixels ; recherche du gamma par dichotomie jusqu'à égaler l'encre du navigateur.
Même mesure pour choisir entre l'auto-hinter et `hinting: Some(false)` sur Figtree.

État : le gamma clair (0,85) et le maintien de l'auto-hinter pour Figtree sont des
estimations prudentes ; la mesure d'encre contre un navigateur reste à faire à la
main. Les thèmes sombres gardent leur fonction d'origine (images inchangées). Les
avances d'une phrase de référence sont identiques avec et sans le hinting lissé
(essai `light_hinting_does_not_move_advances`).

## 3. Limites

- **Pas le même travail.** Discord embarque un navigateur complet
  (Electron, Chromium) et des modules que Ferrocord n'a pas (superposition
  de jeux, par exemple) ; Ferrocord n'a pas encore toutes les fonctions. Les chiffres comparent deux clients pour le
  même usage, pas deux implémentations de la même chose.
- **Premier lancement et cache.** Le premier démarrage après un
  redémarrage de Windows lit le disque ; les suivants viennent du cache du
  système (ici 0,76 s puis 0,40 s pour l'aperçu). Pour comparer, lancez le
  script deux fois et gardez la seconde série, ou notez lequel est un
  démarrage à froid. Discord vérifie aussi ses mises à jour au démarrage
  (écran de chargement) : sa « première fenêtre visible » est cet écran,
  pas la fenêtre principale ; « prêt » est l'indicateur plus juste.
- **« Prêt » est approché.** Le calme du processeur ne garantit pas que les
  messages sont affichés ; c'est un indicateur, pas une mesure de
  l'interface.
- **Compte et serveurs.** Les deux clients doivent être sur le même compte,
  avec les mêmes serveurs, et le même salon ouvert ; la mémoire dépend de
  ce qui a été chargé.
- **Activité à la main.** Votre geste n'est pas le même d'un client à
  l'autre ; les 30 s d'activité donnent un ordre de grandeur.
- **Mesure extérieure.** Mémoire privée = `PrivateMemorySize64` (mémoire
  réservée, différente de la colonne « Mémoire » du Gestionnaire des
  tâches, qui montre l'ensemble de travail privé). Le processeur est relevé
  toutes les secondes ; un pic plus court est lissé.
- **Mesures hors ligne.** La partie 1 utilise l'aperçu, sans réseau ni
  passerelle : ni décompression du flux, ni TLS, ni vrais avatars. Les
  chiffres du banc ne remplacent pas ceux du script sur un compte réel.
- **Vocal.** Mesuré seulement si vous lancez `-Vocal` ; le traitement du
  son (suppression de bruit, Opus) ne se compare qu'avec les mêmes réglages.
- **Charge de la machine.** Toute autre tâche lourde (compilation,
  navigateur) fausse les deux séries ; fermez-les.

## Réception vidéo : minuterie et chien de garde

La connexion vocale arme, tant qu'un flux vidéo d'un autre participant est
reçu, une minuterie de 40 ms : elle relance les NACK dus, abandonne une
image incomplète bloquée depuis 500 ms et redemande une image clé sans
attendre de paquet. Un flux regardé qui ne rend plus d'image pendant une
seconde reçoit en plus un PLI et un FIR, et l'op 15 est renvoyée (au plus une
fois par seconde pendant le blocage, toutes les 5 s sinon). À relever sur un
direct regardé dix minutes : PLI et op 15 par minute (quelques paquets par
seconde au plus) et processeur du fil de connexion, en cycles
(`QueryThreadCycleTime`), moins de 1 % d'un cœur de plus.

## Envoi vidéo : étalement hors de la boucle de connexion

Les paquets d'une image vidéo n'attendent plus dans la boucle de la connexion
vocale : ils vont dans une file d'étalement (`net::voice::video::pacer`). Une
avance de 48 Ko part tout de suite, le reste suit au débit d'étalement
(`Link::pace_rate`), à chaque échéance de la file ; entre deux échéances la
boucle lit l'UDP (NACK, son reçu) et le WebSocket (battement). Un réveil
tardif rattrape au plus 100 ms de débit.
Le temps passé au repos rend du crédit au débit d'étalement, jusqu'à ces 48 Ko :
deux images courantes se suivent donc sans attente. Une file qui n'avance plus depuis
500 ms est vidée avant la mise en file de l'image suivante : une image clé repart
d'une file neuve sans nouvelle demande, une image delta est jetée et l'image clé
est demandée ; jeter seulement des renvois ne coupe pas le flux.

Les paquets redemandés (plafonnés à 256 par demande) passent par la même
file, sur une part réservée de 20 % du débit : ils ne partent plus d'un trait.
Une nouvelle image attend derrière la précédente ; une file qui n'a rien laissé
partir depuis 500 ms, ou qui retient plus d'une seconde d'envoi, est
abandonnée, et l'image clé suivante est demandée à l'encodeur.

Côté encodeur, quand la file vers la connexion est pleine, l'image est comptée
« file pleine » et sautée avant l'encodage : aucune image clé n'est forcée sur
une liaison saturée.

À relever sur un partage 1440p60 pendant un jeu : « pire durée de traitement
d'un tour (ms) » de la ligne de santé, et images clés par minute, avant et
après ; processeur du fil de connexion en cycles (`QueryThreadCycleTime`).

## Cache disque d'images : un dossier par compte, clé sans signature

Le cache disque est en deux parties : `images/commun/` (emojis, autocollants,
badges, décorations ; 64 Mo) et `images/<compte>/` (pièces jointes, embeds,
avatars, bannières, icônes ; 256 Mo par compte, âge inchangé). Le dossier d'un
compte est supprimé à la déconnexion et quand le compte quitte la liste
(le balayage qui purge déjà l'historique hors ligne). L'ancien dossier à plat
est supprimé au premier lancement, en tâche de fond. La clé d'une pièce jointe n'a plus ni `ex`,
ni `is`, ni `hm` : la tête des fichiers ne les contient pas non plus.

Essais : `images::disk` (aiguillage, comptes retirés, déconnexion, migration,
tête de fichier), `net::cdn::tests::cache_key_ignores_the_attachment_signature`
et `images::disk_cache_survives_restart` (bout en bout).

À relever sur un vrai compte (non mesuré ici, hors ligne) : sur une session de
30 minutes qui rouvre, le lendemain, des salons riches en pièces jointes dont
les signatures ont été renouvelées, le nombre de requêtes d'images vers
`media.discordapp.net`, avant et après. Avant : une par pièce jointe visible ;
après : seulement celles que le disque n'a jamais vues. Une icône de serveur
vue par deux comptes est téléchargée deux fois (une par compte), acceptée.

## Minuterie à 1 ms pendant un appel (audit 2, lot L90)

Windows arrondit les attentes chronométrées à 15,6 ms, et Windows 11 ignore la
demande de précision d'un processus dont toutes les fenêtres sont masquées
(derrière un jeu). `platform::media_timer::Resolution` prend la résolution à
1 ms et sort le processus de l'économie d'énergie (`timeBeginPeriod(1)`,
exemption de la limitation d'énergie du processus), comptée par référence :
rendue à la dernière libération.

État : le module est écrit et essayé (comptage, libération, montée refusée),
mais **pas branché** sur l'appel ni sur le partage. La fiche du lot exige une
mesure avant de le garder, et elle ne peut pas se faire hors ligne.

À relever, sur un vrai appel, fenêtre masquée derrière un jeu, 5 minutes
chacun, avant et après (une ligne `Resolution::acquire()` au début de la tâche
d'appel, `voice::call::run`) :

- gigue d'envoi des paquets Opus : écart à 20 ms entre deux envois (plus
  grand écart, écart type) ;
- cycles du processus pendant l'appel (`QueryProcessCycleTime`), pour chiffrer
  le surcoût de la résolution à 1 ms.

Sans gain mesuré sur la gigue, on laisse le module non branché (ou on le
retire). Résultat de la mesure : à noter ici.

## Lecteur des vidéos jointes : couleurs BT.709 et lecture par plages

Couleurs : le lecteur lisait tout en BT.601 à plage limitée ; or les MP4 de 720
lignes et plus sont presque toujours en BT.709 (rouges et verts légèrement
faux). Il lit maintenant les étiquettes de la matrice (`MF_MT_YUV_MATRIX`) et
de la plage (`MF_MT_VIDEO_NOMINAL_RANGE`) du type de sortie ; sans étiquette,
BT.709 à partir de 720 lignes et BT.601 en dessous, plage limitée. Les
coefficients (virgule fixe ×64) sont recalculés depuis les définitions de la
norme et passés à la boucle de conversion avec l'image : les directs et les
tuiles d'appel gardent BT.601. La boucle est la même (seuls les coefficients
changent, lus dans une structure au lieu de constantes).

Gros fichiers : au-delà de 64 Mio, et jusqu'à 1 Gio, un MP4, MOV ou M4A n'est
plus refusé : un flux d'octets de Media Foundation (`video::codec::byte_stream`)
tire des blocs d'1 Mio par requêtes `Range` (`net::cdn::fetch_range`, même
client, mêmes hôtes, aucune redirection), garde 8 blocs au plus en mémoire et
lit un bloc en avant tant que la lecture avance sans saut. Une recherche dans
la vidéo demande le bloc voulu. Un serveur qui répond 200 au lieu de 206 donne
l'échec « fichier trop gros pour le lecteur intégré » ; WebM, MP3 et Ogg, qui
veulent le fichier en mémoire, restent limités à 64 Mio.

Essais : `video::convert::tests` (rouge pur BT.709, plage pleine, BT.601
inchangé), `video::codec::mf::reader::tests` (étiquettes, lecture par plages
identique à la lecture en mémoire, saut), `video::play::ranges::tests` (blocs,
saut, fin de fichier, mémoire bornée, lecture en avant), `net::cdn::tests`
(plages sur un faux serveur local) et `voice::player::tests` (fichier de 65 Mio).

Attente du réseau : un bloc absent du cache bloque la lecture du fichier
jusqu'à son téléchargement. `Ranged` le dit (`on_stall`, la lecture en avant
n'y compte pas) ; la poignée lève `Snapshot::buffering`, l'interface réveillée
affiche l'avis de chargement par-dessus l'image, et le fil du lecteur recale
l'horloge sur la position d'avant l'appel, avancée du son que la sortie a joué
pendant l'attente, au lieu de jeter les images en retard
(une attente annoncée, ou un appel de la source de plus de 200 ms). La couleur
des images est relue de la source à chaque image publiée : une étiquette
trouvée à la première image atteint la conversion.

Cycles du fil de conversion (`QueryThreadCycleTime`, image 1080p I420 en RGBA à
la taille de la source, 50 images par passe, 40 passes, banc hors ligne compilé
en optimisé, sur un PC chargé) : à la base, 888 000 à 909 000 cycles par image
(minimum de trois lancers) ; à la tête, 882 000 à 897 000. Les coefficients lus
dans une structure ne coûtent rien de plus (écart sous le bruit de 2 %) : la
boucle n'est pas monomorphisée par matrice et plage.

À relever sur un vrai appel (non mesuré ici) : mémoire privée (`perf::memory`)
et délai jusqu'à la première image pour une vidéo de 200 Mio ; pour une vidéo de
50 Mio, comparer le chemin en mémoire et le chemin par plages.

### Lot L113 : suppression de bruit DeepFilterNet (8 décembre 2026)

Plugin coupé par défaut (`audio/dsp/dfn/`). Mesures faites hors ligne, sans version optimisée
(aucune compilation de release dans ce lot) :

- **Poids** : 2 133 871 nombres ; `dfn3.f16` 4 267 742 octets au lieu de 8 535 484 en `f32`
  (+4,27 Mo sur l'exécutable). Conversion en `f32` à l'activation du plugin : 8,5 Mio de mémoire
  de plus, rendus à la coupure ; plugin coupé, aucune allocation (compteur
  `dfn::weights::conversions` inchangé, essai `nothing_is_converted_while_the_dfn_plugin_is_off`).
- **Exactitude** : la sortie de référence de libDF (20 trames) est retrouvée avec un rapport
  signal-écart de **63,8 dB** avec les poids en demi-précision (barrière du lot : 30 dB ; Serein,
  en `f32` : plus de 90 dB). Les poids `f32` ne sont donc pas versionnés.
- **Retard** : 30 ms du modèle (essai `the_output_trails_the_input_by_thirty_milliseconds`) plus
  20 ms de la file vers le fil de traitement : 50 ms.
- **Coût d'un pas de 10 ms** : essai `measure_the_cost_of_a_step` (`#[ignore]`), 1 000 pas (bruit,
  voix d'essai, silence), en cycles du fil. En débogage, mesuré : médiane 16,2 ms (50,7 millions de
  cycles), 99e centile 21,8 ms : le réseau n'est pas optimisé dans ce profil, et le repli
  automatique le renvoie à RNNoise. **À relever en version optimisée** sur le PC de l'utilisateur,
  au repos puis chargé :
  `cargo test --release --lib measure_the_cost_of_a_step -- --ignored --nocapture` ; barrière :
  médiane sous 1 ms et 99e centile sous 3 ms par pas, sinon le plugin n'est pas intégré. Référence
  de Serein : 0,18 ms par pas (médiane) sur un Apple M5 Pro.
- **Taille de l'exécutable** : à relever avant et après sur une version optimisée ; attendu :
  +4,3 Mo.


## Texte bidirectionnel : arabe et hébreu mêlés au latin (lot L104)

egui 0.37 met chaque passage en forme avec HarfBuzz mais n'applique pas l'algorithme
bidirectionnel d'Unicode : une ligne qui mêle hébreu ou arabe et latin se lisait dans le désordre.
`src/ui/bidi.rs` (crate `unicode-bidi`) découpe le texte avant la mise en page (un mot de droite à
gauche par section, chaque neutre ou chiffre arabe seul, le latin par morceaux de même niveau),
puis range les passages de chaque ligne dans l'ordre visuel (règles L1 et L2) et refait le
maillage de la ligne (fonds, glyphes, soulignés, barrés) : un glyphe par caractère, dans l'ordre
logique, comme le reste de Ferrocord le suppose. Le texte latin ne passe que par `needs_bidi`
(un test d'ASCII sur le texte entier, puis une recherche de classe sur les seuls caractères
au-delà de U+0590). Messages, pseudos et saisie sont concernés ; les lignes restent alignées à
gauche. Bornes : 16 Kio de texte et 128 lignes ; au-delà, ou si une ligne n'a pas la forme
attendue (mot coupé par le retour à la ligne, texte tronqué), la mise en page d'avant est rendue.

Cycles du fil (`QueryThreadCycleTime`), message de 150 à 200 caractères, **build de test non
optimisé** (`cargo test --lib bidi::tests::measure_costs -- --ignored --nocapture
--test-threads=1`, à refaire en `--release` sur la machine pour les chiffres définitifs) :

| Étape | Cycles par message |
|---|---|
| `needs_bidi`, message latin | 15 000 (0,7 % de la mise en page latine : 2 000 000) |
| mise en page egui, message mixte, avant le lot | 6 000 000 |
| `split_sections` | 300 000 |
| mise en page du texte coupé (une section par mot et par neutre) | 30 000 000 |
| `reorder` | 1 300 000 |

Une mise en page mixte coûte donc environ cinq fois celle d'avant, presque tout dans les sections
de plus ; elle n'est faite qu'une fois par message (cache de `text_cache`, puis cache de galleys
d'egui sur le texte coupé) et une fois par pseudo (même cache). Le texte latin ne change pas :
`latin_text_is_untouched` vérifie que la galley est identique à celle d'egui. À relever sur une
vraie conversation : temps d'image d'un fil de 50 messages mixtes, avant et après, au premier
affichage puis au défilement.

### Lot L110 : décodage H.264 par la carte graphique (8 décembre 2026)

Le décodeur H.264 de Windows reçoit un gestionnaire de périphériques Direct3D 11 (`codec/dxva.rs`, créé une
fois par processus et gardé, quelques Mio) ; une transformée qui le refuse, ou une machine sans carte,
décode sur le processeur. `FERROCORD_DXVA=0` force le processeur (diagnostic) ; le réglage « Décodage
vidéo par la carte graphique » (ajouté par L42) des réglages avancés (`decodage_materiel` dans `[video]`, actif par défaut) fait
de même, pour les vidéos ouvertes ensuite. Les images sont relues
par une texture de relecture gardée par décodeur (`Readback`) : le `Lock` d'un tampon de la carte en
refait une à chaque image. Le lecteur des vidéos jointes reçoit le même gestionnaire et se rouvre sans
lui si l'ouverture échoue. Un décodeur de la carte qui échoue sur une image clé est remplacé par le
décodeur logiciel pour ce participant, jusqu'à la fin de sa vidéo (une ligne dans `partage.log`).
VP8 reste sur le processeur (VP9 et AV1 : voir L123 plus bas). Relevé (essai `#[ignore]` `survey_hardware_decoders_and_memory`,
`MFTEnumEx` avec `MFT_ENUM_FLAG_HARDWARE`, Radeon RX 5600M) : aucune transformée matérielle de décodage
pour VP8, VP9 ni AV1, et aucune non plus pour H.264, qui passe pourtant par la carte : le décodeur H.264
de Windows prend le périphérique Direct3D lui-même, il n'est pas inscrit comme transformée matérielle. Ce
relevé ne dit donc rien d'un éventuel VP9 ou AV1 par la carte.
Les images des vidéos jointes passent par la même relecture que celle du décodeur (`hardware_or_lock_frame`).

Mesure faite en version de débogage (aucune compilation de release dans ce lot), essai `#[ignore]`
`measure_the_h264_decoding_cost` : 55 images 1080p (encodeur logiciel), cycles du **processus** par
image (la transformée décode sur ses propres fils : les cycles du fil appelant sous-estimeraient le
logiciel), Radeon RX 5600M :

| | logiciel | carte graphique |
|---|---|---|
| décodage sans copie (`decode_skip`) | 18,5 à 24 millions de cycles | 2,4 à 3,0 millions |
| décodage avec mise en plans I420 | 20 à 22 millions | 21 à 25 millions |

Le second rang est faussé par le débogage : la mise en plans NV12 → I420 (boucle par point, non
optimisée ici) coûte 14,5 millions de cycles par image, mesurés à part, contre une simple copie pour le
logiciel (sortie déjà en I420). Retranchée, la carte graphique revient à environ 6,5 millions (décodage
et relecture), soit environ 3 fois moins que le logiciel : le gain attendu est confirmé, au prix d'un
reste à relever en version optimisée (`cargo test --release --lib measure_the_h264_decoding_cost
-- --ignored --nocapture --test-threads=1`, sur un PC au repos). Si le gain y tombait sous 30 %, il
faudrait remettre le processeur par défaut. Le décodage par la carte graphique garde le temps mural
par image sous les 16,7 ms d'un direct à 60 images/s ; sur un direct réel, vérifier dans le
Gestionnaire des tâches que « Video Decode » est actif et que le processeur de Ferrocord baisse.
Mémoire du processus d'essai (débogage) avant et après la création du gestionnaire : ensemble de travail
de 18,8 à 45,6 Mio, mémoire privée de 4,2 à 58 Mio. Ce coût comprend le chargement des bibliothèques
Direct3D et du pilote graphique, payé une fois par processus à la première vidéo décodée.

### Lot L123 : directs regardés (abandon sans image, relance des NACK, VP9 et AV1 par la carte graphique)

- **Sans image au bout de 30 s** (`FIRST_PICTURE_WAIT`) : un direct regardé dont aucune image n'est décodée
  est abandonné (fin de l'écoute, donc fin des demandes d'image clé), avec un avis et une ligne dans
  `partage.log` ; la tuile dit « Aucune image n'est arrivée. » et propose « Réessayer ». L'attente est
  suspendue pendant une pause annoncée par l'émetteur, jamais appliquée à mon propre direct, et repart de
  zéro à chaque nouvel essai de connexion.
- **NACK** : l'intervalle de relance d'un trou suit le délai de réparation mesuré (premier NACK jusqu'au RTX,
  lissage exponentiel, mesures de plus d'une seconde ignorées), entre 30 et 160 ms ; 100 ms tant que moins
  de trois réparations ont été mesurées. Ce délai appris se relève dans `partage.log` (une ligne « vidéo
  reçue : réparation apprise … » toutes les 10 s, une fois une réparation mesurée). Aucune mesure de processeur.
- **VP9 et AV1** : les transformées des extensions annoncent Direct3D 11 (`MF_SA_D3D11_AWARE` à 1) et
  acceptent le gestionnaire (relevé `survey_hardware_decoders_and_memory`, Radeon RX 5600M, sortie NV12) ;
  elles décodent donc par la carte graphique, avec le repli par participant sur le processeur
  (`vp9_software`, `av1_software`). Le même relevé montre que la transformée VP8 des extensions annonce
  aussi Direct3D 11, mais elle refuse une petite image (0xc00d6d76 sur le jeu de 96 × 64) : VP8 reste sur le
  processeur. Un essai décode une suite VP9 1080p avec et sans gestionnaire : mêmes dimensions, même nombre
  d'images, luminance moyenne identique.
- **À relever en version optimisée, PC au repos** (non fait dans ce lot, aucune compilation `--release`) :
  `cargo test --release --lib measure_the_vp9_decoding_cost -- --ignored --nocapture --test-threads=1`
  (cycles du processus par image, 60 images 1080p, processeur contre carte graphique, avec et sans mise en
  plans, mémoire avant et après le gestionnaire). Si le gain est inférieur à 30 % : `VPX_HARDWARE = false`
  dans `codec/mf.rs`. Même mesure pour AV1 si l'extension est installée. Sur un direct réel : « Video
  Decode » actif dans le Gestionnaire des tâches, processeur de Ferrocord en baisse.
- **Relevé du 9 décembre 2026** (version optimisée, Radeon RX 5600M, 60 images 1080p, cycles du processus
  par image) : processeur 51,0 M cycles et 5,2 ms ; carte graphique avec copie en I420 9,4 M cycles et
  2,9 ms (−81 %) ; carte graphique sans copie 1,2 M cycles et 0,8 ms (−98 %). Mémoire privée : 23,9 Mio
  avant le gestionnaire Direct3D, 52,9 Mio après (+29 Mio, une fois). Gain bien au-delà de 30 % :
  `VPX_HARDWARE` reste à `true`.

## gg sans installée par l'utilisateur (audit 2, lot L105)

Détection sur le fil « polices » (jamais sur celui de l'interface) : lecture des valeurs
« gg sans » des deux clés du registre des polices, puis, à défaut, des fichiers du dossier des
polices de l'utilisateur ; chaque fichier est projeté en mémoire (jamais copié), vérifié par ses
tables `name`, `OS/2`, `head` et `hhea` (collections ignorées, fichiers tronqués refusés). Rien
n'est écrit, envoyé ni consigné, hors la ligne « gg sans : trouvée, N faces » ou « absente ».

Le décalage de ligne de base se déduit des tables : une page place la ligne de base d'une ligne
de hauteur L à `(L - (A + D)) / 2 + A` (métriques Win, ou typographiques si le bit 7 de
`fsSelection` est posé), egui à `a + (L - (a + d + g)) / 2` (métriques d'epaint) ; la hauteur L
s'élimine et l'écart vaut `((A - D) - (a - d - g)) / 2`, divisé par le corps de la police. Le même
calcul, appliqué à Figtree, Segoe UI et Consolas, redonne les constantes du code en ligne
(0,19 et 0,25) à une fraction de millième près : 0,193 et 0,257 sur les fichiers de ce PC.

Cas « absente » (celui que paient tous les utilisateurs ; mesuré sur ce PC, build de test non
optimisé, `QueryThreadCycleTime` sur le fil qui lance la détection, 15 passes, deux séries) :
lecture des deux clés du registre, aucune valeur « gg sans », puis repli qui lit et analyse chaque
`.ttf` ou `.otf` du dossier des polices de l'utilisateur. Médiane 12,5 et 13,6 millions de cycles
(minimum 9,5 millions, maximum 17,8 millions), soit 3 à 4 ms à 3,5-4 GHz. Ce temps retarde
d'autant l'installation de Segoe UI et des replis au lancement, car la détection se fait sur le fil
« polices » avant `apply()` ; il est payé une fois par lancement, jamais par image. La mesure se
relance par `cargo test --lib -- --ignored --nocapture detection_cycles`.

À relever sur un PC qui a gg sans : le même temps dans le cas « trouvée » (quelques en-têtes de plus,
fichiers projetés), mémoire privée avant et après (pas de hausse notable attendue), et, à l'écran,
texte courant, code en ligne, mention et emoji dans une même ligne, avec et sans gg sans.

## Conversion YUV → RGB par la carte graphique, pour les directs vus en grand

Chemin facultatif, éteint par défaut : `FERROCORD_VIDEO_GPU=1` l'allume, `0` l'éteint (sans valeur, le
défaut est celui de `state::video::GPU_BY_DEFAULT`, éteint tant que la mesure ci-dessous n'est pas faite).

Quand il sert : un rendu OpenGL (pas `rendu-wgpu`), une image NV12 ou I420, aucune moyenne 2 × 2 et une
taille rendue d'au moins 70 % de la source sur chaque axe (`state::video::gpu_route`). Les grilles et
les petites tuiles gardent la conversion du processeur, qui y envoie moins d'octets. Pour ces grandes
tuiles, les plans partent tels quels (1,5 octet par pixel au lieu de 4), une passe de rendu les convertit
dans une texture cible (`ui::video::gpu`), et la tuile dessine cette texture comme les autres. Un échec de
shader ou de rendu coupe le chemin pour la session, avec une ligne au journal, et la conversion revient
au processeur.

À mesurer avant de l'allumer par défaut (PC au repos, direct de 1080p et de 1440p à 60 images/s lu depuis
un fichier, tuile en plein écran, 60 s, avec puis sans `FERROCORD_VIDEO_GPU=1`) : cycles du fil du
décodeur (conversion) et du fil d'interface (téléversement et passe) ; temps de trame de l'interface
(moyenne et 99e centile). Il ne devient le défaut que si la somme baisse d'au moins 25 % et que le temps
de trame ne monte pas.

Relevés : à faire.



## Directs regardés : son et image synchronisés (audit 2, lot L112)

Dans un direct regardé, l'image est montrée à l'heure où sort du périphérique le son de même instant
(le son mène, il n'est jamais retardé). Les rapports d'émetteur (SR) du son (48 kHz) et de l'image
(90 kHz) relient leurs horodatages RTP à une même heure NTP ; le rappel de lecture publie, pour chaque
paquet joué, l'heure où son premier échantillon sort (instant du rappel plus la latence annoncée par le
pilote, sans verrou ni allocation, seulement pour le son d'un direct regardé). Le fil de décodage tient
les images décodées dans une file de 8 au plus et les montre à leur échéance : en retard de plus de
250 ms elle est montrée tout de suite (`sync_late`), en avance de plus de 500 ms aussi, avec remise à
zéro des repères (`sync_reset`). Sans rapport, ou sans son joué depuis 2 s, une enveloppe de gigue
(cible de 60 à 240 ms, +100 ms/s au plus, -2 ms/s) lisse l'arrivée des images. La caméra d'un appel garde
l'affichage immédiat. Une image perdue ou redemandée vide la file.

Contrôles : un rapport est refusé sans paquet déjà reçu de sa SSRC, avec une heure NTP nulle ou qui ne
croît pas, ou avec un horodatage RTP à plus de 10 s du dernier reçu ; un rapport de plus de 30 s est
ignoré ; la phase d'un rapport au suivant ne bouge que de 100 ms. `FERROCORD_SYNC=0` rend le
comportement d'avant (image montrée à son arrivée).

Journal : une ligne toutes les 10 s pendant un direct regardé dans `partage.log` (écart moyen entre
l'échéance et le moment où l'image est montrée, images en retard, remises à zéro, rapports acceptés et
refusés).

Essais sans matériel : une heure de dérive de l'horloge de l'émetteur (50 ppm sur le son) donne un écart
inférieur à 20 ms sans remise à zéro (`voice::sync`) ; la file, les bornes, l'enveloppe, la validation des
rapports (`rtcp`) et le fil de décodage réel (`voice::video`) ont leurs essais.

À mesurer (nécessite un vrai direct, non fait dans ce lot) :

- Écart son-image d'un direct local (fichier avec bips et éclairs synchronisés, boucle locale) sur
  5 minutes, avant (`FERROCORD_SYNC=0`) et après : attendu, moins de 45 ms en moyenne après.
- Latence ajoutée à l'image d'un direct, moyenne et 99e centile, avant et après.
- Cycles du rappel de sortie audio avec un direct regardé : surcoût attendu inférieur à 1 %.
- Casque filaire et casque Bluetooth (latence annoncée par le pilote, écart constant à attendre avec le second).

Relevés : à faire.

### Arrière-plan : mémoire rendue (audit 2, lot L92)

Choix de Ferrocord, sans réveil de l'interface au repos :

| Quoi | Seuil |
|---|---|
| Arrière-plan (fenêtre principale masquée ou réduite, sans tuile ni salon détaché ouvert) : textures d'images (animations comprises) et mises en page de texte rendues | 30 s |
| Mémoire de travail réduite (`EmptyWorkingSet`, fil `ferrocord-memoire`, relevé toutes les 10 s) | masquée depuis 60 s, ou premier plan sans entrée depuis 300 s |
| Nouvelle réduction | seulement si la mémoire de travail a regrossi de plus de 64 Mo au-delà du niveau stable relevé au tour suivant la réduction |
| En appel | une réduction après 60 s d'appel (sans entrée depuis 10 s), puis sur regrossissement |

Regarder une vidéo (direct, tuile, lecteur du fil) compte comme une entrée. Les seuils sont des choix à confirmer : rien n'est mesuré pour l'instant. Au retour, tout revient du cache disque et se refait à la demande ; les
textures des vidéos (tuiles, image dans l'image) ne sont pas touchées. La
mémoire privée engagée ne baisse pas avec la réduction de la mémoire de
travail : ce sont des pages rendues au système (au jeu), pas de la mémoire
libérée. À mesurer avec `tools/mesures.ps1` : colonne « Mémoire » fenêtre
masquée 2 minutes, durée de la première image après le retour, puis
cycles du fil d'interface (`QueryThreadCycleTime`) sur les 5 premières secondes.

## Débit de la voix réglé sur celui du salon (VBR contrainte)

L'encodeur de la voix suit le débit du salon (8 à 510 kb/s, 64 kb/s en appel
privé), changé entre deux trames sans recréer l'encodeur, en débit variable
contraint. Banc hors ligne, à lancer à la main :
`cargo test --lib debit_reel_de_la_voix -- --ignored --nocapture`
(`src/audio/engine/codec.rs`). Il encode 30 s de parole mono à 48 kHz et compte
les octets Opus ; le fichier de parole se donne par la variable
`FERROCORD_PAROLE_PCM` (PCM 16 bits petit-boutiste, mono, 48 kHz), faute de quoi le
signal est synthétisé (harmoniques de 100 à 180 Hz sous deux formants qui glissent,
syllabes à 4 Hz, souffle, phrases de 1,1 s séparées de 0,4 s de silence). Les
chiffres ci-dessous viennent du signal synthétisé, pas d'une vraie voix : ils
valent pour le réglage du débit, pas pour la qualité perçue.

| Cible | Sur tout le signal | Sur les trames voisées (919 sur 1 500) | Écart (voix) | Cycles par trame (moyenne) |
|---|---|---|---|---|
| 64 kb/s | 51 737 b/s | 63 886 b/s | -0,2 % | 0,62 à 1,03 M |
| 96 kb/s | 79 970 b/s | 96 703 b/s | +0,7 % | 0,71 à 1,06 M |
| 128 kb/s | 107 761 b/s | 128 688 b/s | +0,5 % | 0,66 à 1,13 M |

Le débit moyen d'une conversation reste sous la cible : les silences entre
phrases coûtent peu d'octets, la voix elle-même tient la cible à moins de 1 %
(l'essai exige ±15 % sur les trames voisées). Le coût d'encodage vaut, mesuré en
cycles du fil (`QueryThreadCycleTime`, jamais le temps de fil), environ
0,6 à 1,1 million de cycles par trame de 20 ms (la dispersion vient de la charge de la machine), sans lien net avec le débit entre 64 et
128 kb/s : le débit du salon ne pèse pas sur le processeur. La pire trame
(3,1 à 3,7 millions) est la première, qui amorce l'encodeur. Mesuré en profil de
développement, libopus compilée avec ou sans optimisation donne le même ordre.
À refaire avec une vraie voix si le débit perçu paraît s'écarter de la cible.

### Lot L95 : aperçu flou ThumbHash des images en attente

- Mesure du coût sur le fil d'interface de `Images::blur` (décodage ThumbHash
  de 32 × 32 au plus, puis envoi de la texture) : essai `#[ignore]`
  `images::tests::blur_cost_per_image`, 200 images en attente avec empreinte,
  en release (`cargo test --offline --release --lib -- --ignored blur_cost --nocapture`),
  trois passes. Cycles du fil (`QueryThreadCycleTime`), convertis à la fréquence
  nominale du registre (3 187 MHz) ; temps d'horloge en regard.
- Premier appel par image nouvelle (décodage et texture) : médiane 176 000
  cycles (0,055 ms), p95 227 000 à 232 000 (0,071 à 0,073 ms), max 272 000 à
  275 000 (0,086 ms), sur les trois passes. Horloge : médiane 55 µs, p95 72 µs.
  Un seul pic d'horloge isolé à 0,71 ms (passe 2, ordonnanceur ; 275 000 cycles
  seulement).
- Appels suivants (consultation de la table) : médiane 956 cycles (0,0003 ms),
  p95 956 à 1 275, max 1 275 à 1 594 (0,0005 ms).
- Plafond de la spécification (moins de 0,1 ms par image nouvelle, rien quand
  la texture existe) : tenu ; les commentaires de `MAX_BLURS` et de
  `Images::blur` restent exacts. Le défilement d'un salon complet avec pointeur
  simulé n'a pas été mesuré.

## Fichiers copiés dans l'Explorateur, collés dans la saisie (audit 2, lot L116)

Lecture de la liste de fichiers du presse-papiers (`CF_HDROP`, `platform::clipboard_files`) sur le fil
d'interface, une fois par geste de collage. Essai `clipboard_read_cost` (à lancer à la main, il met dix
fichiers temporaires au presse-papiers) : 20 lectures de dix fichiers, en cycles du fil appelant
(`QueryThreadCycleTime`), première lecture écartée.

- Médiane 848 000 cycles, max 2 390 000 cycles, en profil de développement : de l'ordre de 0,2 ms à
  0,6 ms à 4 GHz.
- Seuil de la spécification : 2 ms. Tenu, la lecture reste sur le fil d'interface ; elle n'a lieu que
  sur un geste de collage (jamais par image).
- Coût par image de la saisie au repos : le bouton des autocollants ne construit plus de liste à chaque
  image (constat de lecture du code : `sticker_button` n'appelle plus `picker_stickers`) ; les
  allocations par image, avant et après, ne sont pas mesurées (`FERROCORD_BANC_PROFIL` non lancé). Les
  autocollants verrouillés ne se calculent que sur l'onglet Autocollants. Les émoticônes ne coûtent
  rien par image (calcul à l'envoi seulement).

## Windows pendant un appel : icône, pastille, raccourcis sur une touche seule (lot L118)

- Icône de la zone de notification : l'état vocal (muet, sourdine, appel) est
  recalculé à chaque image en appel sans allocation de chaîne (le nom du salon,
  un `Arc<str>`, n'est refait que s'il change ; sinon un compte de références) ; « je parle » est lissé (300 ms) et l'icône n'est
  mise à jour qu'une fois toutes les 150 ms au plus pour la seule parole ; les
  images déjà dessinées sont gardées (10 au plus). Le menu n'est refait que si
  ce qu'il montre change, jamais pour la parole.
- Pastille de la barre des tâches : posée seulement quand le compte affiché
  change (ou quand l'Explorateur refait le bouton). Coût de la pose : à mesurer
  avec Ferrocord lancé.
- Crochet clavier : un seul pour l'appui-pour-parler et les bascules globales,
  cinq cases lues par des atomiques, aucun verrou dans le rappel ; un front de
  bascule ne fait qu'un atomique et un réveil. La minuterie
  anti-blocage du fil du crochet n'est armée que pendant qu'une case est tenue
  (armée à l'enfoncement, coupée au relâchement ou quand `release_stale` ne
  laisse plus rien d'enfoncé) : hors appui, le fil dort, sans réveil périodique.

Mesures du lot, sans fenêtre, build de test non optimisé (`cargo test --lib
-- --ignored --nocapture --test-threads=1 <essai>`, à refaire en `--release` si
besoin) :

| Mesure | Résultat |
|---|---|
| Cycles du fil par frappe (`QueryThreadCycleTime`), 5 cases remplies, 10 000 frappes simulées (`ptt_keys::tests::measure_cycles_per_keystroke`) | avant (filtre seul sur les cinq cases) 141 cycles ; après (filtre pour le vocal, `toggle_front` pour les deux bascules) 153 cycles ; objectif : moins de 1 µs à 4 GHz, soit 4 000 cycles |
| Appels à `tray` sur 60 s d'appel simulé, parole par rafales (0,2 à 1,2 s, silences de 0,1 à 1 s), une image toutes les 16 ms de temps simulé (`ui::desk::tests::measure_tray_updates`) | 82 appels en 60 s, au plus 3 par seconde ; borne : 7 par seconde |

La lecture du premier plan (`GetForegroundWindow`) n'a lieu qu'à l'enfoncement
d'une touche choisie, jamais pour une autre frappe. Seule la pose de
`SetOverlayIcon` reste à mesurer avec Ferrocord lancé.

### Lot L124 : réponses REST compressées (gzip, deflate)

- Mesure hors ligne, sans fenêtre : essai `#[ignore]` `rest_decompression_cost`
  (`tests/e2e/rest.rs`), page de 100 messages construite sur la fixture
  d'historique, dépendances de compression et d'analyse optimisées
  (`CARGO_PROFILE_DEV_PACKAGE_MINIZ_OXIDE_OPT_LEVEL=3` et les variables de même
  forme pour `ZLIB_RS` et `SERDE_JSON`), 1 000 pages, cycles du fil
  (`voice::sante::cycles`, jamais le temps de fil).
- Taille d'une page : 52 001 octets bruts, 815 octets en gzip, 803 octets en
  zlib (niveau par défaut de flate2). Les cent messages de l'essai sont des
  copies de la même fixture : le taux de compression est donc bien meilleur que
  celui d'un vrai historique, il ne vaut que comme plafond.
- Décompression d'une page, moyenne sur 1 000 pages : environ 0,68 million de
  cycles en gzip, 0,98 million en zlib (l'écart entre les deux est dans le bruit
  d'une machine chargée). Analyse JSON de la même page : environ 6,7 millions de
  cycles.
- Conclusion : décompresser une page coûte de l'ordre d'un dixième de son analyse
  JSON, et se fait déjà sur le fil du client réseau, pas sur celui de l'interface.

### Lot L121 : instantané de démarrage complet

- Le format de l'instantané passe en version 3 (la version 2 se lit encore) :
  relations, présences en ligne, réglages de notification, rôles colorés et
  rôles des auteurs, réponse, embeds et réactions de chaque message gardé. Le
  fichier reste sous 4 Mio (retrait ordonné, essai
  `oversized_extras_never_break_the_byte_limit`).
- Mesures en cycles, version optimisée, à relever : `Capture::snapshot` sur le
  fil d'interface (compte chargé, avec et sans changement), taille et cycles
  d'`encode` des versions 2 et 3, cycles de `decode` et `prepare`, délai
  `shown_after` (écart à garder sous 20 ms).

### Lot L125 : envoi des fichiers en deux temps

- Mesure hors ligne, sans fenêtre : essai `#[ignore]` `upload_cost`
  (`tests/e2e/upload.rs`, `cargo test --offline --test e2e -- --ignored
  --nocapture --test-threads=1 upload_cost`), build de test non optimisé. Un
  fichier de 200 Mio du disque est envoyé vers le faux serveur local (qui lit
  puis jette les corps de plus de 16 Mio, pour ne pas tenir le fichier en
  mémoire), en deux temps (réservation, `PUT`, message) puis en un bloc
  (réservation en 404, repli), deux tours chacun ; le premier tour sert
  d'échauffement. Mémoire de travail du processus échantillonnée toutes les
  20 ms ; cycles du processus (`QueryProcessCycleTime`, jamais le temps de
  fil) divisés par 200 Mio.
- Mémoire : au second tour, le pic de la mémoire de travail dépasse celle du
  départ d'environ 0,4 à 0,9 Mio, dans les deux modes. Elle ne croît pas avec
  la taille du fichier (au plus `AHEAD × CHUNK` = 256 Kio de tampon d'envoi, le
  reste est le bruit des tampons de la connexion et du tas : l'écart avec cette borne
  est identique dans les deux modes et ne dépend pas de la taille).
- Cycles par Mio envoyé (second tour, deux lancements) : de 3,7 à 4,0 millions
  en deux temps, de 3,6 à 3,8 millions en un bloc, soit de l'ordre de 3 à 5 %
  de plus, dans le bruit d'une machine chargée. Le compte inclut le faux
  serveur, qui est dans le même processus, et le code non optimisé des
  dépendances : seule la comparaison entre les deux modes a un sens.

## Journal des réglages de non-lus du compte (audit 2, lot L59)

Le non-lu « peu important » du nouveau système de notifications (pastille
grise, nom non éclairé) manque à Ferrocord ; rien ne disait que le compte
de l'utilisateur s'en sert. Une ligne est écrite dans
`%LOCALAPPDATA%\ferrocord\partage.log`, une par READY et une par
NOTIFICATION_SETTINGS_UPDATE (jamais par image, rien sur
USER_GUILD_SETTINGS_UPDATE), en nombres et en oui, non ou inconnu seulement :
aucun identifiant, aucun nom.

Format : `non-lus : nouveau système {oui|non|inconnu}, mentions pour tout
message {oui|non|inconnu} ; serveurs N dont M muets ; drapeau tous, drapeau
mentions, sans drapeau niveau tous, mentions ou rien ; salons : drapeau tous,
drapeau mentions ; serveurs avec une source « tous »`. Les compteurs sont des
minorants : un serveur indisponible au READY n'y figure qu'à son arrivée.

Lecture, après la première session sur une version qui contient ce lot :

- nouveau système « oui » : corriger (rendu du non-lu peu important), en
  gravité moyenne si « drapeau mentions » et « mentions ou rien » totalisent
  au moins 1 ;
- « non » : clore, sans le bit le client peint tout non-lu non muet en blanc,
  comme Ferrocord ; si « serveurs avec une source tous » est sous le nombre
  d'entrées du rail allumées au même instant dans un relevé du client, le
  doute est levé ;
- « inconnu » : ne pas clore, le champ manquait ou était illisible ; vérifier
  la forme du READY avec l'enregistreur de formes, puis trancher par un relevé
  du client officiel ;
- « mentions pour tout message oui » : ouvrir un constat à part.

## Partage d'écran : réduction et conversion par la carte graphique

Avant, chaque image du partage était copiée par la carte dans une texture de
lecture, relue en entier par le processeur (BGRA, 33 Mo en 4K), réduite à la
taille de l'encodeur (`scale_bgra`, 5,8 ms en 4K vers 1440p) puis convertie en
NV12 par l'encodeur (`bgra_to_nv12`, 4,9 ms en 4K). Maintenant (`capture/gpu.rs`),
le bloc vidéo de Direct3D 11 (`ID3D11VideoProcessor`) réduit et convertit
l'image dans une texture NV12 à la taille de l'encodeur, et seule cette texture
est relue (5,5 Mo en 1440p). L'image sort en NV12 : l'encodeur de la carte,
l'encodeur logiciel et l'aperçu local la prennent tels quels, sans conversion.

- Même conversion qu'avant : BT.601, plage réduite (16 à 235), RGB complet en
  entrée. Sur une mire de barres de couleur et de dégradés à la même taille,
  la carte de développement s'écarte du processeur d'un niveau au plus en
  luminance et de zéro en chroma (essai `la_conversion_de_la_carte_suit_celle_du_processeur`) ;
  la réduction, elle, suit le filtre du pilote et non la moyenne du processeur.
- Le pointeur de la souris est mélangé dans le NV12 (`Pointer::draw_nv12`) : le
  rectangle touché, aligné sur les blocs de chroma, est repassé en BGRA,
  mélangé comme avant, reconverti, et seuls les échantillons modifiés sont réécrits.
- Réglage de secours : « Partage vidéo par la carte graphique » dans les
  réglages avancés (`partage_carte_graphique` dans `[video]`, actif par défaut),
  pris à l'ouverture de chaque partage. Les vignettes du sélecteur restent sur
  le processeur.
- Repli : si le périphérique de la capture n'a pas de bloc vidéo, ou si le pilote
  refuse le BGRA en entrée ou le NV12 en sortie, la capture garde son chemin par
  le processeur (message dans `partage.log`). Une erreur en cours de route refait
  le convertisseur ; trois échecs de suite l'abandonnent pour ce partage, et
  l'image en échec passe par le processeur.
- Reste sur le processeur : la relecture du NV12 réduit et son envoi à
  l'encodeur en échantillon mémoire. Brancher l'encodeur directement sur les
  textures (gestionnaire de périphériques DXGI partagé) demande le même
  adaptateur que la capture ; ce n'est pas fait.
