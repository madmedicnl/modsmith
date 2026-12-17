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

// BC7 partition sets and endpoint interpolation follow the BC7 specification
// (see bcdec by Sergii Kudlai, MIT/Unlicense, for the reference table layout).
const BC7_PARTITION_SETS_2: [[u8; 16]; 64] = [
    [128,   0,   1,   1,   0,   0,   1,   1,   0,   0,   1,   1,   0,   0,   1, 129],
    [128,   0,   0,   1,   0,   0,   0,   1,   0,   0,   0,   1,   0,   0,   0, 129],
    [128,   1,   1,   1,   0,   1,   1,   1,   0,   1,   1,   1,   0,   1,   1, 129],
    [128,   0,   0,   1,   0,   0,   1,   1,   0,   0,   1,   1,   0,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   1,   0,   0,   0,   1,   0,   0,   1, 129],
    [128,   0,   1,   1,   0,   1,   1,   1,   0,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   1,   0,   0,   1,   1,   0,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   1,   0,   0,   1,   1,   0,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   1,   0,   0,   1, 129],
    [128,   0,   1,   1,   0,   1,   1,   1,   1,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   1,   0,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   1,   0,   1,   1, 129],
    [128,   0,   0,   1,   0,   1,   1,   1,   1,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   0,   1,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   0,   1,   1,   1,   1,   1,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   1,   1,   1, 129],
    [128,   0,   0,   0,   1,   0,   0,   0,   1,   1,   1,   0,   1,   1,   1, 129],
    [128,   1, 129,   1,   0,   0,   0,   1,   0,   0,   0,   0,   0,   0,   0,   0],
    [128,   0,   0,   0,   0,   0,   0,   0, 129,   0,   0,   0,   1,   1,   1,   0],
    [128,   1, 129,   1,   0,   0,   1,   1,   0,   0,   0,   1,   0,   0,   0,   0],
    [128,   0, 129,   1,   0,   0,   0,   1,   0,   0,   0,   0,   0,   0,   0,   0],
    [128,   0,   0,   0,   1,   0,   0,   0, 129,   1,   0,   0,   1,   1,   1,   0],
    [128,   0,   0,   0,   0,   0,   0,   0, 129,   0,   0,   0,   1,   1,   0,   0],
    [128,   1,   1,   1,   0,   0,   1,   1,   0,   0,   1,   1,   0,   0,   0, 129],
    [128,   0, 129,   1,   0,   0,   0,   1,   0,   0,   0,   1,   0,   0,   0,   0],
    [128,   0,   0,   0,   1,   0,   0,   0, 129,   0,   0,   0,   1,   1,   0,   0],
    [128,   1, 129,   0,   0,   1,   1,   0,   0,   1,   1,   0,   0,   1,   1,   0],
    [128,   0, 129,   1,   0,   1,   1,   0,   0,   1,   1,   0,   1,   1,   0,   0],
    [128,   0,   0,   1,   0,   1,   1,   1, 129,   1,   1,   0,   1,   0,   0,   0],
    [128,   0,   0,   0,   1,   1,   1,   1, 129,   1,   1,   1,   0,   0,   0,   0],
    [128,   1, 129,   1,   0,   0,   0,   1,   1,   0,   0,   0,   1,   1,   1,   0],
    [128,   0, 129,   1,   1,   0,   0,   1,   1,   0,   0,   1,   1,   1,   0,   0],
    [128,   1,   0,   1,   0,   1,   0,   1,   0,   1,   0,   1,   0,   1,   0, 129],
    [128,   0,   0,   0,   1,   1,   1,   1,   0,   0,   0,   0,   1,   1,   1, 129],
    [128,   1,   0,   1,   1,   0, 129,   0,   0,   1,   0,   1,   1,   0,   1,   0],
    [128,   0,   1,   1,   0,   0,   1,   1, 129,   1,   0,   0,   1,   1,   0,   0],
    [128,   0, 129,   1,   1,   1,   0,   0,   0,   0,   1,   1,   1,   1,   0,   0],
    [128,   1,   0,   1,   0,   1,   0,   1, 129,   0,   1,   0,   1,   0,   1,   0],
    [128,   1,   1,   0,   1,   0,   0,   1,   0,   1,   1,   0,   1,   0,   0, 129],
    [128,   1,   0,   1,   1,   0,   1,   0,   1,   0,   1,   0,   0,   1,   0, 129],
    [128,   1, 129,   1,   0,   0,   1,   1,   1,   1,   0,   0,   1,   1,   1,   0],
    [128,   0,   0,   1,   0,   0,   1,   1, 129,   1,   0,   0,   1,   0,   0,   0],
    [128,   0, 129,   1,   0,   0,   1,   0,   0,   1,   0,   0,   1,   1,   0,   0],
    [128,   0, 129,   1,   1,   0,   1,   1,   1,   1,   0,   1,   1,   1,   0,   0],
    [128,   1, 129,   0,   1,   0,   0,   1,   1,   0,   0,   1,   0,   1,   1,   0],
    [128,   0,   1,   1,   1,   1,   0,   0,   1,   1,   0,   0,   0,   0,   1, 129],
    [128,   1,   1,   0,   0,   1,   1,   0,   1,   0,   0,   1,   1,   0,   0, 129],
    [128,   0,   0,   0,   0,   1, 129,   0,   0,   1,   1,   0,   0,   0,   0,   0],
    [128,   1,   0,   0,   1,   1, 129,   0,   0,   1,   0,   0,   0,   0,   0,   0],
    [128,   0, 129,   0,   0,   1,   1,   1,   0,   0,   1,   0,   0,   0,   0,   0],
    [128,   0,   0,   0,   0,   0, 129,   0,   0,   1,   1,   1,   0,   0,   1,   0],
    [128,   0,   0,   0,   0,   1,   0,   0, 129,   1,   1,   0,   0,   1,   0,   0],
    [128,   1,   1,   0,   1,   1,   0,   0,   1,   0,   0,   1,   0,   0,   1, 129],
    [128,   0,   1,   1,   0,   1,   1,   0,   1,   1,   0,   0,   1,   0,   0, 129],
    [128,   1, 129,   0,   0,   0,   1,   1,   1,   0,   0,   1,   1,   1,   0,   0],
    [128,   0, 129,   1,   1,   0,   0,   1,   1,   1,   0,   0,   0,   1,   1,   0],
    [128,   1,   1,   0,   1,   1,   0,   0,   1,   1,   0,   0,   1,   0,   0, 129],
    [128,   1,   1,   0,   0,   0,   1,   1,   0,   0,   1,   1,   1,   0,   0, 129],
    [128,   1,   1,   1,   1,   1,   1,   0,   1,   0,   0,   0,   0,   0,   0, 129],
    [128,   0,   0,   1,   1,   0,   0,   0,   1,   1,   1,   0,   0,   1,   1, 129],
    [128,   0,   0,   0,   1,   1,   1,   1,   0,   0,   1,   1,   0,   0,   1, 129],
    [128,   0, 129,   1,   0,   0,   1,   1,   1,   1,   1,   1,   0,   0,   0,   0],
    [128,   0, 129,   0,   0,   0,   1,   0,   1,   1,   1,   0,   1,   1,   1,   0],
    [128,   1,   0,   0,   0,   1,   0,   0,   0,   1,   1,   1,   0,   1,   1, 129],
];

const BC7_PARTITION_SETS_3: [[u8; 16]; 64] = [
    [128,   0,   1, 129,   0,   0,   1,   1,   0,   2,   2,   1,   2,   2,   2, 130],
    [128,   0,   0, 129,   0,   0,   1,   1, 130,   2,   1,   1,   2,   2,   2,   1],
    [128,   0,   0,   0,   2,   0,   0,   1, 130,   2,   1,   1,   2,   2,   1, 129],
    [128,   2,   2, 130,   0,   0,   2,   2,   0,   0,   1,   1,   0,   1,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   0, 129,   1,   2,   2,   1,   1,   2, 130],
    [128,   0,   1, 129,   0,   0,   1,   1,   0,   0,   2,   2,   0,   0,   2, 130],
    [128,   0,   2, 130,   0,   0,   2,   2,   1,   1,   1,   1,   1,   1,   1, 129],
    [128,   0,   1,   1,   0,   0,   1,   1, 130,   2,   1,   1,   2,   2,   1, 129],
    [128,   0,   0,   0,   0,   0,   0,   0, 129,   1,   1,   1,   2,   2,   2, 130],
    [128,   0,   0,   0,   1,   1,   1,   1, 129,   1,   1,   1,   2,   2,   2, 130],
    [128,   0,   0,   0,   1,   1, 129,   1,   2,   2,   2,   2,   2,   2,   2, 130],
    [128,   0,   1,   2,   0,   0, 129,   2,   0,   0,   1,   2,   0,   0,   1, 130],
    [128,   1,   1,   2,   0,   1, 129,   2,   0,   1,   1,   2,   0,   1,   1, 130],
    [128,   1,   2,   2,   0, 129,   2,   2,   0,   1,   2,   2,   0,   1,   2, 130],
    [128,   0,   1, 129,   0,   1,   1,   2,   1,   1,   2,   2,   1,   2,   2, 130],
    [128,   0,   1, 129,   2,   0,   0,   1, 130,   2,   0,   0,   2,   2,   2,   0],
    [128,   0,   0, 129,   0,   0,   1,   1,   0,   1,   1,   2,   1,   1,   2, 130],
    [128,   1,   1, 129,   0,   0,   1,   1, 130,   0,   0,   1,   2,   2,   0,   0],
    [128,   0,   0,   0,   1,   1,   2,   2, 129,   1,   2,   2,   1,   1,   2, 130],
    [128,   0,   2, 130,   0,   0,   2,   2,   0,   0,   2,   2,   1,   1,   1, 129],
    [128,   1,   1, 129,   0,   1,   1,   1,   0,   2,   2,   2,   0,   2,   2, 130],
    [128,   0,   0, 129,   0,   0,   0,   1, 130,   2,   2,   1,   2,   2,   2,   1],
    [128,   0,   0,   0,   0,   0, 129,   1,   0,   1,   2,   2,   0,   1,   2, 130],
    [128,   0,   0,   0,   1,   1,   0,   0, 130,   2, 129,   0,   2,   2,   1,   0],
    [128,   1,   2, 130,   0, 129,   2,   2,   0,   0,   1,   1,   0,   0,   0,   0],
    [128,   0,   1,   2,   0,   0,   1,   2, 129,   1,   2,   2,   2,   2,   2, 130],
    [128,   1,   1,   0,   1,   2, 130,   1, 129,   2,   2,   1,   0,   1,   1,   0],
    [128,   0,   0,   0,   0,   1, 129,   0,   1,   2, 130,   1,   1,   2,   2,   1],
    [128,   0,   2,   2,   1,   1,   0,   2, 129,   1,   0,   2,   0,   0,   2, 130],
    [128,   1,   1,   0,   0, 129,   1,   0,   2,   0,   0,   2,   2,   2,   2, 130],
    [128,   0,   1,   1,   0,   1,   2,   2,   0,   1, 130,   2,   0,   0,   1, 129],
    [128,   0,   0,   0,   2,   0,   0,   0, 130,   2,   1,   1,   2,   2,   2, 129],
    [128,   0,   0,   0,   0,   0,   0,   2, 129,   1,   2,   2,   1,   2,   2, 130],
    [128,   2,   2, 130,   0,   0,   2,   2,   0,   0,   1,   2,   0,   0,   1, 129],
    [128,   0,   1, 129,   0,   0,   1,   2,   0,   0,   2,   2,   0,   2,   2, 130],
    [128,   1,   2,   0,   0, 129,   2,   0,   0,   1, 130,   0,   0,   1,   2,   0],
    [128,   0,   0,   0,   1,   1, 129,   1,   2,   2, 130,   2,   0,   0,   0,   0],
    [128,   1,   2,   0,   1,   2,   0,   1, 130,   0, 129,   2,   0,   1,   2,   0],
    [128,   1,   2,   0,   2,   0,   1,   2, 129, 130,   0,   1,   0,   1,   2,   0],
    [128,   0,   1,   1,   2,   2,   0,   0,   1,   1, 130,   2,   0,   0,   1, 129],
    [128,   0,   1,   1,   1,   1, 130,   2,   2,   2,   0,   0,   0,   0,   1, 129],
    [128,   1,   0, 129,   0,   1,   0,   1,   2,   2,   2,   2,   2,   2,   2, 130],
    [128,   0,   0,   0,   0,   0,   0,   0, 130,   1,   2,   1,   2,   1,   2, 129],
    [128,   0,   2,   2,   1, 129,   2,   2,   0,   0,   2,   2,   1,   1,   2, 130],
    [128,   0,   2, 130,   0,   0,   1,   1,   0,   0,   2,   2,   0,   0,   1, 129],
    [128,   2,   2,   0,   1,   2, 130,   1,   0,   2,   2,   0,   1,   2,   2, 129],
    [128,   1,   0,   1,   2,   2, 130,   2,   2,   2,   2,   2,   0,   1,   0, 129],
    [128,   0,   0,   0,   2,   1,   2,   1, 130,   1,   2,   1,   2,   1,   2, 129],
    [128,   1,   0, 129,   0,   1,   0,   1,   0,   1,   0,   1,   2,   2,   2, 130],
    [128,   2,   2, 130,   0,   1,   1,   1,   0,   2,   2,   2,   0,   1,   1, 129],
    [128,   0,   0,   2,   1, 129,   1,   2,   0,   0,   0,   2,   1,   1,   1, 130],
    [128,   0,   0,   0,   2, 129,   1,   2,   2,   1,   1,   2,   2,   1,   1, 130],
    [128,   2,   2,   2,   0, 129,   1,   1,   0,   1,   1,   1,   0,   2,   2, 130],
    [128,   0,   0,   2,   1,   1,   1,   2, 129,   1,   1,   2,   0,   0,   0, 130],
    [128,   1,   1,   0,   0, 129,   1,   0,   0,   1,   1,   0,   2,   2,   2, 130],
    [128,   0,   0,   0,   0,   0,   0,   0,   2,   1, 129,   2,   2,   1,   1, 130],
    [128,   1,   1,   0,   0, 129,   1,   0,   2,   2,   2,   2,   2,   2,   2, 130],
    [128,   0,   2,   2,   0,   0,   1,   1,   0,   0, 129,   1,   0,   0,   2, 130],
    [128,   0,   2,   2,   1,   1,   2,   2, 129,   1,   2,   2,   0,   0,   2, 130],
    [128,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   2, 129,   1, 130],
    [128,   0,   0, 130,   0,   0,   0,   1,   0,   0,   0,   2,   0,   0,   0, 129],
    [128,   2,   2,   2,   1,   2,   2,   2,   0,   2,   2,   2, 129,   2,   2, 130],
    [128,   1,   0, 129,   2,   2,   2,   2,   2,   2,   2,   2,   2,   2,   2, 130],
    [128,   1,   1, 129,   2,   0,   1,   1, 130,   2,   0,   1,   2,   2,   2,   0],
];

const BC7_WEIGHT2: [u32; 4] = [0, 21, 43, 64];
const BC7_WEIGHT3: [u32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const BC7_WEIGHT4: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

fn bc7_read_bits(bits: &mut u128, count: u32) -> u32 {
    if count == 0 {
        return 0;
    }
    let mask = if count >= 128 {
        u128::MAX
    } else {
        (1u128 << count) - 1
    };
    let value = (*bits & mask) as u32;
    *bits >>= count;
    value
}

fn bc7_read_bit(bits: &mut u128) -> u32 {
    let value = (*bits & 1) as u32;
    *bits >>= 1;
    value
}

fn bc7_expand(value: u32, precision: u32) -> u8 {
    let shifted = value << (8 - precision);
    let replicated = shifted | (shifted >> precision);
    (replicated & 0xFF) as u8
}

fn bc7_interpolate(a: u8, b: u8, weights: &[u32], index: usize) -> u8 {
    let weight = weights[index] as i32;
    ((a as i32 * (64 - weight) + b as i32 * weight + 32) >> 6) as u8
}

fn decode_bc7_block(block: &[u8; 16]) -> [[u8; 4]; 16] {
    let mut out = [[0u8; 4]; 16];
    let mut bits = u128::from_le_bytes(*block);
    let mut mode = 0u32;
    while mode < 8 && bc7_read_bit(&mut bits) == 0 {
        mode += 1;
    }
    if mode >= 8 {
        return out;
    }
    let partition = if matches!(mode, 0 | 1 | 2 | 3 | 7) {
        bc7_read_bits(&mut bits, if mode == 0 { 4 } else { 6 }) as usize
    } else {
        0
    };
    let num_partitions = match mode {
        0 | 2 => 3usize,
        1 | 3 | 7 => 2usize,
        _ => 1usize,
    };
    let (rotation, index_selection) = if mode == 4 || mode == 5 {
        let rotation = bc7_read_bits(&mut bits, 2);
        let index_selection = if mode == 4 { bc7_read_bit(&mut bits) } else { 0 };
        (rotation, index_selection)
    } else {
        (0, 0)
    };
    let rgb_bits = [4u32, 6, 5, 7, 5, 7, 7, 5][mode as usize];
    let alpha_bits = [0u32, 0, 0, 0, 6, 8, 7, 5][mode as usize];
    let has_pbits = matches!(mode, 0 | 1 | 3 | 6 | 7);
    let num_endpoints = num_partitions * 2;
    let mut endpoints = [[0u32; 4]; 6];
    // BC7 stores endpoint components channel-major (all R values, then G, ...).
    for channel in 0..3 {
        for endpoint in endpoints.iter_mut().take(num_endpoints) {
            endpoint[channel] = bc7_read_bits(&mut bits, rgb_bits);
        }
    }
    if alpha_bits > 0 {
        for endpoint in endpoints.iter_mut().take(num_endpoints) {
            endpoint[3] = bc7_read_bits(&mut bits, alpha_bits);
        }
    }
    if has_pbits {
        for endpoint in endpoints.iter_mut().take(num_endpoints) {
            for channel in endpoint.iter_mut() {
                *channel <<= 1;
            }
        }
        if mode == 1 {
            let pbit0 = bc7_read_bit(&mut bits);
            let pbit1 = bc7_read_bit(&mut bits);
            for channel in 0..3 {
                endpoints[0][channel] |= pbit0;
                endpoints[1][channel] |= pbit0;
                endpoints[2][channel] |= pbit1;
                endpoints[3][channel] |= pbit1;
            }
        } else {
            for endpoint in endpoints.iter_mut().take(num_endpoints) {
                let pbit = bc7_read_bit(&mut bits);
                for channel in endpoint.iter_mut() {
                    *channel |= pbit;
                }
            }
        }
    }
    let rgb_precision = rgb_bits + u32::from(has_pbits);
    let alpha_precision = alpha_bits + u32::from(has_pbits);
    for endpoint in endpoints.iter_mut().take(num_endpoints) {
        for channel in &mut endpoint[..3] {
            *channel = bc7_expand(*channel, rgb_precision) as u32;
        }
        endpoint[3] = if alpha_bits == 0 {
            255
        } else {
            bc7_expand(endpoint[3], alpha_precision) as u32
        };
    }
    let index_bits = match mode {
        0 | 1 => 3u32,
        6 => 4u32,
        _ => 2u32,
    };
    let index_bits2 = match mode {
        4 => 3u32,
        5 => 2u32,
        _ => 0u32,
    };
    let weights: &[u32] = match index_bits {
        3 => &BC7_WEIGHT3,
        4 => &BC7_WEIGHT4,
        _ => &BC7_WEIGHT2,
    };
    let weights2: &[u32] = if index_bits2 == 2 {
        &BC7_WEIGHT2
    } else {
        &BC7_WEIGHT3
    };
    let partition_value = |x: usize, y: usize| -> u8 {
        if num_partitions == 1 {
            if x == 0 && y == 0 { 128 } else { 0 }
        } else {
            let table = if num_partitions == 2 {
                &BC7_PARTITION_SETS_2[partition.min(63)]
            } else {
                &BC7_PARTITION_SETS_3[partition.min(63)]
            };
            table[y * 4 + x]
        }
    };
    let mut indices = [0u8; 16];
    for y in 0..4 {
        for x in 0..4 {
            let part = partition_value(x, y);
            let bits_to_read = if part & 0x80 != 0 {
                index_bits - 1
            } else {
                index_bits
            };
            indices[y * 4 + x] = bc7_read_bits(&mut bits, bits_to_read) as u8;
        }
    }
    for y in 0..4 {
        for x in 0..4 {
            let part = partition_value(x, y);
            let subset = (part & 0x03) as usize;
            let index = indices[y * 4 + x] as usize;
            let ep0 = subset * 2;
            let ep1 = ep0 + 1;
            let mut rgba = if index_bits2 == 0 {
                [
                    bc7_interpolate(
                        endpoints[ep0][0] as u8,
                        endpoints[ep1][0] as u8,
                        weights,
                        index,
                    ),
                    bc7_interpolate(
                        endpoints[ep0][1] as u8,
                        endpoints[ep1][1] as u8,
                        weights,
                        index,
                    ),
                    bc7_interpolate(
                        endpoints[ep0][2] as u8,
                        endpoints[ep1][2] as u8,
                        weights,
                        index,
                    ),
                    bc7_interpolate(
                        endpoints[ep0][3] as u8,
                        endpoints[ep1][3] as u8,
                        weights,
                        index,
                    ),
                ]
            } else {
                let bits_for_alpha = if x == 0 && y == 0 {
                    index_bits2 - 1
                } else {
                    index_bits2
                };
                let index2 = bc7_read_bits(&mut bits, bits_for_alpha) as usize;
                let (color_weights, color_index, alpha_weights, alpha_index) =
                    if index_selection == 0 {
                        (weights, index, weights2, index2)
                    } else {
                        (weights2, index2, weights, index)
                    };
                [
                    bc7_interpolate(
                        endpoints[ep0][0] as u8,
                        endpoints[ep1][0] as u8,
                        color_weights,
                        color_index,
                    ),
                    bc7_interpolate(
                        endpoints[ep0][1] as u8,
                        endpoints[ep1][1] as u8,
                        color_weights,
                        color_index,
                    ),
                    bc7_interpolate(
                        endpoints[ep0][2] as u8,
                        endpoints[ep1][2] as u8,
                        color_weights,
                        color_index,
                    ),
                    bc7_interpolate(
                        endpoints[ep0][3] as u8,
                        endpoints[ep1][3] as u8,
                        alpha_weights,
                        alpha_index,
                    ),
                ]
            };
            match rotation {
                1 => rgba.swap(0, 3),
                2 => rgba.swap(1, 3),
                3 => rgba.swap(2, 3),
                _ => {}
            }
            out[y * 4 + x] = rgba;
        }
    }
    out
}

fn decode_bc7(data: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let need = blocks_x * blocks_y * 16;
    if data.len() < need {
        return Err("truncated BC7 data".to_owned());
    }
    let mut out = vec![0u8; width * height * 4];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let offset = (by * blocks_x + bx) * 16;
            let block: [u8; 16] = data[offset..offset + 16].try_into().unwrap();
            let pixels = decode_bc7_block(&block);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let pixel = pixels[py * 4 + px];
                    put_pixel(&mut out, width, x, y, pixel);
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
            98 | 99 => b"BC7 ",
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
        b"BC7 " => decode_bc7(data, width, height)?,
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
        let mut bytes = dds_header(4, 4, b"BC6H", 0, 0, 0, 0);
        bytes.extend_from_slice(&[0u8; 16]);
        assert!(decode_dds(&bytes).is_err());
    }

    fn dx10_header(width: u32, height: u32, dxgi: u32) -> Vec<u8> {
        let mut bytes = dds_header(width, height, b"DX10", 0, 0, 0, 0);
        let mut dx10 = vec![0u8; 20];
        dx10[0..4].copy_from_slice(&dxgi.to_le_bytes());
        dx10[4..8].copy_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&dx10);
        bytes
    }

    fn bc7_mode6_solid_white_block() -> [u8; 16] {
        let mut data = [0u8; 16];
        let mut bit_pos = 0usize;
        let mut write_bits = |value: u32, count: u32| {
            for bit in 0..count {
                if (value >> bit) & 1 != 0 {
                    data[bit_pos / 8] |= 1 << (bit_pos % 8);
                }
                bit_pos += 1;
            }
        };
        write_bits(0b1000000, 7); // mode 6
        for _ in 0..3 {
            write_bits(127, 7); // endpoint 0 RGB white
            write_bits(0, 7); // endpoint 1 RGB black
        }
        write_bits(127, 7); // endpoint 0 alpha
        write_bits(0, 7); // endpoint 1 alpha
        write_bits(1, 1); // endpoint 0 p-bit
        write_bits(0, 1); // endpoint 1 p-bit
        write_bits(0, 3); // anchor pixel (0,0) has 3 index bits
        for _ in 1..16 {
            write_bits(0, 4); // remaining pixels pick endpoint 0
        }
        data
    }

    #[test]
    fn decodes_bc7_mode6_dx10_block() {
        let mut bytes = dx10_header(4, 4, 98);
        bytes.extend_from_slice(&bc7_mode6_solid_white_block());
        let (w, h, rgba) = decode_dds(&bytes).unwrap();
        assert_eq!((w, h), (4, 4));
        for pixel in rgba.as_chunks::<4>().0 {
            assert_eq!(pixel, &[255, 255, 255, 255]);
        }
    }

    #[test]
    fn decodes_real_bc7_dds_if_available() {
        // Optional smoke test against an installed local BC7 texture.
        let Some(home) = std::env::var("HOME").ok() else {
            return;
        };
        let candidates = [
            format!(
                "{home}/Games/mod-organizer-2-fallout4-2026-11/mods/Transfer Settlements - Shareable Settlement Blueprints/textures/TransferSettlements/Effects/Gradients/PurpleHighlightGrad.dds"
            ),
            format!(
                "{home}/Games/mod-organizer-2-fallout4-2026-11/mods/Transfer Settlements - Shareable Settlement Blueprints/textures/TransferSettlements/Effects/BlueprintGrid01Tile.dds"
            ),
        ];
        let Some(path) = candidates
            .iter()
            .map(std::path::PathBuf::from)
            .find(|path| path.is_file())
        else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let (width, height, rgba) = decode_dds(&bytes).unwrap();
        assert!(width > 0 && height > 0);
        assert_eq!(rgba.len(), width as usize * height as usize * 4);
        assert!(rgba.iter().any(|byte| *byte != 0));
    }
}
