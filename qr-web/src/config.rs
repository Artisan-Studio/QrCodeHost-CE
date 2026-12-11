//! Central configuration. V1 uses one `Config` that every module reads
//! (module-declared config sections are explicitly deferred).
//!
//! Environment variable names stay compatible with the PHP app's
//! `config/environment.php` where a counterpart exists (`BASE_URL`).

use std::path::PathBuf;
use std::time::Duration;

/// Looks up a compiled-in static asset by relative path.
pub type EmbeddedLookup = fn(&str) -> Option<(&'static str, &'static [u8])>;

/// Shape of the authenticated shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// AdminLTE sidebar with a slim white navbar (the CE default).
    #[default]
    Sidebar,
    /// AdminLTE `layout-top-nav`: a dark top bar with the nav entries as
    /// links, grouped entries as dropdowns and the user menu on the right.
    TopNav,
}

impl Layout {
    /// `topnav` / `sidebar` (case-insensitive); anything else is `None`.
    pub fn parse(s: &str) -> Option<Layout> {
        match s.trim().to_ascii_lowercase().as_str() {
            "topnav" | "top-nav" | "top" => Some(Layout::TopNav),
            "sidebar" => Some(Layout::Sidebar),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Name shown in the navbar/brand/title. Env `APP_NAME`.
    pub app_name: String,
    /// Public base URL of the platform / resolver, no trailing slash needed.
    /// Dynamic QR payloads are `{base_url}/r/{identifier}`. Env `BASE_URL`.
    pub base_url: String,
    /// Set the `Secure` attribute on session/remember cookies. Env
    /// `COOKIE_SECURE` (true/false); default: true iff `base_url` is https.
    pub cookie_secure: bool,
    /// Absolute session lifetime. Env `SESSION_TTL_HOURS` (default 12).
    pub session_ttl: Duration,
    /// A session unused for longer than this is dead even if not yet
    /// absolutely expired. Env `SESSION_IDLE_TTL_MINUTES` (default 120).
    pub session_idle_ttl: Duration,
    /// Remember-me lifetime, sliding (re-armed on every rotation). Env
    /// `REMEMBER_TTL_DAYS` (default 30, as in the PHP app).
    pub remember_ttl: Duration,
    /// Honour `X-Forwarded-For` / `X-Forwarded-Proto`. ONLY set when every
    /// request really arrives through a proxy that overwrites those
    /// headers; otherwise clients can spoof their IP. Env `TRUST_PROXY`.
    pub trust_proxy: bool,
    /// Directory holding `plugins/` and `dist/` (the AdminLTE assets).
    /// Env `ASSET_DIR` (default `./assets`).
    pub asset_dir: PathBuf,
    /// Fallback used when `asset_dir` has no `dist/` directory: maps a
    /// request path such as `dist/css/custom.css` to `(content_type, bytes)`.
    /// The CE binary compiles its assets in, so it works from any cwd.
    pub embedded_assets: Option<EmbeddedLookup>,
    /// URL of the htmx script tag. Env `HTMX_SRC`
    /// (default `/dist/js/htmx.min.js`, i.e. `{asset_dir}/dist/js/htmx.min.js`).
    pub htmx_src: String,
    /// Where the "Manage domains" link on the dynamic-code form points
    /// (`MANAGE_DOMAINS_URL`, e.g. `/domains`). `None` in CE, which has no
    /// domains page, so nothing is rendered. Hosted editions set it.
    pub manage_domains_url: Option<String>,
    /// Plausible analytics script (`PLAUSIBLE_SCRIPT_SRC`, an `https://`
    /// URL). `None` (the CE default): no analytics tag on any page, and the
    /// `data-track*` attributes on pages stay inert. See
    /// [`crate::layout::analytics`].
    pub analytics_script_src: Option<String>,
    /// Where the "Back to the QR code generator" button on the login page
    /// points (`PUBLIC_HOME_URL`, e.g. `/`). `None` in CE, which has no
    /// logged-out generator, so no button is rendered. Hosted editions set it.
    pub public_home_url: Option<String>,
    /// Authenticated shell: sidebar (default) or top bar. Env `UI_LAYOUT`
    /// (`topnav` | `sidebar`).
    pub layout: Layout,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            app_name: "Qrcode Generator".into(),
            base_url: "http://localhost".into(),
            cookie_secure: false,
            session_ttl: Duration::from_secs(12 * 3600),
            session_idle_ttl: Duration::from_secs(120 * 60),
            remember_ttl: Duration::from_secs(30 * 86400),
            trust_proxy: false,
            asset_dir: PathBuf::from("./assets"),
            embedded_assets: None,
            htmx_src: "/dist/js/htmx.min.js".into(),
            manage_domains_url: None,
            analytics_script_src: None,
            public_home_url: None,
            layout: Layout::Sidebar,
        }
    }
}

/// An `https://` URL with nothing that could break out of an attribute or
/// smuggle a second URL scheme: the tag is rendered on every page.
fn safe_script_url(v: &str) -> bool {
    v.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._~/:%?=&+".contains(c))
    })
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

impl Config {
    /// Load from the process environment.
    pub fn from_env() -> Config {
        Config::from_lookup(|k| std::env::var(k).ok())
    }

    /// Load from an arbitrary key lookup (testable without touching the
    /// process environment). Unset/unparseable values fall back to defaults.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Config {
        let d = Config::default();
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let base_url = get("BASE_URL")
            .map(|u| u.trim_end_matches('/').to_owned())
            .unwrap_or(d.base_url);
        let secure_default = base_url.starts_with("https://");
        let num = |k: &str| get(k).and_then(|v| v.trim().parse::<u64>().ok());
        Config {
            app_name: get("APP_NAME").unwrap_or(d.app_name),
            cookie_secure: get("COOKIE_SECURE")
                .and_then(|v| parse_bool(&v))
                .unwrap_or(secure_default),
            session_ttl: num("SESSION_TTL_HOURS")
                .map(|h| Duration::from_secs(h * 3600))
                .unwrap_or(d.session_ttl),
            session_idle_ttl: num("SESSION_IDLE_TTL_MINUTES")
                .map(|m| Duration::from_secs(m * 60))
                .unwrap_or(d.session_idle_ttl),
            remember_ttl: num("REMEMBER_TTL_DAYS")
                .map(|d| Duration::from_secs(d * 86400))
                .unwrap_or(d.remember_ttl),
            trust_proxy: get("TRUST_PROXY")
                .and_then(|v| parse_bool(&v))
                .unwrap_or(d.trust_proxy),
            asset_dir: get("ASSET_DIR").map(PathBuf::from).unwrap_or(d.asset_dir),
            embedded_assets: None,
            htmx_src: get("HTMX_SRC").unwrap_or(d.htmx_src),
            manage_domains_url: get("MANAGE_DOMAINS_URL").filter(|v| !v.trim().is_empty()),
            analytics_script_src: get("PLAUSIBLE_SCRIPT_SRC").and_then(|v| {
                let v = v.trim().to_owned();
                if safe_script_url(&v) {
                    Some(v)
                } else {
                    tracing::warn!(value = %v, "PLAUSIBLE_SCRIPT_SRC ignored: not a plain https:// URL");
                    None
                }
            }),
            public_home_url: get("PUBLIC_HOME_URL").map(|v| v.trim().to_owned()),
            layout: get("UI_LAYOUT")
                .and_then(|v| Layout::parse(&v))
                .unwrap_or(d.layout),
            base_url,
        }
    }

    pub(crate) fn chrono(d: Duration) -> chrono::Duration {
        chrono::Duration::from_std(d).unwrap_or_else(|_| chrono::Duration::days(365))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytics_and_public_home_are_opt_in() {
        let c = Config::from_lookup(|_| None);
        assert_eq!(c.analytics_script_src, None);
        assert_eq!(c.public_home_url, None);
        let c = Config::from_lookup(|k| match k {
            "PLAUSIBLE_SCRIPT_SRC" => Some(" https://stats.example.net/js/pa-X1_y.js ".into()),
            "PUBLIC_HOME_URL" => Some("/".into()),
            _ => None,
        });
        assert_eq!(
            c.analytics_script_src.as_deref(),
            Some("https://stats.example.net/js/pa-X1_y.js")
        );
        assert_eq!(c.public_home_url.as_deref(), Some("/"));
        for bad in [
            "http://stats.example.net/s.js",
            "javascript:alert(1)",
            "https://x.example/\"><script>",
            "https://",
            "//stats.example.net/s.js",
        ] {
            let c = Config::from_lookup(|k| (k == "PLAUSIBLE_SCRIPT_SRC").then(|| bad.to_owned()));
            assert_eq!(c.analytics_script_src, None, "{bad}");
        }
    }

    #[test]
    fn env_lookup_and_defaults() {
        let c = Config::from_lookup(|k| match k {
            "BASE_URL" => Some("https://qr.example.com/".into()),
            "TRUST_PROXY" => Some("true".into()),
            "REMEMBER_TTL_DAYS" => Some("7".into()),
            "SESSION_TTL_HOURS" => Some("bogus".into()),
            _ => None,
        });
        assert_eq!(c.base_url, "https://qr.example.com");
        assert!(c.cookie_secure, "https base_url implies secure cookies");
        assert!(c.trust_proxy);
        assert_eq!(c.remember_ttl, Duration::from_secs(7 * 86400));
        assert_eq!(c.session_ttl, Config::default().session_ttl);
        let d = Config::from_lookup(|_| None);
        assert!(!d.cookie_secure);
        assert_eq!(d.layout, Layout::Sidebar);
    }

    #[test]
    fn layout_from_env() {
        let with = |v: &'static str| {
            Config::from_lookup(move |k| (k == "UI_LAYOUT").then(|| v.to_owned())).layout
        };
        assert_eq!(with("topnav"), Layout::TopNav);
        assert_eq!(with(" TopNav "), Layout::TopNav);
        assert_eq!(with("sidebar"), Layout::Sidebar);
        assert_eq!(with("bogus"), Layout::Sidebar);
    }
}
