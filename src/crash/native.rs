//! Rapport d'un plantage natif (audit 2, lot L91) : une violation d'accès dans
//! un pilote graphique, Media Foundation, WASAPI ou Direct3D 11 ferme le
//! processus sans passer par le crochet de panique de Rust, et ne laissait
//! aucune trace.
//!
//! Un filtre d'exception non gérée ([`install`]) écrit un petit fichier texte
//! à côté des rapports de panique (`plantage-<date>-natif.txt`, proposé au
//! lancement suivant comme les autres) : code de l'exception, module fautif
//! (nom de fichier, sans dossier) et décalage depuis sa base, fil, durée de
//! fonctionnement. Puis il rend la main à Windows (`EXCEPTION_CONTINUE_SEARCH`) :
//! le processus se ferme comme avant.
//!
//! Le filtre tourne dans un état que rien ne garantit : il ne fait ni
//! allocation, ni verrou, ni `std::fs`. Tout ce qu'il lit (chemins en UTF-16,
//! nom de l'exécutable, version) est calculé au lancement par [`Native::new`] ;
//! le texte est assemblé dans un tampon de la pile ; les fichiers passent par
//! `CreateFileW` et `WriteFile`. Le module est retrouvé sans le verrou du
//! chargeur de Windows : `VirtualQuery` donne la base de l'image, et le nom
//! d'une DLL est lu dans son répertoire d'exports.
//!
//! Aucun minidump, aucune copie de mémoire (elle peut contenir le jeton) : le
//! rapport ne dit rien du compte, des messages ni de la machine. Il reste sur
//! cet ordinateur, comme les rapports de panique.

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{CreateDirectoryW, CreateFileW, WriteFile, CREATE_ALWAYS, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ};
use windows::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE};
use windows::Win32::System::Threading::{GetCurrentThreadId, SetThreadStackGuarantee};

/// Place laissée au filtre sur la pile du fil fautif (un dépassement de pile
/// lui en laisse sinon trop peu pour écrire).
const STACK_GUARANTEE: u32 = 64 << 10;
/// Taille du tampon de texte (pile) : l'en-tête précalculé est écrit à part.
const LINE: usize = 512;
/// Longueur maximale d'un nom de module gardé, en octets.
const NAME_MAX: usize = 64;
/// Un seul rapport par processus, et jamais de rappel du filtre par lui-même.
static BUSY: AtomicBool = AtomicBool::new(false);
static NATIVE: OnceLock<Native> = OnceLock::new();

/// Tout ce que le filtre lit, calculé au lancement et jamais modifié ensuite.
pub struct Native {
    /// Dossiers à créer s'ils manquent (parent d'abord), terminés par zéro.
    dirs: Vec<Vec<u16>>,
    /// Chemins du rapport et du témoin « nouveau », terminés par zéro.
    report: Vec<u16>,
    marker: Vec<u16>,
    /// Nom du rapport, écrit dans le témoin.
    name: Vec<u8>,
    /// En-tête du rapport : explications et version.
    header: Vec<u8>,
    /// Nom de fichier de l'exécutable, et base de son image en mémoire.
    exe_name: Vec<u8>,
    exe_base: usize,
    main_thread: u32,
}

fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

impl Native {
    /// Prépare le rapport d'un plantage de ce lancement : fichier `dir\plantage-<stamp>-natif.txt`.
    pub fn new(dir: &Path, stamp: &str, exe: &Path, exe_base: usize, main_thread: u32) -> Native {
        let name = format!("plantage-{stamp}-natif.txt");
        let mut dirs = Vec::new();
        if let Some(parent) = dir.parent() {
            dirs.push(wide(parent));
        }
        dirs.push(wide(dir));
        let header = format!(
            "Rapport de plantage natif de Ferrocord / Ferrocord native crash report\n\
             Ce fichier est resté sur cet ordinateur : rien n'a été envoyé. Il ne contient ni jeton, ni message, ni nom de compte, ni copie de la mémoire.\n\
             This file stayed on this computer: nothing was sent. It holds no token, no message, no account name, no memory dump.\n\n\
             Version : {}\n\
             Système : {} {}\n\
             Genre   : exception native (pilote ou bibliothèque du système)\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let exe_name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Native {
            dirs,
            report: wide(&dir.join(&name)),
            marker: wide(&dir.join(super::MARKER)),
            name: name.into_bytes(),
            header: header.into_bytes(),
            exe_name: exe_name.into_bytes(),
            exe_base,
            main_thread,
        }
    }
}

/// Texte assemblé sur la pile : ni allocation, ni formatage de la bibliothèque standard.
struct Line {
    buf: [u8; LINE],
    len: usize,
}

impl Line {
    fn new() -> Line {
        Line { buf: [0; LINE], len: 0 }
    }

    fn text(&mut self, s: &[u8]) -> &mut Line {
        let n = s.len().min(LINE - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s[..n]);
        self.len += n;
        self
    }

    /// `0x` et au moins `digits` chiffres hexadécimaux.
    fn hex(&mut self, v: u64, digits: usize) -> &mut Line {
        self.text(b"0x");
        let used = (64 - v.leading_zeros() as usize).div_ceil(4).max(digits).min(16);
        for i in (0..used).rev() {
            self.text(&[b"0123456789ABCDEF"[((v >> (4 * i)) & 15) as usize]]);
        }
        self
    }

    fn dec(&mut self, mut v: u64) -> &mut Line {
        let mut digits = [0u8; 20];
        let mut n = 0;
        loop {
            digits[n] = b'0' + (v % 10) as u8;
            n += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            self.text(&[digits[n]]);
        }
        self
    }

    fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Nom lisible des codes d'exception les plus courants.
fn describe(code: u32) -> &'static [u8] {
    match code {
        0xC000_0005 => b"violation d'acc\xc3\xa8s / access violation",
        0xC000_00FD => b"d\xc3\xa9passement de pile / stack overflow",
        0xC000_001D => b"instruction ill\xc3\xa9gale / illegal instruction",
        0xC000_0094 => b"division enti\xc3\xa8re par z\xc3\xa9ro / integer divide by zero",
        0xC000_0096 => b"instruction privil\xc3\xa9gi\xc3\xa9e / privileged instruction",
        0xC000_0374 => b"tas corrompu / heap corruption",
        0xC000_0409 => b"arr\xc3\xaat de s\xc3\xa9curit\xc3\xa9 / fail fast",
        0xC000_0006 => b"erreur de lecture de page / in-page error",
        0xC000_008C => b"indice hors limites / array bounds exceeded",
        0xE06D_7363 => b"exception C++ non attrap\xc3\xa9e / unhandled C++ exception",
        0x8000_0003 => b"point d'arr\xc3\xaat / breakpoint",
        _ => b"",
    }
}

/// Nom de fichier de la DLL chargée à `base`, lu dans son répertoire d'exports ;
/// rend le nombre d'octets écrits dans `out` (0 : pas de nom). Ne lit que de la
/// mémoire que `VirtualQuery` donne comme validée.
///
/// # Safety
/// `base` est le début d'une image que le système a projetée (`MEM_IMAGE`).
unsafe fn export_name(base: usize, out: &mut [u8; NAME_MAX]) -> usize {
    let readable = |addr: usize, len: usize| -> bool {
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: structure locale valide ; l'adresse n'est pas déréférencée par l'appel.
        let got = unsafe { VirtualQuery(Some(addr as *const c_void), &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) };
        got != 0 && mbi.State == MEM_COMMIT && (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize) >= addr.saturating_add(len)
    };
    if !readable(base, 0x40) {
        return 0;
    }
    // SAFETY: les 64 premiers octets de l'image viennent d'être vus validés.
    if unsafe { *(base as *const u16) } != 0x5A4D {
        return 0;
    }
    // SAFETY: idem (e_lfanew est à l'offset 0x3C).
    let nt = unsafe { *((base + 0x3C) as *const u32) } as usize;
    if nt > 0x400 || !readable(base + nt, 0x88) {
        return 0;
    }
    // SAFETY: l'en-tête NT est dans la région validée ci-dessus (signature, puis
    // en-tête optionnel 64 bits : répertoire des exports à l'offset 0x88).
    let (sig, magic, size_of_image, export_rva) = unsafe { (*((base + nt) as *const u32), *((base + nt + 0x18) as *const u16), *((base + nt + 0x50) as *const u32) as usize, *((base + nt + 0x88) as *const u32) as usize) };
    // 0x20B : en-tête optionnel 64 bits (seule forme de ce programme).
    if sig != 0x0000_4550 || magic != 0x20B || export_rva == 0 || export_rva >= size_of_image || !readable(base + export_rva, 0x18) {
        return 0;
    }
    // SAFETY: le répertoire d'exports (0x18 octets) est validé ; `Name` est à l'offset 0x0C.
    let name_rva = unsafe { *((base + export_rva + 0x0C) as *const u32) } as usize;
    if name_rva == 0 || name_rva >= size_of_image || !readable(base + name_rva, 1) {
        return 0;
    }
    let mut n = 0;
    while n < NAME_MAX {
        let at = base + name_rva + n;
        // Une page de plus : revalidée à chaque franchissement de page.
        if (n == 0 || at.is_multiple_of(0x1000)) && !readable(at, 1) {
            break;
        }
        // SAFETY: l'octet est dans une page validée juste avant.
        let b = unsafe { *(at as *const u8) };
        if b == 0 || !(0x20..0x7F).contains(&b) || b == b'\\' || b == b'/' {
            break;
        }
        out[n] = b;
        n += 1;
    }
    n
}

/// Écrit le rapport d'un plantage : `code` d'exception, `address` fautive, `thread` (identifiant
/// du fil), `uptime_s` secondes depuis le lancement. Rend vrai si le fichier a été écrit.
///
/// Appelée par le filtre, donc sans allocation ni verrou ; les essais l'appellent directement
/// avec un faux enregistrement d'exception.
pub fn write_report(n: &Native, code: u32, address: usize, thread: u32, uptime_s: u64) -> bool {
    // Module fautif : base de son image, nom de fichier (sans dossier), décalage.
    let mut name = [0u8; NAME_MAX];
    let (mut name_len, mut base) = (0usize, 0usize);
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: structure locale valide ; l'adresse (inconnue, éventuellement nulle) n'est pas déréférencée.
    let got = unsafe { VirtualQuery(Some(address as *const c_void), &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) };
    if got != 0 && mbi.Type == MEM_IMAGE && mbi.State == MEM_COMMIT {
        base = mbi.AllocationBase as usize;
        if base == n.exe_base {
            name_len = n.exe_name.len().min(NAME_MAX);
            name[..name_len].copy_from_slice(&n.exe_name[..name_len]);
        } else {
            // SAFETY: `base` est la base d'une image projetée (`MEM_IMAGE`).
            name_len = unsafe { export_name(base, &mut name) };
        }
    }
    let mut line = Line::new();
    line.text(b"Code     : ").hex(u64::from(code), 8);
    let d = describe(code);
    if !d.is_empty() {
        line.text(b" (").text(d).text(b")");
    }
    line.text(b"\n");
    let mut rest = Line::new();
    rest.text(b"Module   : ");
    if name_len > 0 {
        rest.text(&name[..name_len]);
    } else {
        rest.text(b"inconnu / unknown");
    }
    rest.text(b"\nD\xc3\xa9calage : ").hex(address.wrapping_sub(base) as u64, 8);
    if base == 0 {
        // Pas dans une image : l'adresse brute dit au moins où.
        rest.text(b" (adresse hors de tout module : ").hex(address as u64, 8).text(b")");
    }
    rest.text(b"\nFil      : ");
    if thread == n.main_thread {
        rest.text(b"principal / main");
    } else {
        rest.text(b"n\xc2\xb0 ").dec(u64::from(thread));
    }
    rest.text(b"\nDur\xc3\xa9e    : ").dec(uptime_s).text(b" s depuis le lancement / since launch\n");
    for d in &n.dirs {
        // Existe déjà : l'erreur est attendue.
        // SAFETY: chemin terminé par zéro, possédé par `n` pour toute la durée de l'appel.
        let _ = unsafe { CreateDirectoryW(PCWSTR(d.as_ptr()), None) };
    }
    // SAFETY: chemin terminé par zéro ; la poignée est fermée plus bas.
    let file = unsafe { CreateFileW(PCWSTR(n.report.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_READ, None, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, None) };
    let Ok(file) = file else { return false };
    let mut ok = true;
    for part in [n.header.as_slice(), b"\n", line.bytes(), rest.bytes()] {
        let mut written = 0u32;
        // SAFETY: `file` est une poignée ouverte en écriture ; `part` et `written` sont valides pour l'appel.
        ok &= unsafe { WriteFile(file, Some(part), Some(&mut written), None) }.is_ok();
    }
    // SAFETY: poignée ouverte ci-dessus, fermée une seule fois.
    let _ = unsafe { CloseHandle(file) };
    if ok {
        // Témoin : le lancement suivant propose ce rapport.
        // SAFETY: comme ci-dessus.
        if let Ok(m) = unsafe { CreateFileW(PCWSTR(n.marker.as_ptr()), GENERIC_WRITE.0, FILE_SHARE_READ, None, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, None) } {
            let mut written = 0u32;
            // SAFETY: poignée ouverte en écriture ; tampons valides.
            let _ = unsafe { WriteFile(m, Some(&n.name), Some(&mut written), None) };
            // SAFETY: poignée ouverte juste avant.
            let _ = unsafe { CloseHandle(m) };
        }
    }
    ok
}

/// Filtre d'exception non gérée : écrit le rapport puis laisse Windows poursuivre.
unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    /// `EXCEPTION_CONTINUE_SEARCH`
    const CONTINUE: i32 = 0;
    // Un seul passage : une faute dans le filtre ne le rappelle pas.
    if BUSY.swap(true, Ordering::SeqCst) || !crate::plugins::on(crate::plugins::Id::CrashReport) {
        return CONTINUE;
    }
    if let Some(n) = NATIVE.get()
        && !info.is_null()
    {
        // SAFETY: Windows donne un pointeur valide pour la durée du filtre ; nul testé.
        let rec = unsafe { (*info).ExceptionRecord };
        if !rec.is_null() {
            // SAFETY: enregistrement donné par Windows, valide pendant le filtre.
            let (code, address) = unsafe { ((*rec).ExceptionCode.0 as u32, (*rec).ExceptionAddress as usize) };
            // SAFETY: appel sans argument.
            let thread = unsafe { GetCurrentThreadId() };
            write_report(n, code, address, thread, super::uptime_s());
        }
    }
    CONTINUE
}

/// Installe le filtre pour tout le processus et réserve de la pile au fil appelant
/// (le fil principal). À appeler une fois, au lancement.
pub fn install(dir: &Path) {
    let stamp = chrono::Local::now().format("%Y-%m-%d-%H-%M-%S").to_string();
    let Ok(exe) = std::env::current_exe() else { return };
    // SAFETY: sans argument ; rend la base de l'image de l'exécutable.
    let exe_base = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_or(0, |h| h.0 as usize);
    // SAFETY: sans argument.
    let main_thread = unsafe { GetCurrentThreadId() };
    if NATIVE.set(Native::new(dir, &stamp, &exe, exe_base, main_thread)).is_err() {
        return;
    }
    let mut guarantee = STACK_GUARANTEE;
    // Refus : le filtre tournera avec la pile qui reste, sans rien perdre d'autre.
    // SAFETY: entier local valide pour l'appel.
    let _ = unsafe { SetThreadStackGuarantee(&mut guarantee) };
    // SAFETY: `filter` a la signature attendue et vit pour tout le processus.
    let _ = unsafe { SetUnhandledExceptionFilter(Some(filter)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::s;
    use windows::Win32::System::LibraryLoader::GetProcAddress;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ferrocord-natif-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn here(name: &str) -> Native {
        let exe = std::env::current_exe().unwrap();
        // SAFETY: sans argument.
        let base = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_or(0, |h| h.0 as usize);
        let dir = temp(name);
        std::fs::create_dir_all(&dir).unwrap();
        Native::new(&dir.join("ferrocord").join("plantages"), "2026-12-08-10-00-00", &exe, base, 7)
    }

    /// Faux enregistrement d'exception dans le code de cet exécutable : le rapport est écrit, annoncé
    /// au lancement suivant, et ne contient ni dossier ni donnée du compte.
    #[test]
    fn report_of_a_fault_in_our_own_code_is_written_and_announced() {
        let n = here("propre");
        let address = report_of_a_fault_in_our_own_code_is_written_and_announced as *const () as usize;
        assert!(write_report(&n, 0xC000_0005, address, 7, 125));
        let report_dir = std::path::PathBuf::from(String::from_utf16_lossy(&n.dirs[1]).trim_end_matches('\0'));
        let path = report_dir.join("plantage-2026-12-08-10-00-00-natif.txt");
        let text = std::fs::read_to_string(&path).unwrap();
        let exe = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        for expected in ["Rapport de plantage natif", "Code     : 0xC0000005 (violation d'accès / access violation)", &format!("Module   : {exe}\n"), "Décalage : 0x", "Fil      : principal / main", "Durée    : 125 s depuis le lancement"] {
            assert!(text.contains(expected), "« {expected} » absent :\n{text}");
        }
        assert!(!text.contains(std::env::temp_dir().to_string_lossy().as_ref()) && !text.contains('\\'), "aucun dossier :\n{text}");
        // Le lancement suivant propose ce rapport, avec le même lecteur que les rapports de panique.
        assert_eq!(super::super::pending(&report_dir), Some(path.clone()));
        // Un deuxième plantage du même lancement ne remplace pas le premier rapport.
        assert!(!write_report(&n, 0xC000_00FD, address, 8, 130));
        assert!(std::fs::read_to_string(&path).unwrap().contains("0xC0000005"));
        let _ = std::fs::remove_dir_all(report_dir.parent().unwrap().parent().unwrap());
    }

    /// Une adresse dans une DLL du système : son nom est celui de son répertoire d'exports, sans dossier.
    #[test]
    fn report_names_a_system_module_and_the_offset_in_it() {
        let n = here("systeme");
        // SAFETY: nom constant terminé par zéro ; la DLL du système est déjà chargée.
        let module = unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!("kernel32.dll")) }.unwrap();
        // SAFETY: nom constant terminé par zéro.
        let sleep = unsafe { GetProcAddress(module, s!("Sleep")) }.unwrap() as usize;
        assert!(write_report(&n, 0xC000_0374, sleep, 9, 0));
        let report_dir = std::path::PathBuf::from(String::from_utf16_lossy(&n.dirs[1]).trim_end_matches('\0'));
        let text = std::fs::read_to_string(report_dir.join("plantage-2026-12-08-10-00-00-natif.txt")).unwrap();
        assert!(text.to_lowercase().contains("module   : kernel32.dll"), "{text}");
        assert!(text.contains("tas corrompu / heap corruption") && text.contains("Fil      : n° 9"), "{text}");
        let offset = sleep - module.0 as usize;
        assert!(text.contains(&format!("Décalage : 0x{offset:08X}")), "{offset:#x} attendu :\n{text}");
        let _ = std::fs::remove_dir_all(report_dir.parent().unwrap().parent().unwrap());
    }

    /// Hors de tout module, ou adresse nulle : un rapport quand même, sans lire de mémoire douteuse.
    #[test]
    fn report_survives_an_address_outside_any_module() {
        let n = here("hors-module");
        assert!(write_report(&n, 0xC000_0005, 0, 7, 3));
        let report_dir = std::path::PathBuf::from(String::from_utf16_lossy(&n.dirs[1]).trim_end_matches('\0'));
        let text = std::fs::read_to_string(report_dir.join("plantage-2026-12-08-10-00-00-natif.txt")).unwrap();
        assert!(text.contains("Module   : inconnu / unknown") && text.contains("hors de tout module"), "{text}");
        let _ = std::fs::remove_dir_all(report_dir.parent().unwrap().parent().unwrap());
    }

    /// Le vrai filtre, dans un vrai plantage : le même programme d'essai est relancé en fils, installe le
    /// filtre puis écrit à une adresse interdite ; le rapport est là, et le processus s'est bien fermé.
    #[test]
    fn a_real_crash_leaves_a_report() {
        const VAR: &str = "FERROCORD_ESSAI_PLANTAGE_NATIF";
        if let Some(dir) = std::env::var_os(VAR) {
            // Côté fils : pas de fenêtre de Windows autour du plantage.
            use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX};
            // SAFETY: entier, sans pointeur.
            unsafe { SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS) };
            let prefs = crate::plugins::PluginPrefs::default();
            crate::plugins::publish(prefs.bits(), &prefs);
            install(Path::new(&dir));
            // SAFETY: écriture volontairement invalide (adresse non nulle et alignée, jamais projetée) : c'est l'essai.
            unsafe { (0x10usize as *mut u8).write_volatile(1) };
            unreachable!("le processus devait se fermer sur l'exception");
        }
        let root = temp("vrai");
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("ferrocord").join("plantages");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash::native::tests::a_real_crash_leaves_a_report", "--test-threads=1"])
            .env(VAR, &dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "le fils devait planter");
        let path = super::super::pending(&dir).unwrap_or_else(|| panic!("aucun rapport annoncé dans {}", dir.display()));
        let text = std::fs::read_to_string(&path).unwrap();
        let exe = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert!(text.contains("0xC0000005") && text.contains(&format!("Module   : {exe}\n")) && text.contains("Fil      : principal"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn line_formats_hex_and_decimal_without_allocating() {
        let mut l = Line::new();
        l.hex(0xC0000005, 8).text(b" ").hex(0x2A, 8).text(b" ").dec(0).text(b" ").dec(1234567890123);
        assert_eq!(std::str::from_utf8(l.bytes()).unwrap(), "0xC0000005 0x0000002A 0 1234567890123");
        let mut full = Line::new();
        for _ in 0..LINE {
            full.text(b"abc");
        }
        assert_eq!(full.bytes().len(), LINE, "borné");
    }
}
