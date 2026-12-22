use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::Path;

use glam::Vec3;

#[repr(C)]
struct RawMesh {
    name: [c_char; 128],
    positions: *mut f32,
    normals: *mut f32,
    uvs: *mut f32,
    indices: *mut u32,
    vertex_count: u32,
    index_count: u32,
    uv_count: u32,
}

unsafe extern "C" {
    fn ms_nif_load(path: *const c_char, err: *mut c_char, err_len: usize) -> *mut c_void;
    fn ms_nif_free(handle: *mut c_void);
    fn ms_nif_shape_count(handle: *mut c_void) -> c_uint;
    fn ms_nif_shape_mesh(
        handle: *mut c_void,
        index: c_uint,
        out: *mut RawMesh,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_mesh_free(mesh: *mut RawMesh);
    fn ms_nif_set_shape_positions(
        handle: *mut c_void,
        index: c_uint,
        xyz: *const f32,
        count: c_uint,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_set_shape_normals(
        handle: *mut c_void,
        index: c_uint,
        xyz: *const f32,
        count: c_uint,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_save(handle: *mut c_void, path: *const c_char, err: *mut c_char, err_len: usize) -> c_int;
    fn ms_nif_shape_name(handle: *mut c_void, index: c_uint, out: *mut c_char, out_len: usize) -> c_int;
    fn ms_nif_retain_shapes(
        handle: *mut c_void,
        names: *const *const c_char,
        count: c_uint,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_clone_shape_from(
        dest: *mut c_void,
        src: *mut c_void,
        src_name: *const c_char,
        dest_name: *const c_char,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_set_shape_uvs(
        handle: *mut c_void,
        index: c_uint,
        uvs: *const f32,
        count: c_uint,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_get_shape_textures(
        handle: *mut c_void,
        index: c_uint,
        out: *mut c_char,
        out_len: usize,
    ) -> c_int;
    fn ms_nif_get_shape_material(
        handle: *mut c_void,
        index: c_uint,
        out: *mut c_char,
        out_len: usize,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_set_shape_material(
        handle: *mut c_void,
        index: c_uint,
        material: *const c_char,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_set_bodytri(
        handle: *mut c_void,
        tri_path: *const c_char,
        to_root: c_int,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_set_dynamic_all(handle: *mut c_void) -> c_int;
    fn ms_nif_shape_bones(handle: *mut c_void, index: c_uint, out: *mut c_char, out_len: usize) -> c_int;
    fn ms_nif_get_vert_weights(
        handle: *mut c_void,
        index: c_uint,
        out_bones: *mut u8,
        out_weights: *mut f32,
        max_vertices: c_uint,
        out_count: *mut c_uint,
    ) -> c_int;
    fn ms_nif_set_vert_weights_batch(
        handle: *mut c_void,
        index: c_uint,
        verts: *const u16,
        bones4: *const u8,
        weights4: *const f32,
        count: c_uint,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_delete_verts(
        handle: *mut c_void,
        index: c_uint,
        indices: *const u16,
        count: c_uint,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn ms_nif_build_inline_precombine(
        out_path: *const c_char,
        root_name: *const c_char,
        sources: *const PrecombineSourceRaw,
        count: u32,
        out_shapes: *mut u32,
        out_skipped: *mut u32,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
}

#[repr(C)]
struct PrecombineSourceRaw {
    path: *const c_char,
    label: *const c_char,
    translation: [f32; 3],
    rotation: [f32; 9],
    scale: f32,
}

#[derive(Debug, Clone)]
pub struct InlinePrecombineSource {
    pub path: std::path::PathBuf,
    pub label: String,
    pub translation: [f32; 3],
    pub rotation: [f32; 9],
    pub scale: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InlinePrecombineOutcome {
    pub shapes: u32,
    pub skipped: u32,
}

/// Build a standard inline-geometry NIF combining static source meshes at
/// world transforms. Used by the own offline precombine builder (step 3b).
pub fn build_inline_precombine(
    out_path: &Path,
    root_name: &str,
    sources: &[InlinePrecombineSource],
) -> Result<InlinePrecombineOutcome, NifError> {
    let c_out = CString::new(out_path.to_string_lossy().as_bytes()).map_err(|_| NifError::BadPath)?;
    let c_root = CString::new(root_name).map_err(|_| NifError::BadPath)?;
    let mut c_paths = Vec::with_capacity(sources.len());
    let mut c_labels = Vec::with_capacity(sources.len());
    for source in sources {
        c_paths.push(
            CString::new(source.path.to_string_lossy().as_bytes()).map_err(|_| NifError::BadPath)?,
        );
        c_labels.push(CString::new(source.label.as_str()).map_err(|_| NifError::BadPath)?);
    }
    let raw: Vec<PrecombineSourceRaw> = sources
        .iter()
        .enumerate()
        .map(|(index, source)| PrecombineSourceRaw {
            path: c_paths[index].as_ptr(),
            label: c_labels[index].as_ptr(),
            translation: source.translation,
            rotation: source.rotation,
            scale: source.scale,
        })
        .collect();
    let mut shapes = 0u32;
    let mut skipped = 0u32;
    let mut err = error_buffer();
    // SAFETY: pointers reference live CStrings/raw array for the call duration.
    let rc = unsafe {
        ms_nif_build_inline_precombine(
            c_out.as_ptr(),
            c_root.as_ptr(),
            raw.as_ptr(),
            raw.len() as u32,
            &mut shapes,
            &mut skipped,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if rc != 0 {
        return Err(NifError::ShapeOp {
            path: out_path.display().to_string(),
            index: 0,
            message: message_from(&err),
        });
    }
    Ok(InlinePrecombineOutcome { shapes, skipped })
}

#[derive(Debug, thiserror::Error)]
pub enum NifError {
    #[error("path contains an interior NUL")]
    BadPath,
    #[error("failed to open {path}: {message}")]
    Open { path: String, message: String },
    #[error("failed to read shape {index} of {path}: {message}")]
    Shape {
        path: String,
        index: u32,
        message: String,
    },
    #[error("failed to modify shape {index} of {path}: {message}")]
    ShapeOp {
        path: String,
        index: u32,
        message: String,
    },
    #[error("failed to save {path}: {message}")]
    Save { path: String, message: String },
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Per-vertex texture coordinates (empty if the NIF shape has no UVs).
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl Mesh {
    /// Recompute area-weighted smooth vertex normals from the current positions
    /// and triangles (used after morphing).
    pub fn recompute_normals(&mut self) {
        if self.positions.is_empty() {
            return;
        }
        let mut normals = vec![Vec3::ZERO; self.positions.len()];
        for tri in self.indices.as_chunks::<3>().0 {
            let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if a >= normals.len() || b >= normals.len() || c >= normals.len() {
                continue;
            }
            let pa = Vec3::from(self.positions[a]);
            let pb = Vec3::from(self.positions[b]);
            let pc = Vec3::from(self.positions[c]);
            let face = (pb - pa).cross(pc - pa);
            normals[a] += face;
            normals[b] += face;
            normals[c] += face;
        }
        self.normals.resize(self.positions.len(), [0.0, 0.0, 0.0]);
        for (slot, normal) in self.normals.iter_mut().zip(&normals) {
            *slot = normal.try_normalize().unwrap_or(Vec3::Y).into();
        }
    }

    /// Compute smooth vertex normals for vertices whose NIF normals are missing.
    pub fn fill_missing_normals(&mut self) {
        if self.normals.iter().any(|n| n != &[0.0, 0.0, 0.0]) {
            return;
        }
        let mut normals = vec![Vec3::ZERO; self.positions.len()];
        for tri in self.indices.as_chunks::<3>().0 {
            let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            let pa = Vec3::from(self.positions[a]);
            let pb = Vec3::from(self.positions[b]);
            let pc = Vec3::from(self.positions[c]);
            let face = (pb - pa).cross(pc - pa);
            normals[a] += face;
            normals[b] += face;
            normals[c] += face;
        }
        for (slot, normal) in self.normals.iter_mut().zip(&normals) {
            *slot = normal.try_normalize().unwrap_or(Vec3::Y).into();
        }
    }
}

fn error_buffer() -> [c_char; 256] {
    [0; 256]
}

fn message_from(buf: &[c_char]) -> String {
    // SAFETY: the shim always NUL-terminates within the buffer.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

pub struct NifFile {
    handle: *mut c_void,
    path: String,
}

impl NifFile {
    pub fn open(path: &Path) -> Result<Self, NifError> {
        let c_path =
            CString::new(path.to_string_lossy().as_bytes()).map_err(|_| NifError::BadPath)?;
        let mut err = error_buffer();
        // SAFETY: c_path is a valid NUL-terminated string; err buffer is valid for err.len().
        let handle = unsafe { ms_nif_load(c_path.as_ptr(), err.as_mut_ptr(), err.len()) };
        if handle.is_null() {
            return Err(NifError::Open {
                path: path.display().to_string(),
                message: message_from(&err),
            });
        }
        Ok(Self {
            handle,
            path: path.display().to_string(),
        })
    }

    pub fn shape_count(&self) -> u32 {
        // SAFETY: handle is valid until drop.
        unsafe { ms_nif_shape_count(self.handle) }
    }

    /// Names of all NIF shapes (including shapes without renderable geometry).
    pub fn shape_names(&self) -> Result<Vec<String>, NifError> {
        let mut names = Vec::new();
        for index in 0..self.shape_count() {
            let mut buf = [0i8; 256];
            // SAFETY: buf is writable for buf.len() bytes; shape name is NUL-terminated.
            let rc = unsafe {
                ms_nif_shape_name(
                    self.handle,
                    index,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len(),
                )
            };
            if rc == 0 {
                let text = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
                    .to_string_lossy()
                    .into_owned();
                names.push(text);
            }
        }
        Ok(names)
    }

    /// Delete every shape whose name is not in `keep`.
    pub fn retain_shapes(&self, keep: &[&str]) -> Result<(), NifError> {
        let c_names: Vec<CString> = keep
            .iter()
            .map(|name| CString::new(*name).map_err(|_| NifError::BadPath))
            .collect::<Result<_, _>>()?;
        let ptrs: Vec<*const c_char> = c_names.iter().map(|name| name.as_ptr()).collect();
        let mut err = error_buffer();
        // SAFETY: ptrs points to c_names strings which outlive the call.
        let rc = unsafe {
            ms_nif_retain_shapes(
                self.handle,
                ptrs.as_ptr(),
                ptrs.len() as u32,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index: 0,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    /// Clone one shape from another NIF into this NIF under `dest_name`.
    pub fn clone_shape_from(
        &self,
        source: &NifFile,
        source_shape: &str,
        dest_name: &str,
    ) -> Result<(), NifError> {
        let c_src = CString::new(source_shape).map_err(|_| NifError::BadPath)?;
        let c_dest = CString::new(dest_name).map_err(|_| NifError::BadPath)?;
        let mut err = error_buffer();
        // SAFETY: handles and C strings are valid for the call.
        let rc = unsafe {
            ms_nif_clone_shape_from(
                self.handle,
                source.handle,
                c_src.as_ptr(),
                c_dest.as_ptr(),
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index: 0,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    pub fn shape_mesh(&self, index: u32) -> Result<Mesh, NifError> {
        let mut raw = RawMesh {
            name: [0; 128],
            positions: std::ptr::null_mut(),
            normals: std::ptr::null_mut(),
            uvs: std::ptr::null_mut(),
            indices: std::ptr::null_mut(),
            vertex_count: 0,
            index_count: 0,
            uv_count: 0,
        };
        let mut err = error_buffer();
        // SAFETY: handle and out-pointer are valid; the shim initializes raw.
        let rc = unsafe {
            ms_nif_shape_mesh(
                self.handle,
                index,
                &mut raw,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::Shape {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        // SAFETY: raw holds freshly allocated arrays of the advertised lengths.
        let mesh = unsafe {
            let name = CStr::from_ptr(raw.name.as_ptr())
                .to_string_lossy()
                .into_owned();
            let pos_slice =
                std::slice::from_raw_parts(raw.positions, raw.vertex_count as usize * 3);
            let nrm_slice =
                std::slice::from_raw_parts(raw.normals, raw.vertex_count as usize * 3);
            let idx_slice =
                std::slice::from_raw_parts(raw.indices, raw.index_count as usize);
            let positions = pos_slice.as_chunks::<3>().0.to_vec();
            let normals = nrm_slice.as_chunks::<3>().0.to_vec();
            let uvs = if !raw.uvs.is_null() && raw.uv_count as usize == raw.vertex_count as usize {
                let uv_slice =
                    std::slice::from_raw_parts(raw.uvs, raw.uv_count as usize * 2);
                uv_slice.as_chunks::<2>().0.to_vec()
            } else {
                Vec::new()
            };
            let indices = idx_slice.to_vec();
            ms_mesh_free(&mut raw as *mut RawMesh);
            Mesh {
                name,
                positions,
                normals,
                uvs,
                indices,
            }
        };
        Ok(mesh)
    }

    /// Replace all vertex positions of a renderable shape by index.
    pub fn set_shape_positions(&self, index: u32, positions: &[[f32; 3]]) -> Result<(), NifError> {
        let flat: Vec<f32> = positions.iter().flat_map(|p| p.iter().copied()).collect();
        let mut err = error_buffer();
        // SAFETY: flat has 3*positions.len() floats; handle is valid.
        let rc = unsafe {
            ms_nif_set_shape_positions(
                self.handle,
                index,
                flat.as_ptr(),
                positions.len() as u32,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    /// Replace vertex normals of a renderable shape by index.
    pub fn set_shape_normals(&self, index: u32, normals: &[[f32; 3]]) -> Result<(), NifError> {
        let flat: Vec<f32> = normals.iter().flat_map(|n| n.iter().copied()).collect();
        let mut err = error_buffer();
        // SAFETY: flat has 3*normals.len() floats; handle is valid.
        let rc = unsafe {
            ms_nif_set_shape_normals(
                self.handle,
                index,
                flat.as_ptr(),
                normals.len() as u32,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    pub fn set_shape_uvs(&self, index: u32, uvs: &[[f32; 2]]) -> Result<(), NifError> {
        let flat: Vec<f32> = uvs.iter().flat_map(|uv| uv.iter().copied()).collect();
        let mut err = error_buffer();
        // SAFETY: flat has 2*uvs.len() floats; handle is valid.
        let rc = unsafe {
            ms_nif_set_shape_uvs(
                self.handle,
                index,
                flat.as_ptr(),
                uvs.len() as u32,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    /// Texture paths referenced by the shader of shape `index`.
    pub fn shape_texture_paths(&self, index: u32) -> Result<Vec<String>, NifError> {
        let mut buf = [0i8; 4096];
        // SAFETY: buf is valid for buf.len() bytes.
        let rc = unsafe {
            ms_nif_get_shape_textures(
                self.handle,
                index,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
            )
        };
        if rc != 0 {
            return Ok(Vec::new());
        }
        let text = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_string_lossy()
            .into_owned();
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Material file path (BSLightingShaderProperty root material, usually
    /// `Materials\...\Name.bgsm`) referenced by shape `index`.
    pub fn shape_material(&self, index: u32) -> Result<String, NifError> {
        let mut buf = [0i8; 1024];
        let mut err = error_buffer();
        // SAFETY: buf is writable for buf.len() bytes; handle is valid.
        let rc = unsafe {
            ms_nif_get_shape_material(
                self.handle,
                index,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::Shape {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        let text = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_string_lossy()
            .into_owned();
        Ok(text)
    }

    /// Rewrite the shader material file path of shape `index` (FO4 BGSM/BGEM).
    pub fn set_shape_material(&self, index: u32, material: &str) -> Result<(), NifError> {
        let c_material = CString::new(material).map_err(|_| NifError::BadPath)?;
        let mut err = error_buffer();
        // SAFETY: c_material is NUL-terminated; handle is valid.
        let rc = unsafe {
            ms_nif_set_shape_material(
                self.handle,
                index,
                c_material.as_ptr(),
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    /// All texture paths referenced by the renderable shapes of this NIF.
    pub fn all_texture_paths(&self) -> Result<Vec<String>, NifError> {
        let mut out = Vec::new();
        for index in 0..self.shape_count() {
            for path in self.shape_texture_paths(index)? {
                if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&path)) {
                    out.push(path);
                }
            }
        }
        Ok(out)
    }

    /// Skinning bone names used by shape `index` (weight bone ids index this list).
    pub fn shape_bones(&self, index: u32) -> Result<Vec<String>, NifError> {
        let mut buf = [0i8; 16384];
        // SAFETY: buf is valid for buf.len() bytes; handle is valid.
        let rc = unsafe {
            ms_nif_shape_bones(
                self.handle,
                index,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
            )
        };
        if rc != 0 {
            return Ok(Vec::new());
        }
        let text = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_string_lossy()
            .into_owned();
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Raw 4-slot bone weights per vertex (FO4 `BSTriShape` vertex data).
    pub fn shape_vertex_weights(
        &self,
        index: u32,
        max_vertices: usize,
    ) -> Result<Vec<[(u8, f32); 4]>, NifError> {
        let mut bones = vec![0u8; max_vertices * 4];
        let mut weights = vec![0.0f32; max_vertices * 4];
        let mut count = 0u32;
        // SAFETY: output buffers have room for max_vertices*4 entries.
        let rc = unsafe {
            ms_nif_get_vert_weights(
                self.handle,
                index,
                bones.as_mut_ptr(),
                weights.as_mut_ptr(),
                max_vertices as u32,
                &mut count,
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: "weight editing is only supported for FO4 BSTriShape meshes".to_owned(),
            });
        }
        let mut out = Vec::with_capacity(count as usize);
        for vertex in 0..count as usize {
            let mut slots = [(0u8, 0.0f32); 4];
            for k in 0..4 {
                slots[k] = (bones[vertex * 4 + k], weights[vertex * 4 + k]);
            }
            out.push(slots);
        }
        Ok(out)
    }

    /// Replace bone weights for a batch of vertices.
    pub fn set_vertex_weights_batch(
        &self,
        index: u32,
        updates: &[(u16, [(u8, f32); 4])],
    ) -> Result<(), NifError> {
        let verts: Vec<u16> = updates.iter().map(|(v, _)| *v).collect();
        let mut bones = Vec::with_capacity(updates.len() * 4);
        let mut weights = Vec::with_capacity(updates.len() * 4);
        for (_, slots) in updates {
            for (bone, weight) in slots {
                bones.push(*bone);
                weights.push(*weight);
            }
        }
        let mut err = error_buffer();
        // SAFETY: arrays lengths match updates.len()*4; handle is valid.
        let rc = unsafe {
            ms_nif_set_vert_weights_batch(
                self.handle,
                index,
                verts.as_ptr(),
                bones.as_ptr(),
                weights.as_ptr(),
                updates.len() as u32,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    /// Delete vertices by index from a shape (updates geometry, normals, UVs,
    /// skinning data and partitions via nifly).
    pub fn delete_verts(&self, index: u32, indices: &[u16]) -> Result<(), NifError> {
        if indices.is_empty() {
            return Ok(());
        }
        let mut err = error_buffer();
        // SAFETY: indices is valid for indices.len() u16 values; handle is valid.
        let rc = unsafe {
            ms_nif_delete_verts(
                self.handle,
                index,
                indices.as_ptr(),
                indices.len() as u32,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::ShapeOp {
                path: self.path.clone(),
                index,
                message: message_from(&err),
            });
        }
        Ok(())
    }

    /// Attach the `BODYTRI` extra data string (replacing any existing one) and
    /// flag all shapes as dynamic/mutable so the game can apply TRI morphs.
    pub fn set_bodytri_and_dynamic(&self, tri_path: &str, to_root: bool) -> Result<(), NifError> {
        let c_path = CString::new(tri_path).map_err(|_| NifError::BadPath)?;
        let mut err = error_buffer();
        let rc = unsafe {
            ms_nif_set_bodytri(
                self.handle,
                c_path.as_ptr(),
                if to_root { 1 } else { 0 },
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if rc != 0 {
            return Err(NifError::Save {
                path: self.path.clone(),
                message: message_from(&err),
            });
        }
        unsafe { ms_nif_set_dynamic_all(self.handle) };
        Ok(())
    }

    /// Save the NIF (in place, i.e. to the same path it was opened from).
    pub fn save_to(&self, path: &Path) -> Result<(), NifError> {
        let c_path =
            CString::new(path.to_string_lossy().as_bytes()).map_err(|_| NifError::BadPath)?;
        let mut err = error_buffer();
        // SAFETY: c_path is valid NUL-terminated; handle is valid.
        let rc = unsafe { ms_nif_save(self.handle, c_path.as_ptr(), err.as_mut_ptr(), err.len()) };
        if rc != 0 {
            return Err(NifError::Save {
                path: path.display().to_string(),
                message: message_from(&err),
            });
        }
        Ok(())
    }

    pub fn meshes(&self) -> Result<Vec<Mesh>, NifError> {
        let mut meshes = Vec::new();
        for index in 0..self.shape_count() {
            match self.shape_mesh(index) {
                Ok(mut mesh) => {
                    mesh.fill_missing_normals();
                    meshes.push(mesh);
                }
                Err(NifError::Shape { .. }) => continue,
                Err(other) => return Err(other),
            }
        }
        Ok(meshes)
    }
}

impl Drop for NifFile {
    fn drop(&mut self) {
        // SAFETY: handle came from ms_nif_load and is freed once.
        unsafe { ms_nif_free(self.handle) };
    }
}
