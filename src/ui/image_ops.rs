//! Copier et enregistrer une image (lot VID) : depuis la visionneuse et le
//! menu contextuel d'une image du fil.
//!
//! Le dessin n'a pas accès à l'application : la demande est déposée dans la
//! mémoire d'egui ([`ask`]) et exécutée à la fin de l'image
//! ([`App::image_ops_tick`]). Le fichier d'origine est alors téléchargé (un
//! geste de l'utilisateur, hôtes de Discord seulement, taille bornée par
//! `net::cdn`), hors du fil d'interface, puis décodé et posé dans le
//! presse-papiers, ou écrit là où la boîte « Enregistrer sous » le dit. Le
//! résultat revient par la même mémoire et devient une notification.

use super::viewer::ViewSrc;
use super::App;
use crate::i18n::table::messages::{f as mf, t as mt};
use crate::i18n::{t as tx, Text};
use crate::theme::{icons::Icon, Tokens};
use eframe::egui::{self, Id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    Copy,
    Save,
    /// Fichier joint (pas une image) : boîte « Enregistrer sous », puis téléchargement en flux.
    Download,
}

/// Fichier joint plus gros : refusé (au-dessus de la limite d'envoi de Discord).
const MAX_ATTACHMENT: u64 = 512 << 20;

/// Destination choisie dans la boîte « Enregistrer sous » : le téléchargement peut partir.
#[derive(Clone, Debug)]
struct Chosen {
    url: String,
    name: String,
    path: std::path::PathBuf,
}

fn chosen() -> Id {
    Id::unique("images-destinations")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Ask {
    op: Op,
    url: String,
    name: String,
}

/// Ce qu'un travail terminé dit à l'utilisateur.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Done {
    Ok(Text),
    /// Texte déjà composé (nom du fichier compris).
    Said(String),
    Failed(String),
}

/// L'enregistrement existe sur cette plateforme (boîte de dialogue native).
pub(super) const CAN_SAVE: bool = cfg!(windows);

fn asks() -> Id {
    Id::unique("images-demandes")
}

fn dones() -> Id {
    Id::unique("images-résultats")
}

/// Adresse du fichier à copier ou enregistrer : l'original s'il est chez
/// Discord (pièce jointe), sinon la copie de son proxy (image d'un embed :
/// le site tiers n'est jamais contacté).
pub(super) fn source<'a>(fetch: &'a str, original: &'a str) -> &'a str {
    if crate::net::cdn::served_by_discord(original) { original } else { fetch }
}

/// Demande la copie ou l'enregistrement de l'image à `url`.
pub(super) fn ask(ctx: &egui::Context, op: Op, url: &str, name: &str) {
    let a = Ask { op, url: url.to_string(), name: name.to_string() };
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Ask>>(asks()).push(a));
    ctx.request_repaint();
}

fn done(ctx: &egui::Context, d: Done) {
    ctx.data_mut(|m| m.get_temp_mut_or_default::<Vec<Done>>(dones()).push(d));
    ctx.request_repaint();
}

/// Menu contextuel d'une image du fil.
pub(super) fn menu(ui: &mut egui::Ui, t: &Tokens, src: &ViewSrc<'_>) {
    let lang = crate::i18n::language();
    let url = source(src.fetch, src.original);
    if super::menu::item(ui, t, mt::COPY_IMAGE.get(lang), Some(Icon::Copy), false).clicked() {
        ask(ui.ctx(), Op::Copy, url, src.name);
    }
    if CAN_SAVE && super::menu::item(ui, t, mt::SAVE_IMAGE.get(lang), Some(Icon::Download), false).clicked() {
        ask(ui.ctx(), Op::Save, url, src.name);
    }
    super::menu::separator(ui, t);
    if super::menu::item(ui, t, tx::COPY_IMAGE_LINK.get(lang), Some(Icon::Link), false).clicked() {
        ui.ctx().copy_text(src.original.to_string());
    }
    if super::menu::item(ui, t, mt::OPEN_LINK.get(lang), Some(Icon::ArrowRight), false).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(src.original));
    }
}

/// Nom de fichier proposé : celui de l'image, sans rien qui sorte du dossier
/// choisi ; l'extension vient du contenu si le nom n'en a pas.
pub(super) fn file_name(name: &str, bytes: &[u8]) -> String {
    // Noms réservés de Windows (`CON.png`…) écartés avant l'extension : `_CON.png`.
    let base = crate::platform::save::safe_file_name(name, "image");
    let ext = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::Jpeg) => "jpg",
        Ok(image::ImageFormat::WebP) => "webp",
        Ok(image::ImageFormat::Gif) => "gif",
        _ => return base,
    };
    let known = base.rsplit_once('.').is_some_and(|(_, e)| ["png", "jpg", "jpeg", "webp", "gif"].contains(&e.to_ascii_lowercase().as_str()));
    if known { base } else { format!("{base}.{ext}") }
}

/// Côté et surface d'une image copiée, au plus : une photo de 50 millions
/// de points ou un panorama passent. Le fichier d'origine n'a pas la borne
/// des images affichées (`images::decode::MAX_SIDE`) ; sans aucune, un
/// fichier de quelques octets annonce une image qui en réserve des centaines
/// de Mo, plusieurs fois (décodage, conversion, presse-papiers).
const COPY_MAX_SIDE: u32 = 16_384;
const COPY_MAX_PIXELS: u64 = 64_000_000;

/// Image décodée (première image d'une animation), prête pour le
/// presse-papiers. `None` : illisible, plus grande que [`COPY_MAX_SIDE`] ou
/// [`COPY_MAX_PIXELS`], ou panique du décodeur (contenue : le fichier vient
/// d'un tiers).
pub(super) fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    crate::panics::contain(|| decode_unguarded(bytes)).flatten()
}

fn decode_unguarded(bytes: &[u8]) -> Option<egui::ColorImage> {
    use image::ImageDecoder;
    #[cfg(test)]
    if bytes == crate::images::decode::PANIC_TRIGGER {
        panic!("décodeur de test");
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(COPY_MAX_SIDE);
    limits.max_image_height = Some(COPY_MAX_SIDE);
    limits.max_alloc = Some(COPY_MAX_PIXELS * 4 + (8 << 20));
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    // Vérifié ici, avant que le décodeur ne réserve la place des points.
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > COPY_MAX_SIDE || h > COPY_MAX_SIDE || u64::from(w) * u64::from(h) > COPY_MAX_PIXELS {
        return None;
    }
    let img = image::DynamicImage::from_decoder(decoder).ok()?.into_rgba8();
    let size = [usize::try_from(img.width()).ok()?, usize::try_from(img.height()).ok()?];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// Clic droit sur un fichier joint : enregistrer, copier le lien, ouvrir le lien.
pub(super) fn file_menu(ui: &mut egui::Ui, t: &Tokens, url: &str, name: &str) {
    let lang = crate::i18n::language();
    if CAN_SAVE && super::menu::item(ui, t, mt::FILE_SAVE.get(lang), Some(Icon::Download), false).clicked() {
        ask(ui.ctx(), Op::Download, url, name);
    }
    if super::menu::item(ui, t, mt::COPY_LINK.get(lang), Some(Icon::Link), false).clicked() {
        ui.ctx().copy_text(url.to_string());
    }
    if super::menu::item(ui, t, mt::OPEN_LINK.get(lang), Some(Icon::ArrowRight), false).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// Raison d'un téléchargement de fichier manqué, en clair.
fn why_file(e: crate::net::cdn::FetchError, lang: crate::i18n::Lang) -> String {
    use crate::net::cdn::FetchError as E;
    match e {
        E::NotFound => mt::FILE_UNAVAILABLE.get(lang).to_string(),
        E::Refused(s) | E::Network(s) => match s.as_str() {
            "fichier trop gros" => mt::FILE_TOO_BIG.get(lang).to_string(),
            "annulé" => mt::FILE_CANCELLED.get(lang).to_string(),
            "flux interrompu" => mt::FILE_STREAM_CUT.get(lang).to_string(),
            "adresse de fichier refusée" => mt::FILE_ADDRESS_REFUSED.get(lang).to_string(),
            "écriture interrompue" => mt::FILE_WRITE_CUT.get(lang).to_string(),
            _ => s,
        },
        E::RateLimited(_) => "HTTP 429".to_string(),
    }
}

/// Boîte « Enregistrer sous » du fichier joint, dans son propre fil (elle bloque) ; la destination
/// choisie revient par la mémoire d'egui. Rien n'est écrit ni téléchargé sans ce geste.
#[cfg(windows)]
fn pick_destination(ctx: egui::Context, url: String, name: String) {
    let spawned = std::thread::Builder::new().name("ferrocord-telecharger".into()).spawn(move || {
        let lang = crate::i18n::language();
        let suggested = crate::platform::save::safe_file_name(&name, "fichier");
        let Some(path) = crate::platform::save::ask_save_path(mt::FILE_SAVE.get(lang), &suggested) else { return };
        // Le nom cité dans les avis est celui choisi dans la boîte (le fichier a pu être renommé).
        let name = path.file_name().map_or(suggested, |n| n.to_string_lossy().into_owned());
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<Chosen>>(chosen()).push(Chosen { url, name, path }));
        ctx.request_repaint();
    });
    drop(spawned);
}

#[cfg(not(windows))]
fn pick_destination(_: egui::Context, _: String, _: String) {}

/// Raison d'un téléchargement manqué, en clair.
fn why(e: crate::net::cdn::FetchError, lang: crate::i18n::Lang) -> String {
    use crate::net::cdn::FetchError as E;
    match e {
        E::NotFound => tx::IMAGE_UNAVAILABLE.get(lang).to_string(),
        E::Refused(s) | E::Network(s) => s,
        E::RateLimited(_) => "HTTP 429".to_string(),
    }
}

#[cfg(windows)]
fn save(ctx: egui::Context, name: String, bytes: Vec<u8>) {
    // La boîte de dialogue bloque : dans son propre fil.
    let spawned = std::thread::Builder::new().name("ferrocord-enregistrer".into()).spawn(move || {
        let lang = crate::i18n::language();
        let Some(path) = crate::platform::save::ask_save_path(mt::SAVE_IMAGE.get(lang), &file_name(&name, &bytes)) else { return };
        // Fichier voisin renommé à la fin : un arrêt en cours ne laisse pas une image tronquée.
        match crate::platform::save::write_new_or_replace(&path, |f| std::io::Write::write_all(f, &bytes)) {
            Ok(()) => done(&ctx, Done::Ok(mt::IMAGE_SAVED)),
            Err(e) => done(&ctx, Done::Failed(mf::image_failed(lang, e.kind()))),
        }
    });
    drop(spawned);
}

#[cfg(not(windows))]
fn save(_: egui::Context, _: String, _: Vec<u8>) {}

impl App {
    /// Demandes de l'image qui vient d'être dessinée, résultats des précédentes.
    pub(super) fn image_ops_tick(&mut self, ctx: &egui::Context) {
        let (asked, finished) = ctx.data_mut(|d| (d.remove_temp::<Vec<Ask>>(asks()).unwrap_or_default(), d.remove_temp::<Vec<Done>>(dones()).unwrap_or_default()));
        // Destinations choisies pour des fichiers joints : le téléchargement part maintenant.
        for c in ctx.data_mut(|d| d.remove_temp::<Vec<Chosen>>(chosen()).unwrap_or_default()) {
            let (cx, name) = (ctx.clone(), c.name.clone());
            let lang = crate::i18n::language();
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let started = self.images.download_to(c.url, c.path, MAX_ATTACHMENT, cancel, move |got| {
                let lang = crate::i18n::language();
                done(&cx, match got {
                    Ok(_) => Done::Said(mf::download_saved(lang, &name)),
                    Err(e) => Done::Failed(mf::download_failed(lang, &name, why_file(e, lang))),
                });
            });
            if started {
                self.notify(mf::download_started(lang, &c.name));
            } else {
                self.notify(mf::download_failed(lang, &c.name, mt::FILE_UNAVAILABLE.get(lang)));
            }
        }
        for a in asked {
            if a.op == Op::Download {
                pick_destination(ctx.clone(), a.url, a.name);
                continue;
            }
            let c = ctx.clone();
            let started = self.images.fetch_raw(a.url, move |got| {
                let lang = crate::i18n::language();
                match (got, a.op) {
                    (Ok(_), Op::Download) => {}
                    (Err(e), _) => done(&c, Done::Failed(mf::image_failed(lang, why(e, lang)))),
                    (Ok(bytes), Op::Save) => save(c, a.name, bytes),
                    (Ok(bytes), Op::Copy) => match decode(&bytes) {
                        Some(img) => {
                            c.copy_image(img);
                            done(&c, Done::Ok(mt::IMAGE_COPIED));
                        }
                        None => done(&c, Done::Failed(mf::image_failed(lang, tx::IMAGE_UNAVAILABLE.get(lang)))),
                    },
                }
            });
            if !started {
                self.notify(tx::IMAGE_UNAVAILABLE);
            }
        }
        for d in finished {
            match d {
                Done::Ok(text) => self.notify(text),
                Done::Said(text) => self.notify(text),
                Done::Failed(why) => self.notify(why),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let img = image::RgbaImage::from_fn(3, 2, |x, _| image::Rgba([x as u8 * 100, 10, 20, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap_or_else(|e| panic!("{e}"));
        out.into_inner()
    }

    /// Fragment PNG : signature et IHDR (CRC juste) annonçant `w` × `h`.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let crc = !ihdr.iter().fold(!0u32, |crc, b| (0..8).fold(crc ^ u32::from(*b), |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }));
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(&ihdr);
        out.extend_from_slice(&crc.to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, b'I', b'D', b'A', b'T', 0x35, 0xAF, 0x06, 0x1E]);
        out
    }

    #[test]
    fn noms_de_fichier_surs() {
        let p = png();
        assert_eq!(file_name("chat.png", &p), "chat.png");
        assert_eq!(file_name("chat", &p), "chat.png");
        assert_eq!(file_name("https://site.invalid/a/b/photo.JPG?x=1", &p), "photo.JPG");
        assert_eq!(file_name("..\\..\\secret", &p), "secret.png");
        assert_eq!(file_name("a<b>:c|d?.gif", &p), "abcd.png");
        assert_eq!(file_name("", &p), "image.png");
        assert_eq!(file_name("...", b"rien"), "image");
        // Noms réservés de Windows : écartés, extension comprise.
        assert_eq!(file_name("CON.png", &p), "_CON.png");
        assert_eq!(file_name("nul", &p), "_nul.png");
        assert_eq!(file_name("COM1", b"rien"), "_COM1");
        assert_eq!(file_name("notes.txt", &p), "notes.txt.png", "extension d'image d'après le contenu");
    }

    #[test]
    fn decode_et_source() {
        let img = decode(&png()).unwrap_or_else(|| panic!("décodage"));
        assert_eq!(img.size, [3, 2]);
        assert_eq!(img.pixels[1], egui::Color32::from_rgb(100, 10, 20));
        assert!(decode(b"pas une image").is_none());
        // Image annoncée démesurée : refusée sur son en-tête ; panique du décodeur : contenue.
        for (w, h) in [(20_000u32, 100u32), (100, 20_000), (9_000, 9_000), (u32::MAX, u32::MAX)] {
            assert!(decode(&png_header(w, h)).is_none(), "{w} × {h}");
        }
        // Image valide, mais d'un côté au-delà de la borne : refusée aussi ; à la borne, copiée.
        let strip = |w: u32| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(image::RgbaImage::new(w, 1)).write_to(&mut out, image::ImageFormat::Png).unwrap_or_else(|e| panic!("{e}"));
            out.into_inner()
        };
        assert!(decode(&strip(COPY_MAX_SIDE + 1)).is_none());
        assert_eq!(decode(&strip(COPY_MAX_SIDE)).map(|i| i.size), Some([COPY_MAX_SIDE as usize, 1]));
        assert!(decode(crate::images::decode::PANIC_TRIGGER).is_none());
        assert!(decode(&png()).is_some(), "le fil décode encore après");
        let proxy = "https://images-ext-1.discordapp.net/external/x/https/site.invalid/a.png";
        assert_eq!(source(proxy, "https://site.invalid/a.png"), proxy, "site tiers : jamais contacté");
        let cdn = "https://cdn.discordapp.com/attachments/1/2/a.png?ex=1";
        assert_eq!(source("https://media.discordapp.net/attachments/1/2/a.png", cdn), cdn);
    }

    /// La demande déposée pendant le dessin est exécutée au passage suivant :
    /// l'image arrive dans le presse-papiers d'egui et une notification le dit.
    #[test]
    fn copie_demandee_puis_notifiee() {
        struct One(Vec<u8>);
        impl crate::images::Source for One {
            fn url(&self, _: &crate::state::model::ImageRef, _: u32) -> String {
                String::new()
            }
            fn fetch(&self, url: String) -> crate::images::FetchFuture {
                let bytes = self.0.clone();
                Box::pin(async move { if url.ends_with("a.png") { Ok(bytes) } else { Err(crate::net::cdn::FetchError::NotFound) } })
            }
        }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap_or_else(|e| panic!("{e}"));
        let ctx = egui::Context::default();
        let images = crate::images::Images::start(ctx.clone(), rt.handle(), std::sync::Arc::new(One(png())), None, crate::images::Config::default(), std::sync::Arc::new(|| {}));
        struct Quiet;
        impl crate::ui::Backend for Quiet {
            fn set_wake(&mut self, _: crate::ui::Wake) {}
            fn connect(&mut self, _: crate::account::Token) {}
            fn disconnect(&mut self) {}
            fn is_connected(&self) -> bool {
                false
            }
            fn poll(&mut self) -> Vec<crate::state::Event> {
                Vec::new()
            }
            fn send(&mut self, _: Vec<crate::state::Cmd>) {}
        }
        let mut app = App::with_context(ctx.clone(), crate::ui::tests::offline_boot(Box::new(Quiet), crate::state::Store::new(), images));
        let wait = |app: &mut App| {
            let t0 = std::time::Instant::now();
            while app.toast.is_none() && t0.elapsed() < std::time::Duration::from_secs(10) {
                app.image_ops_tick(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            app.toast.take().map(|t| t.text.to_string())
        };
        ask(&ctx, Op::Copy, "https://cdn.discordapp.com/attachments/1/2/a.png", "a.png");
        assert_eq!(wait(&mut app).as_deref(), Some(mt::IMAGE_COPIED.get(app.lang)));
        let copied = ctx.output_mut(|o| o.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyImage(i) if i.size == [3, 2])));
        assert!(copied, "image posée dans le presse-papiers");
        ask(&ctx, Op::Copy, "https://cdn.discordapp.com/attachments/1/2/absente.png", "x");
        assert!(wait(&mut app).is_some_and(|t| t != mt::IMAGE_COPIED.get(app.lang)), "échec dit à l'utilisateur");
    }
}
