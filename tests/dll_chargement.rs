//! Recherche des DLL de l'exécutable produit (audit 2, lot L91) : l'éditeur de liens y a posé
//! le drapeau `DependentLoadFlags` du répertoire de configuration de chargement (*load
//! config*) à `LOAD_LIBRARY_SEARCH_SYSTEM32` (0x800), si bien que ses DLL, chargées en différé
//! comprises, ne se cherchent jamais à côté de lui.
//!
//! L'essai lit l'en-tête PE de `ferrocord.exe` tel que cargo vient de le produire ; il est
//! ignoré hors de Windows MSVC.

#![cfg(all(windows, target_env = "msvc"))]

fn u16_at(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize
}

fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

/// Valeur de `DependentLoadFlags` d'une image PE 64 bits.
fn dependent_load_flags(image: &[u8]) -> Option<usize> {
    let nt = u32_at(image, 0x3C);
    assert_eq!(&image[nt..nt + 4], b"PE\0\0");
    let sections = u16_at(image, nt + 6);
    let optional_size = u16_at(image, nt + 20);
    let optional = nt + 24;
    assert_eq!(u16_at(image, optional), 0x20B, "image PE 64 bits attendue");
    // Répertoire n° 10 : configuration de chargement.
    let (rva, size) = (u32_at(image, optional + 112 + 10 * 8), u32_at(image, optional + 112 + 10 * 8 + 4));
    if rva == 0 || size < 0x50 {
        return None;
    }
    let table = optional + optional_size;
    let offset = (0..sections).find_map(|i| {
        let s = table + i * 40;
        let (virtual_size, address, raw_size, raw) = (u32_at(image, s + 8), u32_at(image, s + 12), u32_at(image, s + 16), u32_at(image, s + 20));
        (rva >= address && rva < address + virtual_size.max(raw_size)).then(|| raw + rva - address)
    })?;
    // `DependentLoadFlags` : à l'offset 78 de IMAGE_LOAD_CONFIG_DIRECTORY64 (après `CSDVersion`).
    (u32_at(image, offset) > 78 + 2).then(|| u16_at(image, offset + 78))
}

#[test]
fn executable_loads_its_dlls_from_system32_only() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_ferrocord"));
    let Ok(image) = std::fs::read(exe) else {
        eprintln!("exécutable absent : essai ignoré");
        return;
    };
    assert_eq!(dependent_load_flags(&image), Some(0x800), "DependentLoadFlags de {}", exe.display());
}
