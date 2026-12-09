# Sons de Ferrocord (lot L115)

Les sons d'interface (messages, micro, casque, arrivées, sonneries, direct,
caméra, appuyer-pour-parler…) viennent de trois sources. Pour chaque
événement, la première qui existe l'emporte :

1. **ton fichier personnel**, déposé dans `%APPDATA%\ferrocord\sons\`
   (`Paramètres > Notifications > Sons > Ouvrir le dossier des sons` : la
   notice du dossier donne les noms, en français et en anglais) ;
2. **le son de Discord**, téléchargé sur ton PC, si le réglage « Sons de
   Discord » est actif (il l'est par défaut) ;
3. **le son de Ferrocord**, fabriqué par `src/audio/sons/synth.rs` (même
   gamme, même timbre, même niveau perçu pour tous).

## Les sons de Discord ne sont jamais fournis avec Ferrocord

Ils appartiennent à Discord. Aucun n'est dans l'exécutable, l'installateur, les
essais ni le dépôt (pas même en base64). Ferrocord fait comme le client
officiel : il les télécharge depuis l'hôte public des ressources de Discord,
sur ton PC, à l'usage.

- **Quand** : une fois connecté, en tâche de fond, au plus une passe par
  lancement, et seulement si le réglage est actif. Seuls les fichiers absents
  ou dont l'empreinte est fausse sont demandés ; un fichier déjà juste ne
  provoque aucune requête.
- **Où** : `%LOCALAPPDATA%\ferrocord\sons-discord\`, à côté du cache d'images.
- **Quoi** : seize fichiers, `https://discord.com/assets/<empreinte>.mp3`
  (table dans `src/audio/sons/discord.rs`, noms, adresses et empreintes repris
  de la notice de Serein, `assets/sounds/README.md`) : message, salon ouvert,
  appel entrant, appel sortant, micro coupé et rétabli, casque coupé et
  rétabli, caméra allumée, direct commencé et arrêté, arrivée et départ du
  salon vocal, spectateur de ton direct, appuyer-pour-parler (début et fin).
  Les autres événements (mention, connexion à un salon, demande d'ami,
  événement, réaction, rappel) gardent le son de Ferrocord.
- **Garde-fous** : hôte exactement `discord.com`, chemin `/assets/…mp3`, https
  seulement, sans redirection, sans jeton ni témoin ; réponse bornée à 256 Kio ;
  SHA-256 vérifié avant d'écrire, et revérifié à chaque lecture (un fichier
  remplacé ou abîmé n'est jamais joué) ; un fichier présent mais faux est
  supprimé avant d'être redemandé ; écriture par un fichier voisin puis
  renommage. La passe est **séquentielle** (une requête à la fois), arrêtée au
  premier « trop de requêtes » (429) ou à la première erreur de réseau, sans
  nouvelle tentative avant le lancement suivant ; elle ne partage aucun budget
  avec le limiteur des images (seize petits fichiers, une fois). Les règles
  d'adresse des sons (`CdnHosts::check_sound`) sont à part de celles des
  images, qui n'acceptent toujours pas `discord.com`. Une ligne de journal dit
  combien de fichiers ont été écrits, déjà là ou refusés, sans adresse.
- **Échec** (hors ligne, 404, empreinte changée, réponse trop grosse) : le son
  de Ferrocord reste, rien ne casse.
- **Couper le réglage** n'efface rien : les fichiers restent sur le disque et
  servent de nouveau si tu le réactives. Pour les retirer, supprime le dossier.

## Événements ajoutés

| Événement | Quand |
|---|---|
| Message dans le salon ouvert (`current-channel`) | fenêtre au premier plan, salon ouvert, bas du salon à l'écran : ce son (discret) remplace le silence d'avant ; les règles de notification restent (pas de moi, de personne bloquée, de « Ne pas déranger », de salon muet ou de niveau « rien ») |
| Caméra allumée (`camera-on`) | j'allume ma caméra dans un appel ou un salon vocal |
| Spectateur de ton direct (`viewer-join`) | quelqu'un se met à regarder mon partage d'écran |
| Appuyer pour parler : début et fin (`ptt-start`, `ptt-stop`) | à l'enfoncement et au relâchement ; aucun son quand l'appel se termine ou que le mode change pendant l'appui, ni répétition tant que la touche est tenue |
| Direct commencé, arrêté (`screen-share-on`, `screen-share-off`) | déjà branchés : mon propre partage les déclenche aussi, comme celui des autres |

Chaque événement a sa case dans la section « Sons » et ses noms de fichier
personnel (`salon-ouvert` / `current-channel`, `camera-allumee` / `camera-on`,
`spectateur` / `viewer-join`, `parler-debut` / `ptt-start`, `parler-fin` /
`ptt-stop`).

## Sonneries

Un son de Discord se répète comme chez Serein : l'appel entrant toutes les
6 s, l'appel sortant toutes les 3 s. Le fil du bureau publie l'origine du son
qu'il vient de jouer ; l'interface lit cette information (aucun accès au
disque à l'image). Le son de Ferrocord garde son rythme
(4 s et 3 s : la durée de chaque son bouclé). Un fichier personnel suit lui
aussi ce rythme de 4 s et 3 s : vise ces durées (la notice du dossier les rappelle).

## Appuyer pour parler hors de la fenêtre

Le son d'appui est décidé à chaque passe de logique de l'appli, qui tourne
aussi fenêtre sans focus (en jeu), réduite ou cachée dans la zone de
notification, quand le dessin, lui, ne tourne plus. L'état vient du crochet
clavier global et des boutons de souris lus par la capture ; le crochet et la
capture ne font que lever un drapeau atomique et réveiller (`unpark`) un petit
fil, `ferrocord-reveil-appui`, qui seul demande l'image à l'interface (cette
demande prend un verrou et peut attendre : jamais dans le crochet, qui
retarderait la frappe dans tout le système). Fenêtre réduite ou cachée, le son
peut arriver avec un retard allant jusqu'à 100 ms. Visible, le dessin et la
logique partagent le même état : un seul son par appui.

## Essais

- `audio::sons::tests` : table (seize entrées, hôte et chemin acceptés,
  imitations refusées, empreintes de 64 caractères hexadécimaux), priorité
  personnel / Discord / synthétisé et réglage coupé, cadence des sonneries ;
- `state::notify::tests` : réglage actif par défaut, choix entre salon ouvert
  et message, `PttCues` ;
- `tests/e2e/sons_discord.rs` : téléchargement contre le faux serveur HTTP, sur
  de faux octets dont l'essai calcule l'empreinte (juste : écrit ; fausse :
  rien ; trop gros : refusé ; déjà présent : aucune requête ; hors ligne : sans
  plantage).

## Courbe du volume par personne et des directs (lot L124)

Le curseur de volume d'une personne ou du son d'un direct (0 à 200 %) suit une
courbe en décibels (`state::voice::volume_gain`) : de 0 à 100 %, de -50 dB à
0 dB ; de 100 à 200 %, jusqu'à +6 dB ; 0 coupe et 100 % laisse le son intact.
Les pourcentages enregistrés ne changent pas, mais une voix réglée sous 100 %
s'entend plus bas qu'avant (50 % vaut -25 dB, et non plus -6 dB) ; pour retrouver
l'ancien niveau, remonter le curseur vers 85 à 90 %. Essais :
`state::voice::tests::volume_curve_follows_decibels`,
`ui::voice::ptt_tests` (préférences rejouées et son d'un direct).
