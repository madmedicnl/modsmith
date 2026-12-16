use std::collections::BTreeMap;
use std::path::Path;

use glam::Vec3;

use crate::OsdError;

/// One vertex offset entry from a BodySlide `.osd` diff list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Diff {
    pub index: u16,
    pub offset: Vec3,
}

/// Parsed BodySlide/Outfit Studio shape data (`.osd`) file, version 1.
#[derive(Debug, Clone, Default)]
pub struct OsdFile {
    pub version: u32,
    /// Data name (e.g. `CBBEBreasts`) -> list of per-vertex offsets.
    pub data: BTreeMap<String, Vec<Diff>>,
}

fn read_u16(bytes: &[u8], offset: &mut usize) -> Result<u16, OsdError> {
    let end = *offset + 2;
    let slice = bytes
        .get(*offset..end)
        .ok_or(OsdError::Truncated("uint16"))?;
    *offset = end;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: &mut usize) -> Result<u32, OsdError> {
    let end = *offset + 4;
    let slice = bytes
        .get(*offset..end)
        .ok_or(OsdError::Truncated("uint32"))?;
    *offset = end;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(bytes: &[u8], offset: &mut usize) -> Result<f32, OsdError> {
    let end = *offset + 4;
    let slice = bytes
        .get(*offset..end)
        .ok_or(OsdError::Truncated("f32"))?;
    *offset = end;
    Ok(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

impl OsdFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, OsdError> {
        // `"OSD\0"_mci` written by BodySlide is 0x4F534400 -> bytes 00 44 53 4F.
        if bytes.len() < 12 || bytes[0..4] != [0x00, 0x44, 0x53, 0x4F] {
            return Err(OsdError::BadHeader);
        }
        let mut offset = 4usize;
        let version = read_u32(bytes, &mut offset)?;
        if version != 1 {
            return Err(OsdError::UnsupportedVersion(version));
        }
        let data_count = read_u32(bytes, &mut offset)?;
        let mut data = BTreeMap::new();
        for _ in 0..data_count {
            let name_len = *bytes
                .get(offset)
                .ok_or(OsdError::Truncated("name length"))? as usize;
            offset += 1;
            let name_bytes = bytes
                .get(offset..offset + name_len)
                .ok_or(OsdError::Truncated("data name"))?;
            offset += name_len;
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            let diff_size = read_u16(bytes, &mut offset)? as usize;
            let mut diffs = Vec::with_capacity(diff_size);
            for _ in 0..diff_size {
                let index = read_u16(bytes, &mut offset)?;
                let x = read_f32(bytes, &mut offset)?;
                let y = read_f32(bytes, &mut offset)?;
                let z = read_f32(bytes, &mut offset)?;
                diffs.push(Diff {
                    index,
                    offset: Vec3::new(x, y, z),
                });
            }
            data.insert(name, diffs);
        }
        Ok(Self { version, data })
    }

    pub fn read(path: &Path) -> Result<Self, OsdError> {
        let bytes = std::fs::read(path)?;
        Self::parse(&bytes)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, OsdError> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x00, 0x44, 0x53, 0x4F]);
        out.extend_from_slice(&self.version.to_le_bytes());
        let names: Vec<&String> = self.data.keys().collect();
        if names.len() > u32::MAX as usize {
            return Err(OsdError::Truncated("data count"));
        }
        out.extend_from_slice(&(names.len() as u32).to_le_bytes());
        for name in names {
            let bytes = name.as_bytes();
            if bytes.len() > 255 {
                return Err(OsdError::Truncated("data name length"));
            }
            out.push(bytes.len() as u8);
            out.extend_from_slice(bytes);
            let diffs = &self.data[name];
            if diffs.len() > u16::MAX as usize {
                return Err(OsdError::Truncated("diff count"));
            }
            out.extend_from_slice(&(diffs.len() as u16).to_le_bytes());
            for diff in diffs {
                out.extend_from_slice(&diff.index.to_le_bytes());
                out.extend_from_slice(&diff.offset.x.to_le_bytes());
                out.extend_from_slice(&diff.offset.y.to_le_bytes());
                out.extend_from_slice(&diff.offset.z.to_le_bytes());
            }
        }
        Ok(out)
    }

    pub fn write(&self, path: &Path) -> Result<(), OsdError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_bytes()?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_osd() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x00, 0x44, 0x53, 0x4F]); // header
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.push(4);
        out.extend_from_slice(b"Test");
        out.extend_from_slice(&2u16.to_le_bytes());
        for (index, x) in [(3u16, 0.5f32), (7, -1.25)] {
            out.extend_from_slice(&index.to_le_bytes());
            out.extend_from_slice(&x.to_le_bytes());
            out.extend_from_slice(&2.0f32.to_le_bytes());
            out.extend_from_slice(&3.0f32.to_le_bytes());
        }
        out
    }

    #[test]
    fn parses_v1_osd() {
        let osd = OsdFile::parse(&sample_osd()).unwrap();
        assert_eq!(osd.version, 1);
        let diffs = &osd.data["Test"];
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0], Diff { index: 3, offset: Vec3::new(0.5, 2.0, 3.0) });
        assert_eq!(diffs[1], Diff { index: 7, offset: Vec3::new(-1.25, 2.0, 3.0) });
    }

    #[test]
    fn roundtrips_written_osd() {
        let mut osd = OsdFile { version: 1, data: BTreeMap::new() };
        osd.data.insert(
            "Morph1".to_owned(),
            vec![
                Diff { index: 0, offset: Vec3::new(0.5, -0.25, 1.0) },
                Diff { index: 65535, offset: Vec3::new(-2.0, 3.0, 0.0) },
            ],
        );
        let bytes = osd.to_bytes().unwrap();
        let parsed = OsdFile::parse(&bytes).unwrap();
        assert_eq!(parsed.data["Morph1"], osd.data["Morph1"]);
    }

    #[test]
    fn rejects_bad_header_and_truncation() {
        assert!(matches!(OsdFile::parse(b"nope"), Err(OsdError::BadHeader)));
        let mut bytes = sample_osd();
        bytes.truncate(20);
        assert!(OsdFile::parse(&bytes).is_err());
    }
}
