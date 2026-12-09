//! Text helpers for undoing what the PHP app did to stored strings.

/// Decodes exactly the five entities PHP's
/// `htmlspecialchars($s, ENT_QUOTES, 'UTF-8')` produces: `&amp; &lt; &gt;
/// &quot; &#039;`.
///
/// It is a single left-to-right pass, so the output of one replacement is
/// never decoded again: `&amp;lt;` becomes `&lt;` (not `<`), which is what
/// the user originally typed. Any other `&...;` sequence is left untouched
/// (PHP would have encoded its `&` as `&amp;`, so a bare one was never
/// produced by the app).
pub fn decode_html_entities(s: &str) -> String {
    const TABLE: [(&str, char); 5] = [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&#039;", '\''),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        match TABLE.iter().find(|(ent, _)| rest.starts_with(ent)) {
            Some((ent, ch)) => {
                out.push(*ch);
                rest = &rest[ent.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// PHP `rawurlencode`: everything except `A-Za-z0-9-_.~` is `%XX`
/// (uppercase hex, byte-wise on the UTF-8 encoding).
pub fn rawurlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Plain-text rendering of the small HTML fragments the PHP app stored for
/// static codes (`<strong>`, `<br>`, `<div>` and a literal `&nbsp;`).
/// `<br>` and `</div>` become newlines, other tags vanish, blank lines are
/// dropped. Used only for the "degraded" fallback.
pub fn html_to_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let after = &rest[lt..];
        match after.find('>') {
            Some(gt) => {
                let tag = after[1..gt].trim().to_ascii_lowercase();
                if tag == "br" || tag == "br/" || tag == "br /" || tag == "/div" {
                    out.push('\n');
                }
                rest = &after[gt + 1..];
            }
            None => {
                out.push_str(after);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.replace("&nbsp;", " ")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_five_php_entities() {
        assert_eq!(
            decode_html_entities("a &amp; b &lt;i&gt; &quot;q&quot; it&#039;s"),
            "a & b <i> \"q\" it's"
        );
    }

    #[test]
    fn never_double_decodes() {
        assert_eq!(decode_html_entities("&amp;lt;"), "&lt;");
        assert_eq!(decode_html_entities("&amp;amp;"), "&amp;");
        assert_eq!(decode_html_entities("&amp;#039;"), "&#039;");
        assert_eq!(decode_html_entities("&amp;amp;amp;"), "&amp;amp;");
    }

    #[test]
    fn leaves_everything_else_alone() {
        assert_eq!(decode_html_entities("a & b"), "a & b");
        assert_eq!(
            decode_html_entities("&nbsp; &copy; &#39; &apos;"),
            "&nbsp; &copy; &#39; &apos;"
        );
        assert_eq!(decode_html_entities("trailing &"), "trailing &");
        assert_eq!(decode_html_entities("&&amp;&"), "&&&");
        assert_eq!(decode_html_entities(""), "");
    }

    #[test]
    fn unicode_passes_through() {
        assert_eq!(
            decode_html_entities("Caf\u{e9} &amp; \u{2603} \u{1F600} &lt;\u{65e5}\u{672c}&gt;"),
            "Caf\u{e9} & \u{2603} \u{1F600} <\u{65e5}\u{672c}>"
        );
        assert_eq!(decode_html_entities("\u{e9}&"), "\u{e9}&");
    }

    #[test]
    fn query_string_link() {
        assert_eq!(
            decode_html_entities("https://x.test/?a=1&amp;b=2&amp;c=%26"),
            "https://x.test/?a=1&b=2&c=%26"
        );
    }

    #[test]
    fn rawurlencode_matches_php() {
        assert_eq!(
            rawurlencode("Example:alice@google.com"),
            "Example%3Aalice%40google.com"
        );
        assert_eq!(rawurlencode("a b+c~d_e-f.g"), "a%20b%2Bc~d_e-f.g");
        assert_eq!(rawurlencode("\u{e9}"), "%C3%A9");
        assert_eq!(rawurlencode(""), "");
    }

    #[test]
    fn html_to_text_basic() {
        assert_eq!(
            html_to_text("<div class=\"row\"><strong>A:</strong> 1<br><strong>B:</strong> x&nbsp;y</div><div><strong>C:</strong> 3</div>"),
            "A: 1\nB: x y\nC: 3"
        );
        assert_eq!(html_to_text("no tags"), "no tags");
        assert_eq!(html_to_text("a < b"), "a < b");
    }
}
