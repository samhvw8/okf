//! PyYAML-compatible safe_load on top of saphyr-parser's event stream.
//!
//! The parser is YAML 1.2; the scalar typing is PyYAML's (YAML 1.1): unquoted
//! `yes`/`on` are booleans, unquoted dates and datetimes are dates, `0755` is octal,
//! `1:30` is sexagesimal, and `<<` merges mappings. Only plain scalars are typed;
//! quoted and block scalars are strings, as in PyYAML. Duplicate keys: last wins.
//! Syntax error wording is saphyr's, not PyYAML's (see the judge's residual list).

use crate::pyc;
use regex::Regex;
use saphyr_parser::{Event, Parser, ScalarStyle, Tag};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub enum Yv {
    Null,
    Bool(bool),
    Int(i128),
    BigInt(String),
    Float(f64),
    Str(String),
    Date { y: i64, m: u32, d: u32 },
    DateTime { y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32, us: u32, tz: Option<i64> },
    Seq(Vec<Yv>),
    Map(Vec<(Yv, Yv)>),
}

#[derive(Debug)]
pub enum LoadError {
    /// A yaml.YAMLError in PyYAML: the validator catches it.
    Yaml(String),
    /// Any other exception from a constructor (ValueError): uncaught, so the run crashes.
    Fatal(String),
}

static BOOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)$").unwrap());
static FLOAT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?|\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$").unwrap());
static INT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$").unwrap());
static NULL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:~|null|Null|NULL|)$").unwrap());
static TS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}(?:[Tt]|[ \t]+)[0-9]{1,2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9]{1,2}(?::[0-9]{2})?))?)$").unwrap());
static TS_PARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:(?:[Tt]|[ \t]+)([0-9]{1,2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]*))?(?:[ \t]*(Z|([-+])([0-9]{1,2})(?::([0-9]{2}))?))?)?$").unwrap());

fn fatal(msg: impl Into<String>) -> LoadError {
    LoadError::Fatal(msg.into())
}

fn yaml_err(msg: impl Into<String>) -> LoadError {
    LoadError::Yaml(msg.into())
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 => if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 },
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn split_sign(value: &str) -> (i128, &str) {
    if let Some(r) = value.strip_prefix('-') {
        (-1, r)
    } else if let Some(r) = value.strip_prefix('+') {
        (1, r)
    } else {
        (1, value)
    }
}

fn big_mul_add(digits: &mut Vec<u8>, base: u32, add: u32) {
    let mut carry = add as u64;
    for d in digits.iter_mut() {
        let v = (*d as u64) * (base as u64) + carry;
        *d = (v % 10) as u8;
        carry = v / 10;
    }
    while carry > 0 {
        digits.push((carry % 10) as u8);
        carry /= 10;
    }
}

fn big_digits_to_string(digits: &[u8], neg: bool) -> String {
    let mut end = digits.len();
    while end > 1 && digits[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 || (end == 1 && digits[0] == 0) {
        return "0".to_string();
    }
    let mut s = String::with_capacity(end + usize::from(neg));
    if neg {
        s.push('-');
    }
    for &d in digits[..end].iter().rev() {
        s.push((b'0' + d) as char);
    }
    s
}

fn construct_bigint(sign: i128, body: &str) -> Option<Yv> {
    let neg = sign < 0;
    let mut digits = vec![0u8];
    if let Some(b) = body.strip_prefix("0b") {
        if b.is_empty() {
            return None;
        }
        for c in b.chars() {
            let d = c.to_digit(2)?;
            big_mul_add(&mut digits, 2, d);
        }
    } else if let Some(h) = body.strip_prefix("0x") {
        if h.is_empty() {
            return None;
        }
        for c in h.chars() {
            let d = c.to_digit(16)?;
            big_mul_add(&mut digits, 16, d);
        }
    } else if body.starts_with('0') && body.len() > 1 {
        for c in body.chars() {
            let d = c.to_digit(8)?;
            big_mul_add(&mut digits, 8, d);
        }
    } else if body.contains(':') {
        for p in body.split(':') {
            let d: u32 = p.parse().ok()?;
            big_mul_add(&mut digits, 60, d);
        }
    } else {
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let trimmed = body.trim_start_matches('0');
        let s = if trimmed.is_empty() {
            "0".to_string()
        } else if neg {
            format!("-{trimmed}")
        } else {
            trimmed.to_string()
        };
        return Some(Yv::BigInt(s));
    }
    Some(Yv::BigInt(big_digits_to_string(&digits, neg)))
}

fn construct_bool(value: &str) -> Result<Yv, LoadError> {
    match value.to_lowercase().as_str() {
        "yes" | "true" | "on" => Ok(Yv::Bool(true)),
        "no" | "false" | "off" => Ok(Yv::Bool(false)),
        other => Err(fatal(format!("KeyError: {:?}", other))),
    }
}

fn construct_int(value: &str) -> Result<Yv, LoadError> {
    let value = value.replace('_', "");
    let (sign, body) = split_sign(&value);
    let bad = || fatal(format!("invalid literal for int(): {:?}", value));
    let parsed: Option<i128> = if body == "0" {
        Some(0)
    } else if let Some(b) = body.strip_prefix("0b") {
        i128::from_str_radix(b, 2).ok()
    } else if let Some(h) = body.strip_prefix("0x") {
        i128::from_str_radix(h, 16).ok()
    } else if body.starts_with('0') {
        i128::from_str_radix(body, 8).ok()
    } else if body.contains(':') {
        let mut total: i128 = 0;
        let mut ok = true;
        for p in body.split(':') {
            match p.parse::<i128>().ok().and_then(|d| total.checked_mul(60)?.checked_add(d)) {
                Some(next) => total = next,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        ok.then_some(total)
    } else {
        body.parse::<i128>().ok()
    };
    if let Some(n) = parsed.and_then(|n| n.checked_mul(sign)) {
        return Ok(Yv::Int(n));
    }
    construct_bigint(sign, body).ok_or_else(bad)
}

fn construct_float(value: &str) -> Result<Yv, LoadError> {
    let value = value.replace('_', "").to_lowercase();
    let (sign, body) = split_sign(&value);
    let sign = sign as f64;
    if body == ".inf" {
        return Ok(Yv::Float(sign * f64::INFINITY));
    }
    if body == ".nan" {
        return Ok(Yv::Float(f64::NAN));
    }
    if body.contains(':') {
        let mut parts: Vec<f64> = Vec::new();
        for p in body.split(':') {
            parts.push(p.parse::<f64>().map_err(|_| fatal("could not convert string to float"))?);
        }
        let mut total = 0.0;
        let mut base = 1.0;
        for d in parts.iter().rev() {
            total += d * base;
            base *= 60.0;
        }
        return Ok(Yv::Float(sign * total));
    }
    let f: f64 = body.parse().map_err(|_| fatal("could not convert string to float"))?;
    Ok(Yv::Float(sign * f))
}

fn construct_timestamp(value: &str) -> Result<Yv, LoadError> {
    let c = TS_PARTS.captures(value).ok_or_else(|| fatal("invalid timestamp"))?;
    let num = |i: usize| -> i64 { c.get(i).map(|m| m.as_str().parse::<i64>().unwrap_or(0)).unwrap_or(0) };
    let y = num(1);
    let mo = num(2) as u32;
    let d = num(3) as u32;
    if y < 1 || !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
        return Err(fatal(format!("ValueError: day is out of range for month ({y:04}-{mo:02}-{d:02})")));
    }
    if c.get(4).is_none() {
        return Ok(Yv::Date { y, m: mo, d });
    }
    let h = num(4) as u32;
    let mi = num(5) as u32;
    let s = num(6) as u32;
    if h > 23 || mi > 59 || s > 59 {
        return Err(fatal("ValueError: time out of range"));
    }
    let us = match c.get(7) {
        Some(m) if !m.as_str().is_empty() => {
            let mut f: String = m.as_str().chars().take(6).collect();
            while f.len() < 6 {
                f.push('0');
            }
            f.parse::<u32>().unwrap_or(0)
        }
        _ => 0,
    };
    let tz = if let Some(sign) = c.get(9) {
        let hh = num(10);
        let mm = if c.get(11).is_some() { num(11) } else { 0 };
        let total = hh * 60 + mm;
        let total = if sign.as_str() == "-" { -total } else { total };
        if total.abs() >= 24 * 60 {
            return Err(fatal("ValueError: offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24)"));
        }
        Some(total)
    } else if c.get(8).is_some() {
        Some(0)
    } else {
        None
    };
    Ok(Yv::DateTime { y, mo, d, h, mi, s, us, tz })
}

/// PyYAML's implicit resolver for a plain scalar.
pub fn resolve_plain(v: &str) -> Result<Yv, LoadError> {
    if v.is_empty() {
        return Ok(Yv::Null);
    }
    if BOOL.is_match(v) {
        let t = matches!(v, "yes" | "Yes" | "YES" | "true" | "True" | "TRUE" | "on" | "On" | "ON");
        return Ok(Yv::Bool(t));
    }
    if FLOAT.is_match(v) {
        return construct_float(v);
    }
    if INT.is_match(v) {
        return construct_int(v);
    }
    if NULL.is_match(v) {
        return Ok(Yv::Null);
    }
    if TS.is_match(v) {
        return construct_timestamp(v);
    }
    if v == "=" {
        return Err(yaml_err("could not determine a constructor for the tag 'tag:yaml.org,2002:value'"));
    }
    Ok(Yv::Str(v.to_string()))
}

/// True when PyYAML would not read this plain text back as a string.
pub fn needs_quotes(v: &str) -> bool {
    !matches!(resolve_plain(v), Ok(Yv::Str(_)))
}

fn scalar(value: &str, style: ScalarStyle, tag: Option<&Tag>) -> Result<Yv, LoadError> {
    if let Some(t) = tag {
        let name = if t.handle == "!!" {
            format!("tag:yaml.org,2002:{}", t.suffix)
        } else {
            format!("{}{}", t.handle, t.suffix)
        };
        return match name.strip_prefix("tag:yaml.org,2002:") {
            Some("str") => Ok(Yv::Str(value.to_string())),
            Some("bool") => construct_bool(value),
            Some("int") => construct_int(value),
            Some("float") => construct_float(value),
            Some("null") => Ok(Yv::Null),
            Some("timestamp") => construct_timestamp(value),
            _ => Err(yaml_err(format!("could not determine a constructor for the tag '{}'", name))),
        };
    }
    if style == ScalarStyle::Plain {
        resolve_plain(value)
    } else {
        Ok(Yv::Str(value.to_string()))
    }
}

fn py_key_eq(a: &Yv, b: &Yv) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (Yv::Bool(x), Yv::Int(n)) | (Yv::Int(n), Yv::Bool(x)) => *n == i128::from(*x),
        (Yv::Bool(x), Yv::Float(f)) | (Yv::Float(f), Yv::Bool(x)) => *f == if *x { 1.0 } else { 0.0 },
        (Yv::Int(n), Yv::Float(f)) | (Yv::Float(f), Yv::Int(n)) => (*n as f64) == *f,
        _ => false,
    }
}

fn upsert(out: &mut Vec<(Yv, Yv)>, k: Yv, v: Yv) {
    if let Some(slot) = out.iter_mut().find(|(kk, _)| py_key_eq(kk, &k)) {
        slot.1 = v;
    } else {
        out.push((k, v));
    }
}

/// The most nodes one document may build, aliases expanded. This loader copies an
/// anchored value at each alias, so nested aliases ("billion laughs") multiply: 40 short
/// lines ask for 9^40 nodes. Real frontmatter has tens of nodes, a large one a few
/// thousand. At this limit the load fails after copying at most about a megabyte or two.
const MAX_NODES: usize = 100_000;

/// An anchored value and the number of nodes it holds.
type Anchors = HashMap<usize, (Yv, usize)>;

/// Count `n` more nodes; fail once the document passes MAX_NODES.
fn spend(used: &mut usize, n: usize) -> Result<(), LoadError> {
    *used = used.saturating_add(n);
    if *used > MAX_NODES {
        return Err(yaml_err(format!("aliases expand to more than {MAX_NODES} nodes")));
    }
    Ok(())
}

fn node(
    evs: &[Event],
    i: &mut usize,
    anchors: &mut Anchors,
    used: &mut usize,
    reject_duplicates: bool,
) -> Result<Yv, LoadError> {
    let ev = evs.get(*i).ok_or_else(|| yaml_err("unexpected end of event stream"))?.clone();
    *i += 1;
    let start = *used;
    spend(used, 1)?;
    match ev {
        Event::Scalar(value, style, anchor, tag) => {
            let tag_ref: Option<&Tag> = tag.as_deref();
            let v = scalar(&value, style, tag_ref)?;
            if anchor != 0 {
                anchors.insert(anchor, (v.clone(), *used - start));
            }
            Ok(v)
        }
        Event::Alias(id) => {
            // Charge the copy before making it.
            let (v, size) = anchors.get(&id).ok_or_else(|| yaml_err("found undefined alias"))?;
            spend(used, *size)?;
            Ok(v.clone())
        }
        Event::SequenceStart(anchor, _) => {
            let mut items = Vec::new();
            while !matches!(evs.get(*i), Some(Event::SequenceEnd) | None) {
                items.push(node(evs, i, anchors, used, reject_duplicates)?);
            }
            *i += 1;
            let v = Yv::Seq(items);
            if anchor != 0 {
                anchors.insert(anchor, (v.clone(), *used - start));
            }
            Ok(v)
        }
        Event::MappingStart(anchor, _) => {
            let mut merges: Vec<Vec<(Yv, Yv)>> = Vec::new();
            let mut explicit: Vec<(Yv, Yv)> = Vec::new();
            while !matches!(evs.get(*i), Some(Event::MappingEnd) | None) {
                let is_merge = matches!(&evs[*i], Event::Scalar(v, ScalarStyle::Plain, _, None) if v.as_ref() == "<<");
                if is_merge {
                    *i += 1;
                    match node(evs, i, anchors, used, reject_duplicates)? {
                        Yv::Map(m) => merges.push(m),
                        Yv::Seq(items) => {
                            for it in items {
                                match it {
                                    Yv::Map(m) => merges.push(m),
                                    _ => return Err(yaml_err("expected a mapping for merging")),
                                }
                            }
                        }
                        _ => return Err(yaml_err("expected a mapping or list of mappings for merging")),
                    }
                } else {
                    let k = node(evs, i, anchors, used, reject_duplicates)?;
                    if matches!(k, Yv::Seq(_) | Yv::Map(_)) {
                        return Err(yaml_err("found unhashable key"));
                    }
                    let v = node(evs, i, anchors, used, reject_duplicates)?;
                    if reject_duplicates && explicit.iter().any(|(ek, _)| py_key_eq(ek, &k)) {
                        return Err(yaml_err(format!("duplicate key {:?}", k.py_str())));
                    }
                    explicit.push((k, v));
                }
            }
            *i += 1;
            let mut out: Vec<(Yv, Yv)> = Vec::new();
            for m in merges.iter().rev() {
                for (k, v) in m {
                    upsert(&mut out, k.clone(), v.clone());
                }
            }
            for (k, v) in explicit {
                upsert(&mut out, k, v);
            }
            let v = Yv::Map(out);
            if anchor != 0 {
                anchors.insert(anchor, (v.clone(), *used - start));
            }
            Ok(v)
        }
        _ => Err(yaml_err("unexpected event")),
    }
}

/// PyYAML reads NEL (U+0085), LS (U+2028) and PS (U+2029) as line breaks; YAML 1.2 does not.
/// Fold them to LF outside quoted scalars so single-line quoted strings containing them remain valid.
fn fold_yaml11_linebreaks(text: &str) -> String {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quote = Quote::None;
    let mut escaped = false;
    let mut in_comment = false;
    let mut prev_delim = true;
    while let Some(c) = chars.next() {
        match quote {
            Quote::None => {
                if in_comment {
                    if matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}') {
                        in_comment = false;
                        out.push(if c == '\r' { '\r' } else { '\n' });
                        prev_delim = true;
                    } else {
                        out.push(c);
                    }
                    continue;
                }
                match c {
                    '#' if prev_delim => {
                        in_comment = true;
                        out.push(c);
                        prev_delim = false;
                    }
                    '\'' if prev_delim => {
                        quote = Quote::Single;
                        out.push(c);
                        prev_delim = false;
                    }
                    '"' if prev_delim => {
                        quote = Quote::Double;
                        out.push(c);
                        prev_delim = false;
                    }
                    '\u{85}' | '\u{2028}' | '\u{2029}' => {
                        out.push('\n');
                        prev_delim = true;
                    }
                    _ => {
                        out.push(c);
                        prev_delim = c.is_whitespace() || matches!(c, ':' | ',' | '[' | '{');
                    }
                }
            }
            Quote::Single => {
                out.push(c);
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        out.push(chars.next().unwrap());
                    } else {
                        quote = Quote::None;
                        prev_delim = false;
                    }
                }
            }
            Quote::Double => {
                out.push(c);
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    quote = Quote::None;
                    prev_delim = false;
                }
            }
        }
    }
    out
}

/// yaml.safe_load(text): one document, or None (Null) for an empty stream.
pub fn safe_load(text: &str) -> Result<Yv, LoadError> {
    safe_load_inner(text, false)
}

/// Like `safe_load`, but rejects duplicate mapping keys (OKF v0.3 §4 / YAML 1.2).
pub fn safe_load_strict(text: &str) -> Result<Yv, LoadError> {
    safe_load_inner(text, true)
}

fn safe_load_inner(text: &str, reject_duplicates: bool) -> Result<Yv, LoadError> {
    let text = fold_yaml11_linebreaks(text);
    let mut events: Vec<Event> = Vec::new();
    for item in Parser::new_from_str(&text) {
        match item {
            Ok((ev, _span)) => events.push(ev),
            Err(e) => return Err(yaml_err(e.to_string())),
        }
    }
    let mut i = 0;
    let mut anchors: Anchors = HashMap::new();
    let mut used = 0usize;
    let mut docs = 0;
    let mut root = Yv::Null;
    while i < events.len() {
        match &events[i] {
            Event::StreamStart | Event::DocumentEnd => i += 1,
            Event::StreamEnd => break,
            Event::DocumentStart(_) => {
                docs += 1;
                if docs > 1 {
                    return Err(yaml_err("expected a single document in the stream"));
                }
                i += 1;
                if !matches!(events.get(i), Some(Event::DocumentEnd) | Some(Event::DocumentStart(_)) | Some(Event::StreamEnd) | None) {
                    root = node(&events, &mut i, &mut anchors, &mut used, reject_duplicates)?;
                }
            }
            _ => return Err(yaml_err("unexpected event at document level")),
        }
    }
    Ok(root)
}

impl Yv {
    /// Python's bool(value).
    pub fn truthy(&self) -> bool {
        match self {
            Yv::Null => false,
            Yv::Bool(b) => *b,
            Yv::Int(n) => *n != 0,
            Yv::BigInt(s) => s != "0",
            Yv::Float(f) => *f != 0.0,
            Yv::Str(s) => !s.is_empty(),
            Yv::Seq(v) => !v.is_empty(),
            Yv::Map(m) => !m.is_empty(),
            _ => true,
        }
    }

    /// dict.get(key) for a mapping; None when the value is not a mapping or the key is absent.
    pub fn get(&self, key: &str) -> Option<&Yv> {
        match self {
            Yv::Map(m) => m.iter().find(|(k, _)| matches!(k, Yv::Str(s) if s == key)).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn is_map(&self) -> bool {
        matches!(self, Yv::Map(_))
    }

    /// Python's str(value).
    pub fn py_str(&self) -> String {
        match self {
            Yv::Str(s) => s.clone(),
            Yv::Date { y, m, d } => format!("{:04}-{:02}-{:02}", y, m, d),
            Yv::DateTime { y, mo, d, h, mi, s, us, tz } => {
                let mut out = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, h, mi, s);
                if *us != 0 {
                    out.push_str(&format!(".{:06}", us));
                }
                if let Some(t) = tz {
                    let sign = if *t < 0 { '-' } else { '+' };
                    let a = t.abs();
                    out.push_str(&format!("{}{:02}:{:02}", sign, a / 60, a % 60));
                }
                out
            }
            _ => self.py_repr(),
        }
    }

    /// Python's repr(value), as str() shows it for lists and mappings.
    pub fn py_repr(&self) -> String {
        match self {
            Yv::Null => "None".into(),
            Yv::Bool(true) => "True".into(),
            Yv::Bool(false) => "False".into(),
            Yv::Int(n) => n.to_string(),
            Yv::BigInt(s) => s.clone(),
            Yv::Float(f) => pyc::float_repr(*f),
            Yv::Str(s) => pyc::repr_str(s),
            Yv::Date { y, m, d } => format!("datetime.date({}, {}, {})", y, m, d),
            Yv::DateTime { y, mo, d, h, mi, s, us, tz } => {
                let mut parts = format!("datetime.datetime({}, {}, {}, {}, {}, {}", y, mo, d, h, mi, s);
                if *us != 0 {
                    parts.push_str(&format!(", {}", us));
                }
                match tz {
                    None => {}
                    Some(0) => parts.push_str(", tzinfo=datetime.timezone.utc"),
                    Some(t) => parts.push_str(&format!(", tzinfo=datetime.timezone(datetime.timedelta(seconds={}))", t * 60)),
                }
                parts.push(')');
                parts
            }
            Yv::Seq(items) => format!("[{}]", items.iter().map(|v| v.py_repr()).collect::<Vec<_>>().join(", ")),
            Yv::Map(pairs) => format!(
                "{{{}}}",
                pairs.iter().map(|(k, v)| format!("{}: {}", k.py_repr(), v.py_repr())).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}
