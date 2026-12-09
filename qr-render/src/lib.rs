//! Pure QR renderer (PNG + SVG) and artifact cache keys.

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use qr_core::{
    ArtifactKey, Ecc, Error, ImageBytes, ImageFormat, QrRenderer, RenderOptions, Result, Rgb,
};
use qrcode::{Color, EcLevel, QrCode};
use sha2::{Digest, Sha256};

/// Bump to invalidate every cached artifact when rendering changes.
const RENDERER_VERSION: &str = "v1";

#[derive(Debug, Clone, Copy, Default)]
pub struct QrCodeRenderer;

impl QrCodeRenderer {
    pub fn new() -> Self {
        QrCodeRenderer
    }
}

fn ec_level(e: Ecc) -> EcLevel {
    match e {
        Ecc::L => EcLevel::L,
        Ecc::M => EcLevel::M,
        Ecc::Q => EcLevel::Q,
        Ecc::H => EcLevel::H,
    }
}

impl QrRenderer for QrCodeRenderer {
    fn render(&self, payload: &str, opts: &RenderOptions) -> Result<ImageBytes> {
        let code = QrCode::with_error_correction_level(payload.as_bytes(), ec_level(opts.ecc))
            .map_err(|e| Error::Invalid(format!("cannot encode payload as QR: {e}")))?;
        if opts.size_px == 0 {
            return Err(Error::Invalid("size_px must be > 0".into()));
        }
        match opts.format {
            ImageFormat::Png => render_png(&code, opts),
            ImageFormat::Svg => Ok(render_svg(&code, opts).into_bytes()),
        }
    }
}

fn render_png(code: &QrCode, opts: &RenderOptions) -> Result<ImageBytes> {
    let w = code.width();
    let q = opts.quiet_zone as usize;
    let total = w + 2 * q;
    let size = opts.size_px as usize;
    // Integer module scale; at least 1 (if the image is smaller than the
    // matrix, fall back to nearest-neighbour sampling below).
    let scale = size / total;
    let colors = code.to_colors();
    let fg = [opts.foreground.r, opts.foreground.g, opts.foreground.b];
    let bg = [opts.background.r, opts.background.g, opts.background.b];
    let mut buf = Vec::with_capacity(size * size * 3);
    let (pad, span) = if scale >= 1 {
        ((size - total * scale) / 2, total * scale)
    } else {
        (0, size)
    };
    for y in 0..size {
        for x in 0..size {
            let in_area = x >= pad && x < pad + span && y >= pad && y < pad + span;
            let px = if !in_area {
                bg
            } else {
                let (lx, ly) = (x - pad, y - pad);
                let (mx, my) = if scale >= 1 {
                    (lx / scale, ly / scale)
                } else {
                    (lx * total / size, ly * total / size)
                };
                if mx >= q && my >= q && mx < q + w && my < q + w {
                    if colors[(my - q) * w + (mx - q)] == Color::Dark {
                        fg
                    } else {
                        bg
                    }
                } else {
                    bg
                }
            };
            buf.extend_from_slice(&px);
        }
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&buf, size as u32, size as u32, ExtendedColorType::Rgb8)
        .map_err(|e| Error::Storage(format!("png encode: {e}")))?;
    Ok(out)
}

fn render_svg(code: &QrCode, opts: &RenderOptions) -> String {
    let w = code.width();
    let q = opts.quiet_zone as usize;
    let total = w + 2 * q;
    let colors = code.to_colors();
    let mut path = String::new();
    for y in 0..w {
        let mut x = 0;
        while x < w {
            if colors[y * w + x] == Color::Dark {
                let start = x;
                while x < w && colors[y * w + x] == Color::Dark {
                    x += 1;
                }
                path.push_str(&format!(
                    "M{},{}h{}v1h-{}z",
                    start + q,
                    y + q,
                    x - start,
                    x - start
                ));
            } else {
                x += 1;
            }
        }
    }
    let s = opts.size_px;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{s}\" height=\"{s}\" viewBox=\"0 0 {total} {total}\" shape-rendering=\"crispEdges\">\
<rect width=\"{total}\" height=\"{total}\" fill=\"#{bg}\"/>\
<path fill=\"#{fg}\" d=\"{path}\"/></svg>",
        bg = opts.background.to_hex(),
        fg = opts.foreground.to_hex(),
    )
}

/// Hex SHA-256 over a canonical, versioned encoding of payload + options.
pub fn artifact_key(payload: &str, opts: &RenderOptions) -> ArtifactKey {
    let hex_rgb = |c: Rgb| c.to_hex();
    let canonical = format!(
        "qr-render/{ver}\necc={ecc:?}\nsize={size}\nfg={fg}\nbg={bg}\nquiet={quiet}\nformat={fmt:?}\npayload_len={len}\n{payload}",
        ver = RENDERER_VERSION,
        ecc = opts.ecc,
        size = opts.size_px,
        fg = hex_rgb(opts.foreground),
        bg = hex_rgb(opts.background),
        quiet = opts.quiet_zone,
        fmt = opts.format,
        len = payload.len(),
    );
    ArtifactKey(hex::encode(Sha256::digest(canonical.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> RenderOptions {
        RenderOptions::default()
    }

    fn decode(bytes: &[u8]) -> image::RgbImage {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8()
    }

    #[test]
    fn png_magic_and_dimensions() {
        for size in [100u16, 137, 300, 1000] {
            let o = RenderOptions {
                size_px: size,
                ..opts()
            };
            let b = QrCodeRenderer.render("hello", &o).unwrap();
            assert_eq!(&b[..8], b"\x89PNG\r\n\x1a\n");
            let img = decode(&b);
            assert_eq!((img.width(), img.height()), (size as u32, size as u32));
        }
    }

    #[test]
    fn quiet_zone_pixel_is_background() {
        let o = RenderOptions {
            background: Rgb {
                r: 10,
                g: 200,
                b: 30,
            },
            foreground: Rgb { r: 250, g: 0, b: 0 },
            size_px: 200,
            ..opts()
        };
        let img = decode(&QrCodeRenderer.render("hello", &o).unwrap());
        assert_eq!(img.get_pixel(0, 0).0, [10, 200, 30]);
        assert_eq!(img.get_pixel(199, 199).0, [10, 200, 30]);
    }

    #[test]
    fn svg_output() {
        let o = RenderOptions {
            format: ImageFormat::Svg,
            foreground: Rgb {
                r: 0x12,
                g: 0x34,
                b: 0x56,
            },
            background: Rgb {
                r: 0xab,
                g: 0xcd,
                b: 0xef,
            },
            ..opts()
        };
        let s = String::from_utf8(QrCodeRenderer.render("hello", &o).unwrap()).unwrap();
        assert!(s.starts_with("<svg"));
        assert!(s.ends_with("</svg>"));
        assert!(s.contains("viewBox=\"0 0 "));
        assert!(s.contains("fill=\"#123456\""));
        assert!(s.contains("fill=\"#abcdef\""));
    }

    #[test]
    fn key_deterministic_and_option_sensitive() {
        let o = opts();
        let k = artifact_key("x", &o);
        assert_eq!(k, artifact_key("x", &o));
        assert_eq!(k.0.len(), 64);
        assert!(k.0.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
        let variants = [
            RenderOptions { ecc: Ecc::H, ..o },
            RenderOptions { size_px: 101, ..o },
            RenderOptions {
                foreground: Rgb {
                    r: 1,
                    ..o.foreground
                },
                ..o
            },
            RenderOptions {
                background: Rgb {
                    b: 1,
                    ..o.background
                },
                ..o
            },
            RenderOptions { quiet_zone: 3, ..o },
            RenderOptions {
                format: ImageFormat::Svg,
                ..o
            },
        ];
        for v in variants {
            assert_ne!(k, artifact_key("x", &v));
        }
        assert_ne!(k, artifact_key("y", &o));
    }

    #[test]
    fn oversize_payload_errors() {
        let big = "a".repeat(10_000);
        assert!(matches!(
            QrCodeRenderer.render(&big, &opts()),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn round_trip_decodes() {
        let payloads = [
            "hello world".to_string(),
            "https://example.com/q/AbC123?x=1&y=2".to_string(),
            "0123456789abcdef".repeat(19)[..300].to_string(),
        ];
        for p in &payloads {
            for ecc in [Ecc::L, Ecc::M, Ecc::Q, Ecc::H] {
                let o = RenderOptions {
                    ecc,
                    size_px: 600,
                    quiet_zone: 4,
                    ..opts()
                };
                let img = decode(&QrCodeRenderer.render(p, &o).unwrap());
                let luma = image::DynamicImage::ImageRgb8(img).to_luma8();
                let mut prep = rqrr::PreparedImage::prepare(luma);
                let grids = prep.detect_grids();
                assert_eq!(grids.len(), 1, "payload len {} ecc {:?}", p.len(), ecc);
                let (_, content) = grids[0].decode().unwrap();
                assert_eq!(&content, p);
            }
        }
    }
}
