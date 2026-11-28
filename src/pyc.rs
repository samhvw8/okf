//! Python-compatible helpers for the validator port. The reference is
//! okf_validate.py (CPython str, re and json semantics); these functions copy
//! exactly the parts of those semantics the port depends on.

/// Python's str.isspace() for one character.
pub fn is_py_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Python's str.strip() with no arguments.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_py_space)
}

/// Python's s.lstrip(BOM).
pub fn lstrip_bom(s: &str) -> &str {
    s.trim_start_matches('\u{feff}')
}

/// Python's str.splitlines(keepends). Breaks on \n, \r, \r\n, \v, \f, \x1c,
/// \x1d, \x1e, \x85, \u{2028} and \u{2029}, which Rust's str::lines does not.
pub fn splitlines(s: &str, keepends: bool) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let is_break = matches!(
            c,
            '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if !is_break {
            continue;
        }
        let mut end = i + c.len_utf8();
        if c == '\r' {
            if let Some(&(_, '\n')) = it.peek() {
                it.next();
                end += 1;
            }
        }
        out.push(if keepends { &s[start..end] } else { &s[start..i] });
        start = end;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// What open(..., newline=None) does on read: CRLF and lone CR become LF.
pub fn universal_newlines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// Python's UnicodeDecodeError text for bytes that are not UTF-8.
pub fn decode_utf8_py(bytes: &[u8]) -> Result<&str, String> {
    match std::str::from_utf8(bytes) {
        Ok(s) => Ok(s),
        Err(e) => {
            let pos = e.valid_up_to();
            let (reason, start, end) = match e.error_len() {
                None => ("unexpected end of data", pos, bytes.len()),
                Some(n) => {
                    let b = bytes[pos];
                    if (0x80..=0xc1).contains(&b) || b >= 0xf5 {
                        ("invalid start byte", pos, pos + 1)
                    } else {
                        ("invalid continuation byte", pos, pos + n)
                    }
                }
            };
            let msg = if end == start + 1 {
                format!("'utf-8' codec can't decode byte 0x{:02x} in position {}: {}", bytes[start], start, reason)
            } else {
                format!("'utf-8' codec can't decode bytes in position {}-{}: {}", start, end - 1, reason)
            };
            Err(msg)
        }
    }
}

/// Python's repr() of a str.
pub fn repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        let cp = c as u32;
        if c == '\\' {
            out.push_str("\\\\");
        } else if c == quote {
            out.push('\\');
            out.push(c);
        } else if c == '\n' {
            out.push_str("\\n");
        } else if c == '\r' {
            out.push_str("\\r");
        } else if c == '\t' {
            out.push_str("\\t");
        } else if cp < 0x20 || cp == 0x7f {
            out.push_str(&format!("\\x{:02x}", cp));
        } else if cp < 0x7f || c == ' ' || (!c.is_control() && !c.is_whitespace()) {
            out.push(c);
        } else if cp <= 0xff {
            out.push_str(&format!("\\x{:02x}", cp));
        } else if cp <= 0xffff {
            out.push_str(&format!("\\u{:04x}", cp));
        } else {
            out.push_str(&format!("\\U{:08x}", cp));
        }
    }
    out.push(quote);
    out
}

/// Python's json.dumps() of a str with the default ensure_ascii=True.
pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf).iter() {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
        }
    }
    out.push('"');
    out
}

/// Python's repr() of a float.
pub fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // Shortest round-trip digits, as Rust's {:e} gives them.
    let sci = format!("{:e}", f);
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let neg = mant.starts_with('-');
    let digits: String = mant.trim_start_matches('-').chars().filter(|c| *c != '.').collect();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if (-4..16).contains(&exp) {
        if exp >= 0 {
            let int_len = (exp + 1) as usize;
            if digits.len() <= int_len {
                out.push_str(&digits);
                out.push_str(&"0".repeat(int_len - digits.len()));
                out.push_str(".0");
            } else {
                out.push_str(&digits[..int_len]);
                out.push('.');
                out.push_str(&digits[int_len..]);
            }
        } else {
            out.push_str("0.");
            out.push_str(&"0".repeat((-exp - 1) as usize));
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
    }
    out
}

/// Python's str.title().
pub fn py_title(s: &str) -> String {
    let mut out = String::new();
    let mut prev_cased = false;
    for c in s.chars() {
        if prev_cased {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        prev_cased = c.is_uppercase() || c.is_lowercase();
    }
    out
}

/// Python's str(Path) for a path string: drops empty and "." parts.
pub fn path_str(p: &str) -> String {
    let abs = p.starts_with('/');
    let parts: Vec<&str> = p.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
    let joined = parts.join("/");
    if abs {
        format!("/{}", joined)
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_breaks_like_python() {
        assert_eq!(splitlines("a\u{0c}b\r\nc\rd", false), vec!["a", "b", "c", "d"]);
        assert_eq!(splitlines("a\nb\n", true), vec!["a\n", "b\n"]);
        assert!(splitlines("", true).is_empty());
    }

    #[test]
    fn float_repr_matches_python() {
        assert_eq!(float_repr(0.2), "0.2");
        assert_eq!(float_repr(1.0), "1.0");
        assert_eq!(float_repr(1e16), "1e+16");
        assert_eq!(float_repr(0.0001), "0.0001");
        assert_eq!(float_repr(0.00001), "1e-05");
        assert_eq!(float_repr(-2.5), "-2.5");
    }

    #[test]
    fn json_escapes_non_ascii() {
        let bs = "\\";
        let u = format!("{}u", bs);
        assert_eq!(json_str("\u{e9}\"\n"), format!("\"{}00e9\\\"\\n\"", u));
        assert_eq!(json_str("\u{1f600}"), format!("\"{}d83d{}de00\"", u, u));
    }

    #[test]
    fn decode_errors_match_cpython_wording() {
        assert_eq!(
            decode_utf8_py(b"\xff\xfe").unwrap_err(),
            "'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"
        );
        assert_eq!(
            decode_utf8_py(b"a\xe2\x82").unwrap_err(),
            "'utf-8' codec can't decode bytes in position 1-2: unexpected end of data"
        );
    }

    #[test]
    fn repr_and_title() {
        assert_eq!(repr_str("a'b"), "\"a'b\"");
        assert_eq!(repr_str("x"), "'x'");
        assert_eq!(py_title("my bundle 2nd"), "My Bundle 2Nd");
    }
}
