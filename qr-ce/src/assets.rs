//! Static assets (AdminLTE, plugins, htmx) compiled into the binary so the
//! app renders correctly from any working directory. `ASSET_DIR`, when it
//! points at a real `dist/` directory, still takes precedence.

use include_dir::{include_dir, Dir};

static ASSETS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/assets");

/// `dist/css/custom.css` -> `("text/css", bytes)`.
pub fn lookup(path: &str) -> Option<(&'static str, &'static [u8])> {
    let f = ASSETS.get_file(path)?;
    let ct = mime_guess::from_path(path)
        .first_raw()
        .unwrap_or("application/octet-stream");
    Some((ct, f.contents()))
}
