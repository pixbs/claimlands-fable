use std::borrow::Cow;

/// A CPU-side RGBA8 texture, row-major, top row first (canvas order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in texels.
    pub width: u32,
    /// Height in texels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub data: Vec<u8>,
}

impl RgbaImage {
    /// Transparent black image.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0; (width as usize) * (height as usize) * 4],
        }
    }

    fn offset(&self, x: u32, y: u32) -> usize {
        assert!(
            x < self.width && y < self.height,
            "texel ({x},{y}) outside {}x{}",
            self.width,
            self.height
        );
        ((y as usize) * (self.width as usize) + (x as usize)) * 4
    }

    /// Write one texel.
    pub fn put(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        let o = self.offset(x, y);
        self.data[o..o + 4].copy_from_slice(&rgba);
    }

    /// Read one texel.
    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let o = self.offset(x, y);
        [
            self.data[o],
            self.data[o + 1],
            self.data[o + 2],
            self.data[o + 3],
        ]
    }
}

/// `#rrggbb` to bytes; the prototype's `rgb()`.
///
/// # Panics
/// On anything but seven characters starting with `#` followed by hex digits.
pub fn hex_rgb(hex: &str) -> [u8; 3] {
    assert!(
        hex.len() == 7 && hex.starts_with('#'),
        "expected #rrggbb, got {hex:?}"
    );
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex digit");
    [byte(1), byte(3), byte(5)]
}

/// How a texture axis wraps outside `0..1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    /// Clamp to edge.
    Clamp,
    /// Repeat.
    Repeat,
}

/// How a texture is sampled between texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// Nearest: what every pixel-art texture uses.
    #[default]
    Nearest,
    /// Linear: only the halo, whose gradient must not band.
    Linear,
}

/// An image plus the sampler settings the prototype's `pixelTexture` sets: nearest filtering, no
/// mipmaps, and the given wrap modes. It lives here rather than in `cl-pixelart` because the crate
/// that draws the texels and the crate that uploads them both have to name it.
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    /// Texels.
    pub image: RgbaImage,
    /// Horizontal wrap.
    pub wrap_s: Wrap,
    /// Vertical wrap.
    pub wrap_t: Wrap,
    /// Minification and magnification filter.
    pub filter: Filter,
    /// UV repeat factors (`texture.repeat` in three.js).
    pub repeat: [f64; 2],
    /// Whether the rows are reversed on upload, three.js' `texture.flipY`. Every texture the
    /// prototype draws on a canvas has it on (the `CanvasTexture` default), so its top canvas row
    /// is sampled at `v = 1`; the one it builds from raw bytes, the cloud sky's `DataTexture`, has
    /// it off, so its first row is sampled at `v = 0`. Each `v` the port computes assumes the
    /// prototype's setting for that texture — the atlas' `rows - 1 - cellRow` and the surf sheet's
    /// frame order are written for a flipped sheet, the cloud shell's latitude for an unflipped
    /// one — so the setting travels with the image.
    pub flip_y: bool,
}

impl Texture {
    /// The texels in upload order: the row sampled at `v = 0` first, as both WebGL and wgpu read
    /// an upload. That is the image as stored, or its rows reversed when [`Texture::flip_y`] is on.
    pub fn upload_rows(&self) -> Cow<'_, [u8]> {
        if !self.flip_y {
            return Cow::Borrowed(&self.image.data);
        }
        let stride = (self.image.width as usize) * 4;
        let mut out = Vec::with_capacity(self.image.data.len());
        for row in self.image.data.chunks_exact(stride.max(1)).rev() {
            out.extend_from_slice(row);
        }
        Cow::Owned(out)
    }
}

#[cfg(test)]
#[allow(clippy::pedantic)]
mod tests {
    use super::*;

    #[test]
    fn put_get_round_trip() {
        let mut img = RgbaImage::new(3, 2);
        img.put(2, 1, [1, 2, 3, 4]);
        assert_eq!(img.get(2, 1), [1, 2, 3, 4]);
        assert_eq!(img.get(0, 0), [0, 0, 0, 0]);
        assert_eq!(img.data.len(), 24);
    }

    fn two_rows(flip_y: bool) -> Texture {
        let mut image = RgbaImage::new(2, 2);
        image.put(0, 0, [1, 1, 1, 1]);
        image.put(1, 1, [2, 2, 2, 2]);
        Texture {
            image,
            wrap_s: Wrap::Clamp,
            wrap_t: Wrap::Clamp,
            filter: Filter::Nearest,
            repeat: [1.0, 1.0],
            flip_y,
        }
    }

    #[test]
    fn upload_rows_follow_flip_y() {
        // A canvas texture: the top canvas row is uploaded last, so it is sampled at v = 1.
        let canvas = two_rows(true);
        assert_eq!(&canvas.upload_rows()[..8], &canvas.image.data[8..]);
        assert_eq!(&canvas.upload_rows()[8..], &canvas.image.data[..8]);
        // A data texture: uploaded as stored, its first row sampled at v = 0.
        let data = two_rows(false);
        assert_eq!(&*data.upload_rows(), &data.image.data[..]);
        assert!(matches!(data.upload_rows(), Cow::Borrowed(_)));
    }

    #[test]
    fn upload_rows_of_an_empty_image() {
        let mut t = two_rows(true);
        t.image = RgbaImage::new(0, 0);
        assert!(t.upload_rows().is_empty());
    }

    #[test]
    fn hex_parses_prototype_palette() {
        assert_eq!(hex_rgb("#3f7d34"), [0x3f, 0x7d, 0x34]);
        assert_eq!(hex_rgb("#ffffff"), [255, 255, 255]);
    }
}
