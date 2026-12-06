//! Reads the textures of a THPS2 texture library (`SKED<n>_L.PSX`).
//!
//! Ported from `import_texlib_th2` in `io_thps_scene/import_thps2.py`.

use std::collections::HashMap;

use crate::psx::read_tail;
use crate::DataError;

/// One decoded texture: `width * height` RGBA pixels, rows top to bottom.
#[derive(Debug, Clone)]
pub struct PsxTexture {
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct TextureLibrary {
    textures: Vec<PsxTexture>,
    /// Texture name checksum -> index into `textures`.
    by_name: HashMap<u32, usize>,
}

/// A PlayStation 15-bit colour as RGBA; pure magenta is see-through.
fn ps1_colour(c: u16) -> [u8; 4] {
    let r = (c & 0x1f) as u8;
    let g = ((c >> 5) & 0x1f) as u8;
    let b = ((c >> 10) & 0x1f) as u8;
    if (r, g, b) == (31, 0, 31) {
        return [0, 0, 0, 0];
    }
    let scale = |v: u8| ((v as u32 * 255 + 15) / 31) as u8;
    [scale(r), scale(g), scale(b), 255]
}

fn u16_at(data: &[u8], off: usize) -> Result<u16, DataError> {
    data.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or(DataError::PsxTruncated)
}

fn u32_at(data: &[u8], off: usize) -> Result<u32, DataError> {
    data.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(DataError::PsxTruncated)
}

impl TextureLibrary {
    pub fn parse(data: &[u8]) -> Result<Self, DataError> {
        let tail = read_tail(data)?;
        let names = tail.texture_names;
        let mut cursor = tail.end;

        // Palettes, each tagged with the checksum of the texture it belongs to.
        let mut palettes: HashMap<(u32, usize), Vec<u16>> = HashMap::new();
        for size in [16usize, 256] {
            let count = u32_at(data, cursor)? as usize;
            cursor += 4;
            for _ in 0..count {
                let id = u32_at(data, cursor)?;
                let colours = (0..size)
                    .map(|k| u16_at(data, cursor + 4 + 2 * k))
                    .collect::<Result<Vec<_>, _>>()?;
                palettes.insert((id, size), colours);
                cursor += 4 + 2 * size;
            }
        }

        let count = u32_at(data, cursor)? as usize;
        cursor += 4 + 4 * count; // and one unused word per texture

        let mut textures = Vec::with_capacity(count);
        let mut by_name = HashMap::new();
        for _ in 0..count {
            let palette_size = u32_at(data, cursor + 4)? as usize;
            let hash = u32_at(data, cursor + 8)?;
            let name_index = u32_at(data, cursor + 12)? as usize;
            let width = u16_at(data, cursor + 16)?;
            let height = u16_at(data, cursor + 18)?;
            cursor += 20;

            let (w, h) = (width as usize, height as usize);
            // Bytes per row: 4-bit rows pad to 4 pixels, 8-bit rows to 2.
            let row = match palette_size {
                16 => ((w + 3) & !3) >> 1,
                256 => (w + 1) & !1,
                _ => return Err(DataError::PsxTruncated),
            };
            let extra = if h % 2 == 1 && row % 4 != 0 { 2 } else { 0 };
            let len = row * h + extra;
            let pixels = data.get(cursor..cursor + len).ok_or(DataError::PsxTruncated)?;
            cursor += len;

            let Some(palette) = palettes.get(&(hash, palette_size)) else { continue };
            let mut rgba = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                for x in 0..w {
                    let index = if palette_size == 16 {
                        (pixels[y * row + (x >> 1)] >> ((x & 1) * 4)) & 0xf
                    } else {
                        pixels[y * row + x]
                    };
                    rgba.extend_from_slice(&ps1_colour(palette[index as usize]));
                }
            }
            if let Some(&name) = names.get(name_index) {
                by_name.insert(name, textures.len());
            }
            textures.push(PsxTexture { width, height, rgba });
        }
        Ok(Self { textures, by_name })
    }

    pub fn from_path(path: impl AsRef<std::path::Path>) -> Result<Self, DataError> {
        Self::parse(&std::fs::read(path)?)
    }

    pub fn textures(&self) -> &[PsxTexture] {
        &self.textures
    }

    /// Index into [`Self::textures`] of the texture with this name checksum.
    pub fn index_of(&self, name: u32) -> Option<usize> {
        self.by_name.get(&name).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::ps1_colour;

    #[test]
    fn magenta_is_transparent_and_white_is_full() {
        assert_eq!(ps1_colour(0x7c1f), [0, 0, 0, 0]);
        assert_eq!(ps1_colour(0x7fff), [255, 255, 255, 255]);
        assert_eq!(ps1_colour(0x001f), [255, 0, 0, 255]);
    }
}
