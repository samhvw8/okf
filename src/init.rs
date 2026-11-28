//! `okf init` and `okf template`. The starter files and the templates are read
//! from a templates folder at run time (--templates DIR, else $OKF_TEMPLATES).
//! The init templates reproduce okf_init.py byte for byte once rendered.

use crate::pyc::{path_str, py_title, strip};
use crate::yaml11::needs_quotes;
use anyhow::Result;
use std::fs;
use std::path::{Component, Path, PathBuf};

const STARTER_CONCEPT: &str = "getting-started.md";

fn resolve_templates(flag: Option<&Path>) -> Result<PathBuf, String> {
    let dir = match flag {
        Some(p) => p.to_path_buf(),
        None => match std::env::var("OKF_TEMPLATES") {
            Ok(v) if !v.is_empty() => PathBuf::from(v),
            _ => return Err("error: no templates folder: pass --templates DIR or set OKF_TEMPLATES".to_string()),
        },
    };
    if !dir.is_dir() {
        return Err(format!("error: templates folder not found: {}", path_str(&dir.to_string_lossy())));
    }
    Ok(dir)
}

fn read_template(dir: &Path, name: &str) -> Result<String, String> {
    let path = dir.join(format!("{}.md", name));
    fs::read_to_string(&path).map_err(|_| format!("error: template file not found: {}", path_str(&path.to_string_lossy())))
}

/// Single-pass {{name}} substitution: values are never rescanned, unknown names stay.
fn render(tpl: &str, vars: &[(&str, String)]) -> String {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let key = &after[..end];
                match vars.iter().find(|(k, _)| *k == key) {
                    Some((_, v)) => out.push_str(v),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Wrap a plain YAML scalar at column 80 like PyYAML's Emitter.write_plain (2-space indent).
fn wrap_plain(prefix_len: usize, s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut col = prefix_len;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' ' && col > 80 && chars.peek().is_some_and(|&n| n != ' ') {
            out.push_str("\n  ");
            col = 2;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

/// A plain YAML scalar when PyYAML would write one, single-quoted (with `\n\n  ` for
/// newlines-only) when PyYAML single-quotes, else double-quoted with YAML escapes.
fn yaml_scalar(s: &str, prefix_len: usize) -> String {
    let has_non_lf_ctrl = s
        .chars()
        .any(|c| (c.is_control() && c != '\n') || matches!(c, '\u{2028}' | '\u{2029}'));
    if has_non_lf_ctrl {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for c in s.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\0' => out.push_str("\\0"),
                '\x07' => out.push_str("\\a"),
                '\x08' => out.push_str("\\b"),
                '\t' => out.push_str("\\t"),
                '\n' => out.push_str("\\n"),
                '\x0b' => out.push_str("\\v"),
                '\x0c' => out.push_str("\\f"),
                '\r' => out.push_str("\\r"),
                '\x1b' => out.push_str("\\e"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                c if c.is_control() => {
                    let cp = c as u32;
                    if cp <= 0xff {
                        out.push_str(&format!("\\x{:02x}", cp));
                    } else {
                        out.push_str(&format!("\\u{:04x}", cp));
                    }
                }
                c => out.push(c),
            }
        }
        out.push('"');
        return out;
    }
    if s.contains('\n') {
        let escaped = s.replace('\'', "''");
        let mut out = String::with_capacity(escaped.len() + 8);
        out.push('\'');
        let mut first = true;
        for part in escaped.split('\n') {
            if !first {
                out.push_str("\n\n  ");
            }
            first = false;
            out.push_str(part);
        }
        out.push('\'');
        return out;
    }
    let first = s.chars().next();
    let second = s.chars().nth(1);
    let indicator = matches!(first, Some('[' | ']' | '{' | '}' | ',' | '#' | '&' | '*' | '!' | '|' | '>' | '\'' | '"' | '%' | '@' | '`'));
    let dash_like = matches!(first, Some('-' | '?' | ':')) && (second.is_none() || second == Some(' '));
    let plain = !s.is_empty()
        && !s.starts_with(' ')
        && !s.ends_with(' ')
        && !s.contains(": ")
        && !s.ends_with(':')
        && !s.contains(" #")
        && !indicator
        && !dash_like
        && !needs_quotes(s);
    if plain {
        wrap_plain(prefix_len, s)
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

/// Lexical absolute path: `.` dropped, `..` popped.
fn absolute(p: &Path) -> PathBuf {
    let base = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    let mut out = PathBuf::new();
    for c in base.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// humanize(target.resolve().name)
fn humanize(target: &Path) -> String {
    let resolved = fs::canonicalize(target).unwrap_or_else(|_| absolute(target));
    let name = resolved.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let words = name.replace('-', " ").replace('_', " ");
    let words = strip(&words);
    if words.is_empty() {
        "Untitled".to_string()
    } else {
        py_title(words)
    }
}

/// Every entry named *.md under target, directories included (Path.rglob).
fn existing_md(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => continue,
            Err(e) => return Err(e.into()),
        };
        let p = entry.path();
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            existing_md(&p, out)?;
        }
        if entry.file_name().to_string_lossy().ends_with(".md") {
            out.push(p);
        }
    }
    Ok(())
}

pub fn init(target: &Path, title: Option<&str>, force: bool, templates: Option<&Path>) -> Result<i32> {
    let dir = match resolve_templates(templates) {
        Ok(d) => d,
        Err(msg) => {
            eprintln!("{}", msg);
            return Ok(2);
        }
    };
    let target_str = path_str(&target.to_string_lossy());
    if target.exists() && !target.is_dir() {
        eprintln!("error: {} exists and is not a directory", target_str);
        return Ok(2);
    }
    let mut found = Vec::new();
    if target.is_dir() {
        existing_md(target, &mut found)?;
    }
    if !found.is_empty() && !force {
        eprintln!("refusing: {} already contains .md files (pass --force to scaffold anyway)", target_str);
        found.sort_by(|a, b| a.strip_prefix(target).unwrap_or(a).cmp(b.strip_prefix(target).unwrap_or(b)));
        for p in found.iter().take(5) {
            eprintln!("  {}", p.strip_prefix(target).unwrap_or(p).to_string_lossy());
        }
        return Ok(1);
    }
    let title = match title {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => humanize(target),
    };
    let now = chrono::Utc::now();
    let today = now.format("%Y-%m-%d").to_string();
    let now_iso = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let vars: Vec<(&str, String)> = vec![
        ("title", title.clone()),
        ("today", today),
        ("generated_at", format!("'{}'", now_iso)),
        ("concept_title", yaml_scalar(&format!("Getting started — {}", title), "title: ".len())),
        ("concept_description", yaml_scalar(&format!("Starting point for the {} OKF bundle.", title), "description: ".len())),
    ];
    let files = [
        ("index.md", "init/index"),
        ("log.md", "init/log"),
        (STARTER_CONCEPT, "init/getting-started"),
    ];
    let mut rendered = Vec::new();
    for (file, tpl) in files {
        match read_template(&dir, tpl) {
            Ok(text) => rendered.push((file, render(&text, &vars))),
            Err(msg) => {
                eprintln!("{}", msg);
                return Ok(2);
            }
        }
    }
    fs::create_dir_all(target)?;
    let target_abs = fs::canonicalize(target)?;
    for (file, _) in &rendered {
        let dest = target.join(file);
        let is_sym = fs::symlink_metadata(&dest).map(|m| m.file_type().is_symlink()).unwrap_or(false);
        if is_sym {
            let outside = match fs::canonicalize(&dest) {
                Ok(canon) => !canon.starts_with(&target_abs),
                Err(_) => true,
            };
            if outside {
                eprintln!("error: refusing to write {}: symlink points outside target", file);
                return Ok(1);
            }
        }
    }
    for (file, text) in rendered {
        fs::write(target.join(file), text)?;
    }
    println!("created OKF bundle scaffold at {}", target_str);
    println!("hint: validate it — okf validate {} --strict (or the validate skill)", target_str);
    Ok(0)
}

/// `okf template <name>`: print one template file, byte for byte.
pub fn template(name: &str, templates: Option<&Path>) -> Result<i32> {
    let dir = match resolve_templates(templates) {
        Ok(d) => d,
        Err(msg) => {
            eprintln!("{}", msg);
            return Ok(2);
        }
    };
    if name.is_empty() || name.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        eprintln!("error: not a template name: {}", name);
        return Ok(2);
    }
    match read_template(&dir, name) {
        Ok(text) => {
            print!("{}", text);
            std::io::Write::flush(&mut std::io::stdout())?;
            Ok(0)
        }
        Err(msg) => {
            eprintln!("{}", msg);
            Ok(1)
        }
    }
}
