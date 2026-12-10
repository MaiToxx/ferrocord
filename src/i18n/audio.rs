//! Textes de la page « Voix et vidéo » (lot V5). Module enfant de `table`,
//! mêmes macros.

/// Textes constants.
pub mod t {
    use super::super::super::Text;

    texts! {
        PAGE_VOICE = "Voix et vidéo", "Voice & Video";
        LOCAL_TIP = "Réglages de cet ordinateur (fichier local.toml)\u{a0}: Discord ne les synchronise pas.", "Settings of this computer (local.toml file): Discord doesn't sync them.";
        SEC_VOICE = "Paramètres vocaux", "Voice settings";
        INPUT_DEVICE = "Périphérique d'entrée", "Input device";
        INPUT_DEVICE_TIP = "Micro utilisé dans les salons vocaux et les appels. «\u{a0}Par défaut\u{a0}» suit celui de Windows, même s'il change pendant un appel.", "Microphone used in voice channels and calls. “Default” follows the Windows one, even if it changes during a call.";
        OUTPUT_DEVICE = "Périphérique de sortie", "Output device";
        OUTPUT_DEVICE_TIP = "Casque ou haut-parleurs. «\u{a0}Par défaut\u{a0}» suit celui de Windows, même s'il change pendant un appel.", "Headset or speakers. “Default” follows the Windows one, even if it changes during a call.";
        DEFAULT_DEVICE = "Par défaut (Windows)", "Default (Windows)";
        LOADING_DEVICES = "Recherche des périphériques…", "Looking for devices…";
        REFRESH = "Actualiser la liste", "Refresh list";
        INPUT_VOLUME = "Volume d'entrée", "Input volume";
        INPUT_VOLUME_TIP = "Amplifie ou atténue le micro avant tout traitement.", "Boosts or lowers the microphone before any processing.";
        OUTPUT_VOLUME = "Volume de sortie", "Output volume";
        SOUNDBOARD_VOLUME = "Volume du tableau de sons", "Soundboard volume";
        SOUNDBOARD_VOLUME_TIP = "Volume des sons du tableau que vous entendez, en plus de celui de leur auteur.", "Volume of the soundboard sounds you hear, on top of the sender's own volume.";
        OUTPUT_VOLUME_TIP = "Volume de tout ce que vous entendez dans les appels.", "Volume of everything you hear in calls.";
        SEC_TEST = "Test du micro", "Mic test";
        TEST_TIP = "Parlez\u{a0}: vous vous entendez, avec le volume, la sensibilité et le traitement choisis. Le test s'arrête quand vous quittez cette page.", "Talk: you hear yourself, with the chosen volume, sensitivity and processing. The test stops when you leave this page.";
        TEST_START = "Vérifier", "Let's check";
        TEST_STOP = "Arrêter le test", "Stop testing";
        METER_IDLE = "Lancez le test du micro pour voir son niveau.", "Start the mic test to see its level.";
        SEC_MODE = "Mode de saisie", "Input mode";
        MODE = "Mode", "Mode";
        MODE_TIP = "Détection de la voix\u{a0}: le micro s'ouvre quand vous parlez. Appui pour parler\u{a0}: seulement touche enfoncée.", "Voice activity: the mic opens when you talk. Push to talk: only while the key is held.";
        MODE_VOICE = "Détection de la voix", "Voice activity";
        MODE_PTT = "Appui pour parler", "Push to talk";
        AUTO_THRESHOLD = "Déterminer automatiquement la sensibilité", "Automatically determine input sensitivity";
        AUTO_THRESHOLD_TIP = "Le seuil suit le bruit de fond de la pièce.", "The threshold follows the room's background noise.";
        THRESHOLD = "Sensibilité", "Input sensitivity";
        THRESHOLD_TIP = "Niveau au-dessus duquel le micro s'ouvre. La barre montre le niveau du micro pendant le test.", "Level above which the mic opens. The bar shows the mic level during the test.";
        PTT_KEY = "Raccourci", "Shortcut";
        PTT_KEY_TIP = "Touche ou bouton de souris (milieu, latéraux) à maintenir pour parler. Les autres touches de modification tenues en même temps ne gênent pas. Un jeu lancé en administrateur peut cacher la touche à Ferrocord.", "Key or mouse button (middle, side) to hold down to talk. Other modifier keys held at the same time do not matter. A game running as administrator may hide the key from Ferrocord.";
        PTT_KEY2 = "Second raccourci", "Second shortcut";
        PTT_KEY2_TIP = "Une seconde touche ou un second bouton pour parler, l'un ou l'autre suffit.", "A second key or button to talk with, either one works.";
        PTT_WINDOW_ONLY = "Ne marche que quand Ferrocord a le clavier.", "Only works while Ferrocord has the keyboard.";
        PTT_NONE = "Aucune touche", "No key";
        PTT_SET = "Choisir la touche", "Record key";
        PTT_WAITING = "Appuyez sur une touche ou un bouton de souris… (Échap\u{a0}: annuler)", "Press a key or a mouse button… (Esc: cancel)";
        PTT_CLEAR = "Retirer", "Remove";
        PTT_RELEASE = "Délai de relâchement", "Release delay";
        GLOBAL_KEYS = "Raccourcis vocaux depuis toute application", "Voice shortcuts from any application";
        GLOBAL_KEYS_TIP = "Pendant un appel, les raccourcis du micro, du casque, du mode d'entrée, du mode streamer et du tableau de sons marchent aussi quand Ferrocord n'est pas au premier plan, ainsi que la voix prioritaire et l'appui-pour-couper. Ces touches restent transmises aux autres applications\u{a0}: Ferrocord ne les retire à personne. Pendant qu'un appel sonne, «\u{a0}Répondre\u{a0}» et «\u{a0}Refuser\u{a0}» marchent aussi\u{a0}; leurs combinaisons avec Ctrl, Alt ou une touche de fonction sont alors retirées aux autres applications.", "During a call, the shortcuts for mute, deafen, input mode, streamer mode and the soundboard also work when Ferrocord is in the background, as do priority speaker and push to mute. These keys are still passed on to other applications: Ferrocord takes them from nobody. While a call is ringing, Answer and Decline work too; their combinations with Ctrl, Alt or a function key are then taken away from other applications.";
        WARN_SILENT_MIC = "Avertir quand le micro n'envoie aucun son", "Warn when the microphone sends no sound";
        WARN_SILENT_MIC_TIP = "Pendant un appel, un bandeau apparaît si le micro, ouvert, ne capte que du silence numérique pendant 5\u{a0}secondes (micro coupé sur le casque ou dans Windows, mauvais périphérique). Une seule fois par appel\u{a0}; jamais micro coupé ni casque coupé.", "During a call, a banner appears if the open microphone only picks up digital silence for 5 seconds (microphone muted on the headset or in Windows, wrong device). Once per call; never while muted or deafened.";
        SEC_DUCK = "Atténuation des autres applications", "Attenuating other applications";
        DUCK = "Atténuation", "Attenuation";
        DUCK_TIP = "Pendant un appel, baisse le volume des autres applications (musique, jeu…) de ce pourcentage pendant la parole (selon les cases ci-dessous), puis le rétablit environ une seconde après. 0\u{a0}%\u{a0}: aucune atténuation. Ferrocord n'est jamais baissé\u{a0}; les volumes sont rendus à la fin de l'appel, et au lancement suivant si Ferrocord s'est arrêté en route.", "During a call, lowers the volume of other applications (music, games…) by this percentage during speech (depending on the options below), then restores it about a second later. 0%: no attenuation. Ferrocord itself is never lowered; volumes are restored when the call ends, and at the next launch if Ferrocord stopped halfway.";
        DUCK_ME = "Quand je parle", "When I speak";
        DUCK_ME_TIP = "Baisse les autres applications dès que votre micro envoie votre voix.", "Lowers other applications as soon as your microphone sends your voice.";
        DUCK_OTHERS = "Quand les autres parlent", "When others speak";
        DUCK_OTHERS_TIP = "Baisse les autres applications dès que quelqu'un d'autre parle dans l'appel.", "Lowers other applications as soon as someone else speaks in the call.";
        EXTRA_CODECS = "Recevoir la vidéo en VP9 et AV1 (expérimental)", "Receive VP9 and AV1 video (experimental)";
        EXTRA_CODECS_TIP = "Annonce aux appels et aux directs que cet ordinateur décode aussi VP9 et AV1, avec les extensions vidéo de Windows. Les autres peuvent alors envoyer une image plus nette à débit égal. Vaut à partir du prochain appel. À couper si une vidéo reste noire.", "Tells calls and streams that this computer also decodes VP9 and AV1, using the Windows video extensions. Others can then send a sharper picture at the same bitrate. Applies from the next call. Turn it off if a video stays black.";
        EXTRA_CODECS_NONE = "Windows n'a ni les «\u{a0}Extensions vidéo VP9\u{a0}» ni l'«\u{a0}Extension vidéo AV1\u{a0}» (Microsoft Store)\u{a0}: seuls H.264 et VP8 seront reçus.", "Windows has neither the VP9 Video Extensions nor the AV1 Video Extension (Microsoft Store): only H.264 and VP8 will be received.";
        PTT_RELEASE_TIP = "Le micro reste ouvert ce temps après le relâchement de la touche, pour ne pas couper la fin des mots.", "The mic stays open this long after the key is released, so word endings aren't cut off.";
        SEC_PROCESSING = "Traitement de la voix", "Voice processing";
        NOISE = "Suppression du bruit", "Noise suppression";
        NOISE_TIP = "Retire les bruits de fond (ventilateur, clavier, rue) en gardant la voix.", "Removes background noise (fan, keyboard, street) while keeping your voice.";
        PROCESSING_FALLBACK = "Annulation de l'écho\u{a0}: version légère (repli).", "Echo cancellation: light version (fallback).";
        NOISE_NEEDS_PLUGIN = "Dans cette version légère, la suppression du bruit demande le plugin «\u{a0}Suppression de bruit RNNoise\u{a0}».", "In this light version, noise suppression needs the “RNNoise noise suppression” plugin.";
        ECHO = "Annulation de l'écho", "Echo cancellation";
        ECHO_TIP = "Empêche les autres de s'entendre quand votre micro reprend vos haut-parleurs.", "Stops others from hearing themselves when your mic picks up your speakers.";
        AGC = "Contrôle automatique du gain", "Automatic gain control";
        AGC_TIP = "Ramène votre voix à un niveau régulier, ni trop faible ni saturé.", "Keeps your voice at a steady level, neither too quiet nor clipping.";
        SEC_VIDEO = "Vidéo", "Video";
        CAMERA = "Caméra", "Camera";
        CAMERA_TIP = "Caméra allumée par le bouton de la caméra d'un appel. «\u{a0}Par défaut\u{a0}»\u{a0}: la première que Windows propose\u{a0}; elle remplace aussi une caméra débranchée.", "Camera turned on by the camera button of a call. “Default”: the first one Windows offers; it also replaces an unplugged camera.";
        VIDEO_TEST = "Tester la vidéo", "Test video";
        VIDEO_TEST_STOP = "Arrêter la vidéo", "Stop video";
        VIDEO_TEST_TIP = "La caméra ne s'allume que pendant le test\u{a0}: rien n'est envoyé, et elle s'éteint quand vous quittez cette page.", "The camera is only on during the test: nothing is sent, and it turns off when you leave this page.";
        VIDEO_EFFECTS_NOTE = "Pas de flou ni d'image d'arrière-plan dans Ferrocord. Sur un PC dont la caméra propose les Effets Windows Studio, ils se règlent dans les paramètres de Windows (Bluetooth et appareils, Caméras).", "Ferrocord has no background blur or image. On a PC whose camera offers Windows Studio Effects, they are set in Windows settings (Bluetooth & devices, Cameras).";
        VIDEO_IDLE = "Lancez le test pour voir l'image de votre caméra.", "Start the test to see your camera's picture.";
        VIDEO_STARTING = "Allumage de la caméra…", "Turning the camera on…";
        CAMERA_PREVIEW = "Toujours afficher un aperçu avant d'allumer la caméra", "Always preview video before turning on the camera";
        CAMERA_PREVIEW_TIP = "Le bouton de la caméra ouvre d'abord l'aperçu\u{a0}: l'image ne part qu'après «\u{a0}Allumer la caméra\u{a0}».", "The camera button opens the preview first: video is only sent after “Turn on camera”.";
        SEC_SHARE = "Partage d'écran", "Screen share";
        SHARE_QUALITY = "Qualité par défaut", "Default quality";
        SHARE_QUALITY_TIP = "Définition et images par seconde proposées d'abord dans la fenêtre de partage\u{a0}; elles restent modifiables à chaque partage.", "Resolution and frame rate offered first in the share window; you can still change them for each share.";
        SHARE_SOUND = "Partager le son par défaut", "Share sound by default";
        SHARE_SOUND_TIP = "«\u{a0}Partager le son\u{a0}» est coché d'avance dans la fenêtre de partage (écrans et fenêtres).", "“Share sound” is ticked in advance in the share window (screens and windows).";
        SHARE_OUTPUT = "Son d'un écran partagé", "Sound of a shared screen";
        SHARE_OUTPUT_TIP = "Ce qui part avec un écran. «\u{a0}Tout l'ordinateur\u{a0}» capte le son de toutes les sorties sauf Ferrocord. Avec un mélangeur (Timbre, Voicemeeter…), choisissez la sortie où il envoie le son à partager\u{a0}: sinon le même son part plusieurs fois. Une fenêtre partagée garde le son de son application.", "What goes out with a screen. “Whole computer” captures every output except Ferrocord. With a mixer (Timbre, Voicemeeter…), pick the output it sends the sound to share to: otherwise the same sound goes out several times. A shared window keeps the sound of its app.";
        SHARE_OUTPUT_ALL = "Tout l'ordinateur (sauf Ferrocord)", "Whole computer (except Ferrocord)";
        ERR_NO_INPUT = "Aucun micro disponible.", "No microphone available.";
        ERR_MIC_PRIVACY = "Windows bloque l'accès au micro. Ouvrez Paramètres > Confidentialité et sécurité > Microphone, activez «\u{a0}Accès au microphone\u{a0}» et «\u{a0}Autoriser les applications de bureau à accéder à votre microphone\u{a0}», puis rejoignez de nouveau.", "Windows is blocking microphone access. Open Settings > Privacy & security > Microphone, turn on “Microphone access” and “Let desktop apps access your microphone”, then join again.";
        ERR_INPUT_GONE = "Le micro choisi est absent\u{a0}: celui par défaut de Windows le remplace.", "The chosen microphone is unavailable: the Windows default replaces it.";
        ERR_OUTPUT_GONE = "La sortie choisie est absente\u{a0}: celle par défaut de Windows la remplace.", "The chosen output is unavailable: the Windows default replaces it.";
        ERR_NO_OUTPUT = "Aucune sortie audio disponible.", "No audio output available.";
        ERR_DRIVER_PANIC = "Le pilote audio a rencontré une erreur\u{a0}: ce périphérique n'a pas pu être ouvert.", "The audio driver hit an error: this device couldn't be opened.";
        ERR_OPEN_TIMEOUT = "Les périphériques audio ne répondent pas.", "The audio devices aren't responding.";
        ERR_INPUT_SILENT = "Le micro ne répond plus\u{a0}: nouvel essai en cours.", "The microphone isn't responding: trying again.";
        ERR_OUTPUT_SILENT = "La sortie audio ne répond plus\u{a0}: nouvel essai en cours.", "The audio output isn't responding: trying again.";
    }
}

/// Textes à paramètres.
pub mod f {
    use super::super::super::{fill::fill, Lang};

    templates! {
        default_named(name) = "Par défaut (Windows)\u{a0}: {name}", "Default (Windows): {name}";
        unplugged(name) = "{name} (débranché)", "{name} (unplugged)";
        global_unsuitable(action) = "«\u{a0}{action}\u{a0}» reste limité à la fenêtre\u{a0}: aucune touche valable n'est réglée pour ce raccourci.", "“{action}” stays limited to the window: no usable key is set for this shortcut.";
        global_mouse(action) = "«\u{a0}{action}\u{a0}»\u{a0}: les boutons de souris agissent pendant un appel.", "“{action}”: mouse buttons act during a call.";
        global_refused(action) = "«\u{a0}{action}\u{a0}» reste limité à la fenêtre\u{a0}: une autre application utilise déjà ce raccourci.", "“{action}” stays limited to the window: another application already uses this shortcut.";
        db(n) = "{n}\u{a0}dB", "{n} dB";
        ms(n) = "{n}\u{a0}ms", "{n} ms";
        lost_input(name) = "Micro débranché ({name})\u{a0}: celui par défaut de Windows le remplace.", "Microphone unplugged ({name}): the Windows default replaces it.";
        lost_output(name) = "Sortie débranchée ({name})\u{a0}: celle par défaut de Windows la remplace.", "Output unplugged ({name}): the Windows default replaces it.";
        unsupported(format) = "Format audio non pris en charge\u{a0}: {format}", "Unsupported audio format: {format}";
        audio_error(reason) = "Erreur audio\u{a0}: {reason}", "Audio error: {reason}";
    }
}
