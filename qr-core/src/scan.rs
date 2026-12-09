//! What a scan event records beyond "when". Privacy rules
//! (docs/business/how-not-to-be-evil.md, hosted-plan item 5):
//!
//! * the raw User-Agent is classified and then dropped;
//! * the IP is used for a country lookup and the visitor hash, then
//!   dropped; it is never stored;
//! * the visitor hash is keyed by a salt that rotates daily and is deleted
//!   after a day, so hashes cannot be linked across days or reversed by
//!   brute-forcing the IPv4 space once the salt is gone.

use crate::ids::{QrcodeId, ScanEventId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceClass {
    Mobile,
    Tablet,
    Desktop,
    /// Crawlers, link previewers, monitors. Still counted (as the PHP app
    /// did) so totals match; analytics can leave them out.
    Bot,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Os {
    Ios,
    Android,
    Windows,
    MacOs,
    Linux,
    ChromeOs,
    Other,
}

/// ISO 3166-1 alpha-2, uppercase.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Country(String);

impl Country {
    pub fn parse(s: &str) -> Option<Country> {
        let s = s.trim();
        (s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
            .then(|| Country(s.to_ascii_uppercase()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Everything known about one scan. All optional: CE without a GeoIP
/// database has no country; a request with no address has no visitor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanMeta {
    pub device: Option<DeviceClass>,
    pub os: Option<Os>,
    pub country: Option<Country>,
    /// Hex of a keyed hash of (daily salt, IP, User-Agent). Unique visitors
    /// per day = distinct values that day.
    pub visitor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanEvent {
    pub id: ScanEventId,
    pub qrcode_id: QrcodeId,
    pub scanned_at: DateTime<Utc>,
    pub meta: ScanMeta,
}

/// IP -> country. CE ships none; hosted plugs in a GeoIP database. Sync:
/// lookups are in-memory.
pub trait GeoLookup: Send + Sync {
    fn country(&self, ip: IpAddr) -> Option<Country>;
}

/// Coarse device class and OS from a User-Agent. Deliberately small:
/// substring rules, no version parsing, no fingerprinting.
pub fn classify_user_agent(ua: &str) -> (DeviceClass, Os) {
    let l = ua.to_ascii_lowercase();
    let has = |n: &str| l.contains(n);
    let os = if has("iphone") || has("ipad") || has("ipod") {
        Os::Ios
    } else if has("android") {
        Os::Android
    } else if has("cros") {
        Os::ChromeOs
    } else if has("windows") {
        Os::Windows
    } else if has("mac os x") || has("macintosh") {
        Os::MacOs
    } else if has("linux") || has("x11") {
        Os::Linux
    } else {
        Os::Other
    };
    let bot = l.is_empty()
        || [
            "bot",
            "crawler",
            "spider",
            "preview",
            "slurp",
            "facebookexternalhit",
            "curl/",
            "wget/",
            "python-",
            "go-http-client",
            "headless",
        ]
        .iter()
        .any(|n| has(n));
    let device = if bot {
        DeviceClass::Bot
    } else if has("ipad") || has("tablet") || (os == Os::Android && !has("mobile")) {
        DeviceClass::Tablet
    } else if has("mobi") || has("iphone") || has("ipod") {
        DeviceClass::Mobile
    } else if matches!(os, Os::Windows | Os::MacOs | Os::Linux | Os::ChromeOs) {
        DeviceClass::Desktop
    } else {
        DeviceClass::Other
    };
    (device, os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_agents() {
        let cases = [
            ("Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148", DeviceClass::Mobile, Os::Ios),
            ("Mozilla/5.0 (iPad; CPU OS 16_0 like Mac OS X) AppleWebKit/605.1.15", DeviceClass::Tablet, Os::Ios),
            ("Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/124.0 Mobile Safari/537.36", DeviceClass::Mobile, Os::Android),
            ("Mozilla/5.0 (Linux; Android 13; SM-X700) AppleWebKit/537.36 Chrome/124.0 Safari/537.36", DeviceClass::Tablet, Os::Android),
            ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/124.0", DeviceClass::Desktop, Os::Windows),
            ("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", DeviceClass::Desktop, Os::MacOs),
            ("Mozilla/5.0 (X11; Linux x86_64; rv:125.0) Gecko/20100101 Firefox/125.0", DeviceClass::Desktop, Os::Linux),
            ("Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36", DeviceClass::Desktop, Os::ChromeOs),
            ("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", DeviceClass::Bot, Os::Other),
            ("WhatsApp/2.23 A link preview", DeviceClass::Bot, Os::Other),
            ("curl/8.5.0", DeviceClass::Bot, Os::Other),
            ("", DeviceClass::Bot, Os::Other),
            ("SomethingElse/1.0", DeviceClass::Other, Os::Other),
        ];
        for (ua, d, o) in cases {
            assert_eq!(classify_user_agent(ua), (d, o), "{ua}");
        }
    }

    #[test]
    fn country_codes() {
        assert_eq!(Country::parse(" de ").unwrap().as_str(), "DE");
        assert!(Country::parse("DEU").is_none());
        assert!(Country::parse("1A").is_none());
    }
}
