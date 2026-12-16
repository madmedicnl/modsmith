use std::collections::HashMap;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};

/// Font pixel size at which glyphs are rasterized into the atlas. Quads are
/// scaled from this size for each requested text size.
pub const BASE_PX: f32 = 32.0;
pub const ATLAS_WIDTH: u32 = 2048;
pub const ATLAS_HEIGHT: u32 = 128;

#[derive(Debug, Clone, Copy)]
pub struct AtlasGlyph {
    /// Offset from the pen position (top-left of the line) in BASE_PX pixels.
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub advance: f32,
    /// UV rect (u0, v0, u1, v1).
    pub uv: [f32; 4],
}

/// Rasterized monospace/typewriter font atlas (Courier Prime, SIL OFL).
pub struct FontAtlas {
    pub width: u32,
    pub height: u32,
    /// Single-channel coverage (R8Unorm), row-major.
    pub pixels: Vec<u8>,
    pub glyphs: HashMap<char, AtlasGlyph>,
    pub ascent: f32,
    pub line_height: f32,
}

impl FontAtlas {
    pub fn load_default() -> Self {
        let font = FontArc::try_from_slice(include_bytes!(
            "../assets/fonts/CourierPrime-Regular.ttf"
        ))
        .expect("embedded Courier Prime font must parse");
        Self::from_font(font)
    }

    pub fn from_font(font: FontArc) -> Self {
        let scaled = font.as_scaled(PxScale::from(BASE_PX));
        let ascent = scaled.ascent();
        let line_height = ascent - scaled.descent();
        let mut pixels = vec![0u8; (ATLAS_WIDTH * ATLAS_HEIGHT) as usize];
        // (0,0) is a solid white texel used for untextured rectangles.
        pixels[0] = 255;
        let mut glyphs = HashMap::new();
        let mut pen_x: u32 = 2;
        let mut pen_y: u32 = 1;
        let mut row_height: u32 = 0;

        for code in 32u32..=126u32 {
            let ch = char::from_u32(code).unwrap_or(' ');
            let glyph = scaled.scaled_glyph(ch);
            let advance = scaled.h_advance(glyph.id);
            let outlined = scaled.outline_glyph(glyph);
            if let Some(outlined) = outlined {
                let bounds = outlined.px_bounds();
                let width = bounds.width().ceil().max(1.0) as u32;
                let height = bounds.height().ceil().max(1.0) as u32;
                if pen_x + width + 1 >= ATLAS_WIDTH {
                    pen_x = 2;
                    pen_y += row_height + 2;
                    row_height = 0;
                }
                if pen_y + height >= ATLAS_HEIGHT {
                    // Atlas full: stop adding new glyphs (ASCII at 32px fits easily).
                    break;
                }
                let origin_x = bounds.min.x as i32;
                let origin_y = bounds.min.y as i32;
                let base_x = pen_x as i32;
                let base_y = pen_y as i32;
                outlined.draw(|gx, gy, coverage| {
                    let px = base_x + gx as i32;
                    let py = base_y + gy as i32;
                    if px >= 0
                        && py >= 0
                        && (px as u32) < ATLAS_WIDTH
                        && (py as u32) < ATLAS_HEIGHT
                    {
                        let value = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
                        let slot = (py as u32 * ATLAS_WIDTH + px as u32) as usize;
                        pixels[slot] = pixels[slot].max(value);
                    }
                });
                let u0 = pen_x as f32 / ATLAS_WIDTH as f32;
                let v0 = pen_y as f32 / ATLAS_HEIGHT as f32;
                let u1 = (pen_x + width) as f32 / ATLAS_WIDTH as f32;
                let v1 = (pen_y + height) as f32 / ATLAS_HEIGHT as f32;
                glyphs.insert(
                    ch,
                    AtlasGlyph {
                        left: origin_x as f32,
                        top: ascent + origin_y as f32,
                        width: width as f32,
                        height: height as f32,
                        advance,
                        uv: [u0, v0, u1, v1],
                    },
                );
                pen_x += width + 2;
                row_height = row_height.max(height);
            } else {
                // Whitespace / missing outline: keep advance only.
                let u0 = 0.5 / ATLAS_WIDTH as f32;
                glyphs.insert(
                    ch,
                    AtlasGlyph {
                        left: 0.0,
                        top: 0.0,
                        width: 0.0,
                        height: 0.0,
                        advance,
                        uv: [u0, u0, u0, u0],
                    },
                );
            }
        }

        Self {
            width: ATLAS_WIDTH,
            height: ATLAS_HEIGHT,
            pixels,
            glyphs,
            ascent,
            line_height,
        }
    }

    pub fn glyph(&self, ch: char) -> Option<&AtlasGlyph> {
        self.glyphs.get(&ch).or_else(|| self.glyphs.get(&'?'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_courier_prime_monospace_atlas() {
        let atlas = FontAtlas::load_default();
        let a = *atlas.glyph('A').expect("glyph A");
        let b = *atlas.glyph('B').expect("glyph B");
        assert!(a.width > 0.0 && a.height > 0.0);
        assert!(a.advance > 0.0);
        assert!((a.advance - b.advance).abs() < 0.01, "Courier Prime is monospaced");
        let space = *atlas.glyph(' ').expect("glyph space");
        assert_eq!(space.width, 0.0);
        assert!(atlas.pixels.iter().any(|pixel| *pixel > 0));
    }
}
