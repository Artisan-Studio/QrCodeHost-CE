//! Typed content for "static" QR codes: the full port of the 14 PHP
//! `StaticQrcode::*Qrcode()` builders.
//!
//! Contract other crates rely on:
//!   - `StaticContent` is serde with an internal tag `"type"` (snake_case), so
//!     it round-trips as JSON for DB storage.
//!   - [`StaticContent::content_type`] returns the stable discriminator.
//!   - [`StaticContent::payload`] returns the exact string encoded into the QR.
//!   - [`StaticContent::validate`] rejects obviously bad input.
//!
//! The payload *shapes* follow the PHP app so printed codes stay valid; the
//! per-format escaping, which the PHP code skipped or did inconsistently, is
//! done correctly here. Deliberate deviations are listed on each variant.

use chrono::{LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::Error;

/// Timezone used by the PHP app when the form leaves it empty.
const DEFAULT_TIMEZONE: &str = "Europe/Berlin";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StaticContent {
    /// Raw text.
    Text { text: String },
    /// `MATMSG:TO:..;SUB:..;BODY:..;;` (DoCoMo format; values escaped).
    Email {
        email: String,
        #[serde(default)]
        subject: String,
        message: String,
    },
    /// `TEL:<cc><number>`. `country_code` is digits only, as in the PHP form.
    Phone {
        country_code: String,
        phone_number: String,
    },
    /// `SMSTO:<cc><number>:<message>`.
    Sms {
        country_code: String,
        phone_number: String,
        message: String,
    },
    /// `https://wa.me/<cc><number>?text=<percent-encoded message>`.
    Whatsapp {
        country_code: String,
        phone_number: String,
        #[serde(default)]
        message: String,
    },
    /// `skype:<user>?call` (ported as-is).
    Skype { skype_username: String },
    /// `GEO:<lat>,<lng>;`
    Location { latitude: f64, longitude: f64 },
    /// vCard 3.0 block. Boxed to keep the enum small.
    #[serde(rename = "vcard")]
    VCard(Box<VCardFields>),
    /// iCalendar VEVENT. `start`/`end` are local times in `timezone`
    /// (`Y-m-d H:i`, as the PHP form submits); output is converted to UTC.
    Event {
        title: String,
        start: String,
        end: String,
        /// IANA name; empty means `Europe/Berlin` (the PHP default).
        #[serde(default)]
        timezone: String,
        #[serde(default)]
        location: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        url: String,
    },
    /// `MEBKM:TITLE:..;URL:..;;`
    Bookmark {
        url: String,
        #[serde(default)]
        title: String,
    },
    /// `WIFI:T:<enc>;S:<ssid>;P:<password>;;`
    Wifi {
        /// `WPA`, `WEP`, or empty / `nopass` for an open network.
        #[serde(default)]
        encryption: String,
        ssid: String,
        #[serde(default)]
        password: String,
    },
    /// PayPal checkout URL (ported as-is; values percent-encoded).
    Paypal {
        /// `_click`, `_cart` or `_donations`.
        payment_type: String,
        email: String,
        item_name: String,
        #[serde(default)]
        item_id: String,
        amount: String,
        currency: String,
        #[serde(default)]
        shipping: String,
        #[serde(default)]
        tax_rate: String,
    },
    /// BIP21 `bitcoin:<address>?amount=..&label=..&message=..`.
    Bitcoin {
        address: String,
        amount: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        message: String,
    },
    /// `otpauth://<totp|hotp>/<label>?secret=..&issuer=..`.
    TwoFa {
        /// `totp` or `hotp` (the PHP field is called `algorithms`).
        #[serde(alias = "algorithms")]
        algorithm: String,
        secret: String,
        /// Raw (unencoded) label; encoded in the payload.
        label: String,
        #[serde(default)]
        issuer: String,
    },
}

/// Fields of a vCard (the PHP `vcard.php` form inputs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VCardFields {
    pub full_name: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub website: String,
    pub phone: String,
    #[serde(default)]
    pub home_phone: String,
    #[serde(default)]
    pub work_phone: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub categories: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub photo: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub post_code: String,
    #[serde(default)]
    pub state: String,
}

impl VCardFields {
    pub fn payload(&self) -> String {
        let VCardFields {
            full_name,
            nickname,
            email,
            website,
            phone,
            home_phone,
            work_phone,
            company,
            role,
            categories,
            note,
            photo,
            address,
            city,
            post_code,
            state,
        } = self;
        let mut l: Vec<String> = vec!["BEGIN:VCARD".into(), "VERSION:3.0".into()];
        l.push(format!("N:{};;;;", escape_vcard(full_name)));
        l.push(format!("FN:{}", escape_vcard(full_name)));
        if !nickname.is_empty() {
            l.push(format!("NICKNAME:{}", escape_vcard(nickname)));
        }
        if !email.is_empty() {
            l.push(format!("EMAIL;TYPE=PREF,INTERNET:{}", escape_vcard(email)));
        }
        if !website.is_empty() {
            let url = if website.starts_with("http") {
                website.clone()
            } else {
                format!("http://{website}")
            };
            l.push(format!("URL:{}", escape_vcard_uri(&url)));
        }
        if !phone.is_empty() {
            l.push(format!("TEL;TYPE=CELL:{}", escape_vcard(phone)));
        }
        if !home_phone.is_empty() {
            l.push(format!("TEL;TYPE=HOME:{}", escape_vcard(home_phone)));
        }
        if !work_phone.is_empty() {
            l.push(format!("TEL;TYPE=WORK:{}", escape_vcard(work_phone)));
        }
        if !company.is_empty() {
            l.push(format!("ORG:{}", escape_vcard(company)));
        }
        if !role.is_empty() {
            l.push(format!("ROLE:{}", escape_vcard(role)));
        }
        if !categories.is_empty() {
            let cats: Vec<String> = categories
                .split(',')
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(escape_vcard)
                .collect();
            if !cats.is_empty() {
                l.push(format!("CATEGORIES:{}", cats.join(",")));
            }
        }
        if !note.is_empty() {
            l.push(format!("NOTE:{}", escape_vcard(note)));
        }
        if let Some(ty) = photo_type(photo) {
            l.push(format!(
                "PHOTO;VALUE=uri;TYPE={ty}:{}",
                escape_vcard_uri(photo)
            ));
        }
        if [address, city, post_code, state]
            .iter()
            .any(|s| !s.is_empty())
        {
            // ADR: pobox;ext;street;locality;region;code;country
            l.push(format!(
                "ADR:;;{};{};{};{};",
                escape_vcard(address),
                escape_vcard(city),
                escape_vcard(state),
                escape_vcard(post_code)
            ));
        }
        l.push("END:VCARD".into());
        l.join("\n")
    }
}

impl StaticContent {
    pub fn content_type(&self) -> &'static str {
        match self {
            StaticContent::Text { .. } => "text",
            StaticContent::Email { .. } => "email",
            StaticContent::Phone { .. } => "phone",
            StaticContent::Sms { .. } => "sms",
            StaticContent::Whatsapp { .. } => "whatsapp",
            StaticContent::Skype { .. } => "skype",
            StaticContent::Location { .. } => "location",
            StaticContent::VCard(_) => "vcard",
            StaticContent::Event { .. } => "event",
            StaticContent::Bookmark { .. } => "bookmark",
            StaticContent::Wifi { .. } => "wifi",
            StaticContent::Paypal { .. } => "paypal",
            StaticContent::Bitcoin { .. } => "bitcoin",
            StaticContent::TwoFa { .. } => "two_fa",
        }
    }

    /// The exact string encoded into the QR. Infallible: call
    /// [`validate`](Self::validate) first to reject bad input.
    pub fn payload(&self) -> String {
        match self {
            StaticContent::Text { text } => text.clone(),
            StaticContent::Email { email, subject, message } => format!(
                "MATMSG:TO:{};SUB:{};BODY:{};;",
                escape_docomo(email),
                escape_docomo(subject),
                escape_docomo(message)
            ),
            StaticContent::Phone { country_code, phone_number } => {
                format!("TEL:{country_code}{phone_number}")
            }
            StaticContent::Sms { country_code, phone_number, message } => {
                format!("SMSTO:{country_code}{phone_number}:{message}")
            }
            StaticContent::Whatsapp { country_code, phone_number, message } => format!(
                "https://wa.me/{country_code}{phone_number}?text={}",
                pct_encode(message)
            ),
            StaticContent::Skype { skype_username } => format!("skype:{skype_username}?call"),
            StaticContent::Location { latitude, longitude } => {
                format!("GEO:{latitude},{longitude};")
            }
            StaticContent::VCard(v) => v.payload(),
            StaticContent::Event { .. } => self.event_payload(),
            StaticContent::Bookmark { url, title } => format!(
                "MEBKM:TITLE:{};URL:{};;",
                escape_docomo(title),
                escape_docomo(url)
            ),
            StaticContent::Wifi { encryption, ssid, password } => {
                let enc = if encryption.is_empty() { "nopass" } else { encryption.as_str() };
                format!(
                    "WIFI:T:{};S:{};P:{};;",
                    escape_docomo(enc),
                    escape_docomo(ssid),
                    escape_docomo(password)
                )
            }
            StaticContent::Paypal {
                payment_type,
                email,
                item_name,
                item_id,
                amount,
                currency,
                shipping,
                tax_rate,
            } => format!(
                "https://www.paypal.com/webapps/xorouter?cmd={}&business={}&item_name={}&item_number={}&amount={}&currency_code={}&shipping={}&tax_rate={}",
                pct_encode(payment_type),
                pct_encode(email),
                pct_encode(item_name),
                pct_encode(item_id),
                pct_encode(amount),
                pct_encode(currency),
                pct_encode(shipping),
                pct_encode(tax_rate)
            ),
            StaticContent::Bitcoin { address, amount, label, message } => {
                let mut s = format!("bitcoin:{}?amount={}", pct_encode(address), pct_encode(amount));
                if !label.is_empty() {
                    s.push_str("&label=");
                    s.push_str(&pct_encode(label));
                }
                if !message.is_empty() {
                    s.push_str("&message=");
                    s.push_str(&pct_encode(message));
                }
                s
            }
            StaticContent::TwoFa { algorithm, secret, label, issuer } => {
                let mut s = format!(
                    "otpauth://{}/{}?secret={}",
                    algorithm,
                    pct_encode(label),
                    pct_encode(secret)
                );
                if !issuer.is_empty() {
                    s.push_str("&issuer=");
                    s.push_str(&pct_encode(issuer));
                }
                s
            }
        }
    }

    /// Reject obviously bad input. Modest by design: required fields (as in
    /// the PHP builders), numeric ranges, enumerations and parseable times.
    pub fn validate(&self) -> Result<(), Error> {
        match self {
            StaticContent::Text { text } => required("text", text),
            StaticContent::Email { email, message, .. } => {
                required("email", email)?;
                if !email.contains('@') {
                    return invalid("email: not an email address");
                }
                required("message", message)
            }
            StaticContent::Phone {
                country_code,
                phone_number,
            } => check_phone(country_code, phone_number),
            StaticContent::Sms {
                country_code,
                phone_number,
                message,
            } => {
                check_phone(country_code, phone_number)?;
                required("message", message)
            }
            StaticContent::Whatsapp {
                country_code,
                phone_number,
                ..
            } => check_phone(country_code, phone_number),
            StaticContent::Skype { skype_username } => required("skype_username", skype_username),
            StaticContent::Location {
                latitude,
                longitude,
            } => {
                if !latitude.is_finite() || !(-90.0..=90.0).contains(latitude) {
                    return invalid("latitude: must be between -90 and 90");
                }
                if !longitude.is_finite() || !(-180.0..=180.0).contains(longitude) {
                    return invalid("longitude: must be between -180 and 180");
                }
                Ok(())
            }
            StaticContent::VCard(v) => {
                let VCardFields {
                    full_name,
                    phone,
                    photo,
                    ..
                } = &**v;
                required("full_name", full_name)?;
                required("phone", phone)?;
                if !photo.is_empty() && photo_type(photo).is_none() {
                    return invalid("photo: must be a .jpg, .jpeg, .png or .gif URL");
                }
                Ok(())
            }
            StaticContent::Event {
                title,
                start,
                end,
                timezone,
                ..
            } => {
                required("title", title)?;
                let s = parse_local(start)
                    .ok_or_else(|| Error::Invalid("start: expected 'YYYY-MM-DD HH:MM'".into()))?;
                let e = parse_local(end)
                    .ok_or_else(|| Error::Invalid("end: expected 'YYYY-MM-DD HH:MM'".into()))?;
                if !timezone.is_empty() && timezone.parse::<Tz>().is_err() {
                    return invalid("timezone: unknown IANA timezone");
                }
                if e < s {
                    return invalid("end: must not be before start");
                }
                Ok(())
            }
            StaticContent::Bookmark { url, .. } => required("url", url),
            StaticContent::Wifi {
                encryption, ssid, ..
            } => {
                required("ssid", ssid)?;
                match encryption.as_str() {
                    "" | "WPA" | "WEP" | "nopass" => Ok(()),
                    _ => invalid("encryption: must be WPA, WEP or empty"),
                }
            }
            StaticContent::Paypal {
                payment_type,
                email,
                item_name,
                amount,
                currency,
                ..
            } => {
                if !matches!(payment_type.as_str(), "_click" | "_cart" | "_donations") {
                    return invalid("payment_type: must be _click, _cart or _donations");
                }
                required("email", email)?;
                required("item_name", item_name)?;
                check_amount(amount)?;
                required("currency", currency)
            }
            StaticContent::Bitcoin {
                address, amount, ..
            } => {
                required("address", address)?;
                if !address.chars().all(|c| c.is_ascii_alphanumeric()) {
                    return invalid("address: must be alphanumeric");
                }
                check_amount(amount)
            }
            StaticContent::TwoFa {
                algorithm,
                secret,
                label,
                ..
            } => {
                if !matches!(algorithm.as_str(), "totp" | "hotp") {
                    return invalid("algorithm: must be totp or hotp");
                }
                required("secret", secret)?;
                if !secret
                    .chars()
                    .all(|c| matches!(c, 'A'..='Z' | 'a'..='z' | '2'..='7' | '='))
                {
                    return invalid("secret: must be base32 (A-Z, 2-7)");
                }
                required("label", label)
            }
        }
    }

    // ---- iCalendar ------------------------------------------------------

    fn event_payload(&self) -> String {
        let StaticContent::Event {
            title,
            start,
            end,
            timezone,
            location,
            description,
            url,
        } = self
        else {
            unreachable!()
        };
        let tz: Tz = if timezone.is_empty() {
            DEFAULT_TIMEZONE.parse().expect("default tz is valid")
        } else {
            timezone.parse().unwrap_or(chrono_tz::Europe::Berlin)
        };
        let dtstart = format_ics_time(start, tz);
        let dtend = format_ics_time(end, tz);

        // Deterministic UID so the same content always yields the same payload.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for part in [title, start, end, timezone, location, description, url] {
            for b in part.bytes().chain(std::iter::once(0u8)) {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }

        let mut lines: Vec<String> = vec![
            "BEGIN:VCALENDAR".into(),
            "VERSION:2.0".into(),
            "PRODID:-//hacksw/handcal//NONSGML v1.0//EN".into(),
            "CALSCALE:GREGORIAN".into(),
            "BEGIN:VEVENT".into(),
        ];
        if !location.is_empty() {
            lines.push(fold_ical(&format!("LOCATION:{}", escape_ical(location))));
        }
        if !description.is_empty() {
            lines.push(fold_ical(&format!(
                "DESCRIPTION:{}",
                escape_ical(description)
            )));
        }
        lines.push(format!("DTSTART:{dtstart}"));
        lines.push(format!("DTEND:{dtend}"));
        lines.push(fold_ical(&format!("SUMMARY:{}", escape_ical(title))));
        if !url.is_empty() {
            lines.push(fold_ical(&format!("URL;VALUE=URI:{url}")));
        }
        lines.push(format!("DTSTAMP:{dtstart}"));
        lines.push(format!("UID:{h:016x}@qrcodehost"));
        lines.push("END:VEVENT".into());
        lines.push("END:VCALENDAR".into());
        lines.join("\r\n")
    }
}

// ---- helpers ---------------------------------------------------------------

fn invalid<T>(msg: &str) -> Result<T, Error> {
    Err(Error::Invalid(msg.to_string()))
}

fn required(field: &str, v: &str) -> Result<(), Error> {
    if v.trim().is_empty() {
        Err(Error::Invalid(format!("{field}: required")))
    } else {
        Ok(())
    }
}

fn check_phone(cc: &str, number: &str) -> Result<(), Error> {
    if cc.is_empty() || !cc.chars().all(|c| c.is_ascii_digit()) {
        return invalid("country_code: digits only");
    }
    required("phone_number", number)?;
    if !number
        .chars()
        .all(|c| c.is_ascii_digit() || " -().".contains(c))
    {
        return invalid("phone_number: invalid characters");
    }
    Ok(())
}

fn check_amount(amount: &str) -> Result<(), Error> {
    required("amount", amount)?;
    match amount.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(()),
        _ => invalid("amount: must be a non-negative number"),
    }
}

/// RFC 3986 "rawurlencode": everything but unreserved characters.
fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Escaping for the DoCoMo-style formats (WIFI:, MATMSG:, MEBKM:).
fn escape_docomo(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// vCard 3.0 TEXT escaping: backslash, comma, semicolon, newlines.
fn escape_vcard(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

/// URI values are not TEXT: only strip line breaks so they cannot inject
/// new properties.
fn escape_vcard_uri(s: &str) -> String {
    s.chars().filter(|c| *c != '\r' && *c != '\n').collect()
}

/// iCalendar TEXT escaping (RFC 5545 3.3.11).
fn escape_ical(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

/// Fold a content line at 75 octets (never inside a UTF-8 char) with
/// `CRLF + space` continuations.
fn fold_ical(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut cur = 0usize;
    for c in line.chars() {
        let n = c.len_utf8();
        if cur + n > 75 {
            out.push_str("\r\n ");
            cur = 1;
        }
        out.push(c);
        cur += n;
    }
    out
}

fn parse_local(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    [
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%dT%H:%M:%S",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
}

/// Local time in `tz` -> UTC `YYYYMMDDTHHMMSSZ`. If the time cannot be parsed
/// or does not exist (DST gap), falls back to a floating local time.
fn format_ics_time(s: &str, tz: Tz) -> String {
    let Some(naive) = parse_local(s) else {
        return s.to_string();
    };
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) | LocalResult::Ambiguous(dt, _) => {
            dt.with_timezone(&Utc).format("%Y%m%dT%H%M%SZ").to_string()
        }
        LocalResult::None => naive.format("%Y%m%dT%H%M%S").to_string(),
    }
}

/// Upper-case image type for a vCard PHOTO URL, if the extension is allowed.
fn photo_type(url: &str) -> Option<&'static str> {
    let path = url.split(['?', '#']).next()?;
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => Some("JPEG"),
        "png" => Some("PNG"),
        "gif" => Some("GIF"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> String {
        v.to_string()
    }

    #[test]
    fn text() {
        let c = StaticContent::Text {
            text: s("hello\nworld"),
        };
        assert_eq!(c.content_type(), "text");
        assert_eq!(c.payload(), "hello\nworld");
        assert!(c.validate().is_ok());
        assert!(StaticContent::Text { text: s("  ") }.validate().is_err());
    }

    #[test]
    fn email() {
        let c = StaticContent::Email {
            email: s("a@b.com"),
            subject: s("Hi; there"),
            message: s("x:y,z"),
        };
        assert_eq!(
            c.payload(),
            r"MATMSG:TO:a@b.com;SUB:Hi\; there;BODY:x\:y\,z;;"
        );
        assert!(c.validate().is_ok());
        let bad = StaticContent::Email {
            email: s("nope"),
            subject: s(""),
            message: s("m"),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn phone_sms_whatsapp() {
        let p = StaticContent::Phone {
            country_code: s("44"),
            phone_number: s("7911123456"),
        };
        assert_eq!(p.payload(), "TEL:447911123456");
        assert!(p.validate().is_ok());
        let sms = StaticContent::Sms {
            country_code: s("1"),
            phone_number: s("5551234"),
            message: s("hi: there"),
        };
        assert_eq!(sms.payload(), "SMSTO:15551234:hi: there");
        let wa = StaticContent::Whatsapp {
            country_code: s("1"),
            phone_number: s("5551234"),
            message: s("a b&c=d/é"),
        };
        assert_eq!(
            wa.payload(),
            "https://wa.me/15551234?text=a%20b%26c%3Dd%2F%C3%A9"
        );
        assert!(StaticContent::Phone {
            country_code: s("+1"),
            phone_number: s("1")
        }
        .validate()
        .is_err());
    }

    #[test]
    fn skype_and_location() {
        let k = StaticContent::Skype {
            skype_username: s("live:bob"),
        };
        assert_eq!(k.payload(), "skype:live:bob?call");
        let l = StaticContent::Location {
            latitude: 40.7127753,
            longitude: -74.0059728,
        };
        assert_eq!(l.payload(), "GEO:40.7127753,-74.0059728;");
        assert!(l.validate().is_ok());
        assert!(StaticContent::Location {
            latitude: 91.0,
            longitude: 0.0
        }
        .validate()
        .is_err());
        assert!(StaticContent::Location {
            latitude: 0.0,
            longitude: 181.0
        }
        .validate()
        .is_err());
        assert!(StaticContent::Location {
            latitude: f64::NAN,
            longitude: 0.0
        }
        .validate()
        .is_err());
    }

    fn vcard() -> StaticContent {
        StaticContent::VCard(Box::new(VCardFields {
            full_name: s("Doe, John"),
            nickname: s("JD"),
            email: s("j@d.com"),
            website: s("example.com"),
            phone: s("+1 555"),
            home_phone: s(""),
            work_phone: s("+1 777"),
            company: s("Acme; Inc"),
            role: s("CEO"),
            categories: s("a, b,c"),
            note: s("line1\nline2"),
            photo: s("https://x.com/p.PNG"),
            address: s("1 Main St"),
            city: s("NYC"),
            post_code: s("10001"),
            state: s("NY"),
        }))
    }

    #[test]
    fn vcard_payload() {
        let expected = "BEGIN:VCARD\nVERSION:3.0\nN:Doe\\, John;;;;\nFN:Doe\\, John\nNICKNAME:JD\n\
EMAIL;TYPE=PREF,INTERNET:j@d.com\nURL:http://example.com\nTEL;TYPE=CELL:+1 555\n\
TEL;TYPE=WORK:+1 777\nORG:Acme\\; Inc\nROLE:CEO\nCATEGORIES:a,b,c\nNOTE:line1\\nline2\n\
PHOTO;VALUE=uri;TYPE=PNG:https://x.com/p.PNG\nADR:;;1 Main St;NYC;NY;10001;\nEND:VCARD";
        let c = vcard();
        assert_eq!(c.content_type(), "vcard");
        assert_eq!(c.payload(), expected);
        assert!(c.validate().is_ok());
    }

    #[test]
    fn vcard_minimal_and_validation() {
        let c = StaticContent::VCard(Box::new(VCardFields {
            full_name: s("A"),
            nickname: s(""),
            email: s(""),
            website: s("https://a.b"),
            phone: s("1"),
            home_phone: s(""),
            work_phone: s(""),
            company: s(""),
            role: s(""),
            categories: s(""),
            note: s(""),
            photo: s(""),
            address: s(""),
            city: s(""),
            post_code: s(""),
            state: s(""),
        }));
        assert_eq!(
            c.payload(),
            "BEGIN:VCARD\nVERSION:3.0\nN:A;;;;\nFN:A\nURL:https://a.b\nTEL;TYPE=CELL:1\nEND:VCARD"
        );
        let mut bad = vcard();
        if let StaticContent::VCard(v) = &mut bad {
            v.photo = s("http://x/y.exe");
        }
        assert!(bad.validate().is_err());
        let mut bad = vcard();
        if let StaticContent::VCard(v) = &mut bad {
            v.full_name.clear();
        }
        assert!(bad.validate().is_err());
    }

    fn event(start: &str, tz: &str) -> StaticContent {
        StaticContent::Event {
            title: s("Party, big; fun"),
            start: s(start),
            end: s("2024-07-01 22:00"),
            timezone: s(tz),
            location: s("Hall\nA"),
            description: s(""),
            url: s("https://e.com/?a=1;b"),
        }
    }

    #[test]
    fn event_payload_utc_conversion() {
        let p = event("2024-07-01 20:00", "Europe/Berlin").payload();
        let lines: Vec<&str> = p.split("\r\n").collect();
        assert_eq!(lines[0], "BEGIN:VCALENDAR");
        assert_eq!(lines[1], "VERSION:2.0");
        assert!(lines.contains(&"LOCATION:Hall\\nA"));
        assert!(!lines.iter().any(|l| l.starts_with("DESCRIPTION")));
        assert!(lines.contains(&"DTSTART:20240701T180000Z"));
        assert!(
            lines.contains(&"DTEND:20240702T200000Z") || lines.contains(&"DTEND:20240701T200000Z")
        );
        assert!(lines.contains(&"SUMMARY:Party\\, big\\; fun"));
        assert!(lines.contains(&"URL;VALUE=URI:https://e.com/?a=1;b"));
        assert!(lines.contains(&"DTSTAMP:20240701T180000Z"));
        assert!(lines.last() == Some(&"END:VCALENDAR"));
        // deterministic
        assert_eq!(p, event("2024-07-01 20:00", "Europe/Berlin").payload());
    }

    #[test]
    fn event_default_timezone_and_other_zone() {
        let berlin = event("2024-01-15 10:00", "").payload();
        assert!(berlin.contains("DTSTART:20240115T090000Z"));
        let ny = event("2024-01-15 10:00", "America/New_York").payload();
        assert!(ny.contains("DTSTART:20240115T150000Z"));
        // Event end is parsed too: 22:00 Berlin summer == 20:00Z
        assert!(event("2024-07-01 20:00", "Europe/Berlin")
            .payload()
            .contains("DTEND:20240701T200000Z"));
    }

    #[test]
    fn event_validation() {
        assert!(event("2024-07-01 20:00", "Europe/Berlin")
            .validate()
            .is_ok());
        assert!(event("garbage", "Europe/Berlin").validate().is_err());
        assert!(event("2024-07-01 20:00", "Mars/Base").validate().is_err());
        assert!(event("2024-07-02 20:00", "").validate().is_err()); // end before start
    }

    #[test]
    fn ical_folding() {
        let long = "x".repeat(200);
        let folded = fold_ical(&format!("SUMMARY:{long}"));
        for l in folded.split("\r\n") {
            assert!(l.len() <= 75);
        }
        assert_eq!(folded.replace("\r\n ", ""), format!("SUMMARY:{long}"));
        // multibyte chars are never split
        let folded = fold_ical(&format!("SUMMARY:{}", "é".repeat(100)));
        for l in folded.split("\r\n") {
            assert!(l.len() <= 75);
        }
        assert_eq!(
            folded.replace("\r\n ", ""),
            format!("SUMMARY:{}", "é".repeat(100))
        );
    }

    #[test]
    fn bookmark() {
        let c = StaticContent::Bookmark {
            url: s("https://a.com/x"),
            title: s("My; site"),
        };
        assert_eq!(c.payload(), r"MEBKM:TITLE:My\; site;URL:https\://a.com/x;;");
        assert!(c.validate().is_ok());
        assert!(StaticContent::Bookmark {
            url: s(""),
            title: s("t")
        }
        .validate()
        .is_err());
    }

    #[test]
    fn wifi() {
        let c = StaticContent::Wifi {
            encryption: s("WPA"),
            ssid: s(r#"My;Net:"1",\"#),
            password: s("p;a:s,s"),
        };
        assert_eq!(
            c.payload(),
            r#"WIFI:T:WPA;S:My\;Net\:\"1\"\,\\;P:p\;a\:s\,s;;"#
        );
        assert!(c.validate().is_ok());
        let open = StaticContent::Wifi {
            encryption: s(""),
            ssid: s("Cafe"),
            password: s(""),
        };
        assert_eq!(open.payload(), "WIFI:T:nopass;S:Cafe;P:;;");
        assert!(StaticContent::Wifi {
            encryption: s("WPA3"),
            ssid: s("x"),
            password: s("")
        }
        .validate()
        .is_err());
        assert!(StaticContent::Wifi {
            encryption: s("WPA"),
            ssid: s(""),
            password: s("")
        }
        .validate()
        .is_err());
    }

    #[test]
    fn paypal() {
        let c = StaticContent::Paypal {
            payment_type: s("_click"),
            email: s("shop@x.com"),
            item_name: s("Cool & Nice"),
            item_id: s("7"),
            amount: s("9.99"),
            currency: s("USD"),
            shipping: s("1"),
            tax_rate: s("5"),
        };
        assert_eq!(
            c.payload(),
            "https://www.paypal.com/webapps/xorouter?cmd=_click&business=shop%40x.com&item_name=Cool%20%26%20Nice&item_number=7&amount=9.99&currency_code=USD&shipping=1&tax_rate=5"
        );
        assert!(c.validate().is_ok());
        let mut bad = c.clone();
        if let StaticContent::Paypal { amount, .. } = &mut bad {
            *amount = s("abc");
        }
        assert!(bad.validate().is_err());
    }

    #[test]
    fn bitcoin() {
        let c = StaticContent::Bitcoin {
            address: s("1BoatSLRHtKNngkdXEeobR76b53LETtpyT"),
            amount: s("0.5"),
            label: s("Joe's shop"),
            message: s(""),
        };
        assert_eq!(
            c.payload(),
            "bitcoin:1BoatSLRHtKNngkdXEeobR76b53LETtpyT?amount=0.5&label=Joe%27s%20shop"
        );
        assert!(c.validate().is_ok());
        assert!(StaticContent::Bitcoin {
            address: s("a b"),
            amount: s("1"),
            label: s(""),
            message: s("")
        }
        .validate()
        .is_err());
    }

    #[test]
    fn two_fa() {
        let c = StaticContent::TwoFa {
            algorithm: s("totp"),
            secret: s("JBSWY3DPEHPK3PXP"),
            label: s("Example:alice@google.com"),
            issuer: s("Example Co"),
        };
        assert_eq!(c.content_type(), "two_fa");
        assert_eq!(
            c.payload(),
            "otpauth://totp/Example%3Aalice%40google.com?secret=JBSWY3DPEHPK3PXP&issuer=Example%20Co"
        );
        assert!(c.validate().is_ok());
        let no_issuer = StaticContent::TwoFa {
            algorithm: s("hotp"),
            secret: s("JBSWY3DP"),
            label: s("a"),
            issuer: s(""),
        };
        assert_eq!(no_issuer.payload(), "otpauth://hotp/a?secret=JBSWY3DP");
        assert!(StaticContent::TwoFa {
            algorithm: s("md5"),
            secret: s("AA"),
            label: s("a"),
            issuer: s("")
        }
        .validate()
        .is_err());
        assert!(StaticContent::TwoFa {
            algorithm: s("totp"),
            secret: s("a1"),
            label: s("a"),
            issuer: s("")
        }
        .validate()
        .is_err());
    }

    #[test]
    fn serde_round_trip_all_variants() {
        let all = vec![
            StaticContent::Text { text: s("t") },
            StaticContent::Email {
                email: s("a@b.c"),
                subject: s("s"),
                message: s("m"),
            },
            StaticContent::Phone {
                country_code: s("1"),
                phone_number: s("2"),
            },
            StaticContent::Sms {
                country_code: s("1"),
                phone_number: s("2"),
                message: s("m"),
            },
            StaticContent::Whatsapp {
                country_code: s("1"),
                phone_number: s("2"),
                message: s(""),
            },
            StaticContent::Skype {
                skype_username: s("u"),
            },
            StaticContent::Location {
                latitude: 1.5,
                longitude: -2.5,
            },
            vcard(),
            event("2024-07-01 20:00", "Europe/Berlin"),
            StaticContent::Bookmark {
                url: s("u"),
                title: s(""),
            },
            StaticContent::Wifi {
                encryption: s("WEP"),
                ssid: s("x"),
                password: s("y"),
            },
            StaticContent::Paypal {
                payment_type: s("_cart"),
                email: s("e"),
                item_name: s("i"),
                item_id: s(""),
                amount: s("1"),
                currency: s("EUR"),
                shipping: s(""),
                tax_rate: s(""),
            },
            StaticContent::Bitcoin {
                address: s("a"),
                amount: s("1"),
                label: s(""),
                message: s(""),
            },
            StaticContent::TwoFa {
                algorithm: s("totp"),
                secret: s("AA"),
                label: s("l"),
                issuer: s(""),
            },
        ];
        for c in all {
            let json = serde_json::to_string(&c).unwrap();
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(v["type"], c.content_type());
            let back: StaticContent = serde_json::from_str(&json).unwrap();
            assert_eq!(back, c);
        }
    }

    #[test]
    fn serde_defaults_and_alias() {
        let c: StaticContent = serde_json::from_str(r#"{"type":"wifi","ssid":"x"}"#).unwrap();
        assert_eq!(c.payload(), "WIFI:T:nopass;S:x;P:;;");
        let c: StaticContent = serde_json::from_str(
            r#"{"type":"two_fa","algorithms":"totp","secret":"AA","label":"l"}"#,
        )
        .unwrap();
        assert_eq!(c.content_type(), "two_fa");
    }
}
