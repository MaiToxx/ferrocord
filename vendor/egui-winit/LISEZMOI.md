# egui-winit 0.37.0, copie modifiée

Copie de la caisse `egui-winit` 0.37.0 (licence MIT OR Apache-2.0, fichier
`LICENSE-MIT`, https://github.com/emilk/egui), avec **une** différence : dans
`src/lib.rs`, sous Windows, quand Ctrl **et** Alt sont tenus, un texte
imprimable est transmis comme `Event::Text` au lieu d'être jeté comme effet de
bord d'un raccourci. Beaucoup de claviers et de portables imposent Ctrl+Alt
gauche pour AltGr : sans cela, `@`, `€` ou `[` ne se tapent pas en AZERTY.
Ctrl seul garde le comportement d'origine (Ctrl+C, Ctrl+V inchangés).

`Cargo.toml` (racine) la branche par `[patch.crates-io]`. À une montée de
version d'egui : recopier la nouvelle version d'egui-winit et refaire ce seul
changement (repérer `altgr_types_text`).
