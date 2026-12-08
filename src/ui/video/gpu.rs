//! Conversion YUV → RGB par la carte graphique, pour les grandes tuiles
//! (un direct regardé en grand) : les plans NV12 ou I420 sont téléversés tels
//! quels (1,5 octet par pixel au lieu de 4), une passe de rendu les convertit
//! dans une texture cible, et la tuile dessine cette texture comme n'importe
//! quelle autre. Les grilles et les petites tuiles restent sur la conversion du
//! processeur (`video::convert`), qui y est meilleure : voir
//! `state::video::gpu_route`.
//!
//! L'idée (convertir sur la carte plutôt que sur le processeur) est celle du
//! lecteur de Serein (`gpu_video.rs`, MIT OR Apache-2.0) ; le shader est écrit à
//! neuf en GLSL, pour le contexte OpenGL d'`eframe` (glow, ANGLE sur Direct3D 11).
//!
//! Fonctionnement :
//! - Au lancement (contexte courant), [`Gpu::init`] compile les deux programmes
//!   et crée une réserve de textures cibles. Elles sont inscrites dans egui une
//!   fois (`register_native_glow_texture`) ; leur taille change sans changer
//!   d'identifiant.
//! - Une tuile en prend une ([`Lease`]) quand sa première image YUV arrive, la
//!   rend en quittant l'écran.
//! - Tout appel OpenGL se fait dans un rappel de peinture (`egui_glow`), seul
//!   endroit où le contexte est sûrement courant (avec plusieurs fenêtres, il
//!   ne l'est pas pendant `ui`). L'état OpenGL touché est sauvé puis rendu pour
//!   ne pas déranger le peintre d'egui.
//! - Échec (shader, FBO) : une ligne au journal, une fois, et le chemin carte
//!   est coupé pour la session ([`Gpu::broken`]).
//!
//! Choix assumés :
//! - Une tuile qui repasse sur le processeur rend sa case aussitôt. Une tuile
//!   sans case libre reste sur le processeur ([`VideoSink::deny_gpu`]) jusqu'à
//!   la libération d'une case ou sa sortie de l'écran.
//! - Les cibles ne sont jamais rendues à egui (`free_texture`) : la réserve est
//!   inscrite une fois et son stockage est remis à 0 × 0 à la libération.
//! - Fenêtre principale masquée : les tuiles gardent leur texture (choix de la
//!   fenêtre masquée, qui garde la dernière image), donc leur case et la
//!   mémoire de la carte, jusqu'au retour de la fenêtre.
//! - Un rappel de passe écarté par egui (rectangle de découpe vide) emporte ses
//!   plans : la case repart de plans vides, réalloués à l'image suivante.
//! - Le GLSL n'est vérifié que par la compilation ; `ShaderCoeffs::apply`, sa
//!   recopie en Rust, est comparée au convertisseur du processeur par un essai.

use crate::state::video::{Planes, Tile, VideoSink};
use crate::video::convert::ShaderCoeffs;
use eframe::egui::{epaint::PaintCallback, Rect, Shape, TextureId};
use eframe::egui_glow::CallbackFn;
use eframe::glow::{self, HasContext};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Textures cibles de la réserve : autant de grandes tuiles à la fois.
const POOL: usize = 6;

/// Ligne `#version` et précision d'après la version d'OpenGL (`None` : trop ancienne).
fn shader_header(major: u32, minor: u32, embedded: bool) -> Option<(&'static str, &'static str)> {
    if embedded {
        (major >= 3).then_some(("#version 300 es\n", "precision highp float;\nprecision highp sampler2D;\n"))
    } else {
        ((major, minor) >= (3, 3)).then_some(("#version 330 core\n", ""))
    }
}

/// Sommets : un triangle qui couvre tout l'écran, sans tampon de sommets.
const VERTEX: &str = "out vec2 uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";

/// Fragments communs : la formule de `ShaderCoeffs::apply`.
const FRAGMENT_BODY: &str = "in vec2 uv;
out vec4 color;
uniform sampler2D ty;
uniform sampler2D tc;
uniform sampler2D tv;
uniform vec4 k0; // noir et gain de luminance, milieu de chrominance, rouge selon V
uniform vec3 k1; // vert selon U, vert selon V, bleu selon U
void main() {
    float y = texture(ty, uv).r;
    CHROMA
    float l = (y - k0.x) * k0.y;
    float d = c.x - k0.z;
    float e = c.y - k0.z;
    color = vec4(clamp(vec3(l + k0.w * e, l - k1.x * d - k1.y * e, l + k1.z * d), 0.0, 1.0), 1.0);
}
";

fn fragment_source(nv12: bool) -> String {
    let chroma = if nv12 { "vec2 c = texture(tc, uv).rg;" } else { "vec2 c = vec2(texture(tc, uv).r, texture(tv, uv).r);" };
    FRAGMENT_BODY.replace("CHROMA", chroma)
}

/// Un programme de conversion et ses emplacements d'uniformes.
struct Prog {
    program: glow::Program,
    k0: Option<glow::UniformLocation>,
    k1: Option<glow::UniformLocation>,
}

/// Objets OpenGL d'une case de la réserve (créés au premier usage, dans un rappel).
struct SlotGl {
    /// Texture cible : inscrite dans egui, qui en reste propriétaire.
    target: glow::Texture,
    /// Taille du stockage de la cible (0 × 0 : libérée).
    size: (u32, u32),
    fbo: Option<glow::Framebuffer>,
    y: Option<glow::Texture>,
    c: Option<glow::Texture>,
    v: Option<glow::Texture>,
    /// Tailles des plans téléversés, pour ne réallouer qu'au changement.
    y_size: (u32, u32),
    c_size: (u32, u32),
    v_size: (u32, u32),
    /// Dispositions des chrominances (NV12 : RG8 ; I420 : deux R8).
    nv12: bool,
    passes: u32,
}

struct Res {
    nv12: Prog,
    i420: Prog,
    vao: glow::VertexArray,
    slots: Vec<SlotGl>,
}

struct Shared {
    res: Mutex<Option<Res>>,
    /// Cases prises par une tuile.
    used: AtomicU32,
    /// Cases rendues dont le stockage reste à libérer (au prochain rappel).
    to_free: AtomicU32,
    broken: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Option<Res>> {
        self.res.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Premier échec : une ligne au journal, et le chemin carte est coupé.
    fn fail(&self, what: &str) {
        if !self.broken.swap(true, Ordering::Relaxed) {
            crate::sharelog::line(format_args!("vidéo : conversion par la carte graphique abandonnée ({what}), retour au processeur"));
        }
    }
}

/// La conversion par la carte, côté interface.
pub(super) struct Gpu {
    shared: Arc<Shared>,
    /// Identifiant egui de chaque case, une fois inscrite.
    ids: Vec<Option<TextureId>>,
    /// Textures cibles pas encore inscrites.
    pending: Vec<Option<glow::Texture>>,
}

fn compile(gl: &glow::Context, head: (&str, &str), nv12: bool) -> Result<Prog, String> {
    unsafe {
        let mut shaders = Vec::new();
        let program = gl.create_program()?;
        for (kind, body) in [(glow::VERTEX_SHADER, VERTEX.to_string()), (glow::FRAGMENT_SHADER, fragment_source(nv12))] {
            let sh = gl.create_shader(kind)?;
            gl.shader_source(sh, &format!("{}{}{}", head.0, head.1, body));
            gl.compile_shader(sh);
            if !gl.get_shader_compile_status(sh) {
                let log = gl.get_shader_info_log(sh);
                gl.delete_shader(sh);
                for s in shaders {
                    gl.delete_shader(s);
                }
                gl.delete_program(program);
                return Err(log);
            }
            gl.attach_shader(program, sh);
            shaders.push(sh);
        }
        gl.link_program(program);
        let linked = gl.get_program_link_status(program);
        for s in shaders {
            gl.detach_shader(program, s);
            gl.delete_shader(s);
        }
        if !linked {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(log);
        }
        let (k0, k1) = (gl.get_uniform_location(program, "k0"), gl.get_uniform_location(program, "k1"));
        // Unités de texture fixes : Y sur 0, chrominance sur 1, V (I420) sur 2.
        let prev = gl.get_parameter_program(glow::CURRENT_PROGRAM);
        gl.use_program(Some(program));
        for (name, unit) in [("ty", 0), ("tc", 1), ("tv", 2)] {
            if let Some(loc) = gl.get_uniform_location(program, name) {
                gl.uniform_1_i32(Some(&loc), unit);
            }
        }
        gl.use_program(prev);
        Ok(Prog { program, k0, k1 })
    }
}

impl Gpu {
    /// Programmes et réserve de textures, contexte courant (création de l'application).
    /// `None` : pas de chemin carte (version d'OpenGL trop ancienne, shader refusé).
    pub(super) fn init(gl: &glow::Context) -> Option<Gpu> {
        let v = gl.version();
        let Some(head) = shader_header(v.major, v.minor, v.is_embedded) else {
            crate::sharelog::line(format_args!("vidéo : OpenGL {}.{} trop ancien pour la conversion par la carte graphique", v.major, v.minor));
            return None;
        };
        let built = (|| -> Result<Res, String> {
            let nv12 = compile(gl, head, true)?;
            let i420 = compile(gl, head, false)?;
            unsafe {
                let vao = gl.create_vertex_array()?;
                let mut slots = Vec::with_capacity(POOL);
                for _ in 0..POOL {
                    let target = gl.create_texture()?;
                    slots.push(SlotGl { target, size: (0, 0), fbo: None, y: None, c: None, v: None, y_size: (0, 0), c_size: (0, 0), v_size: (0, 0), nv12: true, passes: 0 });
                }
                Ok(Res { nv12, i420, vao, slots })
            }
        })();
        match built {
            Ok(res) => {
                let pending = res.slots.iter().map(|s| Some(s.target)).collect();
                let shared = Shared { res: Mutex::new(Some(res)), used: AtomicU32::new(0), to_free: AtomicU32::new(0), broken: AtomicBool::new(false) };
                Some(Gpu { shared: Arc::new(shared), ids: vec![None; POOL], pending })
            }
            Err(e) => {
                crate::sharelog::line(format_args!("vidéo : shader de conversion refusé ({}), la conversion reste sur le processeur", e.lines().next().unwrap_or("")));
                None
            }
        }
    }

    /// Inscrit les textures cibles dans egui (une fois ; n'a pas besoin du contexte).
    pub(super) fn register(&mut self, frame: &mut eframe::Frame) {
        for (id, tex) in self.ids.iter_mut().zip(self.pending.iter_mut()) {
            if id.is_none()
                && let Some(t) = tex.take()
            {
                *id = Some(frame.register_native_glow_texture(t));
            }
        }
    }

    /// Une partie de la réserve est-elle prête (inscrite) ?
    pub(super) fn ready(&self) -> bool {
        self.ids.iter().any(Option::is_some)
    }

    /// Le chemin carte a échoué : la conversion repasse sur le processeur.
    pub(super) fn broken(&self) -> bool {
        self.shared.broken.load(Ordering::Relaxed)
    }

    /// Prend une case libre de la réserve.
    pub(super) fn lease(&self) -> Option<Lease> {
        if self.broken() {
            return None;
        }
        for (i, id) in self.ids.iter().enumerate() {
            let Some(id) = *id else { continue };
            let bit = 1u32 << i;
            if self.shared.used.fetch_or(bit, Ordering::AcqRel) & bit == 0 {
                return Some(Lease { shared: self.shared.clone(), idx: i, id });
            }
        }
        None
    }

    /// Rappel qui libère les cases rendues, s'il y en a (à ajouter à la peinture de l'image).
    pub(super) fn sweep_shape(&self, rect: Rect) -> Option<Shape> {
        if self.shared.to_free.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let shared = self.shared.clone();
        let cb = CallbackFn::new(move |_info, painter| {
            let mut g = shared.lock();
            if let Some(res) = g.as_mut() {
                free_released(painter.gl(), &shared, res);
            }
        });
        Some(Shape::Callback(PaintCallback { rect, callback: Arc::new(cb) }))
    }

    /// Fermeture de l'application (contexte courant) : tout est libéré.
    pub(super) fn exit(&mut self, gl: &glow::Context) {
        let Some(res) = self.shared.lock().take() else { return };
        unsafe {
            for p in [&res.nv12, &res.i420] {
                gl.delete_program(p.program);
            }
            gl.delete_vertex_array(res.vao);
            for (i, s) in res.slots.iter().enumerate() {
                for t in [s.y, s.c, s.v].into_iter().flatten() {
                    gl.delete_texture(t);
                }
                if let Some(f) = s.fbo {
                    gl.delete_framebuffer(f);
                }
                // Une cible inscrite appartient à egui, qui la détruit avec son peintre.
                if self.ids[i].is_none() {
                    gl.delete_texture(s.target);
                }
            }
        }
    }
}

/// Une case de la réserve prise par une tuile ; rendue à la chute.
pub(super) struct Lease {
    shared: Arc<Shared>,
    idx: usize,
    pub(super) id: TextureId,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let bit = 1u32 << self.idx;
        self.shared.to_free.fetch_or(bit, Ordering::AcqRel);
        self.shared.used.fetch_and(!bit, Ordering::AcqRel);
    }
}

impl Lease {
    /// Rappel de peinture qui téléverse `planes`, les convertit dans la texture
    /// cible de la case, puis rend les plans à `sink` pour l'image suivante.
    pub(super) fn pass_shape(&self, rect: Rect, planes: Planes, sink: &VideoSink, tile: &Tile) -> Shape {
        let (shared, idx) = (self.shared.clone(), self.idx);
        let (sink, tile) = (sink.clone(), tile.clone());
        let cell = Mutex::new(Some(planes));
        let cb = CallbackFn::new(move |_info, painter| {
            let Some(planes) = cell.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
            let gl = painter.gl();
            {
                let mut g = shared.lock();
                if let Some(res) = g.as_mut() {
                    free_released(gl, &shared, res);
                    if !shared.broken.load(Ordering::Relaxed)
                        && let Err(e) = convert(gl, res, idx, &planes)
                    {
                        shared.fail(&e);
                    }
                }
            }
            sink.give_back_planes(&tile, planes);
        });
        Shape::Callback(PaintCallback { rect, callback: Arc::new(cb) })
    }
}

/// Libère le stockage des cases rendues (et pas reprises depuis).
fn free_released(gl: &glow::Context, shared: &Shared, res: &mut Res) {
    let mut bits = shared.to_free.swap(0, Ordering::AcqRel);
    bits &= !shared.used.load(Ordering::Acquire);
    unsafe {
        for (i, s) in res.slots.iter_mut().enumerate() {
            if bits & (1 << i) == 0 {
                continue;
            }
            for t in [s.y.take(), s.c.take(), s.v.take()].into_iter().flatten() {
                gl.delete_texture(t);
            }
            if let Some(f) = s.fbo.take() {
                gl.delete_framebuffer(f);
            }
            if s.size != (0, 0) {
                gl.bind_texture(glow::TEXTURE_2D, Some(s.target));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 0, 0, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            (s.size, s.y_size, s.c_size, s.v_size, s.passes) = ((0, 0), (0, 0), (0, 0), (0, 0), 0);
        }
    }
}

/// L'état d'OpenGL que la passe modifie, pour le rendre tel quel.
struct Saved {
    fbo: Option<glow::Framebuffer>,
    viewport: [i32; 4],
    unpack: i32,
    program: Option<glow::Program>,
    active: i32,
    bound: [Option<glow::Texture>; 3],
    scissor: bool,
    blend: bool,
}

unsafe fn save(gl: &glow::Context) -> Saved {
    unsafe {
        let mut viewport = [0; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
        let active = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
        let mut bound = [None; 3];
        for (i, b) in bound.iter_mut().enumerate() {
            gl.active_texture(glow::TEXTURE0 + i as u32);
            *b = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        }
        Saved {
            fbo: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
            viewport,
            unpack: gl.get_parameter_i32(glow::UNPACK_ALIGNMENT),
            program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
            active,
            bound,
            scissor: gl.is_enabled(glow::SCISSOR_TEST),
            blend: gl.is_enabled(glow::BLEND),
        }
    }
}

unsafe fn restore(gl: &glow::Context, s: &Saved) {
    unsafe {
        for (i, b) in s.bound.iter().enumerate() {
            gl.active_texture(glow::TEXTURE0 + i as u32);
            gl.bind_texture(glow::TEXTURE_2D, *b);
        }
        gl.active_texture(s.active as u32);
        gl.use_program(s.program);
        gl.bind_framebuffer(glow::FRAMEBUFFER, s.fbo);
        gl.viewport(s.viewport[0], s.viewport[1], s.viewport[2], s.viewport[3]);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, s.unpack);
        for (cap, on) in [(glow::SCISSOR_TEST, s.scissor), (glow::BLEND, s.blend)] {
            if on {
                gl.enable(cap);
            } else {
                gl.disable(cap);
            }
        }
    }
}

/// Dépose un plan sur `unit` : stockage recréé au changement de taille, sinon mise à jour.
unsafe fn plane(gl: &glow::Context, unit: u32, tex: &mut Option<glow::Texture>, size: &mut (u32, u32), (w, h): (u32, u32), (internal, format): (u32, u32), data: &[u8]) -> Result<(), String> {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        let fresh = tex.is_none();
        let t = match *tex {
            Some(t) => t,
            None => {
                let t = gl.create_texture()?;
                *tex = Some(t);
                t
            }
        };
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        if fresh {
            for (p, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
            }
        }
        if fresh || *size != (w, h) {
            gl.tex_image_2d(glow::TEXTURE_2D, 0, internal as i32, w as i32, h as i32, 0, format, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(data)));
            *size = (w, h);
        } else {
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w as i32, h as i32, format, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(data)));
        }
        Ok(())
    }
}

/// Téléverse les plans de `p` et les convertit dans la cible de la case `idx`.
fn convert(gl: &glow::Context, res: &mut Res, idx: usize, p: &Planes) -> Result<(), String> {
    let (w, h) = (p.width, p.height);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (ow, oh) = p.out;
    if w == 0 || h == 0 || ow == 0 || oh == 0 {
        return Err("image vide".into());
    }
    // NV12 : le plan UV entrelacé ; I420 : U puis V. Dans les deux cas, 2 octets par bloc 2 × 2.
    let csize = cw as usize * ch as usize * 2;
    if p.y.len() != w as usize * h as usize || p.c.len() != csize {
        return Err("plans incohérents".into());
    }
    let Res { nv12, i420, vao, slots } = res;
    let s = &mut slots[idx];
    unsafe {
        let saved = save(gl);
        let out = (|| -> Result<(), String> {
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            plane(gl, 0, &mut s.y, &mut s.y_size, (w, h), (glow::R8, glow::RED), &p.y)?;
            // Changement de disposition (NV12 ↔ I420) : les plans de chrominance sont refaits.
            if s.nv12 != p.nv12 {
                for t in [s.c.take(), s.v.take()].into_iter().flatten() {
                    gl.delete_texture(t);
                }
                s.nv12 = p.nv12;
            }
            let mut csz = s.c_size;
            let mut vsz = s.v_size;
            if p.nv12 {
                plane(gl, 1, &mut s.c, &mut csz, (cw, ch), (glow::RG8, glow::RG), &p.c)?;
            } else {
                let (u, v) = p.c.split_at(csize / 2);
                plane(gl, 1, &mut s.c, &mut csz, (cw, ch), (glow::R8, glow::RED), u)?;

                plane(gl, 2, &mut s.v, &mut vsz, (cw, ch), (glow::R8, glow::RED), v)?;
            }
            (s.c_size, s.v_size) = (csz, vsz);
            // Cible : stockage à la taille rendue, accrochée à son FBO.
            gl.bind_texture(glow::TEXTURE_2D, Some(s.target));
            let new_target = s.size != (ow, oh);
            if new_target {
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, ow as i32, oh as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                for (p, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
                }
                s.size = (ow, oh);
            }
            let fbo = match s.fbo {
                Some(f) => f,
                None => {
                    let f = gl.create_framebuffer()?;
                    s.fbo = Some(f);
                    f
                }
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            if new_target || s.passes == 0 {
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(s.target), 0);
                if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                    return Err("cible de rendu refusée".into());
                }
            }
            // La passe : ni découpe, ni mélange, sur toute la cible.
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.viewport(0, 0, ow as i32, oh as i32);
            let prog = if p.nv12 { &*nv12 } else { &*i420 };
            gl.use_program(Some(prog.program));
            let k = ShaderCoeffs::of(p.color);
            gl.uniform_4_f32(prog.k0.as_ref(), k.y_black, k.y_gain, k.c_mid, k.rv);
            gl.uniform_3_f32(prog.k1.as_ref(), k.gu, k.gv, k.bu);
            gl.bind_vertex_array(Some(*vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            if s.passes < 3 {
                let e = gl.get_error();
                if e != glow::NO_ERROR {
                    return Err(format!("erreur OpenGL {e:#x}"));
                }
            }
            s.passes = s.passes.saturating_add(1);
            Ok(())
        })();
        restore(gl, &saved);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_version_du_shader_suit_celle_d_opengl() {
        assert_eq!(shader_header(3, 0, true).map(|h| h.0), Some("#version 300 es\n"));
        assert!(shader_header(2, 0, true).is_none(), "OpenGL ES 2 n'a ni R8 ni RG8");
        assert_eq!(shader_header(4, 6, false).map(|h| h.0), Some("#version 330 core\n"));
        assert_eq!(shader_header(3, 3, false).map(|h| h.0), Some("#version 330 core\n"));
        assert!(shader_header(3, 2, false).is_none());
        assert!(shader_header(2, 1, false).is_none());
    }

    #[test]
    fn les_deux_variantes_lisent_la_chrominance_comme_leur_disposition() {
        let (nv, i4) = (fragment_source(true), fragment_source(false));
        assert!(nv.contains("texture(tc, uv).rg") && !nv.contains("texture(tv, uv)"));
        assert!(i4.contains("texture(tv, uv).r") && !i4.contains(".rg;"));
        assert!(!nv.contains("CHROMA") && !i4.contains("CHROMA"));
    }
}
