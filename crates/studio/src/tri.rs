use std::path::Path;

use glam::Vec3;

use crate::StudioError;

/// On-disk magic written by BodySlide's `"TRIP"_mci` (MSVC packs chars reversed
/// into the little-endian integer -> bytes `PIRT`).
const TRI_MAGIC: [u8; 4] = [0x50, 0x49, 0x52, 0x54];

#[derive(Debug, Clone, PartialEq)]
pub struct TriMorph {
    pub name: String,
    /// Quantized position (or UV) offsets as stored: vertex index + offset.
    pub offsets: Vec<(u16, Vec3)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TriShape {
    pub name: String,
    pub morphs: Vec<TriMorph>,
}

/// RaceMenu / LooksMenu body morph file (`.tri`, BodySlide `TriFile`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriFile {
    pub shapes: Vec<TriShape>,
    pub uv_shapes: Vec<TriShape>,
}

fn read_u8(bytes: &[u8], offset: &mut usize) -> Result<u8, StudioError> {
    let value = *bytes
        .get(*offset)
        .ok_or(StudioError::Invalid("truncated TRI file".to_owned()))?;
    *offset += 1;
    Ok(value)
}

fn read_u16(bytes: &[u8], offset: &mut usize) -> Result<u16, StudioError> {
    let end = *offset + 2;
    let slice = bytes
        .get(*offset..end)
        .ok_or(StudioError::Invalid("truncated TRI file".to_owned()))?;
    *offset = end;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> Result<u32, StudioError> {
    let end = *offset + 4;
    let slice = bytes
        .get(*offset..end)
        .ok_or(StudioError::Invalid("truncated TRI file".to_owned()))?;
    *offset = end;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_string(bytes: &[u8], offset: &mut usize) -> Result<String, StudioError> {
    let len = read_u8(bytes, offset)? as usize;
    let end = *offset + len;
    let slice = bytes
        .get(*offset..end)
        .ok_or(StudioError::Invalid("truncated TRI string".to_owned()))?;
    *offset = end;
    Ok(String::from_utf8_lossy(slice).into_owned())
}

fn read_section(bytes: &[u8], offset: &mut usize, uv: bool) -> Result<Vec<TriShape>, StudioError> {
    let shape_count = read_u16(bytes, offset)? as usize;
    let mut shapes = Vec::with_capacity(shape_count);
    for _ in 0..shape_count {
        let name = read_string(bytes, offset)?;
        let morph_count = read_u16(bytes, offset)? as usize;
        let mut morphs = Vec::with_capacity(morph_count);
        for _ in 0..morph_count {
            let morph_name = read_string(bytes, offset)?;
            let mult = f32::from_bits(read_u32(bytes, offset)?);
            let vert_count = read_u16(bytes, offset)? as usize;
            let mut offsets = Vec::with_capacity(vert_count);
            for _ in 0..vert_count {
                let id = read_u16(bytes, offset)?;
                let x = read_u16(bytes, offset)? as i16;
                let y = read_u16(bytes, offset)? as i16;
                let z = if uv { 0i16 } else { read_u16(bytes, offset)? as i16 };
                let offset_vec = Vec3::new(
                    x as f32 * mult,
                    y as f32 * mult,
                    z as f32 * mult,
                );
                if offset_vec.x != 0.0 || offset_vec.y != 0.0 || offset_vec.z != 0.0 {
                    offsets.push((id, offset_vec));
                }
            }
            morphs.push(TriMorph {
                name: morph_name,
                offsets,
            });
        }
        shapes.push(TriShape { name, morphs });
    }
    Ok(shapes)
}

impl TriFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, StudioError> {
        if bytes.len() < 6 || bytes[0..4] != TRI_MAGIC {
            return Err(StudioError::Invalid("not a BodySlide TRI file".to_owned()));
        }
        let mut offset = 4usize;
        let shapes = read_section(bytes, &mut offset, false)?;
        let uv_shapes = if offset < bytes.len() {
            read_section(bytes, &mut offset, true)?
        } else {
            Vec::new()
        };
        Ok(Self { shapes, uv_shapes })
    }

    pub fn read(path: &Path) -> Result<Self, StudioError> {
        let bytes = std::fs::read(path)?;
        Self::parse(&bytes)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, StudioError> {
        let mut out = Vec::new();
        out.extend_from_slice(&TRI_MAGIC);
        write_section(&mut out, &self.shapes, false)?;
        write_section(&mut out, &self.uv_shapes, true)?;
        Ok(out)
    }

    pub fn write(&self, path: &Path) -> Result<(), StudioError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_bytes()?)?;
        Ok(())
    }
}

fn write_string(out: &mut Vec<u8>, value: &str) {
    let bytes = value.as_bytes();
    let len = bytes.len().min(255);
    out.push(len as u8);
    out.extend_from_slice(&bytes[..len]);
}

fn has_nonzero_offsets(morph: &TriMorph) -> bool {
    morph
        .offsets
        .iter()
        .any(|(_, v)| v.x != 0.0 || v.y != 0.0 || v.z != 0.0)
}

fn write_section(out: &mut Vec<u8>, shapes: &[TriShape], uv: bool) -> Result<(), StudioError> {
    // BodySlide .osp files occasionally contain a slider whose .osd offsets are
    // all zero for an outfit shape. Such a morph has no visual effect and cannot
    // be quantized (the scale factor would be zero); omit it instead of failing
    // the whole outfit build.
    let non_empty: Vec<&TriShape> = shapes
        .iter()
        .filter(|shape| shape.morphs.iter().any(has_nonzero_offsets))
        .collect();
    out.extend_from_slice(&(non_empty.len() as u16).to_le_bytes());
    for shape in non_empty {
        write_string(out, &shape.name);
        let morphs: Vec<&TriMorph> = shape
            .morphs
            .iter()
            .filter(|m| has_nonzero_offsets(m))
            .collect();
        out.extend_from_slice(&(morphs.len() as u16).to_le_bytes());
        for morph in morphs {
            write_string(out, &morph.name);
            let mut mult = 0.0f32;
            for (_, v) in &morph.offsets {
                mult = mult.max(v.x.abs()).max(v.y.abs()).max(v.z.abs());
            }
            mult /= 32767.0;
            out.extend_from_slice(&mult.to_le_bytes());
            out.extend_from_slice(&(morph.offsets.len() as u16).to_le_bytes());
            for (id, v) in &morph.offsets {
                let quantize = |value: f32| -> i16 {
                    (value / mult).round().clamp(-32768.0, 32767.0) as i16
                };
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(&quantize(v.x).to_le_bytes());
                out.extend_from_slice(&quantize(v.y).to_le_bytes());
                if uv {
                    // UV offsets only store x/y.
                    continue;
                }
                out.extend_from_slice(&quantize(v.z).to_le_bytes());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_positions_and_uv() {
        let tri = TriFile {
            shapes: vec![TriShape {
                name: "CBBE".to_owned(),
                morphs: vec![TriMorph {
                    name: "Breasts".to_owned(),
                    offsets: vec![(0, Vec3::new(0.5, -1.25, 2.0)), (42, Vec3::new(-0.1, 0.0, 0.25))],
                }],
            }],
            uv_shapes: vec![TriShape {
                name: "Outfit".to_owned(),
                morphs: vec![TriMorph {
                    name: "UVShift".to_owned(),
                    offsets: vec![(3, Vec3::new(0.01, -0.02, 0.0))],
                }],
            }],
        };
        let bytes = tri.to_bytes().unwrap();
        assert_eq!(&bytes[0..4], &TRI_MAGIC);
        let parsed = TriFile::parse(&bytes).unwrap();
        assert_eq!(parsed.shapes.len(), 1);
        assert_eq!(parsed.shapes[0].name, "CBBE");
        assert_eq!(parsed.shapes[0].morphs[0].name, "Breasts");
        assert_eq!(parsed.shapes[0].morphs[0].offsets.len(), 2);
        let (id, v) = parsed.shapes[0].morphs[0].offsets[0];
        assert_eq!(id, 0);
        // Quantization precision is ~max/32767 (~6e-5 for 2.0).
        assert!((v.x - 0.5).abs() < 0.001);
        assert!((v.y + 1.25).abs() < 0.001);
        assert!((v.z - 2.0).abs() < 0.001);
        assert_eq!(parsed.uv_shapes.len(), 1);
        assert_eq!(parsed.uv_shapes[0].morphs[0].offsets[0].1.z, 0.0);
    }

    #[test]
    fn rejects_bad_magic_and_truncation() {
        assert!(TriFile::parse(b"not a tri").is_err());
        let mut bytes = vec![0x50, 0x49, 0x52, 0x54];
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.push(10);
        bytes.extend_from_slice(b"CBBE");
        assert!(TriFile::parse(&bytes).is_err());
    }
}
