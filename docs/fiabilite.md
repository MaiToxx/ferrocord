# Fiabilité et cohérence (lot « fiable »)

But du lot : que Ferrocord se comporte comme un client normal, propre et
cohérent, sans les signaux d'un client bancal ou d'un robot (rafales,
erreurs répétées, requêtes mal formées, en-têtes incohérents, reconnexions
en boucle).

**Ce document ne promet rien.** Ferrocord reste un client non officiel :
Discord peut le reconnaître (voir « Ce qui distingue encore Ferrocord »), et
l'usage d'un client tiers sur un compte utilisateur reste contraire à ses
conditions. Le risque demeure ; ce lot réduit seulement ce qui, dans le
comportement de Ferrocord, le rendait plus fragile ou plus remarquable qu'il
n'a besoin de l'être.

Limites tenues : aucune imitation d'empreinte TLS ou HTTP/2, aucun
contournement de captcha (seule la personne en résout un, dans la fenêtre de
Ferrocord, lot L106), aucun achat, aucune automatisation, aucune fausse
télémétrie, aucune requête nouvelle vers Discord (valable pour ce lot-là : le
lot L115 y ajoute le téléchargement des sons de Discord, depuis
`discord.com/assets/…mp3`, voir `docs/sons.md`). Aucun test ne contacte autre
chose que `127.0.0.1`. Rien de ce qui suit n'a été essayé sur un vrai compte.

Forme sur le fil et sources : `docs/passerelle-utilisateur.md`, section
« Fiabilité et cohérence (lot « fiable ») ».

## 1. Audit

« e2e » : `tests/e2e/…` contre le faux serveur local. Les autres tests sont
unitaires, dans le fichier nommé.

### Passerelle

| Point | État avant | Correction | Test |
|---|---|---|---|
| Code 4004 (jeton refusé) | déjà : arrêt définitif, retour à l'écran de connexion | aucune | e2e `gateway::close_4004_is_fatal_bad_token`, `net::gateway::tests::close_4004_is_fatal_bad_token` |
| Questions « appel en cours ? » (op 13) posées avant READY ou RESUMED | jetées : reposées trente secondes plus tard seulement, l'appel en cours n'apparaissait qu'en ouvrant la conversation | gardées (sans doublon, 32 au plus) et envoyées dès que la session est établie | `net::gateway::tests::call_questions_asked_before_the_session_are_held`, e2e `calls::a_call_question_asked_before_the_session_is_kept` |
| Codes 4010 à 4014 | déjà : arrêt définitif, sans reconnexion | aucune | `gateway::tests::close_4010_to_4014_is_fatal_without_bad_token` |
| Codes 4007, 4009 | déjà : session abandonnée, Identify neuf | aucune | `gateway::tests::close_4007_4009_reconnect_without_resume` |
| Codes 4008, 4015 | reconnexion immédiate | session gardée, attente d'une fenêtre entière (60 s) | e2e `fiable::close_4008_waits_a_full_window_then_resumes`, `gateway::tests::close_4008_and_4015_slow_down_but_keep_the_session` |
| Op 9 (Invalid Session) | Identify ou reprise aussitôt | attente tirée entre 1 et 5 s (doc officielle), puis reprise si `d: true`, Identify neuf sinon | e2e `fiable::invalid_session_waits_a_random_time_within_bounds`, `gateway::op9_resumable_resumes`, `gateway::op9_not_resumable_identifies_again`, `gateway::repeated_invalid_session_backs_off` |
| Op 7 (Reconnect) | déjà : reprise | fermeture en 4000 (session gardée) | e2e `gateway::op7_reconnects_and_resumes`, `gateway::repeated_reconnect_request_before_ready_backs_off` |
| Compteur d'échecs | remis à zéro à chaque READY : une session coupée juste après READY revenait sans jamais ralentir | remis à zéro seulement après 30 s de session établie, ou au signal de retour du réseau (hors fenêtre 4008/4015) | e2e `fiable::a_session_cut_right_after_ready_backs_off` |
| Attentes de reconnexion | 1 s, 2 s, 4 s pile | recul exponentiel avec gigue (moitié à totalité), plafond 60 s | `net::backoff::tests`, `gateway::tests::reconnect_delay_doubles_and_caps_at_60s`, e2e `gateway::repeated_close_after_hello_backs_off` |
| Reprise refusée en boucle | RESUME sans fin | après 3 refus du serveur (trame de fermeture ou op 9 après l'ouverture de la connexion) : Identify neuf | e2e `fiable::a_resume_refused_three_times_gives_way_to_a_fresh_identify` |
| Adresse de reprise morte | reprise sans fin sur la même adresse | après 3 échecs : passerelle par défaut | e2e `fiable::a_dead_resume_address_falls_back_to_the_default_gateway` |
| Coupure du transport pendant une reprise | comptée comme un refus : après trois, la session reprenable et l'appel en cours étaient jetés | seul ce que dit le serveur compte comme un refus ; coupure, Hello absent, fin de flux, zombie : la session est gardée (adresse par défaut après trois) | e2e `fiable::transport_cuts_during_a_resume_do_not_drop_the_session` |
| Retour du réseau, sortie de veille | attente jusqu'au bout (60 s pour la passerelle, 10 min pour les images) | le système prévient (adresse IP qui apparaît, sortie de veille) : la passerelle repart après 1 s au plus (signal ignoré pendant la fenêtre entière après 4008 ou 4015) et son recul est remis à zéro, les images en échec sont redemandées ; en session, un battement part aussitôt et son accusé est exigé sous 5 s (sinon fermeture 4000 et reprise) | e2e `fiable::the_network_coming_back_cuts_the_reconnect_wait_short`, `the_network_coming_back_does_not_shorten_a_4008_window`, `a_failed_attempt_right_after_the_network_signal_retries_soon`, `the_network_coming_back_probes_a_live_session`, `an_unanswered_probe_closes_the_connection_and_resumes`, `images::tests::the_network_coming_back_retries_failed_images_at_once` |
| Déconnexion, changement de compte | requêtes lancées, envois en file et téléversements continuaient avec l'ancien jeton | toutes les tâches filles de la connexion s'arrêtent avec elle | e2e `fiable::disconnecting_stops_requests_and_queued_sends` |
| Présences après une session neuve | les amis partis restaient « en ligne » | les présences de l'ancienne session sont retirées une fois celles de la nouvelle reçues (READY_SUPPLEMENTAL, ou 15 s au plus) | `net::people::tests::a_fresh_session_drops_presences_it_does_not_announce`, `net::people::tests::stale_presences_are_purged_even_without_a_supplemental` |
| Accusé de lecture perdu | tenu pour fait, jamais renvoyé | renvoyé au retour de la connexion, sans reculer un accusé plus récent, groupés (un /ack seul, sinon ack-bulk par 100) | `state::store_relations::tests::lost_acks_are_sent_again_grouped`, `state::store_relations::tests::a_lost_ack_is_sent_again_when_the_connection_returns` |
| Page d'historique ratée pendant une coupure | « Réessayer » à la main | redemandée une fois au retour de la connexion | `state::store::tests::a_page_lost_to_a_cut_is_asked_again_when_the_connection_returns` |
| Premier heartbeat | toujours à la moitié de l'intervalle | à `intervalle × aléa`, sans rattrapage en rafale | e2e `gateway::periodic_heartbeat_carries_seq` |
| Heartbeat sans accusé, veille de l'ordinateur | fermeture sans code choisi | fermeture en 4000, puis reprise ; saut d'horloge détecté | e2e `fiable::a_zombie_connection_is_closed_with_a_resumable_code`, `gateway::unacked_heartbeat_reconnects_and_resumes` |
| Délais | aucun sur l'ouverture, le Hello, l'envoi | 20 s chacun | pas de test propre (constantes) ; saut d'horloge : `gateway::tests::a_clock_jump_is_told_from_an_ordinary_beat` |
| Identify | déjà : par `gwlimit` (5 s entre deux, 1000 par jour) | compté dans `net::health` | `gwlimit::tests::identify_spacing_and_daily_cap`, e2e `fiable::an_ordinary_session_produces_no_refusal_at_all` (un seul Identify) |
| Commandes | déjà : 120 par minute au plus | aucune | `gwlimit::tests::command_121_is_delayed_until_the_window_frees` |
| Intervalle de heartbeat absurde | déjà : erreur de session | aucune | e2e `gateway::short_heartbeat_interval_is_a_session_error` |

### REST

| Point | État avant | Correction | Test |
|---|---|---|---|
| 401 | déjà : arrêt, jamais renvoyé | aucune | e2e `fiable::a_401_is_never_retried`, `rest::unauthorized_history_is_fatal`, `rest::unauthorized_send_is_fatal` |
| 403, 404 sur une lecture | redemandée à chaque passage (martèlement d'une ressource refusée) | mémoire des refus : 10 s, 20 s, 40 s… 5 min au plus ; vidée par une écriture réussie | e2e `fiable::a_refused_read_is_not_asked_again_right_away` |
| 5xx, coupure | aucun nouvel essai, ou sans borne selon la route | lectures seulement : deux nouveaux essais avec recul et gigue ; une écriture ne repart jamais seule | e2e `fiable::a_read_is_retried_after_a_502_but_a_write_never_is`, `fiable::a_lasting_outage_stops_after_two_retries` |
| Doublon de message | déjà : `nonce`, réponse perdue non renvoyée | aucune | e2e `rest::lost_response_is_unconfirmed_until_the_gateway_echoes_the_nonce`, `rest::message_of_someone_else_with_same_nonce_confirms_nothing` |
| 429, limite globale, 429 sans corps ou mal formé | déjà : attente, trois essais au plus, pause générale | aucune | e2e `rest::rate_limit_waits_then_retries`, `rest::rate_limit_gives_up_after_three_attempts`, `rest::bad_retry_after_values_do_not_break_sending`, `rest::global_limit_pauses_all_requests`, `rest::firewall_429_pauses_everything_without_retry`, `rest::exhausted_bucket_waits_before_sending_without_429` |
| Corps de réponse | lu en entier, sans borne | 16 Mio au plus, par morceaux ; ouverture de connexion 10 s | `net::rest::tests::body_of_429_is_bounded` |
| Redirection | suivie jusqu'à dix fois, vers n'importe quel hôte, avec les en-têtes d'identité (reqwest ne retire que `Authorization`) | suivie seulement vers le même hôte (5 au plus) ; sinon la réponse 3xx est rendue telle quelle | e2e `fiable::a_redirect_to_another_host_is_never_followed` |
| Jeton dans une erreur | le texte d'erreur du serveur était repris tel quel | texte borné à 300 caractères, jeton retiré | e2e `fiable::nothing_loggable_ever_holds_the_token` |
| Usage normal | non mesuré | compteurs par connexion (`net::health`), affichés dans Paramètres › Avancés | e2e `fiable::an_ordinary_session_produces_no_refusal_at_all` : démarrage, trois salons, un message : aucun 4xx, aucun 429, aucun nouvel essai |

### Données reçues

| Point | État avant | Correction | Test |
|---|---|---|---|
| Analyseurs binaires du vocal (RTP, RTCP, DAVE, MLS) | lus avec vérifications, non éprouvés | paquets hostiles (tronqués, longueurs fausses, aléatoires) : aucun ne panique | `net::voice::robust`, `net::voice::dave::robust` |
| Passerelle texte, REST | relu dans ce lot : accès par `get`, durées bornées (`ratelimit::seconds`), aucune indexation sur une donnée reçue | décompression et enveloppe JSON d'un paquet sous `panics::contain` (l'état du décompresseur y est écrit, puis jeté avec la connexion) : une panique y devient une reprise de session ; l'application des paquets reste hors de `contain` | e2e `rest::bad_retry_after_values_do_not_break_sending`, `gateway::short_heartbeat_interval_is_a_session_error` ; essai `gateway::tests::a_panicking_pure_decode_becomes_interrupted` |
| Son téléchargé (décodeur tiers `symphonia`) | une panique du décodeur arrêtait l'application | décodage sous `panics::contain` : son illisible, rien de plus | pas de test propre : aucun fichier connu ne fait paniquer le décodeur ; `panics::tests` éprouve `contain` |
| Son personnel (MP3, Ogg déposé dans le dossier des sons) | même décodeur, appelé sans `contain` | décodage sous `panics::contain` : le fichier est refusé comme format illisible | `audio::sons::tests::un_decodeur_qui_panique_refuse_le_fichier` |
| Son de Discord téléchargé (lot L115) | — | `discord.com` exactement et `/assets/<hexadécimal>.mp3` (`net::cdn::is_discord_sound`), réponse bornée à 256 Kio, SHA-256 vérifié avant d'écrire (fichier voisin puis renommage), décodage sous `panics::contain` ; une seule passe par lancement, arrêtée à la première erreur de réseau ou 429 ; ni jeton ni témoin | `tests/e2e/sons_discord.rs`, `audio::sons::tests` |
| Vidéo WebM jointe (`video::mkv`) | additions sur des tailles et des dates lues dans le fichier (débordement : panique en build de développement) ; analyse hors de `contain` | additions vérifiées ou saturées ; analyse sous `panics::contain` | `video::mkv` (tests existants) |
| Époque MLS (`epoch + 1`) | débordement possible en build de développement | `wrapping_add` (l'échange échoue ensuite proprement) | `net::voice::dave` (tests existants) |
| Flux H.264 reçu en appel (`openh264`, code C) | non protégé | **laissé** : une panique Rust n'y est pas le risque, et `contain` ne protège pas d'une faute dans du code C | aucun |
| Taille d'une image vidéo reçue en appel (0.1.56) | la taille annoncée par l'en-tête (jusqu'à 16 383 de côté en VP8, 65 536 en VP9 et en AV1) était confiée telle quelle au décodeur | `video::codec::check_decoded_size` : 8 192 de côté et deux fois la 4K au plus, sur la taille annoncée avant le décodeur, et sur la taille décodée avant la copie (H.264 compris) | `video::codec::tests::an_oversized_key_frame_is_refused_before_the_decoder` |
| Autocollant Lottie (0.1.56) | seule la profondeur des précompositions était bornée : calques multipliés à chaque niveau, tirets par millions, courbes et ellipses aux coordonnées géantes occupaient un décodeur d'images sans fin | budget de travail par animation (`images::lottie::draw::Work`, 200 millions d'unités, de dix à vingt secondes au pire) : passé le budget, l'animation est refusée ; un tracé non fini ou au-delà de dix millions d'unités n'est pas dessiné | `images::lottie::tests::a_fan_of_precomps_is_refused`, `a_single_absurd_shape_costs_nothing`, `ordinary_animations_stay_far_below_the_budget` ; réglage : `lottie_work_units` (ignoré) |
| Durée d'un son téléchargé (0.1.56) | les dix minutes se comptaient en trames à 48 kHz : un MP3 à 8 kHz passait six fois plus long, puis était multiplié par six ; un `Vec` par paquet Ogg, même vide | borne en secondes à la fréquence du fichier (`clip::MAX_SECONDS`) ; `ogg::MAX_PACKETS` | `audio::clip::tests::the_duration_cap_holds_at_any_sample_rate`, `audio::clip::ogg::tests::empty_packets_are_bounded` |
| « Copier l'image » (0.1.56) | fichier d'origine décodé sans borne de taille, hors de `contain` | 16 384 de côté et 64 millions de points au plus, vérifiés sur l'en-tête ; décodage sous `panics::contain` | `ui::image_ops::tests::decode_et_source` |

### Passerelle vocale

| Point | État avant | Correction | Test |
|---|---|---|---|
| Codes 4014, 4022 | fin de la connexion, mais avant l'op 4 l'état restait « se connecte » avec le même jeton : la tâche repartait aussitôt, sans attente, en boucle | le serveur et le jeton sont oubliés, l'appel attend le prochain serveur vocal (minuterie de 15 s) ; même règle pour un direct fermé avant d'être prêt (4006, 4009, 4014, 4022), qui attend un nouveau serveur de direct | `state::voice::tests::a_closed_connection_forgets_its_token_until_a_new_server_arrives`, `state::stream::tests::a_stream_closed_before_ready_waits_for_a_new_server` |
| Code 4015, coupures | reprise (op 7) avec recul, abandon de l'appel après cinq reprises ratées ou un échec UDP | un appel établi n'est plus abandonné : passé la limite des reprises, identification neuve (op 0, nouvelle socket, nouvelle découverte) avec l'attente plafonnée à 16 s (2 minutes après un refus HTTP 4xx à l'ouverture) ; un appel jamais établi et un direct gardent leur limite ; échec de découverte ou de socket UDP = coupure à reprendre ; codes WebSocket inférieurs à 4000 (1002, 1008, 1013…) = reprise | `net::voice::tests::close_codes`, e2e `voice_transport` (`voice_established_call_survives_eight_refused_resumes`, `voice_failed_discovery_retries_instead_of_giving_up`, `voice_resumes_after_a_websocket_level_close`, `voice_never_established_is_unreachable_after_failed_attempts`) |
| Affichage pendant une coupure | « Connecté au vocal » et la dernière latence | la connexion annonce la coupure et la reprise ; le panneau dit « Connexion au vocal… » sans latence, l'appel reste ouvert ; point d'accès nul : attente d'une minute avant l'échec | `state::voice::tests::a_cut_in_progress_keeps_the_call_open_and_only_flags_the_link`, `a_withdrawn_voice_server_waits_longer_than_an_op4_answer`, e2e `voice_announces_the_cut_and_the_resumption` |
| Nouvelle session de la passerelle principale (READY) pendant un appel | l'appel disparaissait sans message | le salon est rejoint (op 4) une fois les serveurs du READY appliqués, sous la limite de 3 par 5 minutes ; salon disparu : message | `state::voice::tests::a_new_session_rejoins_the_call_it_erased` |
| Journal de partage | coupures sans cause, appel et direct indiscernables | cause de chaque coupure (code, erreur, battement, ouverture), préfixe « appel » ou « direct », décisions de l'état, trous d'écoute comptés par ligne de 5 s | `net::voice::conn::route_tests::every_cut_says_its_cause` |
| Codes 4006, 4009 (session expirée) | une op 4 repartait à chaque fois, sans compteur : boucle possible | 3 reprises automatiques au plus par 5 minutes ; au-delà, message et arrêt (le bouton reste) | `state::voice::tests::a_voice_session_that_keeps_expiring_stops_rejoining`, e2e `voice_call` |
| Mon compte en appel sur un autre appareil | un état vocal à moi était pris pour celui de cette session : panneau vocal ouvert, attente d'un serveur vocal qui ne vient jamais, échec, et « Raccrocher » envoyait une op 4 nulle qui pouvait couper l'appel du téléphone | un état à moi sans appel ici (aucune op 4 de ma part) n'entre que dans la liste du salon et dans la mémoire « ailleurs » ; pendant l'attente d'un salon, l'état d'un autre salon n'est pas le mien | `state::voice::tests::a_state_of_mine_from_another_device_opens_nothing_here`, `while_joining_a_state_in_another_channel_is_not_mine` |
| Appel pris par un autre appareil | l'état de l'autre appareil écrasait ma session, ou passait pour un déplacement ; la connexion fermée par Discord renvoyait une op 4 qui reprenait l'appel à l'autre appareil | un état à moi dont la session diffère de celle de la connexion établie coupe l'appel ici, sans op 4, avec un avis « L'appel continue sur un autre appareil. » ; même session et autre salon : déplacement, comme avant | `state::voice::tests::an_other_device_taking_over_the_call_cuts_it_without_an_op4`, `the_same_session_in_another_channel_is_a_move`, `an_other_device_state_after_the_close_is_a_takeover` |
| Session expirée (4006, 4009), délai de grâce | l'op 4 repartait tout de suite, avant l'état qui annonce une prise de relais | la tâche d'appel s'arrête aussitôt, l'expiration n'est annoncée qu'après 2 s, et la même connexion n'est pas relancée entre-temps (la reprise qui suit passe par la même limite de 3 par 5 minutes) | e2e `voice_call::an_expired_session_is_announced_after_the_grace_delay`, `an_expiring_session_is_not_relaunched_with_the_same_key` |
| « Appeler » | la sonnerie en attente n'était oubliée qu'à l'arrivée de l'appel : lancée des heures plus tard par l'autre personne, elle faisait sonner tout le monde au nom de Ferrocord | oubliée en raccrochant, à l'échec ou à la coupure de la connexion, en changeant d'appel et en cas de prise de relais ; ne sonne que si je suis dans cet appel | `state::calls::tests::a_forgotten_start_call_never_rings_later`, `the_ring_needs_me_to_be_in_that_call` |
| Quitter Ferrocord en plein appel | aucune op 4 nulle : les autres voyaient le compte dans le salon jusqu'à ce que Discord constate la perte ; un encodeur matériel pouvait se fermer pendant la sortie du processus | à la fermeture de la fenêtre (pas dans la zone de notification), le départ est annoncé et la sortie attend la passerelle 500 ms au plus ; puis elle attend 2 s au plus que les fils de capture et d'encodage aient rendu leur encodeur (une ligne au journal si l'un tarde) | `ui::voice::link::exit_tests`, `ui::groups::tests::exiting_during_a_call_sends_one_leave_and_waits_for_the_network`, `voice::teardown::tests` |
| File de contrôle pendant une coupure | lue seulement en session : ses 64 places se remplissaient de son pendant l'ouverture d'une reprise, « je me tais » se perdait, et le maintien UDP s'arrêtait tant que « je parle » restait vrai | lue aussi hors session (son jeté, états retenus, raccrocher servi tout de suite) ; « je parle » redit à chaque reprise ; maintien UDP après cinq secondes sans émission, quel que soit « je parle » | `net::voice::conn::route_tests`, e2e `voice_transport` (`voice_control_queue_is_read_while_the_gateway_opens`, `voice_silence_asked_during_a_cut_reaches_the_server`, `voice_keepalive_does_not_depend_on_the_speaking_flag`) |
| État du chiffrement de bout en bout | les codes de vérification restaient proposés, et ceux d'avant affichés, quand l'appel repassait au chiffrement de transport seul | état annoncé à chaque changement (`VoiceEvent::EndToEnd`), codes vidés avec lui, avertissement affiché sous le transport seul | `net::voice::dave::tests`, `ui::voice::link::tests`, e2e `voice_transport::voice_tells_the_end_to_end_state` |
| Chiffrement de bout en bout essayé de bout en bout | les sessions DAVE parlaient entre elles sans connexion vocale, et la connexion vocale n'était essayée qu'avec un faux chiffreur : rien ne couvrait la jonction (son muet après l'arrivée d'un membre, image de direct indéchiffrable après une perte, transition d'époque pendant une reprise) | de vraies sessions DAVE dans de vraies connexions vocales, face à une salle simulée à plusieurs clients (relais UDP qui ne voit jamais le clair, pertes à graine fixe, numérotation et rejeu des messages à la reprise) : appel à deux, arrivée et départ en cours de parole, transport seul puis retour à DAVE, Commit illisible (op 31, membre retiré puis réintégré), direct regardé avec 5 % de pertes et NACK, coupure de la WebSocket entre l'annonce et l'exécution d'une transition. La passerelle simulée (`net::voice::dave::sim`) vient de la fonctionnalité `essais-dave`, active seulement par la dépendance de développement du paquet sur lui-même : rien n'en entre dans l'exécutable livré. Elle suit `protocol.md` tel que Ferrocord le comprend : elle prouve la cohérence de Ferrocord avec lui-même, non l'accord avec Discord | e2e `dave_bout_en_bout` ; `net::voice::dave::tests::simulateur_hors_de_l_executable` |
| Tampons et envois de la connexion vocale | la socket UDP gardait les 64 Kio de réception de Windows, qui débordent quand une image clé de direct arrive en centaines de paquets (pertes lues comme de la congestion) ; un envoi WebSocket pouvait bloquer la boucle sans limite, et un envoi UDP attendait dans la boucle qui lit aussi le réseau ; aucun compteur ne disait si un appel coupé venait du réseau, de la machine ou d'un périphérique | tampons de 4 Mio en réception et 1 Mio en envoi (le système peut plafonner, sans erreur), envoi WebSocket borné à 5 s (dépassement : connexion perdue, reprise), envoi UDP sans attente (paquet jeté et compté si le système refuse), compteurs de santé écrits au journal toutes les 30 s s'ils ont bougé et en fin d'appel | `net::voice::conn` : `the_voice_socket_has_enlarged_buffers`, `a_websocket_send_that_stalls_times_out`, `a_refused_udp_send_is_dropped_and_counted` ; `voice::sante::tests` |

### Périphériques audio

| Point | État avant | Correction | Test |
|---|---|---|---|
| Pertes des deux sens (casque débranché) | la perte d'un sens jetait celle de l'autre pendant la réouverture : un flux restait mort | pertes fusionnées, chacune numérotée par la génération du flux qui l'émet (la perte d'un flux déjà remplacé est ignorée) ; 200 ms de regroupement avant de rouvrir ; recul de 2 s après trois pertes rapprochées, pendant lequel les pertes de l'autre sens sont gardées et rouvertes avec les autres | `audio::io::backend::tests::losses_of_both_sides_are_merged`, `a_loss_of_the_other_side_during_the_wait_reopens_both`, `rapid_losses_back_off` |
| Erreurs du flux | seuls quatre genres d'erreur rouvraient le flux (service audio arrêté, périphérique pris en exclusif : flux mort, sans message) | toute erreur rouvre le flux, sauf sous-alimentation et refus de la priorité temps réel ; un échec de réouverture est réessayé toutes les 2 s | `audio::io::backend::tests::only_glitches_and_denied_priority_keep_the_stream` |
| Caméra qui ne livre plus d'images | image figée sans fin, sans message, aucune erreur de Windows | après 5 s sans image (relevés d'une seconde, trou de plus de 3 s ignoré), une réouverture ; un second blocage dans la minute éteint la caméra avec un message ; horodatages recalés sur la première image rouverte ; ouverture et signaux de Windows écrits dans partage.log | `voice::video::tests::a_camera_that_stops_sending_is_reopened_then_turned_off`, `a_camera_that_never_sends_is_turned_off_with_a_message`, `a_camera_that_comes_back_after_the_reopen_keeps_running`, `a_still_screen_is_never_reopened` |
| Sans micro, ou sans sortie | un sens qui ne s'ouvrait pas coupait aussi l'autre, pour tout l'appel | si au moins un sens demandé s'ouvre, l'autre est réessayé toutes les 2 s et son erreur montrée tout de suite ; si aucun ne s'ouvre, l'appel retente l'ouverture à 2, 5, puis 10 s, avec un seul message | `audio::io::backend::tests::a_partial_open_is_a_success_only_if_a_side_opens`, `voice::media::tests::partial_open_shows_its_error_at_once_and_recovery_is_reported`, `open_retries_are_spaced_2_5_10`, e2e `voice_call::a_failed_open_is_retried_and_clears_the_banner` |
| Périphérique choisi, absent puis revenu | le défaut de Windows servait jusqu'à la fin de l'appel | tant qu'un sens est en repli, le périphérique voulu est guetté toutes les 2 s et repris à son retour ; s'il est là mais ne se construit pas, le défaut reste en place et le retour n'est retenté qu'après 30 s, puis 1, 2, 4 et 8 min tant qu'il échoue (chaque essai coupe un instant le flux de repli) | à la main : débrancher puis rebrancher |
| Bandeau d'erreur audio | jamais effacé après le rétablissement ; une erreur d'un sens pouvait en effacer une autre | le fil publie un état : l'erreur du premier sens qui en a une (le micro d'abord), ou le rétablissement quand plus aucun n'en a ; l'appel relève l'erreur et le rétablissement ensemble, l'erreur l'emporte ; rien n'est republié à l'identique ; le journal dit le sens et le genre d'erreur, jamais le nom du périphérique | `audio::io::backend::tests::the_published_state_keeps_an_error_while_any_side_has_one`, `the_log_names_the_kind_of_error_never_the_device`, e2e `voice_call::an_error_then_a_recovery_show_then_clear_the_banner`, `a_new_error_after_a_recovery_keeps_the_banner` |
| Sortie seule sans périphérique (direct regardé, vidéo) | une ouverture à chaque image | une tentative, puis 2, 5, 10 s d'attente | `voice::clips::fiable_tests::no_output_is_not_reopened_every_frame` |
| Ouverture qui ne répond jamais (pilote figé) | appel muet sans message ; à la fermeture, le processus ne se terminait plus | attente de 10 s au plus, puis l'ouverture est abandonnée (le fil est laissé) ; arrêt du fil attendu 3 s au plus ; un changement de périphérique relance l'ouverture même si une autre est en cours ; fermeture du runtime au bout de 2 s ; au plus deux ouvertures abandonnées dont le fil n'est pas revenu : au-delà, l'ouverture échoue tout de suite sans créer de fil (un fil figé rend sa place en revenant) ; un fil laissé (ouverture abandonnée, fermeture sans réponse) a ses rappels coupés : il ne capte ni ne joue plus rien, même si un flux déjà lancé tourne encore ; message traduit | `session::tests::shutdown_is_bounded`, `audio::io::backend::tests::a_stuck_open_gives_up_after_the_wait_and_is_counted`, `audio::io::backend::tests::abandoned_opens_are_counted_until_their_thread_returns`, `audio::io::backend::tests::an_open_is_refused_without_a_thread_when_the_cap_is_reached`, `audio::io::backend::tests::an_open_that_answers_in_time_returns_its_thread`, `audio::io::backend::tests::callbacks_of_a_left_thread_produce_nothing` |
| Flux qui ne rappelle plus (attente sans fin de WASAPI) | jamais détecté : appel muet dans un sens jusqu'au départ | un compteur par rappel et par sens (une addition, rien d'autre sur le fil temps réel), relevé toutes les 2 s sous Windows : 4 s de silence tolérées pour un flux qui tournait, 8 s de grâce après une ouverture ou un relevé en retard (veille, fil de contrôle occupé), puis le sens muet est rouvert, à 8, 16 puis 30 s d'écart ; bandeau dès la deuxième réouverture, effacé au retour des rappels ; au plus trois lignes de journal par incident et un incident journalisé par minute et par sens, sans nom de périphérique ; ni repli de capture en boucle ni capture de processus concernés | `audio::io::backend::tests::a_running_side_that_goes_silent_is_reopened`, `a_fresh_side_gets_a_grace_before_its_first_callback`, `callbacks_keep_the_watch_quiet`, `a_side_that_stays_silent_is_reopened_less_and_less`, `callbacks_back_reset_the_backoff`, `a_late_check_restarts_the_watch`, `incidents_are_logged_once_a_minute`, `callbacks_are_counted_even_when_served_in_silence`, `a_stalled_side_is_reopened_and_shows_its_banner_from_the_second_time`, `the_silent_banner_clears_when_callbacks_return`, `a_running_stream_is_never_awaited_without_a_timeout` |
| Panique de `cpal` | arrêt de l'application en plein appel | chaque appel au pilote (ouverture, lecture du nom, configuration du flux, lancement) sous `panics::contain`, sans jamais y enfermer un verrou de Ferrocord : erreur « pilote audio », l'appel continue sans son | `audio::io::backend::tests::a_panic_in_the_driver_becomes_an_error` |
| Priorité des fils des flux audio | les rappels de capture et de lecture tournaient à priorité normale : craquements quand un jeu occupe tous les cœurs | chaque rappel s'inscrit à MMCSS « Pro Audio » à son premier appel (repli au plus `THREAD_PRIORITY_HIGHEST`, échec dit une fois dans le journal), de même la boucle du son d'une fenêtre partagée ; le fil de contrôle n'est pas élevé ; les discontinuités de capture (Xrun), les rappels de lecture servis en silence et les paquets jetés sont comptés dans `partage.log` | `platform::mmcss::tests::le_fil_est_eleve_sans_planter`, `audio::io::backend::tests::a_capture_xrun_is_counted_and_does_not_reopen` |
| Paquets reçus quand la sortie manque | file de lecture sans borne : les paquets s'accumulaient tant que la sortie ne rappelait pas | paquets sur une file bornée à 1 024 (environ 20 s d'une personne), jetés et comptés quand elle est pleine ; volume, muet et sons courts sur une file à part, jamais perdus | `voice::media::tests::the_packet_queue_is_bounded_and_commands_always_pass` |
| Son d'un partage | traité comme une voix : mono, passe-haut à 80 Hz, Opus VoIP à 64 kb/s | aucun étage de la voix ; encodeur Opus musique stéréo à 128 kb/s (CELT, sans FEC annoncée : une perte annoncée fait passer libopus en hybride) ; capture stéréo de bout en bout, voie centrale d'un 5.1 reprise dans les deux côtés | `audio::engine::tests::le_son_du_partage_garde_les_graves_et_la_stereo`, `voice::media::tests::the_share_sound_has_no_voice_stage_at_all`, `video::capture::sound::tests::a_mono_device_is_doubled_and_surround_keeps_the_dialogue` |
| Panne du son d'un partage | le son s'arrêtait pour de bon sans message (erreur de la boucle jamais relevée, repli `cpal` sans nouvel essai) | la tâche du direct relève l'erreur à chaque contrôle d'appareils, la dit une seule fois, ferme le son et le rouvre à 2, 4, 8, 16 puis 30 s ; le repli `cpal` réessaie lui-même toutes les 2 s tant qu'il n'a plus de flux | `voice::stream::tests::a_failure_is_told_once_and_reopened_with_a_growing_delay`, `a_stream_that_fails_after_opening_gives_a_message_then_a_reopening` |

### Vidéo envoyée

| Point | État avant | Correction | Test |
|---|---|---|---|
| Caméra coupée pendant l'ouverture de l'encodeur | le fil d'envoi annonçait sa taille directement à la connexion, après « caméra coupée » : la caméra restait annoncée et l'image figée chez les autres ; « coupée » pouvait aussi se perdre sur une file pleine | la tâche d'appel est seule source de l'état annoncé : le fil lui dit la taille (numéro de génération du `Sending`), elle ne la relaie que si cette caméra est encore la sienne ; « coupée » est servie par le bras `net.reserve()` de la boucle, sans perte et sans attente | `voice::call::tests::a_camera_turned_off_while_the_encoder_opens_is_never_announced_again`, `only_the_current_camera_is_announced` |
| Trou d'envoi (pas de clé de bout en bout avant le premier spectateur) | l'encodeur tournait à plein régime, une image clé par seconde jetée, une demande par image jetée | la connexion dit `VideoHeld(true)` une fois, une seule demande d'image clé par trou, puis `VideoHeld(false)` à l'arrivée de la clé ; pendant le trou, l'encodeur n'est plus nourri (l'aperçu local continue) | e2e `voice_video::trou_d_envoi_une_seule_demande_puis_reprise`, `voice::video::tests::a_held_send_feeds_no_encoder_and_resumes_on_a_key_frame_without_waiting` |
| Reprise après un trou | la première image clé attendait jusqu'à une seconde de plus (écart minimal entre deux images clés) | `VideoHeld(false)`, ou l'annonce de la vidéo après des images jetées (`KeyframeNow`), donne une image clé servie sans cet écart | idem, e2e `voice_video::annonce_apres_des_images_jetees_demande_une_image_cle_tout_de_suite`, `voice::video::tests::urgent_key_frame_skips_the_minimum_gap_but_an_ordinary_one_waits` |
| Image clé différée | la minuterie de répétition revenait à une période : la même image était redonnée à l'encodeur à chaque période jusqu'à la fin de l'écart | l'échéance est celle de l'écart minimal (`repeat_due`) | `voice::video::tests::the_deferred_key_frame_keeps_its_own_due_time`, `a_deferred_key_frame_does_not_double_the_images` |
| Contenu à 30 images/s pour 60 visées | débit moitié moindre que la cible (l'encodeur répartit son débit sur la cadence visée) | quand la cadence réelle reste sous les trois quarts de la cadence visée sur deux mesures de suite, avec peu d'images redonnées, le débit réglé est relevé (au plus le double) ; écart de plus de 20 % et un changement au plus toutes les 6 s | `voice::video::tests::a_content_at_30_images_for_60_is_tuned_up_with_hysteresis` |
| Encodeur logiciel ouvert sans panne | OpenH264 servait à pleine définition, sans message, pour tout le partage | traité comme un repli : palier ramené à 720p, message, matériel réessayé après 30 s puis toutes les 2 min, repris sur une image clé s'il s'ouvre | `voice::video::tests::a_software_encoder_opened_without_a_fallback_is_reported_and_the_hardware_retried`, `a_hardware_encoder_that_opens_is_not_reported_as_a_fallback` |
| Retard du décodage (à-coup de 300 ms) | file de 8 images : pleine, tout était jeté jusqu'à la prochaine image clé | file de 32 images ; images en retard décodées sans conversion (`Decoder::decode_skip`), chaîne de référence intacte ; file à 4 images ou plus pendant 2 s : qualité demandée à 50 (tuile visible seulement), rendue quand la file reste calme 30 s (délai doublé à chaque retour du retard) ; une image est montrée au moins toutes les 100 ms même en retard ; image clé demandée seulement si la file déborde | `voice::video::tests::a_300_ms_stall_of_the_decoder_asks_no_key_frame_and_catches_up`, `a_decoder_slower_than_the_stream_lowers_the_requested_quality_instead_of_asking_a_key_frame`, `a_decoder_slower_than_the_stream_still_shows_an_image_every_150_ms`, `a_passing_decoder_lag_lowers_the_quality_then_gives_it_back` |

### Identité

| Point | État avant | Correction | Test |
|---|---|---|---|
| `X-Discord-Locale` | langue du système, alors que l'interface en affiche une autre | langue choisie dans Ferrocord, figée pour la connexion | `net::identity::tests` |
| Sons et fichiers lus (`voice::clips`) | partaient vers le CDN sans `User-Agent` | `User-Agent` de la session | `voice::clips::fiable_tests` |
| Connexion par QR code | WebSocket sans `Accept-Language`, contrairement à la passerelle principale | même en-tête | `tests/remote_auth.rs` : `the_qr_socket_announces_what_the_main_gateway_announces` |
| Numéros de version | pouvaient vieillir sans que rien ne le dise | avertissement dans Paramètres › Avancés (relevé embarqué de plus de 56 jours, build de plus de 21 jours) | `net::identity::tests` |
| Identify ↔ `X-Super-Properties` | déjà : une seule structure sérialisée | aucune | e2e `identity::desktop_identity_is_the_same_on_the_gateway_the_api_and_the_cdn` |

## 2. Inventaire des en-têtes et des champs d'identité

Mode « bureau » (défaut sous Windows), compte utilisateur.

| Requête | `User-Agent` | Autres en-têtes d'identité | Jeton |
|---|---|---|---|
| API REST (toutes les routes, envoi de fichiers compris : un seul point de sortie, `rest::api_req`) | Electron de la session | `X-Super-Properties`, `X-Discord-Locale`, `X-Discord-Timezone`, `Accept-Language`, `Referer`, `Sec-CH-UA*`, `Sec-Fetch-*`, `Origin` hors GET et HEAD | `Authorization`, tel que saisi |
| Passerelle (WebSocket) | le même | `Origin`, `Accept-Language` ; Identify : mêmes propriétés que l'en-tête, plus `is_fast_connect` et `gateway_connect_reasons` | dans l'Identify et le Resume |
| Passerelle vocale (WebSocket) | le même | `Origin`, `Accept-Language` ; Identify vocal sans propriétés | jeton vocal seulement |
| Voix (UDP) | sans objet | aucun | aucun |
| CDN (images, émojis, autocollants, enregistrer une image, export) | le même | aucun | jamais |
| CDN (fichier joint enregistré par « Télécharger » : boîte « Enregistrer sous », écriture en flux dans un fichier voisin renommé à la fin, 512 Mio au plus) | le même | aucun | jamais |
| CDN (sons, messages vocaux, audio et vidéo joints) | le même | aucun | jamais |
| Connexion par QR code | le même | WebSocket : `Origin`, `Accept-Language` ; échange du ticket : comme l'API | aucun |
| Connexion par mot de passe (lot L106) | le même | comme l'API, plus `X-Fingerprint` (lu une fois dans `/experiments`) ; rejeu d'un défi : `X-Captcha-Key`, `X-Captcha-Rqtoken`, `X-Captcha-Session-Id` | aucun |
| Relevé des versions (une fois par jour) | le même | aucun | jamais |
| Mises à jour (GitHub) | `Ferrocord/<version>` (voulu) | aucun | jamais |
| Traduction (service choisi par l'utilisateur, plugin coupé par défaut) | `Ferrocord/<version>` | aucun | jamais |

Constats :

- aucun `User-Agent` de bibliothèque : reqwest n'en pose pas par défaut, et
  chaque client en reçoit un explicitement ; tungstenite n'en ajoute pas ;
- le préfixe `Bot ` n'est jamais ajouté par le code : il n'existe que si le
  jeton saisi le porte (compte de bot) ;
- le jeton ne part que vers l'API et les passerelles, sur des hôtes vérifiés ;
- les valeurs sont figées par connexion (`Identity`, partagée par la
  passerelle et l'API) : `User-Agent`, `client_launch_id`,
  `launch_signature`, langue ; `client_heartbeat_session_id` change toutes
  les 30 minutes, comme documenté, et l'Identify et l'en-tête lisent le même.

Écarts connus, laissés :

- **changement de mode d'identité sans redémarrage** : la passerelle et
  l'API suivent le nouveau mode à la reconnexion ; le CDN, le vocal et les
  sons gardent celui du lancement. Redémarrer après avoir changé de mode ;
- **compte de bot avec le mode bureau** : l'API et la passerelle restent en
  identité Ferrocord, mais le CDN et le vocal annoncent l'`User-Agent`
  d'Electron. Sans effet sur un compte utilisateur ;
- le `User-Agent` d'Electron part aussi vers `cdn.jsdelivr.net` (Twemoji) et
  `media.tenor.com` (GIF), sans jeton ni propriétés : invisible pour Discord.

## 3. Décisions

### `capabilities`, `presence`, `client_state` : non envoyés, aucun réglage

Relu sur docs.discord.food (« Gateway », « Gateway Events ») le 15 novembre
2026. Les trois champs sont **optionnels** dans l'Identify. La page décrit 17
bits de `capabilities` (0 à 16) et ne dit pas quelle valeur le client officiel
envoie ; son seul exemple (`1734653`, avec des propriétés factices) contient
les bits 17, 19 et 20, qui ne sont pas documentés.

Choix : ne rien envoyer, et ne pas écrire de réglage pour l'activer.

1. Chaque bit change la forme de ce que Discord renvoie (READY déshydraté,
   READY en deux temps, `read_state` et `user_guild_settings` versionnés,
   PASSIVE_UPDATE_V2, réactions groupées, réglages en protobuf seulement).
   Sans capture d'un vrai compte, la lecture ne peut pas être vérifiée, et un
   client qui demande des formes qu'il lit mal est moins fiable.
2. Une valeur partielle (les seuls bits que Ferrocord saurait lire) est une
   valeur qu'aucun client officiel n'envoie : elle distingue autant que
   l'absence du champ.
3. Un réglage désactivé, testé seulement contre un faux serveur écrit d'après
   la même page, ne prouverait rien de plus et laisserait du code mort
   capable de casser la session le jour où on l'active.

Ce qu'il faudrait pour le faire : une capture du READY d'un vrai compte pour
la valeur exacte du client officiel du moment ; la lecture du READY
déshydraté (`users`, `merged_members`) et de READY_SUPPLEMENTAL ; les états de
lecture et réglages de serveur versionnés ; PASSIVE_UPDATE_V2 ;
MESSAGE_REACTION_ADD_MANY ; `client_state` tenu à jour (versions par
serveur) ; les bits 17, 19 et 20 compris.

### Champ « client modifié »

docs.discord.food (« Client Properties ») documente `has_client_mods`
(booléen : le client porte des modifications, BetterDiscord par exemple) ;
ses trois exemples de client de bureau le donnent à `false`. La même page
décrit `launch_signature` : un UUID dont certains bits signalent des
modifications détectées (BetterDiscord, Vencord, OpenAsar, Shelter,
Moonlight…), à zéro pour un client non modifié.

Ferrocord envoie déjà `has_client_mods: false` et une `launch_signature` aux
bits de détection à zéro, à l'identique dans l'Identify et dans
`X-Super-Properties` (même structure). Rien à changer. Rien d'autre n'est
documenté à ce sujet : rien d'autre n'est envoyé.

Deux champs à signaler :

- `client_app_state` (focus de la fenêtre) est documenté et **absent** des
  propriétés de Ferrocord (choix du lot identité-bureau : l'exemple Windows
  de la page ne le contient pas non plus) ;
- `gateway_connect_reasons` est envoyé dans l'Identify mais ne figure pas
  dans le tableau de la page relue : à vérifier sur un vrai compte.

### Valeurs périmées

Les versions d'Electron et de Chromium ne se renouvellent que par une mise à
jour de Ferrocord ; le numéro de build est relevé une fois par jour. Un
avertissement apparaît dans Paramètres › Avancés quand elles vieillissent
(56 jours et 21 jours). Aucune requête n'a été ajoutée.

**À arbitrer par l'utilisateur** : le relevé quotidien (`GET
https://discord.com/login` et le manifeste des mises à jour, sans jeton, avec
l'`User-Agent` du client de bureau) est une requête que le client officiel ne
fait pas sous cette forme. Elle part au plus une fois par jour. La retirer
laisserait le numéro de build vieillir entre deux versions de Ferrocord ; la
garder ajoute une requête atypique. Non tranché par ce lot.

## 4. Rythme

| Flux | Déclencheur | Avant | Maintenant |
|---|---|---|---|
| Souscription au serveur (op 37) | salon affiché, défilement de la liste des membres | un seul serveur à la fois, 250 ms puis 1,5 s entre deux ; aucune rafale au démarrage | inchangé |
| Membres (op 8, op 14) | — | jamais envoyées | inchangé |
| Appel déjà en cours (op 13) | ouverture d'un MP ou d'un groupe ; READY | jamais envoyée | **une par conversation et par 30 s** ; après un READY, la conversation ouverte et 15 conversations récentes au plus, par le limiteur commun de la passerelle |
| Accusé de lecture | bas de la liste visible, fenêtre active | groupé, 3 s après la lecture | inchangé |
| « Marquer tout comme lu », « Marquer comme lu » d'un dossier de serveurs | commande de la palette, menu du dossier | une requête par serveur et une par conversation, lancées ensemble | **un seul accusé groupé** (par lots de 100) |
| Saisie (`/typing`) | frappe | au plus une par 8 s et par salon | inchangé |
| Présence (op 3) | jeu détecté, Rich Presence, inactivité | au moins 4 s entre deux : une application bavarde donnait une op 3 toutes les 4 s pile | **écart tiré entre 4 et 7 s** |
| Liste des jeux (`/games/detectable`) | connexion, une fois par jour | 60 s pile après la connexion ; redemandée à chaque READY après un échec | **60 à 90 s** ; **pas redemandée dans l'heure qui suit un échec** |
| Historique | ouverture d'un salon, défilement vers le haut | une demande à la fois par sens, une page par seconde au plus | inchangé |
| Navigation au clavier, touche maintenue | répétition du système | un salon (et son historique) par répétition, une trentaine par seconde | **4 par seconde au plus** ; un nouvel appui passe toujours |
| Cartes d'invitation | carte visible | jusqu'à 64 requêtes d'un coup | **4 en vol au plus**, les suivantes à mesure |
| Profil | ouverture d'une carte ou d'un MP (jamais au survol) | une fois par personne et serveur, 5 min de cache, jamais deux en vol | inchangé |
| Suppression d'une sélection | modération, après confirmation | jusqu'à 100 suppressions dos à dos | **pause tirée entre 0,35 et 0,9 s** entre deux |
| Export d'une conversation | clic « Exporter… » | 600 ms pile entre deux pages | 0,6 à 1,5 s |
| Images | à l'écran | 6 à la fois, dédupliquées, cache disque (écriture de fond sans `sync_all`, format FCI2 à longueur et empreinte : un fichier tronqué se relit comme absent), pause après un 429 | inchangé |
| Reprise vocale après session expirée | code 4006 ou 4009 | sans borne | 3 par 5 minutes |

Rythme des écritures sur la durée (lot L83), en plus des compartiments de
Discord :

| Flux | Règle | Effet |
|---|---|---|
| Garde anti-rafale (`net::garde`) | fenêtre glissante par genre : 15 messages en 30 s, le même texte dans 4 salons en 2 min, des invitations dans 4 salons en 15 min, 3 mentions de masse en 10 min, 7 MP ouverts en 15 min, 8 changements d'amis en 10 min, 5 refus de débit en 2 min | un avis non bloquant (une notification), au plus un par genre toutes les 3 minutes ; rien n'est retenu ni envoyé à Discord |
| Changements d'amis (ajout, acceptation, retrait, blocage, « ignorer ») | une file unique | **2 s fixes** entre deux changements, 6 s une fois 4 faits en 45 s, 60 s de pause après un refus de débit (même un 429 rejoué avec succès) ; un captcha vide la file (chaque action restante dit de faire la vérification dans l’application officielle) ; la notification dit combien d'actions attendent. Aucun hasard dans ces écarts |
| Pages d'historique vers le passé (`before`) | deux seaux à jetons communs à tous les salons | 3 pages d'un coup puis une par seconde, et 90 pages de réserve rendues à 30 par minute ; au-delà de 60 s d'attente, la page est refusée (« réessayer ») ; la première page d'un salon et les pages vers le présent restent libres ; l'export affiche le temps restant estimé |

Tests : `net::garde::tests`, `net::rest::relations::tests` (file d'amis),
`net::ratelimit::tests::history_pace_*`,
`net::rest::tests::history_pace_waits_its_turn_and_gives_the_place_back_when_cancelled`,
`state::export::tests::remaining_time_is_estimated_from_progress_and_elapsed`.

Tests : `state::store_relations::tests::mark_all_read_is_one_grouped_ack`,
`net::games::tests::gate_sends_on_change_with_a_gap`,
`state::activity::tests::a_failed_list_is_not_asked_again_at_every_ready`,
`ui::keys::tests::a_held_key_does_not_race_through_channels`,
`state::invites::tests::only_a_few_invites_are_asked_at_once`,
e2e `fiable::selected_messages_are_not_deleted_back_to_back`.

Laissés tels quels : les délais fixes qui suivent un geste (3 s avant un
accusé, 8 s entre deux `/typing`, 1,5 s entre deux op 37 pendant un
défilement) : leur instant dépend du geste, pas d'une horloge ; plusieurs
accusés à la même échéance quand plusieurs vues sont ouvertes ; les pièces
jointes d'un export, téléchargées une à une sans pause.

## 5. Extras : ce qui part vers Discord sans geste immédiat

Repère : le dépôt public de Vencord refuse les « selfbots or API spam
(animated status, message pruner, auto reply, nitro snipers, etc) », ainsi
que FakeDeafen et FakeMute ; son plugin NoTrack, obligatoire, coupe la
télémétrie.

Absents du code (cherchés) : statut animé ou programmé, réponse automatique,
réactions en série, envoi répété, changement automatique d'avatar ou de
pseudo, faux état du micro ou du casque (l'op 4 porte toujours l'état réel),
progression automatique de quête (`/heartbeat`, `/video-progress` jamais
appelés), envoi automatique d'un message programmé.

| Fonction | Ce qui part | Rythme | Déclencheur | Défaut | Classement |
|---|---|---|---|---|---|
| Messages programmés | un `POST` de message | un par clic | l'échéance n'affiche qu'un rappel ; l'envoi demande un clic | activé | sans risque |
| Brouillons, journal des messages, mots-clés, recherche locale, onglets, zoom, thèmes | rien | — | — | variable | sans risque |
| Traduction | rien vers Discord (service choisi par l'utilisateur) | un par clic | clic | coupé | sans risque |
| Quêtes | liste, acceptation, récompense | sur geste ; liste relue si plus de 5 min à l'ouverture de la page | clic | — | sans risque |
| Progression des quêtes (0.1.13) | `POST …/heartbeat` (1/min tant que le jeu tourne), `…/video-progress` (toutes les 10 s lues) | activité réelle seulement | jeu détecté, vidéo en lecture | **coupé** | à connaître : requêtes du client officiel, envoyées sans ses empreintes de programme |
| Accusés de lecture | `POST …/ack` | 3 s après lecture, groupés | lecture à l'écran | activé | sans risque (le client officiel fait de même) |
| Saisie | `POST …/typing` | une par 8 s | frappe | activé | sans risque |
| Inactivité automatique | op 3 `idle`, `afk: true`, puis retour | à 10 min sans saisie, et au retour | horloge locale de dernière saisie | toujours | sans risque (le client officiel fait de même) |
| Jeu détecté | op 3 avec le jeu ; `GET /games/detectable` une fois par jour | à chaque changement de jeu, 4 à 7 s au moins entre deux | relevé local des programmes toutes les 20 s | activé (réglage Discord « afficher le jeu ») | sans risque |
| Rich Presence locale | op 3 avec l'activité donnée par une application locale | 4 à 7 s au moins entre deux | l'application tierce | activé | **à surveiller** : une application qui change son activité sans arrêt fait partir une op 3 toutes les 4 à 7 s, soit le rythme d'un statut animé. Le limiteur le borne, mais c'est l'application qui décide |
| Mode discret | **retient** `/typing` et les accusés automatiques (accusé au clic) ; ne change ni la présence ni le chargement | — | réglage | coupé | **à surveiller**, à laisser coupé par défaut : l'absence de ces signaux n'est pas une requête, mais un compte qui lit sans jamais accuser ni écrire « en train d'écrire » s'écarte du profil ordinaire |
| Suppression d'une sélection | `DELETE` de message, un par un | jusqu'à 100, pause de 0,35 à 0,9 s | sélection et confirmation, permission de gérer les messages | — | **à surveiller** : c'est la forme d'un « message pruner », même déclenché à la main. Recommandation : abaisser le plafond à 25 par geste pour un compte utilisateur |
| « Marquer tout comme lu » | `POST /read-states/ack-bulk` | une requête par 100 salons | commande de la palette | — | sans risque depuis ce lot |
| Export d'une conversation | `GET` d'historique en série, pièces jointes sur demande | une page par 0,6 à 1,5 s, 1000 pages au plus | clic | activé | **à surveiller** : 1000 pages, c'est 50 000 messages lus d'affilée, ce qu'aucun usage ordinaire ne produit. Recommandation : plafond par défaut à 200 pages, le reste sur confirmation |
| Cartes d'invitation | `GET /invites/{code}` | 4 en vol | carte visible | — | sans risque |
| Relevé des versions | deux `GET` sans jeton | une fois par jour | connexion | activé en mode bureau | **à désactiver par défaut ?** voir « Valeurs périmées » : à arbitrer |
| Reprise vocale | op 4 | 3 par 5 min | session vocale expirée | — | sans risque depuis ce lot |
| Enregistrement d'appel, incrustation, égaliseur | rien | — | — | coupés ou locaux | sans risque |

Aucune fonction n'a été retirée ni désactivée par ce lot. Les trois
recommandations (plafond de suppression, plafond d'export, relevé des
versions) sont soumises à l'utilisateur.

## 6. Ce qui distingue encore Ferrocord du client officiel

Par importance décroissante. Aucun de ces points n'est masqué par ce lot.

| # | Signal | État | Pourquoi |
|---|---|---|---|
| 1 | **Empreinte TLS et HTTP/2** : rustls et hyper ne négocient pas comme Chromium (suites, extensions, ordre, réglages HTTP/2, ordre des pseudo-en-têtes). Visible dès la première connexion, avant toute requête | volontairement non traité | imiter une empreinte est un contournement de détection : refusé. C'est le signal le plus net, et il contredit l'`User-Agent` annoncé |
| 2 | **Ordre et casse des en-têtes HTTP**, `Accept: */*`, absence de cookies (`__dcfduid`, `__sdcfduid`, `__cf_bm`), de `X-Debug-Options`, `X-Installation-ID`, `X-Context-Properties` | non traité | l'ordre tient à la bibliothèque (même famille que le point 1) ; les cookies et en-têtes de contexte ne sont pas documentés assez précisément pour être reproduits sans les inventer |
| 3 | **Télémétrie absente** (`/science`, métriques) | volontairement non traité | pas de fausse télémétrie. L'absence n'a rien de rare : le plugin NoTrack de Vencord la coupe pour tous ses utilisateurs |
| 4 | **Identify sans `capabilities`, `presence` ni `client_state`**, compression du transport en `zlib-stream` (celle du client officiel du moment n'a pas été vérifiée) | volontairement non traité | voir « Décisions » : change la forme de tout ce qui est reçu, invérifiable sans vrai compte |
| 5 | **Profil de trafic au démarrage** : le client officiel fait des dizaines de requêtes que Ferrocord ne fait pas (expériences, bibliothèque, facturation, boutique…) et charge ses scripts | non traité | les faire sans s'en servir serait du trafic factice |
| 6 | **Relevé quotidien des versions** : `GET /login` sans en-têtes de navigation | à arbitrer | voir « Valeurs périmées » |
| 7 | **Numéros de version** qui vieillissent entre deux versions de Ferrocord | traité en partie | avertissement ; le build est relevé chaque jour |
| 8 | `client_app_state` absent ; `gateway_connect_reasons` non confirmé par la page relue | à vérifier sur un vrai compte | une capture trancherait |
| 9 | **Langue** : `X-Discord-Locale` suit Ferrocord, pas la langue enregistrée dans les réglages Discord du compte ; `Accept-Language` suit le système | traité en partie | cohérent au sein de Ferrocord ; peut différer du compte |
| 10 | **Mode d'identité changé sans redémarrage**, compte de bot en mode bureau | laissé, documenté | voir l'inventaire |
| 11 | **Rythmes** : heartbeats, accusés, saisie, présence | traité | gigue et bornes ; les valeurs exactes du client officiel ne sont pas connues |
| 12 | **Fonctions que le client officiel n'a pas** : export en série, suppression par sélection, mode discret | à surveiller | voir « Extras » |

## 7. Prouvé, et ce qui ne peut pas l'être ici

Prouvé par test contre le faux serveur local : tout le tableau d'audit
(reconnexions, reprises, attentes, nouveaux essais, mémoire des refus,
redirections, absence du jeton dans ce qui se journalise, session ordinaire
sans aucun refus, pause entre les suppressions), l'égalité de l'identité
entre la passerelle, l'API et le CDN, et les bornes de rythme.

À vérifier sur un vrai compte, et seulement là :

- qu'une reprise après veille donne RESUMED et non un READY neuf ;
- que la fermeture 4000 côté client garde bien la session ;
- le compteur de Paramètres › Avancés après une journée d'usage : 4xx et 429
  attendus à zéro ; tout autre chiffre désigne une requête à corriger ;
- que Discord accepte un Identify sans `capabilities` sans changer de
  comportement (c'est le cas aujourd'hui dans l'usage, non garanti) ;
- `gateway_connect_reasons`, `client_app_state` ;
- que `X-Discord-Locale` différent de la langue du compte ne change rien aux
  textes renvoyés ;
- que la mémoire des refus (403, 404) ne masque pas trop longtemps un droit
  tout juste accordé (elle est vidée par toute écriture réussie).
