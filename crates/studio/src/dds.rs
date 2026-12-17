//! Minimal DDS decoder for preview textures (DXT1/DXT3/DXT5/BC1/BC3 and
//! uncompressed 24/32-bit RGB(A)). Only the top mip level is decoded; enough
//! for the Studio preview, not a general image library.

fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn c565(c: u16) -> [u8; 3] {
    let r = ((c >> 11) & 0x1F) as u32;
    let g = ((c >> 5) & 0x3F) as u32;
    let b = (c & 0x1F) as u32;
    [
        ((r * 255 + 15) / 31) as u8,
        ((g * 255 + 31) / 63) as u8,
        ((b * 255 + 15) / 31) as u8,
    ]
}

fn put_pixel(out: &mut [u8], width: usize, x: usize, y: usize, rgba: [u8; 4]) {
    let i = (y * width + x) * 4;
    out[i] = rgba[0];
    out[i + 1] = rgba[1];
    out[i + 2] = rgba[2];
    out[i + 3] = rgba[3];
}

fn decode_color_block(block: &[u8], always_four: bool) -> [[u8; 4]; 4] {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let rgb0 = c565(c0);
    let rgb1 = c565(c1);
    let mut palette = [[0u8; 4]; 4];
    palette[0] = [rgb0[0], rgb0[1], rgb0[2], 255];
    palette[1] = [rgb1[0], rgb1[1], rgb1[2], 255];
    if always_four || c0 > c1 {
        palette[2] = [
            ((2 * rgb0[0] as u16 + rgb1[0] as u16) / 3) as u8,
            ((2 * rgb0[1] as u16 + rgb1[1] as u16) / 3) as u8,
            ((2 * rgb0[2] as u16 + rgb1[2] as u16) / 3) as u8,
            255,
        ];
        palette[3] = [
            ((rgb0[0] as u16 + 2 * rgb1[0] as u16) / 3) as u8,
            ((rgb0[1] as u16 + 2 * rgb1[1] as u16) / 3) as u8,
            ((rgb0[2] as u16 + 2 * rgb1[2] as u16) / 3) as u8,
            255,
        ];
    } else {
        palette[2] = [
            ((rgb0[0] as u16 + rgb1[0] as u16) / 2) as u8,
            ((rgb0[1] as u16 + rgb1[1] as u16) / 2) as u8,
            ((rgb0[2] as u16 + rgb1[2] as u16) / 2) as u8,
            255,
        ];
        palette[3] = [0, 0, 0, 0];
    }
    palette
}

fn decode_bc1(data: &[u8], width: usize, height: usize, fourcc_alpha: bool) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let need = blocks_x * blocks_y * 8;
    if data.len() < need {
        return Err("truncated DXT1 data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[(by * blocks_x + bx) * 8..][..8];
            let palette = decode_color_block(block, false);
            let bits = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let idx = ((bits >> (2 * (py * 4 + px))) & 3) as usize;
                    let mut px4 = palette[idx];
                    if idx == 3 && !fourcc_alpha {
                        let c0 = u16::from_le_bytes([block[0], block[1]]);
                        let c1 = u16::from_le_bytes([block[2], block[3]]);
                        if c0 <= c1 {
                            px4 = [0, 0, 0, 0];
                        }
                    }
                    put_pixel(&mut out, width, x, y, px4);
                }
            }
        }
    }
    Ok(out)
}

fn decode_bc2(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let need = blocks_x * blocks_y * 16;
    if data.len() < need {
        return Err("truncated DXT3 data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[(by * blocks_x + bx) * 16..][..16];
            let alpha_bits = u64::from_le_bytes(block[..8].try_into().unwrap());
            let palette = decode_color_block(&block[8..16], true);
            let bits = u32::from_le_bytes(block[12..16].try_into().unwrap());
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let idx = ((bits >> (2 * (py * 4 + px))) & 3) as usize;
                    let alpha4 = ((alpha_bits >> (4 * (py * 4 + px))) & 0xF) as u8;
                    let mut px4 = palette[idx];
                    px4[3] = alpha4 * 17;
                    put_pixel(&mut out, width, x, y, px4);
                }
            }
        }
    }
    Ok(out)
}

fn bc4_block_values(block: &[u8]) -> [u8; 16] {
    let a0 = block[0] as u16;
    let a1 = block[1] as u16;
    let mut palette = [0u8; 8];
    palette[0] = a0 as u8;
    palette[1] = a1 as u8;
    if a0 > a1 {
        for i in 1..7 {
            palette[i + 1] = (((7 - i as u16) * a0 + i as u16 * a1) / 7) as u8;
        }
    } else {
        for i in 1..5 {
            palette[i + 1] = (((5 - i as u16) * a0 + i as u16 * a1) / 5) as u8;
        }
        palette[6] = 0;
        palette[7] = 255;
    }
    let mut bits = 0u64;
    for (i, b) in block[2..8].iter().enumerate() {
        bits |= (*b as u64) << (8 * i);
    }
    let mut out = [0u8; 16];
    for (i, value) in out.iter_mut().enumerate() {
        let idx = ((bits >> (3 * i)) & 7) as usize;
        *value = palette[idx];
    }
    out
}

fn decode_bc4(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let need = blocks_x * blocks_y * 8;
    if data.len() < need {
        return Err("truncated BC4 data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[(by * blocks_x + bx) * 8..][..8];
            let values = bc4_block_values(block);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let v = values[py * 4 + px];
                    put_pixel(&mut out, width, x, y, [v, v, v, 255]);
                }
            }
        }
    }
    Ok(out)
}

fn decode_bc5(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let need = blocks_x * blocks_y * 16;
    if data.len() < need {
        return Err("truncated BC5 data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[(by * blocks_x + bx) * 16..][..16];
            let red = bc4_block_values(&block[0..8]);
            let green = bc4_block_values(&block[8..16]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let index = py * 4 + px;
                    let nx = red[index] as f32 / 255.0 * 2.0 - 1.0;
                    let ny = green[index] as f32 / 255.0 * 2.0 - 1.0;
                    let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
                    put_pixel(
                        &mut out,
                        width,
                        x,
                        y,
                        [
                            ((nx * 0.5 + 0.5) * 255.0).round() as u8,
                            ((ny * 0.5 + 0.5) * 255.0).round() as u8,
                            ((nz * 0.5 + 0.5) * 255.0).round() as u8,
                            255,
                        ],
                    );
                }
            }
        }
    }
    Ok(out)
}

fn decode_bc3(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let need = blocks_x * blocks_y * 16;
    if data.len() < need {
        return Err("truncated DXT5 data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let block = &data[(by * blocks_x + bx) * 16..][..16];
            let a0 = block[0] as u16;
            let a1 = block[1] as u16;
            let mut alpha = [0u8; 8];
            alpha[0] = a0 as u8;
            alpha[1] = a1 as u8;
            if a0 > a1 {
                for i in 1..7 {
                    alpha[i + 1] = (((7 - i as u16) * a0 + i as u16 * a1) / 7) as u8;
                }
            } else {
                for i in 1..5 {
                    alpha[i + 1] = (((5 - i as u16) * a0 + i as u16 * a1) / 5) as u8;
                }
                alpha[6] = 0;
                alpha[7] = 255;
            }
            let mut alpha_idx_bits = 0u64;
            for (i, b) in block[2..8].iter().enumerate() {
                alpha_idx_bits |= (*b as u64) << (8 * i);
            }
            let palette = decode_color_block(&block[8..16], true);
            let bits = u32::from_le_bytes(block[12..16].try_into().unwrap());
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let idx = ((bits >> (2 * (py * 4 + px))) & 3) as usize;
                    let aidx = ((alpha_idx_bits >> (3 * (py * 4 + px))) & 7) as usize;
                    let mut px4 = palette[idx];
                    px4[3] = alpha[aidx];
                    put_pixel(&mut out, width, x, y, px4);
                }
            }
        }
    }
    Ok(out)
}

fn mask_component(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 255;
    }
    let shift = mask.trailing_zeros();
    let bits = mask >> shift;
    let v = (value >> shift) & bits;
    ((v * 255 + bits / 2) / bits) as u8
}

#[allow(clippy::too_many_arguments)]
fn decode_uncompressed(
    data: &[u8],
    width: usize,
    height: usize,
    bpp: u32,
    rmask: u32,
    gmask: u32,
    bmask: u32,
    amask: u32,
) -> Result<Vec<u8>, String> {
    let bytes_per_pixel = (bpp / 8) as usize;
    if !matches!(bytes_per_pixel, 3 | 4) {
        return Err(format!("unsupported uncompressed DDS bit count {bpp}"));
    }
    if data.len() < width * height * bytes_per_pixel {
        return Err("truncated uncompressed DDS data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for i in 0..width * height {
        let p = &data[i * bytes_per_pixel..];
        let value = u32::from_le_bytes([p[0], p.get(1).copied().unwrap_or(0), p.get(2).copied().unwrap_or(0), 0]);
        let rgba = [
            mask_component(value, rmask),
            mask_component(value, gmask),
            mask_component(value, bmask),
            if amask != 0 { mask_component(value, amask) } else { 255 },
        ];
        out[i * 4..i * 4 + 4].copy_from_slice(&rgba);
    }
    Ok(out)
}

/// Decode a DDS file to an RGBA8 top mip level.
pub fn decode_dds(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 128 || &bytes[0..4] != b"DDS " {
        return Err("not a DDS file".to_owned());
    }
    if rd_u32(bytes, 4) != Some(124) {
        return Err("invalid DDS header size".to_owned());
    }
    let height = rd_u32(bytes, 12).ok_or("truncated DDS header")? as usize;
    let width = rd_u32(bytes, 16).ok_or("truncated DDS header")? as usize;
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(format!("unsupported DDS dimensions {width}x{height}"));
    }
    let fourcc = &bytes[84..88];
    let pf_flags = rd_u32(bytes, 80).unwrap_or(0);
    let rgb_bits = rd_u32(bytes, 88).unwrap_or(0);
    let (format_fourcc, data_offset) = if fourcc == b"DX10" {
        if bytes.len() < 148 {
            return Err("truncated DX10 DDS header".to_owned());
        }
        let dxgi = rd_u32(bytes, 128).unwrap_or(0);
        let mapped: &[u8] = match dxgi {
            71 | 72 => b"BC1 ",
            77 | 78 => b"BC3 ",
            74 | 75 => b"BC2 ",
            80 | 81 => b"BC4 ",
            83 | 84 => b"BC5 ",
            _ => return Err(format!("unsupported DX10 DDS format {dxgi}")),
        };
        (mapped, 148usize)
    } else {
        (fourcc, 128usize)
    };
    let data = bytes.get(data_offset..).ok_or("missing DDS pixel data")?;
    let rgba = match format_fourcc {
        b"DXT1" => decode_bc1(data, width, height, true)?,
        b"DXT3" => decode_bc2(data, width, height)?,
        b"DXT5" => decode_bc3(data, width, height)?,
        b"BC1 " => decode_bc1(data, width, height, true)?,
        b"BC2 " => decode_bc2(data, width, height)?,
        b"BC3 " => decode_bc3(data, width, height)?,
        b"BC4 " | b"ATI1" => decode_bc4(data, width, height)?,
        b"BC5 " | b"BC5U" | b"ATI2" => decode_bc5(data, width, height)?,
        _ => {
            if pf_flags & 0x4 != 0 {
                return Err(format!(
                    "unsupported DDS FourCC '{}'",
                    String::from_utf8_lossy(format_fourcc)
                ));
            }
            decode_uncompressed(
                data,
                width,
                height,
                rgb_bits,
                rd_u32(bytes, 92).unwrap_or(0),
                rd_u32(bytes, 96).unwrap_or(0),
                rd_u32(bytes, 100).unwrap_or(0),
                rd_u32(bytes, 104).unwrap_or(0),
            )?
        }
    };
    Ok((width as u32, height as u32, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dds_header(width: u32, height: u32, fourcc: &[u8; 4], rgb_bits: u32, rmask: u32, gmask: u32, bmask: u32) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[0..4].copy_from_slice(b"DDS ");
        b[4..8].copy_from_slice(&124u32.to_le_bytes());
        b[12..16].copy_from_slice(&height.to_le_bytes());
        b[16..20].copy_from_slice(&width.to_le_bytes());
        b[76..80].copy_from_slice(&32u32.to_le_bytes());
        if fourcc == b"    " {
            b[80..84].copy_from_slice(&0x40u32.to_le_bytes());
        } else {
            b[80..84].copy_from_slice(&0x4u32.to_le_bytes());
        }
        b[84..88].copy_from_slice(fourcc);
        b[88..92].copy_from_slice(&rgb_bits.to_le_bytes());
        b[92..96].copy_from_slice(&rmask.to_le_bytes());
        b[96..100].copy_from_slice(&gmask.to_le_bytes());
        b[100..104].copy_from_slice(&bmask.to_le_bytes());
        b
    }

    #[test]
    fn decodes_dxt1_block() {
        let mut bytes = dds_header(4, 4, b"DXT1", 0, 0, 0, 0);
        // color0 = pure red (0xF800), color1 = pure blue (0x001F), all indices 0.
        bytes.extend_from_slice(&[0x00, 0xF8, 0x1F, 0x00, 0, 0, 0, 0]);
        let (w, h, rgba) = decode_dds(&bytes).unwrap();
        assert_eq!((w, h), (4, 4));
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn decodes_uncompressed_rgba() {
        let mut bytes = dds_header(2, 1, b"    ", 32, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF);
        bytes.extend_from_slice(&[0x33, 0x22, 0x11, 0xFF, 0xAA, 0xBB, 0xCC, 0x80]);
        let (w, h, rgba) = decode_dds(&bytes).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&rgba[0..4], &[0x11, 0x22, 0x33, 255]);
        assert_eq!(&rgba[4..8], &[0xCC, 0xBB, 0xAA, 255]);
    }

    #[test]
    fn decodes_bc5_normal_block() {
        let mut bytes = dds_header(4, 4, b"BC5 ", 0, 0, 0, 0);
        // Two BC4 blocks: R=255 (X=+1) constant, G=128 (Y~0); blocks have
        // endpoints 255/255 and 128/128 with all indices 0.
        bytes.extend_from_slice(&[255, 255, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&[128, 128, 0, 0, 0, 0, 0, 0]);
        let (w, h, rgba) = decode_dds(&bytes).unwrap();
        assert_eq!((w, h), (4, 4));
        assert_eq!(rgba[0], 255);
        assert!((rgba[1] as i32 - 128).abs() <= 1);
        assert_eq!(rgba[3], 255);
    }

    #[test]
    fn decodes_bc4_grayscale_block() {
        let mut bytes = dds_header(4, 4, b"ATI1", 0, 0, 0, 0);
        bytes.extend_from_slice(&[64, 64, 0, 0, 0, 0, 0, 0]);
        let (_, _, rgba) = decode_dds(&bytes).unwrap();
        assert_eq!(&rgba[0..4], &[64, 64, 64, 255]);
    }

    #[test]
    fn rejects_unsupported_fourcc() {
        let mut bytes = dds_header(4, 4, b"BC7 ", 0, 0, 0, 0);
        bytes.extend_from_slice(&[0u8; 16]);
        assert!(decode_dds(&bytes).is_err());
    }
}
