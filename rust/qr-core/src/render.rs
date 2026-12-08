//! Render options and the renderer seam. The renderer is pure (no I/O)
//! so it is identical for CE and hosted and trivially testable. One
//! implementation backs it in practice; the trait keeps it swappable.

use serde::{Deserialize, Serialize};

/// Error-correction level, as in the PHP app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ecc {
    L,
    M,
    Q,
    H,
}

impl Default for Ecc {
    fn default() -> Self {
        Ecc::L
    }
}

/// CE core supports PNG + SVG only (settled). jpg/gif/eps can be added
/// behind this enum + renderer later without touching callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    Png,
    Svg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
    pub const WHITE: Rgb = Rgb {
        r: 255,
        g: 255,
        b: 255,
    };

    /// Parse `#rrggbb` or `rrggbb`. The PHP app stored the hex with the
    /// leading `#` stripped; we accept both.
    pub fn from_hex(s: &str) -> Option<Rgb> {
        let s = s.strip_prefix('#').unwrap_or(s);
        if s.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some(Rgb { r, g, b })
    }

    pub fn to_hex(self) -> String {
        format!("{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderOptions {
    pub ecc: Ecc,
    pub size_px: u16,
    pub foreground: Rgb,
    pub background: Rgb,
    pub quiet_zone: u8,
    pub format: ImageFormat,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            ecc: Ecc::L,
            size_px: 100,
            foreground: Rgb::BLACK,
            background: Rgb::WHITE,
            quiet_zone: 2,
            format: ImageFormat::Png,
        }
    }
}

impl RenderOptions {
    /// Clamp size to the PHP app's accepted range.
    pub fn with_clamped_size(mut self, requested: u32) -> Self {
        self.size_px = requested.clamp(100, 1000) as u16;
        self
    }
}

/// Raw encoded bytes of a rendered QR image.
pub type ImageBytes = Vec<u8>;

/// Pure QR renderer. `payload` is the exact string to encode.
pub trait QrRenderer: Send + Sync {
    fn render(&self, payload: &str, opts: &RenderOptions) -> crate::Result<ImageBytes>;
}
