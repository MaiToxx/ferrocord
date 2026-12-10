# Design de Ferrocord

Direction visuelle de l'interface de bureau (lot E, novembre 2026). Tout ce qui
suit est porté par les jetons de `src/theme/` : ce document dit quelles valeurs
ils prennent et pourquoi, et quelles règles suivent les composants. Aucun écran
n'écrit une couleur, un rayon ou un espacement en dur.

## 1. Parti pris : chez soi dans Discord

Ferrocord est un client tiers pour Discord : qui l'ouvre doit s'y retrouver
sans chercher. L'interface reprend donc la disposition et les conventions du
client officiel (où sont les choses, comment se lit un état), avec des moyens
qui restent les nôtres :

1. **Mêmes repères.** Rail des serveurs à gauche, colonne des salons, panneau
   utilisateur en bas, discussion, membres à droite ; paramètres en plein
   écran, catégories à gauche et « ÉCHAP » à droite (préréglages calqués :
   fenêtre centrée sur un voile, comme le client).
2. **Mêmes signaux.** Gris neutres-froids du plus sombre (rail) au plus clair
   (discussion), accent bleu-violet, vert pour ce qui est actif, rouge pour le
   danger et les mentions, pilule blanche au bord du rail.
3. **Rien de copié.** Ni logo, ni image, ni icône du client officiel, ni sa
   police : les pictogrammes sont dessinés par le code (`theme/icons.rs`), le
   texte est en Figtree (police libre, licence OFL) ou en Segoe UI du système.

## 2. Couleurs

Les noms sont ceux des jetons de `[couleurs]` dans `theme.toml`. Le thème
sombre par défaut garde la clé `rouille` dans les fichiers (compatibilité) ; il
s'affiche « Sombre ».

### Surfaces

Quatre niveaux, du plus sombre au plus clair. Deux niveaux voisins se
distinguent sans trait ; un filet (`separator`) ne sépare que les grandes zones.

| Jeton | Sombre | Clair | Rôle |
|---|---|---|---|
| `bg0` | `#1a1b1e` | `#e3e5e8` | rail, champs de saisie, écran de connexion |
| `bg1` | `#232428` | `#f2f3f5` | colonne des salons, membres, cartes (embeds, fichiers), colonne des paramètres |
| `bg2` | `#2b2d31` | `#ffffff` | discussion, pages de paramètres, fenêtres |
| `bg3` | `#34363c` | `#ebedef` | zone de saisie, barre d'actions, notifications |
| `row_hover` | `#31333a` | `#e1e3e6` | ligne survolée |
| `selected` | `#393b41` | `#d7d9dc` | ligne ouverte |
| `pill` | `#2b2d31` | `#ffffff` | pastille du rail sans icône |
| `border` | `#3d3f46` | `#d0d2d6` | contour des cartes et des champs, filets des paramètres |
| `separator` | `#35373d` | `#e1e2e4` | filet entre deux zones |
| `hover` | noir à 9 % | noir à 3 % | message survolé |
| `scrim` | noir à 70 % | noir à 45 % | voile sous une fenêtre modale |
| `shadow` | noir à 43 % | noir à 18 % | ombre portée |

Le panneau utilisateur (et le panneau vocal) est à mi-chemin de `bg0` et de
`bg1` (`Tokens::panel_bg`) : il se détache de la colonne sans filet. Les
préréglages au calque (§ 9) posent le jeton `panel_bg`.

### Texte

| Jeton | Sombre | Clair | Rôle |
|---|---|---|---|
| `text_strong` | `#f7f8f9` | `#060607` | titres, noms, ligne ouverte ou non lue |
| `text` | `#dbdee1` | `#313338` | texte des messages |
| `muted` | `#a9aeb7` | `#4e5058` | texte secondaire, lignes au repos, descriptions |
| `faint` | `#a2a7b0` | `#5c5e66` | heures, légendes, icônes au repos |

### Accent et états

| Jeton | Sombre | Clair | Rôle |
|---|---|---|---|
| `accent` | `#5966f2` | `#5865f2` | action principale, serveur ouvert ou survolé, sélection |
| `on_accent` | `#ffffff` | `#ffffff` | texte posé sur l'accent et sur l'aplat rouge |
| `link` | `#00a8fc` | `#0068e0` | liens |
| `danger` | `#fb8389` | `#ad2222` | erreurs, suppression, « Déconnexion » (texte) |
| `focus` | `#00a8fc` | `#0b5cd5` | contour de l'élément qui a le clavier |
| `online` / `idle` / `dnd` / `offline` | `#23a55a` `#f0b232` `#f23f43` `#80848e` | `#248046` `#a87708` `#c62828` `#747780` | présence ; `online` : interrupteur activé, « + » du rail |

`danger` est réglé pour être lu comme texte. Un aplat rouge qui porte du texte
(bouton destructeur, pastille de mentions, « EN DIRECT ») prend
`Tokens::danger_fill` : le même rouge, foncé jusqu'à ce que le texte
`on_accent` y atteigne 4,5:1.

Les noms d'auteurs sans couleur de rôle prennent l'une des huit teintes de
`authors`, toutes à 4,5:1 au moins sur `bg2`.

### Contraste

WCAG 2.1 AA, vérifié par les tests `presets_meet_wcag_aa` et
`presets_meet_contrast` pour chaque préréglage : 4,5:1 pour tout texte de
taille courante (y compris `muted`, `faint`, `danger`, liens et auteurs) sur
chaque fond où il se pose ; 3:1 pour les éléments graphiques (pastilles de
présence, contour du clavier, accent sur le fond). C'est ce qui écarte un peu
les valeurs de celles du client officiel : fonds un cran plus sombres, gris de
texte un cran plus clairs.

Les autres préréglages suivent : Clair (blanc, gris clairs, même accent),
Minuit (noir pur, même accent), Contraste (noir, blanc, ambre), Compact et
Aéré (variantes de densité du thème sombre).

## 3. Typographie

Police : **Figtree** embarquée (`assets/fonts/Figtree-wght.ttf`, police
variable, 62 712 octets, licence OFL 1.1 dans `assets/fonts/OFL.txt` et dans
les licences de l'application), un seul fichier pour les graisses 400, 500, 600
et 700 (axe `wght` instancié par egui) ; pas d'italique dans ce fichier,
l'italique est penché par egui. Segoe UI du système (Roboto sur Android) reste
derrière elle pour les caractères qu'elle n'a pas, et la remplace en entier avec
le jeton `typographie.family = "systeme"` (Paramètres › Apparence › Police ;
`"figtree"` par défaut). Sans demi-grasse, le gras la remplace ; sans gras, la
couleur `text_strong`. Code : Consolas, redescendue d'une fraction de sa taille
(`ui/fonts.rs`) pour rester sur la ligne de base du texte.

**gg sans de l'utilisateur.** Ferrocord ne livre pas gg sans (police non libre) :
elle n'est ni embarquée, ni téléchargée, ni copiée. Si l'utilisateur l'a lui-même
installée dans Windows (valeurs du registre des polices, sinon dossier des polices
de l'utilisateur), Ferrocord la lit en place au lancement, sur le fil « polices »,
et la met devant Figtree quand le thème demande Figtree (graisses 400, 500, 600 et
700, italiques si le fichier en a ; Figtree reste derrière pour les caractères
absents). Le choix « Segoe UI » et la police choisie par l'utilisateur ne changent
pas. La ligne de base et l'interligne se calculent sur les tables du fichier, sans
aucune métrique codée en dur : décalage vertical des faces, du code en ligne
(Consolas) et interligne « normal » du texte courant quand le thème n'en impose
pas. Installée pendant que Ferrocord tourne, elle n'est prise en compte qu'au
lancement suivant.

**Rendu du texte.** Le texte clair sur fond sombre garde la fonction de transfert
d'egui (`2c - c²`) ; le texte sombre des thèmes clairs reçoit un gamma
(`alpha = couverture^gamma`, `Tokens::text_transfer`) qui l'épaissit un peu. Les
polices du système, qui ont des instructions (Segoe UI, Consolas, polices de
repli), sont hintées en cible lisse, verticale seulement, sans rendu symétrique,
avances de la police gardées : la mise en page ne dépend pas du hinting.
Figtree, sans instructions, garde l'auto-hinter d'egui. Réglages et méthode de
mesure : `docs/mesures.md`. Dans un champ de texte, Ctrl+Alt (AltGr de beaucoup
de claviers) tape son caractère (`@`, `€`, `[`) au lieu de déclencher un raccourci
(`vendor/egui-winit/LISEZMOI.md`).

**Polices de nom.** Un nom au style de nom de Discord
(`display_name_styles.font_id`) est dessiné dans la police que Discord
utilise, quand elle est libre : quatorze polices sous SIL Open Font License 1.1
sont embarquées (`assets/fonts/noms/<famille>/`, fichier de licence à côté de
chaque police, texte complet dans Paramètres › À propos). Table unique
`fonts::NAMES` (`ui/fonts.rs`), lue par le rendu (`fonts::styled`) et par le
sélecteur « Style du pseudonyme », qui écrit chaque choix dans sa police.

| `font_id` | Style dans Discord | Police | Fichier | Auteur (fichier de licence) | Licence |
|---|---|---|---|---|---|
| 1 (retiré) | Bangers | Bangers | `Bangers-Regular.ttf` | The Bangers Project Authors | SIL Open Font License 1.1 |
| 2 (retiré) | BioRhyme | BioRhyme | `BioRhyme[wdth,wght].ttf`, graisse 700 | The BioRhyme Project Authors | SIL Open Font License 1.1 |
| 3 | Sakura | Cherry Bomb One | `CherryBombOne-Regular.ttf` | The Cherry Bomb Project Authors | SIL Open Font License 1.1 |
| 4 | Jellybean | Chicle | `Chicle-Regular.ttf` | Angel Koziupa et Alejandro Paul | SIL Open Font License 1.1 |
| 5 (retiré) | Compagnon | Compagnon | `Compagnon-Bold.otf` | non nommé dans le fichier de licence ; d'après le fichier de police : Chloé Lozano, Velvetyne Type Foundry | SIL Open Font License 1.1 |
| 6 | Modern | MuseoModerno | `MuseoModerno[wght].ttf`, graisse 700 | The MuseoModerno Project Authors | SIL Open Font License 1.1 |
| 7 | Medieval | Néo-Castel | aucun (publiée sur Gumroad seulement, sans licence libre) : Palatino Linotype de Windows, ou le fichier de l'utilisateur | — | — |
| 8 | 8Bit | Pixelify Sans | `PixelifySans[wght].ttf`, graisse 700 | The Pixelify Sans Project Authors | SIL Open Font License 1.1 |
| 9 (retiré) | Ribes | Ribes | `Ribes-Black.otf` | Collletttivo (Luigi Gorlero, d'après le fichier de police) | SIL Open Font License 1.1 |
| 10 | Vampyre | Sinistre | `Sinistre-Bold.otf` | Collletttivo (Jules Durand, d'après le fichier de police) | SIL Open Font License 1.1 |
| 11 | gg Sans | gg sans (propriétaire) | aucun : demi-grasse de l'interface | — | — |
| 12 | Tempo | Zilla Slab | `ZillaSlab-SemiBold.ttf` (demi-grasse, 600) | The Mozilla Foundation | SIL Open Font License 1.1 |
| 13 | Monkey Bars | Playpen Sans | `PlaypenSans[wght].ttf`, graisse 700 | The Playpen Sans Project Authors | SIL Open Font License 1.1 |
| 14 | Mainframe | Orbitron | `Orbitron[wght].ttf`, graisse 700 | The Orbitron Project Authors | SIL Open Font License 1.1 |
| 15 | Headbang | New Rocker | `NewRocker-Regular.ttf` | Pablo Impallari, Brenda Gallo et Rodrigo Fuenzalida | SIL Open Font License 1.1 |
| 16 | Journal | Kalam | `Kalam-Bold.ttf` | Indian Type Foundry | SIL Open Font License 1.1 |

Association identifiant → police : relue le 2026-11-15 sur la source
(« Display Name Font », docs.discord.food/resources/user) ; la table `NAMES`
y correspond pour les seize identifiants (1 à 12 dans l'ordre de l'énumération,
13 Playpen Sans, 14 Orbitron, 15 New Rocker, 16 Kalam).

Graisses des fichiers statiques : la source ne les donne pas. Zilla Slab est
en demi-grasse (600) ; Ribes (Light, Regular, Black) en « Black » et Sinistre
(Regular, Bold, Dark) en « Bold », par cohérence avec les autres polices de
nom (graisse 700), sans confirmation par une source.

Néo-Castel (7) n'est publiée que sur la page Gumroad de son auteur
(maxlilllo.gumroad.com/l/neo-castel), sans licence libre : elle n'est pas
embarquée. Qui l'a obtenue de son auteur peut poser le fichier dans
`%APPDATA%\ferrocord\polices\7.otf` (ou `7.ttf`) : lu au démarrage par le
fil des polices (`fonts::read_names`), il remplace Palatino Linotype pour ce
style. Mêmes contrôles que pour toute police lue sur le disque (8 Mo au plus,
en-tête TrueType ou OpenType).

Chargement à la demande : les fichiers sont dans l'exécutable (3 509 384
octets en tout, dont 1 567 080 pour Playpen Sans, gardée entière faute d'outil
de sous-ensemble), mais egui ne connaît une police de nom qu'à partir de la
première image qui dessine un nom la portant (ou de l'ouverture du
sélecteur). Rien au démarrage ; à la demande, egui refait ses polices au début
de l'image suivante, une fois par police, et une seule image est redemandée
(le nom est en demi-grasse pendant cette image). Les caractères absents d'une
police de nom (cyrillique, emojis, idéogrammes) retombent sur la chaîne de la
demi-grasse puis sur les polices de repli. Graisse des fichiers variables :
700, réglée sur l'axe `wght` par egui (vérifié : le texte s'élargit de 400 à
700). Planche : `--scene polices-nom` de l'aperçu ; sélecteur :
`--scene profil-edition-style`.

| Jeton | Taille | Usage |
|---|---|---|
| `logo` | 30 | écran de connexion |
| `h1` / `h2` / `h3` | 24 / 20 / 17 | titres dans les messages |
| titre de page | 20, demi-gras | pages de paramètres (`title` × 1,25) |
| `title` | 16, demi-gras | nom du salon, du serveur, section de paramètres |
| `body` | 15 | messages, lignes, champs |
| `button` | 14 | boutons |
| `small` | 12 | heures, descriptions, en-têtes de groupe |
| `icon` | 20 | icône d'en-tête |
| `rail` | 15 | initiales du rail |

Règles :
- trois graisses seulement : normale (texte), demi-grasse (noms, titres,
  ligne non lue), grasse (mise en forme `**…**` des messages) ;
- les en-têtes de groupe (catégories, groupes de membres, groupes de la
  colonne des paramètres) sont en `small`, capitales, demi-gras, `muted` (dans
  les préréglages calqués, les titres de la colonne des paramètres sont en 14,
  graisse moyenne, et le libellé d'une entrée en graisse moyenne ; entrées de 36,
  sous-entrées de 32 en graisse normale le long d'un trait de 2, recherche de 40,
  pied sans filet en 10 : valeurs relevées sur le client) ;
- jamais de texte sous 12 points (hors le pied de la colonne des paramètres) ; jamais de capitales hors de ces en-têtes
  (et de « ÉCHAP »).

## 4. Espacement

Grille de 4 points. Les espacements verticaux suivent la densité (aéré × 1,4,
compact × 0,6).

| Mesure | Valeur | Jeton |
|---|---|---|
| écart entre éléments | 8 × 4 | `item_x`, `item_y` |
| marge intérieure d'un bouton | 12 × 6 | `control_x`, `control_y` |
| ligne de salon, de catégorie de paramètres | 32 | `channel_row` |
| ligne de membre | 42 | `member_row` |
| marge de la colonne | 8 | `channels_pad` |
| avant une catégorie, autour d'un filet de section | 16 | `category_gap` |
| marge latérale d'un message | 16 | `message_x` |
| entre deux groupes de messages | 16 | `message_gap` |
| dans un groupe | 2 | `message_gap_grouped` |
| avatar de message, écart | 40, 14 | `avatar_size`, `avatar_gap` |
| petit avatar (membres, MP, panneau utilisateur) | 32 | `small_avatar` |
| marge d'une carte, d'un embed | 12 | `embed_pad` |
| marge d'une fenêtre | 28 | `card_pad` |

Largeurs : rail 72, salons 240, membres 240, embeds 520 au plus (préréglages calqués : 432 contour compris avec un grand média — image, vidéo, galerie —, sinon la largeur du contenu jusqu'à 521), page de
paramètres 660 au plus (696 dans les préréglages calqués), colonne des paramètres 218 (220 pour les paramètres
utilisateur dans les calqués, 264 ailleurs).

## 5. Formes, élévation

### Rayons

Multipliés par le réglage « arrondi » :

| Rayon | Valeur | Jetons | Pour |
|---|---|---|---|
| petit | 6 | `row`, `embed`, `code_radius` | lignes, embeds, fichiers, pastilles de réaction, code |
| moyen | 8 | `control`, `composer`, `toast` | boutons, champs, zone de saisie, notifications |
| fenêtre | 12 | `card` | fenêtres, cartes de profil, tuiles d'appel |
| rail | 24, puis 16 | `rail`, `rail_selected` | pastille ronde au repos, carré arrondi au survol et ouverte |
| pilule | moitié de la hauteur | — | interrupteur, pastille de mentions |

Les avatars sont ronds (ou carrés arrondis, réglage).

Images jointes : tant qu'une image charge, la case montre un aperçu flou fait de l'empreinte ThumbHash que Discord joint (pas pour un spoiler ni un contenu sensible : aplat uni) ; la bande d'un profil sans bannière prend la couleur dominante de l'avatar, pas sa moyenne.

### Élévation

| Niveau | Ce qui s'y trouve | Rendu |
|---|---|---|
| 0 | zones de l'application, paramètres en plein écran | aplats `bg0` à `bg2`, filets |
| 1 | cartes dans le flux (embeds, fichiers, sondages, zone de saisie) | fond `bg1` ou `bg3`, contour `border`, pas d'ombre (`Tokens::card_frame`) ; exceptions des calqués : fichier, sondage et invitation sur la surface des embeds (`content_card_frame`), carte de fichier avec l'ombre basse du client (`shadow_low`), carte audio sur `bg2` |
| 2 | ce qui flotte (menus, infobulles, barre d'actions, carte de profil, sélecteurs, modales) | contour `border`, ombre `shadow` (`window_frame`, `float_frame`) |

Ombres : menus et infobulles, décalage 0 × 6, flou 18 ; fenêtres, 0 × 12,
flou 36. Une modale pose en plus un voile noir (alpha 100 ; 184 en Onyx, valeur relevée sur le client, par `modal_veil`), posé aussi sur la barre de titre. Dans les préréglages
calqués, le menu a l'ombre 0 × 12, flou 24 (Sombre, Onyx) ou 36 (Clair), et
les ombres sont plus légères (jeton `shadow`, valeurs relevées sur le client).
Les fenêtres, infobulles et la carte de profil prennent le fond `window_bg`
quand il est posé (surface haute). Les notifications, bulles et encarts posés
sur une fenêtre pourront prendre le fond `highest_bg` (surface la plus haute : Sombre,
Onyx et Clair ; transparent ailleurs, chaque usage garde alors son fond), par
`Tokens::highest_fill`, que les lots d'interface raccordent à leurs usages.

Gabarit commun des préréglages calqués (`theme/commun.rs`, `theme/appel.rs`) :
gris du client en aides pures (`tint_*` pour les fonds à 8, 12 et 20 ou 24 %,
`edge_*` pour les filets à 4 jusqu'à 52 %), ombres basse et moyenne
(`shadow_low`, `shadow_medium`), voile des commandes posées sur un média (noir à
56 %), cadres de la fenêtre modale, de la notification et du sélecteur
d'expressions, états des boutons, barres de défilement, barre des non-lus et
curseur. Chaque aide rend la valeur du client dans les préréglages calqués et
`None`, `Shadow::NONE` ou le rendu d'avant ailleurs : Rouille, Minuit, Contraste
élevé, Compact et Aéré ne changent pas d'un pixel (le rail de 4 des curseurs d'egui est
remis à 8 à chaque application d'un de ces préréglages). Les états des boutons pleins (survol,
appui) ne sont ceux du client que si l'accent, le rouge ou le vert sont ceux du préréglage ;
réglés, ils se dérivent du repos réel (`on_accent` à 4,5:1), et le contour de « ma réponse »
d'un sondage suit l'accent réglé. De même, l'anneau de parole d'une tuile d'appel et la
pastille vocale du rail ne prennent le vert du client que si `online` est celui du préréglage ;
désaturé ou réglé, l'anneau s'en dérive (éclairci à 3:1 sur le fond des tuiles et sur le noir)
et la pastille aussi (foncée jusqu'à ce que l'icône blanche y tienne 3:1). Une valeur qui n'atteint pas
`MIN_TEXT` ou `MIN_MUTED` est ramenée à la couleur la plus proche qui l'atteint.

Colonnes et rail, dans les préréglages calqués (`ui/scroll_look.rs`, `ui/jump_bar.rs`) : les barres de
défilement du client (fine dans les salons, les conversations et les membres, large dans la discussion)
sont deux styles `Arc<egui::Style>` construits au changement de thème, posés sur le `ui` le temps d'une
zone (des clones d'`Arc`, jamais de `Style` à l'image) ; le contenu reprend le style normal. La piste est raccourcie en bas (36 dans la
discussion, 16 dans la colonne et la liste des MP, valeurs relevées sur le client). Une
barre « mentions non lues » ou « messages non lus » se pose en haut ou en bas du rail et de la colonne des
salons quand ce qu'elle annonce est hors de la vue : les lignes qui se dessinent déjà disent seulement où
elles sont (la plus proche de chaque bord, mention d'abord), un clic y amène la zone, centrée. Une catégorie
muette est atténuée (nom lu « muet »), une ligne muette survolée reste à 50 % du texte fort, relevée jusqu'à
3:1 au besoin. Le MP de l'appel où je suis passe en tête du rail, même sans non-lu, avec sa pastille d'appel
(verte quand j'y suis) ; le serveur où je suis en vocal porte la même pastille verte, même sans ami. Les
membres en chargement et la liste vide des conversations montrent des lignes fantômes (disque, barre
de 12 de haut à 40 % de la largeur) ; celles des membres battent en mouvement complet seulement. Rouille,
Minuit, Contraste élevé, Compact et Aéré gardent leur rendu.

## 6. États

| État | Ligne (salon, membre, catégorie) | Bouton | Champ |
|---|---|---|---|
| repos | pas de fond, texte `muted`, icône `faint` | fond `button_bg` | fond `bg0`, contour léger |
| survol | fond `row_hover`, texte `text` | fond `control_bg` | — |
| enfoncé | — | fond `selected` | — |
| ouvert, sélectionné | fond `selected`, texte `text_strong` demi-gras | — | — |
| clavier | contour `focus` de 2 points | idem | contour `accent` ; calqués : anneau `accent` de 2 (`field_active_stroke`), sans que le champ change de taille |
| inactif | — | contenu à 45 % | idem |
| non lu | texte `text_strong` demi-gras, pilule à gauche | — | — |
| mention | pastille rouge à droite | — | — |

Le bouton principal d'une fenêtre est plein (`accent`, texte `on_accent`). Une
action destructrice est rouge (texte `danger`, ou aplat `danger_fill`). Les
autres boutons sont neutres.

Animations : voir le § 10 ; aucune ne tourne au repos, et le réglage « réduire les
animations » les coupe (`ui/motion.rs`).

### Clavier et lecteurs d'écran

Tout se fait sans souris, et ce que l'écran ne fait que dessiner se dit
(`ui/a11y.rs`, `ui/zones.rs`) :

- **Zones.** F6 passe d'une zone de l'écran principal à la suivante (serveurs,
  salons et conversations, contenu principal, membres), Maj+F6 revient. La zone désignée
  prend le clavier sous son nom, son contour se dessine, et Tab entre dedans.
  Elle ne s'ajoute pas à l'ordre de Tab.
- **Menus.** La touche Menu, comme Maj+F10, ouvre le menu de l'élément qui a
  le clavier : elle lui envoie un clic droit, tous les menus s'ouvrent donc par
  le même chemin. La première ligne du menu prend le clavier ; Échap le ferme
  et rend le clavier à l'élément.
- **États.** Une ligne de serveur ou de salon donne son nom puis son état :
  « non lu », le chiffre de sa pastille de mentions, « muet ». La ligne ouverte
  est dite comme un bouton enfoncé (`a11y::row_info`).
- **Zones cliquables.** Une zone posée à la main (`ui.interact`) reçoit un
  rôle et un nom (`a11y::button`) : en-tête du serveur, « Événements »,
  réactions, réponses d'un sondage, « nouveaux messages ». L'essai `unnamed`
  refuse tout élément qui prend le clavier sans nom, quel que soit son rôle.
  Le voile derrière une fenêtre (sélecteur rapide, palette) se clique mais ne
  prend pas le clavier.
- **Sélecteur rapide.** Dans les préréglages calqués, il suit le client : cadre
  centré dans la fenêtre (marges 20, 20, 20, 16 ; contenu de 638,67 ; ombre de
  menu), champ de 70 de haut au texte de 20 sans anneau d'accent, liste de 236
  même courte, lignes jointives de 34 (rayon 3, case d'icône de 20 à 10 du bord,
  nom à 35 en graisse moyenne, contexte à droite). L'encre est `muted` ; une
  conversation non lue passe le nom en `text_strong`. Le contexte est estompé au
  repos (79 %) sans jamais passer sous 4,5:1. Dans Onyx, le voile est noir à 72 %
  (celui de la palette aussi) et la ligne choisie est le gris du client à 24 %.
  Les autres préréglages gardent leur rendu d'avant (`theme/selecteur.rs`).
- **Pages plein écran.** Paramètres, Paramètres du serveur et « Modifier le
  salon » couvrent l'interface : ce qui est dessous reste dessiné, mais ne
  prend plus le clavier et n'est plus lu (`App::under_ui`).

## 7. Composants

### Rail des serveurs
Fond `bg0`. Pastilles de 48, rondes au repos, carrés arrondis (rayon 16) au
survol et pour le serveur ouvert ; sans icône, la pastille est sur `pill` et
passe à l'accent au survol et quand elle est ouverte. Les messages privés sont
en haut (icône de bulle), suivis d'un filet court. Une pilule `text_strong`,
collée au bord gauche, dit l'état : courte pour un serveur non lu, mi-haute au
survol, haute pour le serveur ouvert. Les mentions sont comptées dans une
pastille rouge en bas à droite. « Ajouter un serveur » est un « + » vert
(`online`), plein au survol.

Dans Sombre, Cendre, Onyx et Clair (valeurs relevées sur le client) : pastilles
de 40 ; pilule de 4 collée au bord de la fenêtre, coins droits arrondis,
haute de 8 (non lu), 20 (survol) ou 40 (ouvert) ; filet sous les messages
privés de 32 × 1 en `panel_border`. « Ajouter un serveur » et « Découvrir »
ne sont plus verts : fond du survol (`hover`) et icône `text` de 20 au repos,
fond `accent` et icône `on_accent` au survol ou une fois ouverts, en 150 ms.
Toutes les entrées du rail en pastilles (accueil, messages privés non lus, serveurs,
serveurs d'un dossier déplié) sont espacées de 8 ; le filet garde 8 de chaque côté.
Un serveur dans un dossier déplié garde ses 40 ; la capsule du dossier déplié
fait 48 de large (rayon 16, bord de 1 à 4 %), le dossier replié une case de
48 (rayon 16, marge de 4, mini-icônes écartées de 2, couleur du dossier à
40 %) ; le dépliage dure 150 ms. Une pastille enfoncée descend d'un point.
Pastille de mentions : 16 de large (moins de 10), 22 (moins de 100), 30 au-delà. Elle
donne le nombre de mentions non lues du serveur (somme de celles de ses salons, vocaux
compris, hors salons masqués ; celle d'un dossier, la somme de ses serveurs), écrit tel
quel jusqu'à 999 puis « 1k+ » à « 9k+ » dans les préréglages calqués (« 99+ » ailleurs).

Messages privés non lus : l'avatar de chaque conversation (MP à deux ou groupe) dont
le compte de messages non lus est supérieur à 0 prend place entre le bouton
d'accueil et le filet, du plus récent au plus ancien, 20 au plus (une demande de
message n'y est jamais ; un MP muet n'y est que sur une @mention directe). Avatar
rond de côté égal à celui d'une pastille de serveur, pilule de gauche comme un serveur
non lu (8, 20 au survol, 40 pour la conversation ouverte), pastille rouge du nombre
de messages au coin bas droit, infobulle du nom ; un clic ouvre la conversation, le
clic droit ouvre le menu de sa ligne dans la colonne des salons. Le bouton d'accueil
ne porte plus de point rouge ; il garde la petite marque « non lu » seulement pour un
non-lu absent du rail (sans compte, ou au-delà de 20). L'entrée grandit de 0 à sa
hauteur en 0,2 s (opacité et échelle de 0,5 à 1) et rétrécit de même en partant ; sans
animation au premier affichage, fenêtre sans le focus ou animations réduites.
Un MP muet garde son non-lu, sans compte : il n'est pas dans le rail ni dans la marque de
l'accueil ; sa ligne de la colonne des salons (préréglages calqués) a l'avatar à 30 %
(pleine opacité au survol), le nom en texte discret et sa pilule de non-lu à 30 %.
### Colonne des salons
Fond `bg1`. En-tête : nom du serveur demi-gras et chevron ; il ouvre le menu
du serveur (paramètres, inviter, marquer comme lu, quitter). Catégories en
en-tête de groupe, précédées d'un petit chevron. Lignes de 32, rayon 6, en
retrait de 8 ; icône puis nom. Ligne ouverte : fond `selected`. Non lu : nom
en `text_strong` demi-gras et pilule au bord gauche. Mention : pastille rouge.

Dans les préréglages calqués : pas de 34 entre deux lignes, icône de 20, nom en
graisse moyenne (500) quand la ligne est ouverte ou non lue (icône `muted`
si non lue), `text_strong` au survol, `faint` à 50 % pour un salon muet au repos. Nom
d'une catégorie à 16 du bord de la colonne en `channel_idle`, `text_strong`
(nom et chevron de 12) au survol. Fils : lignes en retrait de 28, sans icône,
le texte à 36 du bord de la liste ; un trait vertical de 2 (couleur de la barre
de citation, bouts arrondis) à 24 du bord descend du salon jusqu'au dernier
fil, avec un coude arrondi vers chacun. Nom du serveur en graisse moyenne,
chevron `text_strong`. Messages privés : 12 entre l'avatar et le nom, nom en
`text_strong` au survol, sous-titre en 12 graisse moyenne, croix de 16 (opacité
0,7, puis 1) ; « Rechercher ou lancer une conversation » : 32 de haut, texte
de 14 en graisse moyenne et `faint`, à gauche (marge de 12), fond noir à 12 %
et bord à 20 % dans les thèmes sombres. Pas de filet entre la colonne et la
discussion quand leurs fonds diffèrent (Sombre, Clair ; Onyx le garde) ; le
coin haut gauche de la colonne est arrondi de 12 sous une barre de titre intégrée.
Conversations privées : lignes de 44 avec avatar de 32 et pastille de présence.
Ces listes bougent sous la main (un message remonte sa conversation, quelqu'un
arrive en vocal) : chaque ligne a un identifiant tiré de ce qu'elle montre et
non de sa place (`util::keyed_row`), pour qu'un menu ouvert reste le sien, et
le menu d'une conversation privée ou d'une personne en vocal commence par son
nom (`menu::title` : 12 demi-gras, plus bas qu'une ligne, coupé s'il est long).

### Panneau utilisateur
En bas de la colonne, sur `panel_bg` : avatar de 32 (avec ma décoration) et
présence (le statut choisi), nom demi-gras au style de mon nom (couleurs,
lueur, police du style), ma plaque en fond de toute la carte sous un
voile de `panel_bg`. À droite, dans l'ordre : manette (seulement quand une
activité est détectée ; ouvre la page « Activité »), micro et casque suivis
chacun d'un petit chevron, engrenage (`ui/user_panel.rs`). Un clic sur l'icône
coupe ou rétablit ; seul le chevron ouvre le menu (périphérique en sous-menu,
profil d'entrée, volume sur toute la largeur, « Paramètres vocaux »), ancré
au-dessus du bouton. Coupé : icône barrée `danger` sur un fond rouge sombre
(30 % de `danger` sur le fond) qui englobe icône et chevron. Survol : aplat
`row_hover` arrondi par bouton. Dans les préréglages calqués : nom en graisse
moyenne (sans style de profil), statut en 12 graisse moyenne ; la zone avatar
et nom prend au survol un aplat `hover` à 16 % de rayon 4, et chaque bouton le
même en 200 ms ; coupé : rouge à 12 % (24 % au survol) ; l'icône et son
chevron sont séparés d'un point, coins intérieurs droits. Panneau vocal : les
boutons larges portent une icône de 20 ; actifs, ils sont en vert (`online`)
à 12 % (24 % au survol), bord vert à 12 %, icône verte (l'aplat d'accent si
le vert n'atteint pas 3:1). Les boutons-icônes du panneau vocal font 32 avec
une icône de 20, séparés de 4, à 12 de la rangée du bas ; la suppression de
bruit active suit le même vert. Les états (connecté, connexion, chiffrement
absent) prennent les couleurs de retour du client (`voice_status_ink`), si
`online` et `idle` sont ceux du préréglage et que la valeur tient 4,5:1 sur le
fond de la carte ; sinon le jeton, ramené à 4,5:1 (saturation à 0 %, thème
réglé à la main). La ligne « salon / serveur » est un lien qui ouvre l'appel.
Dans la liste des salons, un salon vocal prend l'encre, l'icône et la graisse
des salons (fond « sélectionné » seulement ouvert) ; le haut-parleur d'un salon
occupé, où l'on n'est pas connecté, reste vert. Les occupants prennent la
couleur des salons, forte au survol et en parlant. Colonne étroite : le nom et le statut se
coupent (points de suspension), puis les chevrons disparaissent (le menu passe
au clic droit), puis la manette ; micro, casque et engrenage ne sont jamais
coupés. La déconnexion est en bas des paramètres.

Un clic sur l'avatar ou le nom ouvre la **carte de mon compte**, ancrée
au-dessus du panneau (largeur `profile_width`, à 8 de lui dans les préréglages calqués, ombre `profile_shadow` dans les préréglages relevés sur le client) : en-tête de
profil (bannière, avatar, décoration), nom, identifiant, pronoms, statut
personnalisé, bio (trois rangées de 18, 55 au plus, dans les préréglages calqués), puis deux blocs de lignes de menu pleine
largeur (`menu::line` : icône ou pastille à gauche, hauteur d'un contrôle),
chacun dans une carte arrondie (`r_embed`) dont le fond est la couleur du texte
à 6 % : il se détache du fond de la carte, clair, foncé ou aux couleurs du thème
du profil. Dans les préréglages calqués, chaque bloc a une marge de 8 et un rayon de 8 ; son fond est la
surface la plus haute du client (`highest_bg` : Sombre, Onyx, Clair, avec un filet de 1 dans Clair
seulement ; Cendre et profil à thème gardent la teinte translucide) ; un filet de 1 (`edge_subtle`),
en retrait de 4 et à 8 au-dessus et au-dessous, sépare deux lignes ; l'icône d'une ligne est de 16
(texte à 32), le point de statut de 12 ; au repos l'encre est atténuée, au survol le gris du client à
12 % sur le rayon de 8 (`card_row_radius`) et le texte fort ; 12 entre les deux blocs. Premier bloc :
« Modifier le profil » et le statut en cours (pastille, chevron) ; second bloc : « Changer de compte »
(chevron) et « Copier l'identifiant ». Le statut personnalisé se règle dans sa bulle, au-dessus de
l'en-tête (voir plus bas), et non par une ligne. Aucun champ de saisie dans la carte. Les lignes à
chevron ouvrent, au survol ou au clic, un sous-menu (`menu_frame`) à droite de
la carte, à gauche si la place manque, toujours dans la fenêtre : les quatre
statuts avec leur description, ou les comptes enregistrés et « Gérer les
comptes ». Le statut personnalisé se règle dans une petite fenêtre modale
(emoji, texte, « Effacer après » ; « Retirer le statut », « Annuler »,
« Enregistrer »). Échap ou un clic en dehors ferme le sous-menu, puis la carte.
Le clic droit sur le panneau donne les mêmes actions dans un menu.

**Édition rapide du profil** : fenêtre modale (`window_frame`) par-dessus la
discussion ; titre, onglets « Profil principal » / « Profil de ce serveur »,
formulaire à gauche (340) et aperçu en direct à droite (`profile_width`), pied
avec « Plus d'options » (lien vers la page Profils), l'indication
« Modifications non enregistrées » (`muted`, `danger` après un clic à côté),
« Annuler » et « Enregistrer » (primaire). Un champ que Discord refuserait
sans Nitro est remplacé par la mention « Réservé à Nitro » (`faint`). Fenêtre
étroite : le formulaire seul.

### Discussion
Fond `bg2`. En-tête : icône du salon, nom demi-gras, actions en icônes à
droite, champ de recherche ; filet dessous. Dans les préréglages calqués :
icône du salon de 20 en `channel_idle`, nom en graisse moyenne, sujet de 14
en graisse moyenne après un filet `panel_border` suivi de 4, icônes de la
barre `faint` au repos, `muted` au survol, `text_strong` quand leur panneau est
ouvert, marge droite de 8. Messages groupés par auteur :
avatar de 40, nom demi-gras à la couleur du rôle, heure en `small` `faint` ;
16 entre deux groupes, 2 dans un groupe. Survol : voile `hover` (la ligne
s'assombrit) et barre d'actions flottante à droite ; entre deux messages, un
seul est survolé. Séparateur de jour : filet et date centrée. « Nouveaux
messages » : filet et étiquette `danger`.

Dans les préréglages calqués, le fil suit en plus les mesures du client :
- code : bloc en 14 / 18, marge 7, rayon 4, au plus 90 % de la largeur ; code
  en ligne à 85 % de la ligne, fond arrondi de 4, contour `border` ;
- divulgâcheur : rayon 4, un cran plus clair au survol (fondu de 0,2 s) ; une
  fois révélé, il garde le fond `hover` ; mention et heure `<t:…>` en pastilles
  de rayon 3, la mention passe en accent au survol (0,05 s) ;
- réaction : émoji de 20, pastille de 30, fond 12 % puis 16 % au survol, la
  mienne en accent à 24 % avec contour (fondu de 0,1 s) ;
- titres : 16 avant, 8 après ; citation en `muted` ; listes de 16 par niveau ;
- réponse citée : corps 14, avatar de 16, nom atténué, barre plus claire au
  survol ;
- mode compact : première ligne depuis le bord, lignes suivantes (et fichiers,
  réactions, embeds) à 80, heure de 11 dans une boîte de largeur fixe alignée
  à droite, pas d'émojis en grand ;
- en-tête : 4 entre le nom et l'heure, nom et heure en graisse moyenne ;
  message survolé : voile à coins droits arrondis de 4, heure du message
  groupé alignée à droite à 4 du texte ; message ciblé : fond d'accent à 16 %
  et barre de 2 ;
- embed : carte et média de rayon 4, texte 14 / 18, pied de 12 en graisse
  moyenne, icônes de 24 et 20, 16 avant la vignette, fond de la surface des
  fenêtres ; fichier joint : carte de 432, marge 16 ;
- filets : étiquette « NOUVEAU » de 10 en gras, haute de 13, rayon 4 ; filet à
  14 du bord droit, 4 avant et après un filet sans date ; bandeau du haut haut
  de 32, graisse moyenne, « Marquer comme lu » en pastille de rayon 8 ;
- saisie : boutons de droite de 32, à 8 les uns des autres et à 12 du bord, « + » de 32 à 12 du bord gauche (texte à 64), icône de 20 (18 pour l'émoji), fond à 24 % en Onyx,
  fond `#97979f` à 20 % (rayon 8, 0,2 s) ; ligne « écrit… » de 24 ; barre
  « Réponse à » sur `bg2` ; barre d'actions : boutons de 28, icône de 20
  (agrandie de 1,1 au survol), rayon 6, séparateur de 1 × 24 en `panel_border` ; la barre
  flotte à 16 au-dessus du message et à 14 du bord droit, ombre de 1 / 4.

Dans les messages :
- citation : barre `quote_bar` de 3 à gauche ;
- code : fond `code_bg`, contour `border`, rayon 6 ;
- mention : fond d'accent translucide, texte `mention_text` ;
- réaction : pastille de rayon 6 sur `bg3` ; la mienne : fond d'accent
  translucide et contour `accent` ;
- embed, fichier, sondage, invitation : carte de niveau 1 ; l'embed garde sa
  barre de couleur de 4 à gauche ;
- image : rayon 6, jamais de contour ;
- plusieurs images d'un message : mosaïque de `media_width` au plus, écart de
  4, rangées de 280 au plus (3 et 4 images : 350 de haut au plus, soit deux
  rangées de 173 pour 4), images recadrées sans déformation ; 2 côte à
  côte, 3 avec une grande à gauche (deux tiers) et deux empilées, 4 en 2 × 2,
  puis des rangées de trois (5 = 2 + 3, 7 = 1 + 3 + 3, 8 = 2 + 3 + 3, 10 =
  1 + 3 × 3). Des embeds de même adresse dont les suivants ne portent qu'une
  image (quatre au plus) forment une seule carte, leurs images en mosaïque, chacune
  gardant la clé de son embed. Les quatre coins extérieurs ont le rayon 8, les coins
  intérieurs 2. Géométrie pure (`ui/mosaic.rs`), testée de 1 à 12 images ;
  les vidéos gardent leur lecteur et restent hors de la mosaïque.

Messages en cours d'envoi (`ui/pending.rs`) : ils sont dans la discussion,
après le dernier message reçu, dans l'ordre d'envoi et pour leur salon
seulement ; le fil reste collé en bas. Un envoi en cours est à 50 % d'opacité
et sans actions ; un échec garde sa place à pleine opacité, texte en `danger`,
avec « Non envoyé (raison) » et « Réessayer » / « Supprimer » ; un envoi non
confirmé garde la couleur du texte, avec une ligne atténuée « Envoi non
confirmé » et les mêmes actions (la ligne d'état finit sans deux-points). Les
mentions d'un envoi portent déjà le nom que le message reçu aura. Les fichiers en cours gardent leur barre de
progression, leurs tailles et « Annuler » à pleine opacité. Le message reçu
remplace l'envoi dans le même événement : ni saut, ni doublon. Le pied de
liste prend la hauteur de ces lignes ; chacune a sa propre clé de cache,
distincte de celle d'un message reçu.

### Zone de saisie
Carte de niveau 1 : fond `bg3`, rayon 8. À gauche, « + » dans un disque
(joindre un fichier) ; à droite, sondage, message vocal et sélecteur d'emojis
(qui contient aussi les autocollants). Les bandes d'état (« … écrit », réponse
en cours) se posent au-dessus, en `small`.

Les fichiers pas encore envoyés sont des cartes en tête de la carte de saisie,
au-dessus du champ, séparées de lui par un filet `panel_border` : 200 × 200,
marge intérieure 8, rayon 8, contour `border` de 1, fond `bg2` ; aperçu recadré
sans déformation (rayon 4) ou icône de fichier ; nom sur une ligne de 14,
tronqué. Rangée : 24 entre les cartes, marges 20 en haut, 10 sur les côtés et
en bas (10 exactement entre les cartes et le filet), défilement horizontal par
une barre flottante fine, dans la marge basse : elle ne recouvre pas les cartes
et ne grandit pas la carte de saisie. Les actions (spoiler, modifier, retirer) forment
une petite barre en haut à droite, boutons de 28 au moins, visible au survol et
quand la carte a le clavier ; l'état « spoiler » se lit sans survol (voile et
mot « Spoiler »). Un fichier trop gros garde son erreur (« Plus de … ») en
`danger` sur la carte.

Choisir une conversation pour y écrire donne le clavier à la saisie, sans
clic de plus : clic sur la ligne d'un salon ou d'un MP (ou fichier déposé
dessus), « Message » dans la liste d'amis et dans « Actifs en ce moment »,
« Envoyer un message » d'une carte, d'un profil ou d'un menu, destination du
sélecteur rapide. Un MP à créer le prend à son arrivée (5 s au plus) ; d'ici
là, la saisie de la conversation restée à l'écran ne prend rien. Pas
quand la ligne est activée au clavier ou par un lecteur d'écran (le focus
reste dans la liste), ni en disposition tactile (le clavier à l'écran
couvrirait la conversation).

### Liste des membres
Fond `bg1`. Sections « EN LIGNE — N » en en-tête de groupe. Lignes de 42 (44 avec une activité ; 40 pour l'en-tête de groupe, 42 dans les calqués) :
avatar de 32 avec pastille de présence, nom à la couleur du rôle, activité en
`small` `muted`. Hors ligne : nom estompé (`muted`).

### Carte de profil
Niveau 2 : surface haute, rayon 8 (bande de bannière comprise), ombre de
menu (Sombre, Onyx, Clair) et, en sombre, contour de 1 px blanc à 8 %. Bannière en 17:6 sur toute la largeur de la carte,
recadrée au centre (jamais déformée), coins du haut arrondis ; à défaut la
couleur d'accent du compte, de la même hauteur (0,35 fois la largeur de la carte, soit 105
pour 300) dans les préréglages calqués. Dans le profil complet, bannière de 0,35 fois la
largeur (préréglages calqués). Avatar de 80 à cheval sur le bas de la bannière (à 61 du haut de la carte dans les préréglages calqués, 59 et à 14 du bord avec un thème de profil), cerclé du fond de
la carte, avec sa décoration (1,2 fois le côté de l'avatar). Thème du profil :
fond en dégradé vertical des deux couleurs sur toute la hauteur de la carte,
contour de la couleur claire du thème, jetons de texte recalculés pour
garder le contraste (4,5 pour le texte, 3 pour le texte secondaire) ; les blocs
(rangée de badges, bulle de statut) sont translucides (couleur du texte à 7 %).
Deux boutons ronds sur la bannière, en haut à droite (calqués : 32, noir à 56 % avec un liseré blanc, icône blanche de 16, à 8 du haut et 12 du bord ; 8 et 8 dans le panneau d'un MP ; le survol ne change ni le fond ni le liseré, le clavier est montré par l'anneau de focus ; ailleurs voile `media_veil`) :
l'amitié (menu) et « … ». Statut personnalisé en bulle de pensée à droite de
l'avatar (deux petits ronds, trois lignes au plus). Dans les préréglages calqués : texte de 14 sur 18
et deux lignes au plus, 181 de large au plus, emoji de 16 devant le texte (32 s'il est seul), rayon de
16, fond de la surface la plus haute du client (la couleur de la carte éclaircie dans Cendre et sur un
profil à thème), filet de 1 (`edge_muted`, `edge_strong` sur un profil à thème sombre), ombre basse,
coin haut gauche à 105 du bord de la carte (109 dans le panneau d'un MP) et à 7 au-dessus du bas de la
bande, ronds de 20 et de 10 posés avant la bulle ; sur la carte calquée, la bulle est posée en absolu et ne
repousse pas le nom (réserve de 35 sous la bande), dans le panneau d'un MP elle repousse le corps. Sur ma carte (carte du compte et ma carte de
profil), la bulle est cliquable (elle ouvre la fenêtre du statut) ; au survol, deux boutons de 24
(modifier, effacer), nommés pour les lecteurs d'écran, paraissent sur son bord haut ; sans statut, une
bulle d'invite en texte atténué tient la même place. Le panneau d'un MP a le rayon du profil (8), le
fond de saisie du client (`bg3`) dans Sombre, Onyx et Clair, et un pied de 72 (bouton de 40 entre 16
et 16) ; son contenu, bande comprise, est posé à 2 du bord (coins hauts de la bande au rayon 6). La capsule des badges, calquée : badges de 20, marges de 3 sur 1, écart de 2, fond gris à 12 %
et filet de 1, « +N » dans une case de 20 (texte de 14) ; la ligne « en commun » : texte de 14 sur 18
(12 sur 16 dans le panneau d'un MP), avatars de 16 ; le tag de serveur : pastille de 24 de haut, badge de 14, texte de 12. Nom en 20 demi-gras au
style du profil (couleur ou dégradé, lueur, contour ou ombre, police du style :
§ 3, « Polices de nom » ; lisible sur le fond réel de la carte), ligne « identifiant • pronoms » et pastille du tag de serveur
(calqués : le nom sans style en texte courant, l'identifiant en texte fort),
rangée de badges dans une pastille arrondie (le téléphone d'abord quand la
personne est sur mobile ; infobulle à grande image, catégorie grise, palier en
capitales, ancienneté). Suivent « avatars empilés, N amis en commun • N serveurs
en commun », la bio sans titre, les rôles sans titre (rien quand il n'y en a pas),
les comptes connectés en pastilles rondes, avec 12 entre deux parties dans les
préréglages calqués. Ni « Membre depuis », ni identifiant, ni liens de rôles et de
modération, ni bouton « Voir le profil complet » : l'avatar et le nom, cliquables et
nommés, ouvrent le profil complet, et « ⋯ » porte le reste ; le panneau d'un MP et le
profil complet gardent la date. La carte finit 20 sous son dernier bloc ; sa hauteur
suit son contenu, bornée à la fenêtre (le corps défile).
sections en en-têtes de groupe, rôles et badges en étiquettes de rayon 6.
Bannière, avatar et décoration ne s'animent que dans un profil ouvert, selon
« lire les GIF » et « réduire les animations » ; ailleurs, image fixe (avatar
animé au survol).

### Paramètres (utilisateur, serveur, salon)
Un seul gabarit, `ui/settings/shell.rs`, pour les trois fenêtres.

- **Plein écran**, par-dessus l'application ; Échap ferme. Une liste déroulante
  ou un menu ouvert prend Échap d'abord : le premier ferme la liste, le second
  la fenêtre.
- **Paramètres utilisateur dans les préréglages calqués** (Sombre, Cendre, Onyx, Clair ; valeurs relevées sur le
  client) : une fenêtre centrée sur un voile (noir à 72 % en Onyx, `widgets::modal_veil`), de 1400 de large au plus,
  haute de l'écran moins deux marges (72 dès 1600 de large, comptés depuis le haut et le bas de l'écran, barre de titre comprise ; 40 en dessous, comptés depuis la zone sous la barre), rayon 12, filet gris 20 %, ombre
  `0 12 24` noire à 24 % ; sous 1080 de large : l'écran entier, sans filet ni rayon ni voile. Colonne de 252
  (contenu de 220 à 12 du bord, 16 sous le haut, filet à droite) ; à droite, un en-tête de 48 avec le fil d'Ariane
  (nom de la page, 16 en graisse moyenne, à 16 du bord) et le bouton Fermer carré de 31,33 (rayon 8, icône de 16, à 8
  du bord, gris translucide au survol), filet dessous ; aucun titre de page dans le contenu, qui commence 64 sous
  l'en-tête, page de 696 centrée, défilant sous l'en-tête. Échap, Fermer et un clic sur le voile ferment la fenêtre.
  L'interface reste dessinée sous le voile (`App::veiled`) mais compte comme recouverte : vidéos arrêtées sur leur
  dernière image (comme sous une page opaque), emojis, autocollants, GIF, avatars, points « écrit » et squelettes de
  l'interface principale figés (`Motion::covered`, limité à la couche de fond : la fenêtre des paramètres joue), aucun
  réveil pour eux. Les paramètres du serveur et du salon, et les autres préréglages, gardent la page plein écran
  décrite ci-dessous.
- **Brouillons protégés** (serveur et salon, comme l'éditeur de profil) : tant
  que la vue d'ensemble du serveur (valeurs changées, image en recadrage ou en
  encodage), un rôle ouvert, la vue d'ensemble ou les permissions d'un salon
  portent des modifications non enregistrées, Échap, la croix, le « X » d'en-tête
  et le retour mobile ne ferment pas la fenêtre : elle revient à la page du
  brouillon (liste des pages cachée), et la barre « modifications non
  enregistrées » rougit et tremble. Changer de page ou « Retour » depuis un rôle
  modifié est refusé de même (le brouillon du serveur et celui du salon, eux,
  survivent au changement de page, sauf vers « Intégrations » et vers le salon
  ouvert depuis la page Communauté, qui ferment la fenêtre : refusés aussi).
  À chaque refus, la barre du serveur, au bas d'une longue page, est amenée en
  vue ; une image seule en recadrage ou en encodage a aussi sa barre. « Réinitialiser » et « Enregistrer » lèvent
  l'avertissement, un enregistrement en vol ne retient rien, et les fermetures
  forcées (serveur quitté, droit perdu, salon supprimé) ferment toujours. Les
  autres formulaires de la fenêtre du serveur (accueil, intégration, règle
  d'AutoMod, expressions) ont leur propre bouton et restent hors de cette garde.
- **Raccourcis fixes** (page « Raccourcis clavier »), dans les préréglages
  calqués : une carte (rayon 12, marge de 16, filet discret, fond des menus) à
  rangées de 56 séparées par un filet ; chaque segment de la combinaison est
  une touche de 23 de haut (rayon 4, marge 3, 6, 4, 6, 3 entre touches,
  capitales de 12 en demi-gras). Les autres préréglages gardent leurs rangées
  de réglage.
- **Colonne des catégories** à gauche, sur `bg1` jusqu'au bord de la fenêtre,
  large de 218 et collée contre la page (la colonne et la page sont centrées
  ensemble). Titres de groupe en en-tête de groupe, filets entre les groupes,
  lignes de 32 ; en bas, l'action rouge (« Déconnexion », « Supprimer le
  salon »).
- **Page** sur `bg2` (le fond du panneau, `panel_bg`, dans les préréglages
  calqués), large de 660 au plus (696 dans les calqués) : titre de page en grand
  (20, demi-gras), sections titrées (`title`, demi-gras) sous un filet. Calqués (valeurs relevées sur le
  client) : colonne de 220, titre de section de 24 en graisse moyenne dans une boîte de 32, 40 de part et d'autre
  du filet de section, filet de la colonne pleine largeur à 8 dessus et dessous, titres de groupe en encre discrète
  retrait 8, filet d'un point au bord droit de la colonne ; rangée de réglage de 48 au moins, marge de 8, 24 entre le
  texte et le contrôle, 4 entre libellé et description (572 au plus), interrupteur au haut du libellé quand une
  description est montrée, valeur à l'encre du texte.
- **Fermeture** : bouton rond « X » à 40 à droite de la page, « ÉCHAP »
  dessous (calqués : disque gris 12 % au survol, 16 % à l'appui avec le dessin
  enfoncé de 1, nom de la touche à 6 et de la couleur du trait). La page des
  paramètres du serveur et « Modifier le salon » s'ouvrent comme celle de
  l'utilisateur : de l'échelle 1,1 à 1 avec un fondu de 0,15 s ; la fermeture
  de ces fenêtres n'est pas animée.
- **Ligne de réglage** (`shell::settings_row`) : libellé en `text_strong` et
  description grise à gauche (libellé en graisse moyenne et description en 14
  dans les préréglages calqués, `small` ailleurs), réglage à droite, centré sur
  la ligne. Interrupteur en pilule (`shell::switch`, 48 × 24 ; Sombre, Onyx et
  Clair : `accent` quand il est activé, un cran plus sombre au survol, noir à
  12 % avec un contour gris à 20 % (40 % au survol) quand il est éteint ;
  ailleurs : vert `online` et gris `offline`), liste de choix, curseur avec sa
  valeur, bouton. Dans Sombre, Onyx et Clair, l'interrupteur éteint a son
  contour (noir 16 % en Clair), le bouton gris foncé en Clair, un contour
  allumé gris, un fond enfoncé à l'appui et l'anneau du clavier en `focus` ;
  la description et les notes sont en `muted` (calqués). Dans les préréglages
  calqués aussi : la valeur d'une rangée en lecture seule (`value_row`) est en
  graisse moyenne, les titres de section d'Apparence (`appearance::heading`, aussi
  l'aperçu et les réglages de thème synchronisés) sont en 24 de graisse moyenne,
  chaque connexion de la page « Comptes liés » est une carte (fond gris 12 %,
  filet de 0,667, rayon 8, marge 16, 24 entre deux cartes, pastille ronde de 32
  à l'initiale du service, nom en 16 demi-gras et état en 12 dessous), et 64
  d'espace (80 sous 1080 de large) suivent le dernier réglage (`shell::page_end`).
- **Listes déroulantes** (`widgets::combo`) : dans les préréglages calqués, le
  champ de sélection de 40 de haut à chevron fin (retourné quand la liste est
  ouverte), fond et filet du client (Cendre : géométrie seulement, sans anneau
  à l'ouverture), options de 40 sur une marge de 4. Les options passent par
  `widgets::option` et `widgets::option_value` : l'option choisie a une coche
  en `text_strong` à droite (sa place est toujours réservée). L'option ou
  l'onglet choisi porte `text_strong` sur un gris translucide, #97979f à 20 %
  (Sombre, Cendre) ou 24 % (Onyx, Clair) (valeur relevée sur le client), qui se
  compose sur le menu comme sur la page (fournisseur de style de bouton de
  `theme/field.rs`, posé à chaque application du thème). Ailleurs : egui, sans
  chevron ni coche ni marge, comme avant.
- **Bas de page** : 64 sous le dernier réglage dans une fenêtre d'au moins 1080
  de large, 80 en dessous (calqués).
- **Dans une page**, une ligne a d'emblée la hauteur d'un bouton
  (`shell::page_style`) : un libellé posé devant un bouton est centré sur lui.
- Fenêtre étroite ou disposition mobile : une colonne (la liste des pages, ou
  la page avec son titre et sa croix), comme avant.

Les pages ne dessinent pas leurs lignes elles-mêmes : elles passent par
`settings::{section, toggle, choice, value_row, in_discord, note}` et
`appearance::row`, qui s'appuient sur le gabarit. Une case à cocher posée par
une page devient `shell::switch_label` (interrupteur puis libellé).

### Modales, sélecteurs
Niveau 2 : fond `window_bg` (à défaut `bg2`), contour, rayon 12, ombre de
fenêtre, voile. Marge 28. Titre en `title` demi-gras. Boutons en bas, le
principal en premier. Dans les préréglages calqués : 442 de large, contenu à 24
des côtés, pied de 40 de haut du même fond que la fenêtre, croix à icône de 24
dans une boîte de 32 (opacité 0,5, puis 1 au survol en 0,2 s, sans fond), à 24 du bord
droit et à 16 du haut, contour du filet ordinaire et ombre moyenne (`modal_frame`).
La fenêtre est un dialogue nommé par son titre pour les lecteurs d'écran, dans tous les
préréglages ; la fenêtre nue (`pane`) l'est par son nom.

Boutons du gabarit (`ui/widgets.rs`). Dans les préréglages calqués : marge latérale de 12
pour les boutons de 32 et de 16 pour ceux de 40 du pied, largeur minimale de 60 et de 100
(les cibles ne rétrécissent jamais), survol et appui pris sur le client (`button_states`),
appui du secondaire plus marqué que son survol, contour intérieur de 1 (un seul : le bouton
bordé des cartes d'activité n'en ajoute pas). Infobulle générique : boîte de 190 au plus
(164 de texte) dans les calqués, texte de 190 ailleurs. Filet des menus : `menu_rule`.
Notification : alerte nommée par son texte pour les lecteurs d'écran, cadre et texte de
256 au plus des calqués (`toast_frame`, `toast_text_width`).

Sélecteur d'expressions (`ui/emoji_picker.rs`, `ui/gif_picker.rs`). Dans les
préréglages calqués : cadre de 498 de large (contour compris), rayon 8, marge de
16 en haut seulement (`picker_frame`) ; onglets en 14 demi-gras (30 de haut) et
champ de recherche de 40, loupe à gauche, à 16 des bords, avec un filet discret
dessous ; le rail des catégories (fond `bg2`, arrondi en bas à gauche, cases de
32 au pas de 34, de 40 pour les serveurs, pastille de 4 × 24 pour la section
choisie) et le bandeau de l'inspecteur (fond `bg2`, filet haut ordinaire, deux
lignes : nom, puis origine) touchent les bords ; en-têtes de section en casse
normale (14 demi-gras, icône à 8 et libellé à 28), 12 sous chaque section, grille
décalée de 8 ; survol des cases par `picker_cell_hover`. L'onglet « Sons » (en
vocal) montre la grille des sons du serveur puis ceux par défaut. Sélecteur de
GIF : rayon 5 (4 pour les tuiles de catégorie), au survol un voile plus sombre
et un contour fort de 1, l'anneau de 2 réservé au clavier. Les sections sont
gardées d'une image à l'autre et ne sont refaites que si le salon, la requête,
la langue, les emojis du compte (`Store::picker_stamp`), les favoris ou les
récents changent ; l'empreinte du magasin n'est refaite qu'après un événement qui
n'est pas de ceux écartés d'avance (messages, frappe, réactions, voix, appels…). Super-réactions : le contour
d'une pastille prend la première couleur reçue (`burst_colors`, y compris sur une
super réaction arrivée en direct) et, au niveau de mouvement « complet », un court
éclat part de la pastille quand le compte monte, y compris à la toute première
super réaction reçue en direct sur un emoji (le magasin la garde fraîche un instant). Rouille, Minuit, Contraste
élevé, Compact et Aéré gardent leur sélecteur d'avant.

### Boutons, champs, menus
Bouton : hauteur 33 (14 de texte, marge 12 × 6), rayon 8. Champ : fond `bg0`,
contour léger, contour `accent` quand il a le clavier. Curseur : partie
remplie en accent opaque ; dans les préréglages calqués (`widgets::slider`) rail de 4, poignée ronde blanche de 16, valeur en infobulle pendant le glisser, 180 de large au moins, flèches, Début et Fin au clavier ; le contour de focus est celui de tout élément (clavier seulement). Menu et infobulle : niveau 2, ligne survolée en `row_hover`. Dans les préréglages
calqués, le menu a 8 de marge et de séparation, le texte au repos en
`text_strong`, l'icône en `muted`, et une ligne dangereuse survolée est teintée
de rouge à 8 % avec le texte `danger`. Case à cocher et radio (calqués, `ui/choice.rs`, un seul dessin pour les
réglages, les fenêtres et les menus) : 20, écart 12 ; case de rayon 4, non
cochée contour gris de 1 sur noir à 8 %, cochée aplat `accent` et coche
`on_accent` ; radio à anneau gris de 2, choisi : disque `accent` et point
`on_accent`. Le gris du contour (relevé : `#97979f` à 64 %, 80 % au survol)
gagne en opacité, puis fonce en thème clair, quand il ne tient pas 3:1 sur un
fond (`choice_edge`) ; un aplat d'accent qui ne tient pas 3:1 est bordé de ce
gris (`choice_on_edge`). Les autres préréglages gardent le rendu d'egui.

### Appel
Tuiles sur `bg3`, rayon 12 (l'image vidéo épouse les coins) ; celle de qui
parle est cerclée de `online`. Étiquette du nom en bas à gauche sur `scrim`.
« Regarder » sous l'avatar, jamais dessus. Préréglages calqués : tuiles sur `#1e1f22`
(`call_tile_fill()`), scène noire Clair compris (`call_stage_bg()`, textes en `on_media`),
8 entre les tuiles (`call_tile_gap()`), anneau de parole de 2 en vert puis 1 de noir
(`speaking_tile_ring()`), étiquette du nom à 12 du bord, remplissage 12 × 6 sur le voile
noir à 56 % (`tile_label_look()`).
Barre de contrôle : la rangée de blocs du bandeau d'un MP dans tous les préréglages (micro et
caméra avec leurs menus, partage, tableau de sons, « … », raccrocher en rouge). La sourdine est
dans « … », avec « Masquer les participants sans vidéo » ; le menu d'une tuile propose « Ne plus
recevoir sa vidéo ». Calqués : en-tête et barre en surimpression sur la scène, avec un dégradé
du noir au transparent, effacés en fondu après 3 s sans geste ; un seul réveil est programmé
pour l'échéance, le clavier (focus) et un menu ouvert gardent les commandes visibles.
Boutons verts (Accepter, Rejoindre, Succès des robots) : `success_fill()` dans tous les
préréglages, pour que le texte blanc se lise à 4,5:1 au moins.
Bandeau d'un MP : `call_band_bg()`. Dans les préréglages calqués, il est sur la surface
haute du thème sans vidéo (Cendre : `bg2`) et noir avec vidéo ; `call_bg()` reste pour le
sélecteur de partage et les autres préréglages. Blocs de commandes : dans les calqués,
rayon 12 et bord de 1 en gris du client à 4, 4, 16 ou 20 % ; cases et chevrons de rayon 8.
Le fond, les états et le survol restent ceux de Ferrocord. Case « +N » sur `button_bg`.
Dans les calqués, le bandeau n'a de filet bas qu'en Onyx (`band_rule()`), la pastille « micro
coupé » est rouge `#da3e44` à glyphe blanc, et qui n'a pas décroché est entouré d'un anneau de 3
qui pulse (seule animation du bandeau) à la place des points d'attente.
Sélecteur de partage (calqués) : vignettes sur fond noir (Clair compris), 24 entre les rangées,
icône de genre de 16 ; au survol, voile noir à 40 %, anneau de 4 à l'extérieur (rayon 12, gris du
client) et bouton blanc au centre ; le focus clavier garde le contour du thème.
Surimpressions d'une tuile (préréglages calqués) : « EN DIRECT » et le compte des spectateurs
sont en haut à droite, à 8 des bords, les spectateurs à gauche de la pastille ; les boutons de
survol sont en bas à droite, alignés sur l'étiquette du nom, et la barre de son du direct est à
leur gauche, ou au-dessus d'eux quand la place manque. La croix du plein écran et l'épingle de
la fenêtre détachée sont évitées. Les autres préréglages gardent les positions d'origine.
Discussion d'un salon vocal : le bouton « Discussion » de l'en-tête l'ouvre à côté de l'appel quand la
zone mesure au moins 700 (360 pour l'appel, 340 pour la discussion) hors disposition mobile : l'appel reste
à gauche dans un volet redimensionnable (60 % au départ), coins droits de la scène arrondis à 8 dans les
calqués, et ses tuiles restent affichées, donc leurs vidéos continuent d'arriver ; le même bouton
(« Masquer la discussion ») la referme. Zone plus étroite ou mobile : la bande « Revenir à l'appel »
remplace l'appel.

### Notifications
Niveau 2 : fond `bg3`, contour, rayon 8, ombre de menu ; en bas de la
discussion, jamais sur un message.

## 8. Fichiers de thème existants

Un `theme.toml` écrit avant ce lot contient toutes les valeurs de l'ancien
thème. À la lecture, un fichier sans `version` est mis à jour : chaque valeur
restée égale à celle de l'ancien préréglage prend la nouvelle valeur ; ce que
l'utilisateur avait réglé lui-même est gardé. Le fichier réécrit porte
`version = 2` et n'est plus touché.

## 9. Fondations visuelles (lot V1, `docs/ecarts-visuels.md` § 5)

Ce lot aligne le gabarit sur le client de 2025-2026. Ce qui précède décrit le
préréglage d'origine, gardé sous le nom « Rouille » ; ce qui suit vaut pour les
quatre préréglages au calque (`Preset::calque`) : Sombre, Cendre, Onyx, Clair.
Les valeurs de Sombre, d'Onyx et de Clair sont celles relevées sur le client
(lot « jetons exacts ») ; Cendre a les textes et les menus relevés sur le client (`text`
`#f3f3f4`, `text_strong` `#ffffff`, `muted` `#c5c6ca`, `faint` `#abacb2`, `link`
`#76aff6`, `danger` `#ffa09b`, `channel_idle` `#999aa1`, menus `#3c3d45` et survol gris
`#47484f`, spoiler `#7d7e87`, aplat rouge `#d22d39`, encre des menus du client), mais garde
ses fonds d'origine.

### Préréglages
| Clé | Nom | Fonds (`bg0` → `bg3`) | Remarque |
|---|---|---|---|
| `sombre` | Sombre (défaut) | `#121214`, `#121214`, `#1a1a1e`, `#222327` | texte `#efeff1`, liens `#4d96ee`, panneau `#202024`, filets `panel_border` `#97979f` à 12 % |
| `cendre` | Cendre | ceux de Rouille | l'ancien gris-bleu ; ses fonds d'origine, plus clairs, ne tiennent pas 3:1 avec l'accent, ils ne sont donc pas repris ; textes et menus relevés sur le client |
| `onyx` | Onyx | `#000000`, `#000000`, `#000000`, `#101013` | noir (écrans OLED) ; `panel_border` `#97979f` à 20 %, panneau `#000000` ; ligne choisie `#242426`, ligne survolée `#121213`, survol `#97979f` à 12 %, statuts `#45a366` `#ffc04e` `#da3e44` `#84858d` (relevés sur la page Amis) |
| `clair` | Clair | `#f3f3f4`, `#f3f3f4`, `#fbfbfb`, `#ffffff` | texte `#2e2e34`, panneau `#fbfbfb` ; `faint` et `idle` gardés (contraste) |
| `rouille`, `minuit`, `contraste`, `compact`, `aere` | — | inchangés | géométrie d'avant ce lot |

`presets_meet_wcag_aa` et `presets_meet_contrast` valent pour tous.

### Page Amis, colonne des MP, menus (lot « amis-relevé », `theme/amis.rs`)
Mesures relevées sur le client pour les quatre préréglages calqués (géométrie) ; les couleurs
relevées ne valent que pour Onyx. Chaque valeur passe par une petite fonction de `Tokens`
essayée, les autres préréglages gardent leur rendu (`before` ou branche `else`).
- Rail : plus de marge haute (`rail_y` 0). Onglets : 32 de haut, marge 12, rayon des contrôles,
  16 entre deux. En-tête : icône de 20 dans une case de 32, titre en 500, point de 4 entre deux
  marges de 4 (le dessin de l'icône est posé à 6,67 de sa case, `friend_head_icon_offset`). Champ de
  recherche : 40 de haut, rayon 8, loupe de 16 à 12, texte à 39 ; contour `#242426` et loupe en `text` (Onyx).
- Liste : marges de page 24 et 16, avatar à 24 de la colonne ; fond de survol à +10 à gauche et
  −10 à droite ; filet de +6 à −20, qui disparaît aussi sous la ligne survolée ; boutons à 20 du bord ;
  nom de 16, seconde ligne en 500, identifiant à 5 (couleur `text` pour Onyx), puce de tag à 4 sur
  `selected` (Onyx) ; titre « En ligne — n » en 500 (`text` pour Onyx) à 24 du champ et 14 de la
  liste. Le repère `amis.ligne` couvre le fond de survol, qui est aussi la zone cliquable.
- « Actifs en ce moment » : colonne à 30 % de la page, entre 360 et 420 (`active_width`), marge haute
  14, 12 entre le titre de 20 et la première carte ; cartes de rayon 16, marge 16, écart 12, tête de
  68 (contenu de 36) ; tête à 8 % de gris et ombre `0 1 4` (Onyx) ; résumé de 14 ; salon de 14 et
  serveur de 12 ; image de serveur ronde ; visages recouverts de 2 ; activité de rayon 4 et icône de
  24 ; insigne sur `menu_bg` (Onyx). Le repère `amis.actifs` couvre la colonne entière.
- Messages privés : bande de recherche à 8 du bord, texte centré en 500 (`text_strong` pour Onyx) ;
  entrées du haut de 38, icône de 20 à 8 et texte à 40, toujours en 500 (entrée choisie : texte en
  `text` pour Onyx, icône en `text_strong`) ; en-tête « Messages privés » : filet sur toute la
  largeur entre deux espaces de 12, rangée de 24 (texte en haut, sans écart de plus avant la
  première ligne), « + » de 16 à 16 du bord dans une case de 24 ; croix dans un rond de 18 au survol.
- Texte discret d'Onyx : `faint` reste `#8b8c94` (le `#81828a` du client ne tient pas 4,5:1 sur
  la ligne choisie) ; la valeur du client n'est appliquée qu'aux endroits relevés
  (`Tokens::client_faint` : entrées et lignes de MP, seconde ligne des amis, titre et « + » des MP,
  colonne « En ligne »), et pas si l'utilisateur a réglé `faint`.
- Page : 12 entre le haut de la page et le champ de recherche (`friend_page_top`) ; l'avatar des
  amis est remonté de 2,75 (`friend_avatar_lift`, texte de 37,5 centré, avatar aligné en haut).
- Onglet « Ajouter un ami » (`friend_add_page`, valeurs relevées sur le client ; calqués seulement) : panneau
  sans marge, sections à 30 des côtés et 20 du haut, grille de la ligne « Explorer » à 20 ; titres de 20 et
  textes en 500 à 8 sous le titre ; carte de marge 12 × 0 (rangée de 56, champ de 44 centré, 16 avant le
  bouton), filet au bas de la rangée, note de deux lignes, compteur et aide de 14 en `muted` ; écarts de 16,
  20 et 16 autour du filet de section, qui va d'un bord à l'autre ; ligne « Explorer » de 55,33 à la moitié
  de la colonne, rayon 8, pavé de 36 (rayon 8) à 14,67, texte en `text` à 58,67, flèche à 22,67. Onyx : onglet
  choisi en `#6374f4` (`friend_add_ink`), contour de la carte `#242426`, contour de la ligne gris 20 %, pavé `#3d9e60`.
- Panneau utilisateur : 8 entre boutons. Menus : lignes de 34 (36 avec une icône de 20) qui se
  touchent (pas d'écart entre deux lignes, `menu_row_gap`), icône de ligne à gauche (à 8 du bord,
  texte à 36 ; cases, ronds et chevrons restent à droite), séparateur de 8 + 1 + 8 dont le filet va
  d'un bord de ligne à l'autre, rayon 2, contour `panel_border` (Onyx). Infobulle du rail : nom de 176 au plus.
- Migration : `theme.toml` passe en version 11 (`tokens_v10`), puis 12 (`tokens_v11` : largeur
  d'embed et en-tête de groupe des membres), puis 13 (`tokens_v12` : marge du panneau utilisateur),
  puis 14 (`tokens_v13` : surface la plus haute `highest_bg`, aplat critique de Clair `#d22d39`,
  texte des boutons secondaires d'Onyx `#dcdcdf`, barre des citations d'Onyx `#383940`).
- Salon (lot « salon-relevé ») : en-tête du serveur avec le chevron collé au nom (16, à 2), catégories
  de 24 de haut, boutons d'en-tête de 32 à 8, infobulle à flèche de 7 à 11 de son bouton, nom du
  serveur demi-gras ; ces valeurs ne touchent que les préréglages calqués.
- Écarts du banc, passe 1 (salon, discussion, membres ; `theme/salon.rs`, calqués seulement, couleurs
  d'Onyx seulement) : nom des salons en graisse moyenne ; icônes de la barre de titre de 18 ;
  marge du panneau utilisateur de 12 (`user_bar_x/y`, migration en version 13), contour d'Onyx à
  16 % ; pastille du rail de 4 visibles aux coins droits arrondis (forme deux fois plus large, coupée
  au bord) ; zone du menu du serveur élargie de 8 de chaque côté, menu large de 220 au moins (un
  libellé français plus long l'élargit) ; nom de catégorie après tout le retrait ; voile de survol
  d'un message à 16 du bord de la colonne et 2 au-dessus du contenu d'un premier message, barre
  d'actions à 14 du voile ; « + » de réaction toujours dessiné, icône de 18 dans 33,33 ; compte de
  réaction en 16 ; heure du message (`#73747d`) et invite du champ (`#6c6d76`) d'Onyx, ramenées à
  la valeur la plus proche qui tient 4,5:1 (le contraste du texte courant : `#7c7d86` et `#878890` ; ailleurs `faint`) sur chacun de leurs fonds (jamais de test assoupli) ; le
  panneau des membres garde sa largeur quand son contenu est étroit (egui la ramenait à celle de la
  note de chargement).

### Nouveaux jetons
| Jeton | Rôle | Calque |
|---|---|---|
| `couleurs.panel_border` | filet entre rail, salons et discussion, et sous la barre de titre ; contour du panneau utilisateur | Sombre `#97979f` à 12 %, Onyx à 20 % |
| `couleurs.menu_bg`, `menu_hover` | fond des menus et infobulles, ligne survolée | `#28282d`, `#36363b` |
| `couleurs.channel_idle` | nom d'un salon lu, au repos | `#82838b` |
| `couleurs.panel_bg` | fond du panneau utilisateur et du panneau vocal (transparent : milieu de `bg0` et `bg1`) | Sombre `#202024`, Onyx `#000000`, Clair `#fbfbfb` |
| `couleurs.danger_bg` | aplat rouge (pastille de mentions, bouton destructeur) ; transparent : `danger` foncé | Sombre, Cendre, Onyx et Clair `#d22d39` |
| `typographie.line_height` | interligne du texte courant (0 : celui de la police) | 22 |
| `typographie.family` | police du texte : `figtree` (embarquée) ou `systeme` | `figtree` |
| `espacements.header_height` | hauteur des en-têtes (0 : d'après les marges) | 48 |
| `espacements.message_right` | marge à droite d'un message | 24 |
| `espacements.control_height` | hauteur des boutons, champs et lignes de menu | 32 |
| `mise_en_page.titlebar` | `integree` ou `windows` | `integree` |
| `mise_en_page.titlebar_height` | hauteur de la barre de titre | 32 |

Un `theme.toml` d'avant ce lot (`version` 2 ou absente) est mis à jour comme au
§ 8 : ce qui valait le préréglage d'avant prend la valeur du nouveau, `rouille`
devient `sombre`, les réglages de l'utilisateur sont gardés ; il est réécrit en
`version = 10`.

Version 10 : les textes et les menus de Cendre suivent les valeurs relevées sur le
client (les fonds ne bougent pas). Même règle : une valeur restée celle de l'ancien
préréglage prend la nouvelle, une valeur réglée par l'utilisateur est gardée ; les
autres préréglages ne changent pas.

Version 9 : la discussion et la saisie suivent les mesures relevées sur le client
(bloc de code, retrait des listes, retrait du mode compact, marge intérieure de
la saisie). Même règle : une valeur restée celle de l'ancien préréglage prend la
nouvelle, une valeur réglée par l'utilisateur est gardée.

Version 8 : le fond des fenêtres (jeton `window_bg`), le fond de `button_bg`
du Sombre et les ombres relevées sur le client remplacent ceux de la version 7.
Même règle : une valeur restée celle de l'ancien préréglage prend la nouvelle,
une valeur réglée par l'utilisateur est gardée.

Version 7 : les valeurs relevées sur le client (Sombre, Onyx, Clair), le fond du
panneau utilisateur et les largeurs des colonnes (salons 268, membres 264)
remplacent celles de la version 6. Un fichier de version 6 dont une valeur est
restée celle de son préréglage prend la nouvelle ; une valeur réglée par
l'utilisateur est gardée.

### Typographie
Texte courant 16, graisse moyenne (500) pour les boutons, lignes de menu et
titres de la barre. Depuis l'intégration du lot : Figtree embarquée (§ 3), axe
`wght` à 500 ; avec `typographie.family = "systeme"`, Segoe UI Variable du
système comme avant. Code : Consolas.

### Icônes
`theme/icons.rs` : jeu plein sur une grille de 24 (`Icon::ALL`, 73 dessins),
toujours dessiné par le code. Planche : `preview --gallery icones`.

### Barre de titre
Sous Windows, la fenêtre est créée sans décoration et `ui/titlebar.rs` dessine
la barre (fond `bg0`, nom du serveur ou « Messages privés » au centre, boîte de
réception, aide, réduire, agrandir, fermer). `platform/caption.rs` double la
procédure de fenêtre : la barre répond `HTCAPTION` (déplacement, double-clic,
menu système, ancrage : faits par Windows), le bouton d'agrandissement
`HTMAXBUTTON` (volet d'ancrage de Windows 11), les bords gardent leur
redimensionnement. `mise_en_page.titlebar = "windows"` rend la barre du système.
Dans les préréglages calqués, la boîte de réception et l'aide sont des cases de
24 (rayon 6) écartées de 12, précédent et suivant des cases de 24 écartées de 8
et centrées sur les 72 du rail ; icône `faint` (boîte, aide) ou `muted` au repos,
`text_strong` et fond du survol au survol ; flèche inactive à 0,3. Réduire et
agrandir prennent le survol (`hover`, 16 % enfoncé) posé sur le fond de la barre.

### Composants partagés
- `ui/widgets.rs` : `button` (primaire, secondaire, danger, succès, lien ;
  hauteur `control_height`), `field` (hauteur 40), `tip` (infobulle à flèche,
  immédiate), `modal` (titre et croix, contenu, pied en bande `bg1` où les
  boutons sont à droite, le principal au bout), `close_button`.
- `ui/menu.rs` : `item`, `check`, `radio`, `submenu`, `separator` ; texte à
  gauche, icône à gauche du texte dans les préréglages calqués (à droite ailleurs, comme les
  marques), ligne survolée en `menu_hover`, danger en rouge. Le cadre des menus d'egui vient de `Tokens::menu_frame`.
- `settings/shell.rs` : l'interrupteur porte une coche ou une croix.
- Liste des membres (préréglages calqués) : titre de groupe en casse d'origine,
  14 demi-gras, couleur `channel_idle` ; 12 entre l'avatar et le nom ; étiquette
  BOT de 16 de haut, rayon 4, à 4 du nom ; pastille de statut au barème fixe du
  client selon la taille de l'avatar.
- Planche : `preview --gallery composants` et `--gallery fenetre`.

## 10. Structure et place (lot V2, `docs/ecarts-visuels.md` § 5)

- **Colonnes** : rail 72, salons 268, membres 264. Les deux colonnes se
  redimensionnent à la souris par leur bord ; la largeur est un réglage du
  thème (`channels_width`, `members_width`), donc retenue. Le bouton
  « Membres » de l'en-tête affiche ou masque la liste.
- **Fenêtre étroite** (`ui/layout.rs`) : la discussion garde 420. En dessous,
  la liste des membres s'efface d'abord, puis la colonne des salons se
  resserre jusqu'à sa borne (160). Les réglages ne changent pas : tout revient
  avec la place.
- **Panneau utilisateur** : carte `panel_bg` bordée (`panel_border`, rayon 8),
  à 8 des bords, qui passe sous le rail (le rail lui laisse le bas
  libre). Deux lignes : nom demi-gras, puis statut personnalisé ou statut en
  mots (`small`, `muted`). Le filet entre le rail et la colonne s'arrête à la
  carte.
- **Rail** : pilule d'état de 4 de large, haute de 8 (non lu), 20 (survol) ou
  40 (ouvert) pour une pastille de 48. Pastille de mentions : 16 de haut,
  chiffres de 12 demi-gras, anneau de 3 à la couleur du rail. Filet sous les
  messages privés : 32 × 2. Dossier replié : teinte à 40 %.
- **Colonne des salons** : marque de non-lu de 4 × 8, arrondie côté texte.
- **Liste des membres** : fond de la discussion (`bg2`), filet de 1 à gauche
  (`panel_border`), pas de 44 (ligne de 42, écart de 2). Hors ligne : la
  ligne entière à 30 % d'opacité, pleine au survol et au focus.

## 11. Animations (lot ANIM, `ui/motion.rs`)

Tout mouvement de l'interface passe par `ui/motion.rs` : aucun écran n'écrit
de durée ni de courbe.

- **Jetons.** Durées dans `motion::dur` (survol 120 ms, apparition 140 ms,
  fenêtre 160 ms, changement de forme 180 ms, message 200 ms, mention 900 ms),
  échelles `POP_SCALE` (0,95), `POP_START`, glissement `SLIDE` (8 points).
  Une seule courbe, `ease_out`.
- **Primitives.** `hover` / `toward` (fondu vers un état), `value` (grandeur
  qui en rejoint une autre), `appear` (depuis la première image d'un élément),
  `watch` (« pop » quand une valeur change), `kick` / `played` (une fois),
  `Span` (fondu et déplacement de ce qui vient d'être dessiné), `dots` (trois
  points d'écriture), `typing_pill` (pastille de statut qui écrit), `skeleton`.
- **Zones flottantes.** Menus contextuels, popovers, cartes de profil,
  fenêtres modales et infobulles d'egui apparaissent en fondu et à l'échelle
  0,95 → 1 sans rien demander aux écrans : toute zone d'ordre `Foreground` ou
  `Tooltip` qui vient d'apparaître est animée en fin de passe. Le voile d'une
  fenêtre modale se fond sans changer d'échelle.
- **Repos.** Une animation ne demande une image que pendant sa durée ; les
  points d'écriture et les squelettes ne battent (25 images par seconde) que
  tant qu'ils sont dessinés. Chaque primitive a un test d'arrêt.
- **Chargement.** Un seul indicateur dans toute l'interface, celui de
  `ui/spinner.rs` : 25 images par seconde (12 fenêtre inactive), calées sur la grille commune de 20 ms, et un arc immobile au cran `aucune`.
  Celui d'egui demande une image à chaque image, donc toute l'interface
  redessinée à la cadence de l'écran pendant le chargement : un essai refuse
  son retour dans les sources.
- **Fenêtre inactive.** Quand la fenêtre n'est pas au premier plan, emojis,
  autocollants et GIF ne jouent plus d'eux-mêmes ; ce que le pointeur survole
  joue encore (`Motion::in_window`) ; points d'écriture et squelettes battent à 12 images par seconde et la cadence est bornée à 60. Recouverte par un jeu plein écran, la fenêtre coupe ses animations (`platform::couverture`). Cela vaut aussi pour l'incrustation « qui parle » affichée par-dessus le jeu : ses changements sont instantanés, sans fondu. C'est ce que dit le réglage des GIF
  (« quand la fenêtre est active »).
- **Réglages.** Accessibilité > « Intensité des animations » (`local.toml`,
  `intensite_animations`) : `aucune` (tout est immédiat), `discrete` (fondus
  seulement), `complete`. « Réduire les animations » vaut `aucune`.
- **Volume d'une personne en appel.** Un clic sur son avatar ouvre un petit
  volet : son nom, le curseur de 0 à 200 % et « Rendre muet (pour moi) ».
  Vaut pour les avatars du bandeau d'appel d'un MP, pour les tuiles de la
  vue d'appel (l'avatar, ou le nom quand la caméra occupe la tuile) et pour
  les lignes de la liste vocale d'un serveur. Le clic droit garde le même
  contenu. Le volet reste ouvert pendant le réglage et se ferme au clic
  ailleurs. Jamais sur mon propre avatar.
- **Appel en cours dans la liste des MP.** Un téléphone vert en fin de
  ligne (infobulle « Appel en cours »), à gauche de la pastille de mentions.
- **Cadence.** Avancés > « Limite d'images par seconde » (`local.toml`,
  `images_par_seconde`) : `ecran`, `120` (par défaut), `60`. Sur un écran
  plus rapide, une image tous les deux, trois ou quatre rafraîchissements
  (`rendu::cadence`, sous ANGLE) ; mesures dans `docs/mesures.md`, lot
  « cadence ».
- **Aperçu.** `preview --scene ecriture | ecriture-deux | ecriture-plusieurs |
  transitions`, avec `--at <ms>` pour capturer à un instant donné.

## 12. Contenu et écrans (lot V3, `docs/ecarts-visuels.md` § 5)

- **Cartes de contenu.** Embeds, invitations, sondages, composants, pièces
  jointes et messages système sur `Tokens::card_fill()` (un cran plus clair
  que le fond dans les thèmes sombres calqués) ; marges d’embed par
  `embed_card_margin()`. Dans Sombre, Onyx et Clair, la carte de fichier, le
  sondage et l'invitation prennent la surface des embeds
  (`content_card_frame()`) ; Cendre et les autres gardent `card_fill()`.
- **Carte de fichier (calqués).** Feuille de 30 × 40, bouton icône de 32 à
  droite (même action et même infobulle que l'ancien bouton texte, nom
  accessible de l'infobulle), taille en `faint`, ombre basse du client : seule
  exception à « pas d'ombre » du niveau 1, la règle de la référence la posant
  sur cette carte.
- **Sondage (calqués).** Carte de 472 au plus, marge 16 ; réponses de 50 au
  moins, marges 16, 8 entre elles, 8 au-dessus de la liste et 16 dessous ; fond
  de réponse gris à 8 %, aucun contour au repos, barre grise à 20 % ; ma
  réponse : barre d'accent et contour clair de marque (accent en Clair), elle
  l'emporte sur la gagnante d'un sondage terminé, barre et contour `online` ;
  choix multiple : cases carrées de rayon 3.
- **Invitation (calqués).** Carte de 432 au plus, marge 16 ; en-tête en gras
  `muted` avec 12 dessous ; icône de 48 ; en ligne et membres précédés de
  pastilles de 8 (`online`, gris), à 12 l'un de l'autre.
- **Carte audio (calqués).** Fond `bg2` (base basse du client, exception à la
  règle des cartes), marge 16, feuille de 30 × 40 devant le nom et la taille,
  barre de commandes de 32 sur noir à 40 %, rayon 8, 4 au-dessus ; l'encre des
  commandes passe du blanc au texte fort quand la barre reste trop claire (3:1).
- **Message vocal (calqués).** Pastille de rayon 24 au gris du client à 12 %
  (`tint_subtle()`), marge et écart de 12, bouton de 32 rempli de l'accent,
  blanc à l'icône d'accent en lecture (l'accent reste en thème clair).
- **Écarts des accessoires (calqués).** Au total, 2 avant le premier
  accessoire (image, embed, sondage, invitation), 4 entre deux, 8 avant et
  entre les cartes de fichier, d'audio et de message vocal ; l'écart d'egui
  est compté (`lead_gap`, `card_gap`). Champs d'embed : deux par rangée avec
  une vignette (trois sinon), 8 au-dessus du bloc et entre les rangées, 2 sous
  le nom.
- **Réactions.** Pastilles de `reaction_height()` (24) avec émoji de
  `reaction_emoji()` (16), compteur en demi-gras, sans contour hors « la
  mienne » ; le « + » n’apparaît qu’au survol du message.
- **Zone de saisie.** Bande « Réponse à … » collée au-dessus de la carte
  (coins hauts arrondis, coins bas droits) ; mode lent sous la carte, à
  droite de la ligne d’écriture ; bouton émoji gris au repos.
- **Profils.** Carte : anneau `profile_ring`, bannière `profile_banner`,
  champ « Envoyer un message à @nom » (« Membre depuis » dans le profil complet). Fenêtre
  complète : avatar `profile_full_avatar()`, croix sur la bannière, onglets
  soulignés `widgets::tab`, connexions en cartes sur deux colonnes.
- **Mon compte.** Préréglages calqués : des rangées (titre, valeur dessous, bouton
  secondaire moyen de 39,33 à droite ; 63,33 de haut, écart de 8), sans carte de
  profil, comme le client ; « Modifier le profil » est sur la rangée du nom
  d'affichage. Autres préréglages : carte extérieure (en-tête de profil,
  « Modifier le profil ») et carte intérieure des valeurs.
- **Connexion.** Deux colonnes sur ordinateur : formulaire à gauche, QR à
  droite. Le QR n’est demandé au réseau qu’après « Afficher le QR code ».
- **Appel.** Fond `call_bg()` (`call_band_bg()` pour le bandeau d'un MP), tuiles
  `r_media`, raccrocher en rouge dans la rangée de blocs.
- **Aperçu.** `preview --scene reponse` (bande de réponse).
