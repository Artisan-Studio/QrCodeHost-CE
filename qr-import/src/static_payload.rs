//! Recovering a static code's QR payload from what the PHP app stored.
//!
//! IMPORTANT: PHP did NOT store the encoded payload. For each static code it
//! built two strings: `sData` (the payload, sent to the image generator and
//! then forgotten) and `sContent` (an HTML *display* fragment such as
//! `<strong>Phone number:</strong> 447700900123`), and only the latter was
//! saved (through `htmlspecialchars`). So the payload has to be rebuilt from
//! the display fragment:
//!
//! * `text`: the fragment is `<strong>Text:</strong> ` + the payload, so the
//!   payload is recovered byte-exactly ([`Fidelity::Exact`]).
//! * `email phone sms whatsapp skype location bookmark wifi paypal bitcoin
//!   2fa`: every field is shown in a fixed template, so the fields are cut
//!   out and re-inserted into the PHP payload format
//!   ([`Fidelity::Reconstructed`]). This is exact unless a field value itself
//!   contains the template's own separator markup (for example a wifi
//!   password containing `<br><strong>SSID:</strong> `), which is
//!   practically never.
//! * `vcard` and `event`: the display fragment omits fields and the payload
//!   (vCard / iCalendar text with generated UIDs and timestamps) cannot be
//!   rebuilt. They fall back to a plain-text rendering of the fragment
//!   ([`Fidelity::Degraded`]); the printed image keeps working but a
//!   re-rendered one would not be a vCard/event any more.
//! * An unknown type, or a fragment that does not match its template, is
//!   also [`Fidelity::Degraded`].

use crate::html::{html_to_text, rawurlencode};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fidelity {
    /// Payload is byte-identical to what was printed (`text`).
    Exact,
    /// Payload rebuilt from the displayed fields in the original PHP format.
    Reconstructed,
    /// Payload is NOT what was printed (plain-text rendering of the display).
    Degraded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    pub payload: String,
    pub fidelity: Fidelity,
    /// Why it was degraded (for the report).
    pub note: Option<String>,
}

/// Cuts `s` along `lits` (`lits.len() == fields + 1`): `s` must start with
/// `lits[0]`, end with the last literal, and each field is the text up to the
/// first following occurrence of the next literal.
fn split_template(s: &str, lits: &[&str]) -> Option<Vec<String>> {
    let (first, rest) = lits.split_first()?;
    let mut cur = s.strip_prefix(first)?;
    let (last, mids) = rest.split_last()?;
    let mut out = Vec::with_capacity(rest.len());
    for lit in mids {
        let p = cur.find(lit)?;
        out.push(cur[..p].to_owned());
        cur = &cur[p + lit.len()..];
    }
    // The final field runs to the end, which must carry the closing literal.
    let body = cur.strip_suffix(last)?;
    out.push(body.to_owned());
    Some(out)
}

fn degrade(content: &str, note: impl Into<String>) -> Recovered {
    Recovered {
        payload: html_to_text(content),
        fidelity: Fidelity::Degraded,
        note: Some(note.into()),
    }
}

fn rebuilt(payload: String) -> Recovered {
    Recovered {
        payload,
        fidelity: Fidelity::Reconstructed,
        note: None,
    }
}

/// `content` is the already entity-decoded display fragment.
pub fn recover_payload(kind: &str, content: &str) -> Recovered {
    let fields = |lits: &[&str]| split_template(content, lits);
    let mismatch = || {
        degrade(
            content,
            format!("stored content does not match the PHP '{kind}' template"),
        )
    };
    match kind {
        "text" => match content.strip_prefix("<strong>Text:</strong> ") {
            Some(t) => Recovered {
                payload: t.to_owned(),
                fidelity: Fidelity::Exact,
                note: None,
            },
            None => mismatch(),
        },
        "email" => match fields(&[
            "<strong>Email:</strong> ",
            "<br><strong>Subject:</strong> ",
            "<br><strong>Message:</strong> ",
            "",
        ]) {
            Some(f) => rebuilt(format!("MATMSG:TO:{};SUB:{};BODY:{};", f[0], f[1], f[2])),
            None => mismatch(),
        },
        "phone" => match fields(&["<strong>Phone number:</strong> ", ""]) {
            Some(f) => rebuilt(format!("TEL:{}", f[0])),
            None => mismatch(),
        },
        "sms" => match fields(&[
            "<strong>Phone number:</strong> ",
            "<br><strong>Message:</strong> ",
            "",
        ]) {
            Some(f) => rebuilt(format!("SMSTO:{}:{}", f[0], f[1])),
            None => mismatch(),
        },
        "whatsapp" => match fields(&[
            "<strong>Phone number:</strong> ",
            "<br><strong>Message:</strong> ",
            "",
        ]) {
            Some(f) => rebuilt(format!("https://wa.me/{}?text={}", f[0], f[1])),
            None => mismatch(),
        },
        "skype" => match fields(&["<strong>Skype username:</strong> ", ""]) {
            Some(f) => rebuilt(format!("skype:{}?call", f[0])),
            None => mismatch(),
        },
        "location" => match fields(&[
            "<strong>Latitude:</strong> ",
            "<br><strong>Longitude:</strong> ",
            "",
        ]) {
            Some(f) => rebuilt(format!("GEO:{},{};", f[0], f[1])),
            None => mismatch(),
        },
        "bookmark" => match fields(&["<strong>Title:</strong> ", "<br><strong>Url:</strong> ", ""]) {
            Some(f) => rebuilt(format!("MEBKM:TITLE:{};URL:{};", f[0], f[1])),
            None => mismatch(),
        },
        "wifi" => match fields(&[
            "<strong>Encryption:</strong> ",
            "<br><strong>SSID:</strong> ",
            "<br><strong>Password:</strong> ",
            "",
        ]) {
            Some(f) => rebuilt(format!("WIFI:T:{};S:{};P:{};", f[0], f[1], f[2])),
            None => mismatch(),
        },
        "paypal" => match fields(&[
            "<div class=\"row\"><div class=\"col-sm-4\"><strong>Payment type:</strong> ",
            "<br><strong>Email:</strong> ",
            "<br><strong>Item name:</strong> ",
            "<br><strong>Item id:</strong> ",
            "</div><div class=\"col-sm-4\"><strong>Amount:</strong> ",
            "<br><strong>Currency:</strong> ",
            "<br><strong>Shipping:</strong> ",
            "<br><strong>Tax rate:</strong> ",
            "</div></div>",
        ]) {
            Some(f) => rebuilt(format!(
                "https://www.paypal.com/webapps/xorouter?cmd={}&business={}&item_name={}&item_number={}&amount={}&currency_code={}&shipping={}&tax_rate={}",
                f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]
            )),
            None => mismatch(),
        },
        "bitcoin" => match fields(&[
            "<strong>BTC address:</strong> ",
            "<br><strong>Amount:</strong> ",
            "<br><strong>Label:</strong> ",
            "<br><strong>Message:</strong> ",
            "",
        ]) {
            Some(f) => rebuilt(format!(
                "bitcoin:{}?amount={}&label={}&message={}",
                f[0], f[1], f[2], f[3]
            )),
            None => mismatch(),
        },
        "2fa" => {
            // PHP showed the rawurldecoded label/issuer but encoded the
            // rawurlencoded ones; re-encoding restores them exactly.
            let with_issuer = fields(&[
                "<strong>Type:</strong> ",
                "<br><strong>Secret:</strong> ",
                "<br><strong>Label:</strong> ",
                "<br><strong>Issuer:</strong> ",
                "",
            ]);
            if let Some(f) = with_issuer {
                return rebuilt(format!(
                    "otpauth://{}/{}?secret={}&issuer={}",
                    f[0],
                    rawurlencode(&f[2]),
                    f[1],
                    rawurlencode(&f[3])
                ));
            }
            match fields(&[
                "<strong>Type:</strong> ",
                "<br><strong>Secret:</strong> ",
                "<br><strong>Label:</strong> ",
                "",
            ]) {
                Some(f) => rebuilt(format!(
                    "otpauth://{}/{}?secret={}",
                    f[0],
                    rawurlencode(&f[2]),
                    f[1]
                )),
                None => mismatch(),
            }
        }
        "vcard" | "event" => degrade(
            content,
            format!("'{kind}' payloads cannot be rebuilt from the stored display text"),
        ),
        other => degrade(content, format!("unknown static type '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(kind: &str, c: &str) -> Recovered {
        recover_payload(kind, c)
    }

    #[test]
    fn text_is_exact_even_with_markup_inside() {
        let r = rec("text", "<strong>Text:</strong> a <b>b</b> & \"c\"");
        assert_eq!(r.payload, "a <b>b</b> & \"c\"");
        assert_eq!(r.fidelity, Fidelity::Exact);
    }

    #[test]
    fn text_multiline_and_empty_tail() {
        assert_eq!(
            rec("text", "<strong>Text:</strong> l1\nl2").payload,
            "l1\nl2"
        );
        assert_eq!(rec("text", "<strong>Text:</strong> ").payload, "");
    }

    #[test]
    fn simple_types_match_the_php_payloads() {
        assert_eq!(
            rec("email", "<strong>Email:</strong> a@b.test<br><strong>Subject:</strong> Hi<br><strong>Message:</strong> Body").payload,
            "MATMSG:TO:a@b.test;SUB:Hi;BODY:Body;"
        );
        assert_eq!(
            rec("email", "<strong>Email:</strong> a@b.test<br><strong>Subject:</strong> <br><strong>Message:</strong> M").payload,
            "MATMSG:TO:a@b.test;SUB:;BODY:M;"
        );
        assert_eq!(
            rec("phone", "<strong>Phone number:</strong> 447700900123").payload,
            "TEL:447700900123"
        );
        assert_eq!(
            rec("sms", "<strong>Phone number:</strong> 447700900123<br><strong>Message:</strong> hello there").payload,
            "SMSTO:447700900123:hello there"
        );
        assert_eq!(
            rec(
                "whatsapp",
                "<strong>Phone number:</strong> 1555<br><strong>Message:</strong> hi"
            )
            .payload,
            "https://wa.me/1555?text=hi"
        );
        assert_eq!(
            rec("skype", "<strong>Skype username:</strong> live:bob").payload,
            "skype:live:bob?call"
        );
        assert_eq!(
            rec(
                "location",
                "<strong>Latitude:</strong> 51.5<br><strong>Longitude:</strong> -0.12"
            )
            .payload,
            "GEO:51.5,-0.12;"
        );
        assert_eq!(
            rec(
                "bookmark",
                "<strong>Title:</strong> T<br><strong>Url:</strong> https://x.test/?a=1&b=2"
            )
            .payload,
            "MEBKM:TITLE:T;URL:https://x.test/?a=1&b=2;"
        );
        assert_eq!(
            rec("wifi", "<strong>Encryption:</strong> WPA<br><strong>SSID:</strong> Home<br><strong>Password:</strong> p;w").payload,
            "WIFI:T:WPA;S:Home;P:p;w;"
        );
    }

    #[test]
    fn paypal_and_bitcoin() {
        let pp = "<div class=\"row\"><div class=\"col-sm-4\"><strong>Payment type:</strong> _xclick<br><strong>Email:</strong> m@x.test<br><strong>Item name:</strong> Cup<br><strong>Item id:</strong> 7</div><div class=\"col-sm-4\"><strong>Amount:</strong> 9.99<br><strong>Currency:</strong> EUR<br><strong>Shipping:</strong> 1<br><strong>Tax rate:</strong> 20</div></div>";
        let r = rec("paypal", pp);
        assert_eq!(
            r.payload,
            "https://www.paypal.com/webapps/xorouter?cmd=_xclick&business=m@x.test&item_name=Cup&item_number=7&amount=9.99&currency_code=EUR&shipping=1&tax_rate=20"
        );
        assert_eq!(r.fidelity, Fidelity::Reconstructed);
        let b = rec(
            "bitcoin",
            "<strong>BTC address:</strong> 1abc<br><strong>Amount:</strong> 0.1<br><strong>Label:</strong> L<br><strong>Message:</strong> M",
        );
        assert_eq!(b.payload, "bitcoin:1abc?amount=0.1&label=L&message=M");
    }

    #[test]
    fn twofa_reencodes_label_and_issuer() {
        let with = rec(
            "2fa",
            "<strong>Type:</strong> totp<br><strong>Secret:</strong> JBSWY3DP<br><strong>Label:</strong> Example:alice@x.test<br><strong>Issuer:</strong> My Corp",
        );
        assert_eq!(
            with.payload,
            "otpauth://totp/Example%3Aalice%40x.test?secret=JBSWY3DP&issuer=My%20Corp"
        );
        let without = rec(
            "2fa",
            "<strong>Type:</strong> totp<br><strong>Secret:</strong> S<br><strong>Label:</strong> bob",
        );
        assert_eq!(without.payload, "otpauth://totp/bob?secret=S");
    }

    #[test]
    fn vcard_event_unknown_and_garbage_are_degraded() {
        let v = rec(
            "vcard",
            "<div class=\"row\"><div class=\"col-sm-4\"><strong>Full name:</strong> Jo<br><strong>Email:</strong> j@x.test</div></div>",
        );
        assert_eq!(v.fidelity, Fidelity::Degraded);
        assert_eq!(v.payload, "Full name: Jo\nEmail: j@x.test");
        assert_eq!(
            rec("event", "<strong>Title:</strong> X").fidelity,
            Fidelity::Degraded
        );
        assert_eq!(rec("nope", "<b>x</b>").fidelity, Fidelity::Degraded);
        let g = rec("phone", "just a number");
        assert_eq!(g.fidelity, Fidelity::Degraded);
        assert!(g.note.unwrap().contains("template"));
    }
}
