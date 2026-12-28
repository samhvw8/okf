//! Ranked section search: BM25 over sections, with each file's title,
//! description, tags and path folded into every one of its sections.

use crate::bundle::{Bundle, Doc, Section};
use crate::graph::{Graph, Role};
use crate::usage::{RerankParams, UsagePrior};
use rayon::prelude::*;
use rust_stemmers::{Algorithm, Stemmer};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "has", "have", "how", "in", "is", "it", "its", "of",
    "on", "or", "that", "the", "this", "to", "was", "were", "what", "when", "where", "which", "who", "why", "will",
    "with", "we", "our", "you", "your", "i", "me", "my", "do", "does", "did", "can", "not", "no", "so", "if", "then",
    "there", "these", "those", "they", "them", "about", "into", "all", "any", "but", "just", "only", "also", "md", "okf",
];

/// Fold Latin and Vietnamese diacritics to base ASCII letters, stripping Unicode combining marks.
pub fn fold_diacritics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let code = c as u32;
        // Skip Unicode combining diacritical marks.
        if (0x0300..=0x036F).contains(&code)
            || (0x1AB0..=0x1AFF).contains(&code)
            || (0x1DC0..=0x1DFF).contains(&code)
            || (0xFE20..=0xFE2F).contains(&code)
        {
            continue;
        }
        let mapped = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ȁ' | 'ȃ'
            | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => 'a',
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' | 'Ǎ' | 'Ȁ' | 'Ȃ'
            | 'Ạ' | 'Ả' | 'Ấ' | 'Ầ' | 'Ẩ' | 'Ẫ' | 'Ậ' | 'Ắ' | 'Ằ' | 'Ẳ' | 'Ẵ' | 'Ặ' => 'A',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ȅ' | 'ȇ'
            | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
            'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' | 'Ȅ' | 'Ȇ'
            | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ế' | 'Ề' | 'Ể' | 'Ễ' | 'Ệ' => 'E',
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ǐ' | 'ȉ' | 'ȋ'
            | 'ỉ' | 'ị' => 'i',
            'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' | 'Ǐ' | 'Ȉ' | 'Ȋ'
            | 'Ỉ' | 'Ị' => 'I',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | 'ȍ' | 'ȏ'
            | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => 'o',
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' | 'Ơ' | 'Ǒ' | 'Ȍ' | 'Ȏ'
            | 'Ọ' | 'Ỏ' | 'Ố' | 'Ồ' | 'Ổ' | 'Ỗ' | 'Ộ' | 'Ớ' | 'Ờ' | 'Ở' | 'Ỡ' | 'Ợ' => 'O',
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | 'ȕ' | 'ȗ'
            | 'ụ' | 'ủ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u',
            'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' | 'Ư' | 'Ǔ' | 'Ȕ' | 'Ȗ'
            | 'Ụ' | 'Ủ' | 'Ứ' | 'Ừ' | 'Ử' | 'Ữ' | 'Ự' => 'U',
            'ỳ' | 'ý' | 'ÿ' | 'ŷ' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
            'Ỳ' | 'Ý' | 'Ÿ' | 'Ŷ' | 'Ỵ' | 'Ỷ' | 'Ỹ' => 'Y',
            'đ' | 'ď' | 'ð' => 'd',
            'Đ' | 'Ď' | 'Ð' => 'D',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => 'C',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'Ñ' | 'Ń' | 'Ņ' | 'Ň' => 'N',
            'ś' | 'ŝ' | 'ş' | 'š' => 's',
            'Ś' | 'Ŝ' | 'Ş' | 'Š' => 'S',
            'ź' | 'ż' | 'ž' => 'z',
            'Ź' | 'Ż' | 'Ž' => 'Z',
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
            'Ĺ' | 'Ļ' | 'Ľ' | 'Ŀ' | 'Ł' => 'L',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'Ŕ' | 'Ŗ' | 'Ř' => 'R',
            'ţ' | 'ť' | 'ŧ' => 't',
            'Ţ' | 'Ť' | 'Ŧ' => 'T',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => 'G',
            'ĥ' | 'ħ' => 'h',
            'Ĥ' | 'Ħ' => 'H',
            'ĵ' => 'j',
            'Ĵ' => 'J',
            'ķ' => 'k',
            'Ķ' => 'K',
            'ŵ' => 'w',
            'Ŵ' => 'W',
            _ => c,
        };
        out.push(mapped);
    }
    out
}

/// True for CJK Unified Ideographs, Japanese Kana, and Korean Hangul characters.
pub(crate) fn is_cjk_or_hangul(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF   // Hangul Jamo
        | 0x3040..=0x309F // Hiragana
        | 0x30A0..=0x30FF // Katakana
        | 0x3130..=0x318F // Hangul Compatibility Jamo
        | 0x31F0..=0x31FF // Katakana Phonetic Extensions
        | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xAC00..=0xD7A3 // Hangul Syllables
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
    )
}

pub(crate) const PREFIX_MIN_LEN: usize = 4;
pub(crate) const PREFIX_CAP: usize = 5;
pub(crate) const PREFIX_WEIGHT: f32 = 0.6;
pub(crate) const DL1_MIN_LEN: usize = 5;
pub(crate) const DL1_CAP: usize = 3;
pub(crate) const DL1_WEIGHT: f32 = 0.5;
pub(crate) const SUBSTR_MIN_LEN: usize = 5;
pub(crate) const SUBSTR_CAP: usize = 5;
pub(crate) const SUBSTR_WEIGHT: f32 = 0.4;

/// True when ASCII terms `a` and `b` are within Damerau-Levenshtein distance 1
/// (1 substitution, 1 adjacent transposition, or 1 insertion/deletion; `a != b`).
pub(crate) fn damerau_levenshtein_le1(a: &str, b: &str) -> bool {
    if !a.is_ascii() || !b.is_ascii() {
        return false;
    }
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (la, lb) = (ab.len(), bb.len());
    if la.abs_diff(lb) > 1 || ab == bb {
        return false;
    }
    if la == lb {
        let mut i = 0;
        while i < la && ab[i] == bb[i] {
            i += 1;
        }
        if i + 1 < la && ab[i] == bb[i + 1] && ab[i + 1] == bb[i] {
            return ab[i + 2..] == bb[i + 2..];
        }
        return ab[i + 1..] == bb[i + 1..];
    }
    let (short, long) = if la < lb { (ab, bb) } else { (bb, ab) };
    let mut i = 0;
    while i < short.len() && short[i] == long[i] {
        i += 1;
    }
    short[i..] == long[i + 1..]
}

pub struct Tokenizer {
    stem: Stemmer,
    /// Stems already computed: prose repeats words, and stemming dominates the build.
    cache: std::cell::RefCell<FxHashMap<String, String>>,
}

impl Tokenizer {
    pub fn new() -> Self {
        Tokenizer { stem: Stemmer::create(Algorithm::English), cache: Default::default() }
    }

    fn stem_ascii(&self, p: &str) -> String {
        let mut cache = self.cache.borrow_mut();
        match cache.get(p) {
            Some(s) => s.clone(),
            None => {
                let s = self.stem.stem(p).into_owned();
                cache.insert(p.to_string(), s.clone());
                s
            }
        }
    }

    /// Words for indexing: split at non-alphanumerics and at camelCase humps. A compound word
    /// (snake_case, kebab-case, camelCase) also yields its joined form, so an exact
    /// identifier scores above its loose parts. Words with diacritics also emit
    /// their ASCII-folded form as an extra token so queries typed without marks match
    /// while queries with marks still prefer exact diacritic matches.
    pub fn tokens(&self, text: &str) -> Vec<String> {
        self.tokens_inner(text, true)
    }

    /// Words without extra folded aliases: used for query terms (so marked Vietnamese
    /// words keep 1x weight instead of 2x vs English words) and for base word counts.
    pub fn tokens_base(&self, text: &str) -> Vec<String> {
        self.tokens_inner(text, false)
    }

    /// Diacritic-folded (and ASCII-stemmed when alphabetic) fallback for a non-ASCII query term.
    pub(crate) fn folded_fallback(&self, term: &str) -> Option<String> {
        if term.is_ascii() {
            return None;
        }
        let f = fold_diacritics(term);
        if f.is_empty() || f == term || STOP.contains(&f.as_str()) {
            return None;
        }
        if f.chars().all(|c| c.is_ascii_alphabetic()) {
            Some(self.stem_ascii(&f))
        } else {
            Some(f)
        }
    }

    fn tokens_inner(&self, text: &str, emit_folded: bool) -> Vec<String> {
        let mut out = Vec::new();
        for raw in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')) {
            if raw.is_empty() {
                continue;
            }
            let parts = split_word(raw);
            if parts.len() > 1 {
                let joined: String = parts.concat().to_lowercase();
                if joined.chars().count() > 2 {
                    if joined.chars().all(|c| c.is_ascii_alphabetic()) {
                        let stemmed = self.stem_ascii(&joined);
                        if stemmed != joined {
                            out.push(stemmed);
                        }
                    } else if emit_folded && !joined.is_ascii() {
                        let fj = fold_diacritics(&joined);
                        if fj != joined && fj.chars().count() > 2 {
                            out.push(fj);
                        }
                    }
                    out.push(joined);
                }
            }
            for p in parts {
                let p = p.to_lowercase();
                if p.is_empty() {
                    continue;
                }
                if p.chars().all(is_cjk_or_hangul) {
                    let cs: Vec<char> = p.chars().collect();
                    if cs.len() == 1 {
                        out.push(p);
                    } else {
                        for w in cs.windows(2) {
                            let mut bg = String::with_capacity(6);
                            bg.push(w[0]);
                            bg.push(w[1]);
                            out.push(bg);
                        }
                    }
                    continue;
                }
                if STOP.contains(&p.as_str()) {
                    continue;
                }
                if p.chars().count() == 1 && !p.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if p.chars().all(|c| c.is_ascii_alphabetic()) {
                    out.push(self.stem_ascii(&p));
                } else {
                    if emit_folded && !p.is_ascii() {
                        let fp = fold_diacritics(&p);
                        if fp != p
                            && !fp.is_empty()
                            && !STOP.contains(&fp.as_str())
                            && !(fp.chars().count() == 1 && !fp.chars().all(|c| c.is_ascii_digit()))
                        {
                            if fp.chars().all(|c| c.is_ascii_alphabetic()) {
                                out.push(self.stem_ascii(&fp));
                            } else {
                                out.push(fp);
                            }
                        }
                    }
                    out.push(p);
                }
            }
        }
        out
    }
}

impl Tokenizer {
    /// How many base tokens `tokens_base` would return, without stemming or keeping them.
    /// Section lengths use base token count so diacritic aliases do not inflate section length.
    pub fn count(&self, text: &str) -> usize {
        let mut n = 0;
        for raw in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')) {
            if raw.is_empty() {
                continue;
            }
            let parts = split_word(raw);
            if parts.len() > 1 && parts.concat().to_lowercase().chars().count() > 2 {
                n += 1;
            }
            for p in parts {
                let p = p.to_lowercase();
                if p.is_empty() {
                    continue;
                }
                if p.chars().all(is_cjk_or_hangul) {
                    let c_len = p.chars().count();
                    n += if c_len == 1 { 1 } else { c_len - 1 };
                    continue;
                }
                if STOP.contains(&p.as_str()) {
                    continue;
                }
                if p.chars().count() == 1 && !p.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                n += 1;
            }
        }
        n
    }

    /// Query terms: a grep-style pattern ("a|b|c", "foo.*bar") becomes its words.
    /// Uses base tokens so words with diacritics do not double-count against ASCII words.
    pub fn query_terms(&self, q: &str) -> Vec<String> {
        let cleaned: String = q.replace("\\b", " ").replace("\\s", " ").replace(".*", " ").replace("\\.", ".");
        let mut terms = self.tokens_base(&cleaned);
        terms.sort();
        terms.dedup();
        terms
    }
}

/// Text in the form the prefilter scans: lowercase, diacritic-folded, with _ and - removed,
/// so a joined compound (task_id -> taskid) or unmarked query is a substring of it like its parts are.
fn normalize(text: &str) -> String {
    let lowered: String = text.chars().filter(|c| *c != '_' && *c != '-').flat_map(|c| c.to_lowercase()).collect();
    if lowered.is_ascii() {
        lowered
    } else {
        fold_diacritics(&lowered)
    }
}

/// Substrings that every text containing a query term must contain. A stem can
/// differ from the word in its last two letters (story -> stori, dying -> die),
/// so stemmed terms keep all but those; other terms are kept whole.
fn prefilter_patterns(terms: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in terms {
        let n = normalize(t);
        // Snowball's three -ying -> -ie exceptions change the 2nd letter.
        let extra = match n.as_str() {
            "die" => Some("dying"),
            "lie" => Some("lying"),
            "tie" => Some("tying"),
            _ => None,
        };
        let chars: Vec<char> = n.chars().collect();
        let p: String = if !chars.is_empty() && chars.iter().all(|c| c.is_ascii_alphabetic()) {
            chars[..chars.len().saturating_sub(2).max(2).min(chars.len())].iter().collect()
        } else {
            n
        };
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
        if let Some(e) = extra {
            if !out.iter().any(|x| x == e) {
                out.push(e.to_string());
            }
        }
    }
    out
}

fn split_word(w: &str) -> SmallVec<[String; 4]> {
    let mut parts = SmallVec::new();
    for chunk in w.split(|c| c == '_' || c == '-') {
        if chunk.is_empty() {
            continue;
        }
        let cs: Vec<char> = chunk.chars().collect();
        let mut cur = String::new();
        for i in 0..cs.len() {
            let c = cs[i];
            let boundary = i > 0
                && ((is_cjk_or_hangul(c) != is_cjk_or_hangul(cs[i - 1]))
                    || (c.is_uppercase() && cs[i - 1].is_lowercase())
                    || (c.is_uppercase() && i + 1 < cs.len() && cs[i + 1].is_lowercase() && cs[i - 1].is_uppercase()));
            if boundary && !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
    }
    parts
}

struct Entry {
    doc: usize,
    sec: usize,
    /// Weighted term frequencies across fields.
    /// Positive = term appears in this section's own heading or body;
    /// Negative = term appears ONLY in file-level title/description/tags/path.
    tf: FxHashMap<String, f32>,
    len: f32,
    /// Lowercased raw text, for exact-phrase checks.
    raw: String,
}

pub struct Index {
    pub graph: Graph,
    entries: Vec<Entry>,
    /// Sections in the whole bundle, matched or not: BM25's N.
    n_entries: usize,
    df: FxHashMap<String, usize>,
    avglen: f32,
    tok: Tokenizer,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileHit {
    pub rel: String,
    pub doc: usize,
    pub sec: usize,
    pub score: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusedScore {
    pub rrf: f32,
    pub primary: Option<f32>,
    pub secondary: Option<f32>,
}

/// Collapse section hits to one entry per file, keeping the highest-ranked section per `doc`.
pub fn dedup_file_hits<F: Fn(usize) -> String>(hits: &[Hit], rel_of: F) -> Vec<FileHit> {
    let mut seen = rustc_hash::FxHashSet::default();
    let mut out = Vec::new();
    for h in hits {
        if seen.insert(h.doc) {
            out.push(FileHit {
                rel: rel_of(h.doc),
                doc: h.doc,
                sec: h.sec,
                score: h.score,
            });
        }
    }
    out
}

/// Combine two ranked result lists with Reciprocal Rank Fusion (`1 / (k_rrf + rank)`).
pub fn rrf_fuse<K: Eq + std::hash::Hash + Clone + Ord>(
    primary: &[(K, f32)],
    secondary: &[(K, f32)],
    k_rrf: f32,
    limit: usize,
) -> Vec<(K, FusedScore)> {
    let mut map: std::collections::HashMap<K, FusedScore> = std::collections::HashMap::new();
    for (rank, (key, score)) in primary.iter().enumerate() {
        let entry = map.entry(key.clone()).or_insert(FusedScore {
            rrf: 0.0,
            primary: None,
            secondary: None,
        });
        entry.rrf += 1.0 / (k_rrf + (rank + 1) as f32);
        entry.primary = Some(*score);
    }
    for (rank, (key, score)) in secondary.iter().enumerate() {
        let entry = map.entry(key.clone()).or_insert(FusedScore {
            rrf: 0.0,
            primary: None,
            secondary: None,
        });
        entry.rrf += 1.0 / (k_rrf + (rank + 1) as f32);
        entry.secondary = Some(*score);
    }
    let mut out: Vec<(K, FusedScore)> = map.into_iter().collect();
    out.sort_by(|a, b| {
        b.1.rrf
            .partial_cmp(&a.1.rrf)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    out.truncate(limit);
    out
}

#[derive(Debug, Clone, Copy)]
pub struct Hit {
    pub doc: usize,
    pub sec: usize,
    pub score: f32,
}

// Ranking parameters, tuned on half of the replayed transcript events (the private okf-evals repo).
pub const W_TITLE: f32 = 1.5;
pub const W_DESC: f32 = 1.0;
pub const W_TAGS: f32 = 2.0;
pub const W_KEYWORDS: f32 = 2.5;
pub const W_ALIASES: f32 = 2.5;
pub const W_PATH: f32 = 2.0;
pub const W_HEAD: f32 = 2.5;
pub const W_BODY: f32 = 1.0;
pub const K1: f32 = 1.2;
pub const B: f32 = 0.3;
pub const PHRASE_BOOST: f32 = 1.6;
pub const NAME_BOOST: f32 = 2.0;
pub const EXACT_MATCH_BOOST: f32 = 3.0;
pub const SECOND_SECTION_SHARE: f32 = 0.3;
pub const INDEX_PENALTY: f32 = 0.5;
pub const SUPERSEDED_PENALTY: f32 = 0.5;
pub const DEPRECATED_PENALTY: f32 = 0.7;
/// Maximum file-level multiplier from matching distinct query terms across multiple surviving sections.
pub const DOC_COV_BONUS_MAX: f32 = 1.35;
/// Multiplier for a section that matches query terms ONLY via inherited file metadata
/// (title/description/tags/path) with zero matches in its own heading or body.
pub const META_ONLY_SEC_PENALTY: f32 = 0.8;

/// Normalize text for exact title / file-stem matching:
/// diacritic-folded, lowercased, non-alphanumerics collapsed to single spaces.
pub fn norm_exact(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for c in fold_diacritics(s).chars().flat_map(|c| c.to_lowercase()) {
        if c.is_alphanumeric() {
            out.push(c);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// PageRank prior: file score × rank^PR_ALPHA (rank = 1.0 for the mean concept).
/// Tuned on the dev split; spreading scores along links did not help and was dropped.
pub const PR_ALPHA: f32 = 0.1;

/// Tokenize one document into its per-section `(sec_idx, len, tf_map)` entries.
pub fn tokenize_doc(tok: &Tokenizer, d: &Doc) -> Vec<(usize, f32, FxHashMap<String, f32>)> {
    let path_t = tok.tokens(&d.rel.trim_end_matches(".md").replace('/', " "));
    let title_t = tok.tokens(&d.meta.title);
    let desc_t = tok.tokens(&d.meta.description);
    let tags_t = tok.tokens(&d.meta.tags.join(" "));
    let keywords_t = tok.tokens(&d.meta.keywords.join(" "));
    let aliases_t = tok.tokens(&d.meta.aliases.join(" "));
    let mut out = Vec::with_capacity(d.sections.len().max(1));
    for (si, s) in d.sections.iter().enumerate() {
        let mut tf = FxHashMap::default();
        add_meta(&mut tf, &title_t, W_TITLE);
        add_meta(&mut tf, &desc_t, W_DESC);
        add_meta(&mut tf, &tags_t, W_TAGS);
        add_meta(&mut tf, &keywords_t, W_KEYWORDS);
        add_meta(&mut tf, &aliases_t, W_ALIASES);
        add_meta(&mut tf, &path_t, W_PATH);
        let head_t = tok.tokens(&s.headings.join(" "));
        add_own(&mut tf, &head_t, W_HEAD);
        let body_t = tok.tokens(&s.body);
        add_own(&mut tf, &body_t, W_BODY);
        let len = (tok.count(&s.body) + tok.count(&s.headings.join(" "))) as f32 + 8.0;
        out.push((si, len, tf));
    }
    if d.sections.is_empty() {
        let mut tf = FxHashMap::default();
        add_meta(&mut tf, &title_t, W_TITLE);
        add_meta(&mut tf, &desc_t, W_DESC);
        add_meta(&mut tf, &tags_t, W_TAGS);
        add_meta(&mut tf, &keywords_t, W_KEYWORDS);
        add_meta(&mut tf, &aliases_t, W_ALIASES);
        add_meta(&mut tf, &path_t, W_PATH);
        out.push((usize::MAX, 8.0, tf));
    }
    out
}

pub fn extract_phrases(q: &str) -> Vec<String> {
    let mut phrases: Vec<String> = Vec::new();
    for alt in q.split('|') {
        let a = alt.trim().trim_matches(|c| c == '(' || c == ')' || c == '^' || c == '$').to_lowercase();
        if a.len() >= 4 && (a.contains(' ') || a.contains('_') || a.contains('-') || a.contains('.') || a.chars().any(|c| c.is_ascii_digit())) {
            phrases.push(a.replace("\\", ""));
        }
    }
    for w in q.split_whitespace() {
        let w = w.to_lowercase();
        if w.len() >= 4 && (w.contains('_') || w.contains('.') || w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_alphabetic())) {
            phrases.push(w);
        }
    }
    phrases
}

pub fn extract_name_alts(q: &str) -> Vec<String> {
    q.split(|c: char| c == '|' || c.is_whitespace())
        .map(|a| crate::bundle::slugify(a.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')).replace('_', "-"))
        .filter(|a| a.len() >= 3)
        .collect()
}

/// Decide whether `rel` receives `NAME_BOOST` for query `q`, returning `(boosted, stem_matched)`.
///
/// Short `|` alternatives (`<= 3` non-stop words) preserve exact stem and path-segment matching.
/// Long natural-language alternatives only match multi-word file stems appearing as a whole-word
/// phrase, or file stems whose tokens are explicitly boosted (`word^N > 1.0`) via `--query`.
pub fn match_name_boost(tok: &Tokenizer, q: &str, spec: &QuerySpec, rel: &str) -> (bool, bool) {
    let stem = rel.trim_end_matches(".md").to_lowercase();
    let file_stem = stem.rsplit('/').next().unwrap_or("");
    if file_stem.is_empty() {
        return (false, false);
    }
    let file_stem_norm = norm_exact(file_stem);
    let file_stem_words = file_stem_norm.split_whitespace().count();
    let mut boosted = false;
    let mut stem_matched = false;
    for alt in q.split('|') {
        let alt_trim = alt.trim();
        if alt_trim.is_empty() {
            continue;
        }
        let words: Vec<String> = alt_trim
            .split_whitespace()
            .map(|a| {
                crate::bundle::slugify(a.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_'))
                    .replace('_', "-")
            })
            .filter(|a| a.len() >= 3 && !STOP.contains(&a.as_str()))
            .collect();
        let alt_slug = crate::bundle::slugify(alt_trim).replace('_', "-");
        if words.len() <= 4 {
            let sm = words.iter().any(|a| file_stem == a.as_str())
                || (alt_slug.len() >= 3 && alt_slug == file_stem);
            if sm {
                stem_matched = true;
                boosted = true;
            } else if words.iter().any(|a| stem.split('/').any(|seg| seg == a.as_str())) {
                boosted = true;
            }
        } else {
            if file_stem_words >= 2 {
                let alt_norm = norm_exact(alt_trim);
                if !alt_norm.is_empty()
                    && format!(" {alt_norm} ").contains(&format!(" {file_stem_norm} "))
                {
                    stem_matched = true;
                    boosted = true;
                }
            }
            if !spec.weights.is_empty() {
                let stem_toks = tok.tokens(file_stem);
                if !stem_toks.is_empty()
                    && stem_toks
                        .iter()
                        .all(|t| spec.weights.get(t).copied().unwrap_or(1.0) > 1.0)
                {
                    stem_matched = true;
                    boosted = true;
                }
            }
        }
        if stem_matched {
            break;
        }
    }
    (boosted, stem_matched)
}

/// Weight of a word marked with a bare `^` in `okf find --query`.
pub const QUERY_BOOST: f32 = 2.5;
/// Largest weight `word^N` accepts.
pub const QUERY_WEIGHT_MAX: f32 = 100.0;

/// A parsed `okf find --query` string. A plain `okf find words` never builds one from
/// its syntax: `QuerySpec::plain` has no weight and no filter, and scores as before.
///
/// Syntax, one item per whitespace-separated word or quoted phrase:
/// `word` ranks; `word^3` counts 3 times as much (`word^` uses `QUERY_BOOST`);
/// `+word` a hit must hold; `-word` a hit must not hold; `"a b"` a hit must hold
/// literally; `-"a b"` a hit must not hold literally.
#[derive(Debug, Clone)]
struct TokenGroup {
    /// Whole/joined forms (e.g. `["tasklifecycl", "tasklifecycle"]`): any one satisfies the group.
    alts: Vec<String>,
    /// Split parts (e.g. `["task", "lifecycl"]`): all must match when no joined form matches.
    parts: Vec<String>,
}

impl TokenGroup {
    fn all_tokens(&self) -> impl Iterator<Item = &str> {
        self.alts.iter().chain(self.parts.iter()).map(String::as_str)
    }

    fn holds(&self, has: &impl Fn(&str) -> bool) -> bool {
        if self.alts.iter().any(|t| has(t)) {
            return true;
        }
        !self.parts.is_empty() && self.parts.iter().all(|t| has(t))
    }
}

#[derive(Clone, Debug, Default)]
pub struct QuerySpec {
    /// The words that rank, without the syntax: what the scorer, the snippets and the
    /// unmatched-word line read.
    pub text: String,
    /// Stemmed token to weight; a token not listed weighs 1.0.
    weights: FxHashMap<String, f32>,
    /// Each group is the tokens of one word piece: a hit must hold every group.
    must: Vec<TokenGroup>,
    /// Each excluded word is its pieces: a hit that holds every piece of one is dropped.
    must_not: Vec<Vec<TokenGroup>>,
    /// Lowercased phrases the hit's text must hold.
    phrases: Vec<String>,
    /// Lowercased phrases the hit's text must not hold.
    not_phrases: Vec<String>,
    /// The filters as written (`+pkce`, `-jwt`, `"a b"`), for messages.
    pub filters: Vec<String>,
}

/// The token groups of a word, one per piece the tokenizer splits it into (`a.b` is 2 pieces).
fn word_groups(tok: &Tokenizer, word: &str) -> Vec<TokenGroup> {
    word.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .filter_map(|piece| {
            let toks = tok.query_terms(piece);
            if toks.is_empty() {
                return None;
            }
            if toks.len() == 1 {
                return Some(TokenGroup { alts: toks, parts: Vec::new() });
            }
            if toks.iter().all(|t| t.chars().all(is_cjk_or_hangul)) {
                return Some(TokenGroup { alts: Vec::new(), parts: toks });
            }
            // Compound word: extract joined raw + stemmed forms as alternatives, rest as parts.
            let parts_raw = split_word(piece);
            if parts_raw.len() > 1 {
                let joined = parts_raw.concat().to_lowercase();
                let mut alts = Vec::new();
                if joined.chars().count() > 2 {
                    if joined.chars().all(|c| c.is_ascii_alphabetic()) {
                        let st = tok.stem_ascii(&joined);
                        if st != joined {
                            alts.push(st);
                        }
                    }
                    alts.push(joined);
                }
                let parts: Vec<String> = toks.into_iter().filter(|t| !alts.contains(t)).collect();
                Some(TokenGroup { alts, parts })
            } else {
                Some(TokenGroup { alts: toks, parts: Vec::new() })
            }
        })
        .collect()
}

fn raw_holds(raw: &str, folded: &mut Option<String>, p: &str) -> bool {
    if raw.contains(p) {
        return true;
    }
    if raw.is_ascii() || !p.is_ascii() {
        return false;
    }
    folded.get_or_insert_with(|| fold_diacritics(raw)).contains(p)
}

impl QuerySpec {
    /// A query with no syntax: the words as given.
    pub fn plain(q: &str) -> Self {
        QuerySpec { text: q.to_string(), ..Default::default() }
    }

    /// Parse the `--query` syntax. An error names the item and how to write it.
    pub fn parse(tok: &Tokenizer, input: &str) -> Result<Self, String> {
        let cs: Vec<char> = input.chars().collect();
        let mut spec = QuerySpec::default();
        let mut words: Vec<String> = Vec::new();
        let mut i = 0;
        while i < cs.len() {
            if cs[i].is_whitespace() {
                i += 1;
                continue;
            }
            let mut sign = None;
            if (cs[i] == '+' || cs[i] == '-') && i + 1 < cs.len() && !cs[i + 1].is_whitespace() {
                sign = Some(cs[i]);
                i += 1;
            }
            let quoted = cs[i] == '"';
            let mut body = String::new();
            let mut weight: Option<f32> = None;
            let mut tail = String::new();
            if quoted {
                let Some(close) = (i + 1..cs.len()).find(|&j| cs[j] == '"') else {
                    return Err(format!("the phrase that starts at {:?} has no closing quote", cs[i..].iter().collect::<String>()));
                };
                body = cs[i + 1..close].iter().collect::<String>().trim().to_string();
                i = close + 1;
                while i < cs.len() && !cs[i].is_whitespace() {
                    tail.push(cs[i]);
                    i += 1;
                }
                if body.is_empty() {
                    return Err("an empty phrase \"\" matches nothing: put words between the quotes".to_string());
                }
            } else {
                while i < cs.len() && !cs[i].is_whitespace() {
                    body.push(cs[i]);
                    i += 1;
                }
                // A caret after the first character starts a weight; a leading one is a grep anchor.
                if let Some(p) = body.char_indices().skip(1).filter(|(_, c)| *c == '^').map(|(p, _)| p).last() {
                    tail = body[p..].to_string();
                    body.truncate(p);
                }
            }
            let shown = if quoted { format!("\"{body}\"") } else { body.clone() };
            if !tail.is_empty() {
                let Some(num) = tail.strip_prefix('^') else {
                    return Err(format!("unexpected {tail:?} after {shown}: put a space after the closing quote, or write {shown}^3 for a weight"));
                };
                let w = if num.is_empty() {
                    QUERY_BOOST
                } else {
                    num.parse::<f32>().map_err(|_| format!("bad weight {tail:?} on {shown}: write a number, such as {shown}^3"))?
                };
                if !w.is_finite() || w <= 0.0 || w > QUERY_WEIGHT_MAX {
                    return Err(format!("bad weight {tail:?} on {shown}: a weight is above 0 and at most {QUERY_WEIGHT_MAX}"));
                }
                weight = Some(w);
            }
            let groups = word_groups(tok, &body);
            if sign == Some('-') {
                if weight.is_some() {
                    return Err(format!("-{shown} is excluded, so its weight {tail:?} has no effect: remove one of the two"));
                }
                if quoted {
                    spec.not_phrases.push(body.to_lowercase());
                } else if groups.is_empty() {
                    return Err(format!("-{shown} has no searchable word (too short, or a common word)"));
                } else {
                    spec.must_not.push(groups);
                }
                spec.filters.push(format!("-{shown}"));
                continue;
            }
            if groups.is_empty() {
                if sign == Some('+') || quoted {
                    return Err(format!("{}{shown} has no searchable word (too short, or a common word)", if sign.is_some() { "+" } else { "" }));
                }
                words.push(body);
                continue;
            }
            if let Some(w) = weight {
                for g in &groups {
                    for t in g.all_tokens() {
                        let e = spec.weights.entry(t.to_string()).or_insert(w);
                        *e = e.max(w);
                    }
                }
            }
            if quoted {
                // The phrase is checked on the text; its words gate which entries are read.
                spec.phrases.push(body.to_lowercase());
                spec.must.extend(groups);
                spec.filters.push(shown);
            } else if sign == Some('+') {
                spec.must.extend(groups);
                spec.filters.push(format!("+{shown}"));
            }
            words.push(body);
        }
        spec.text = words.join(" ");
        if tok.query_terms(&spec.text).is_empty() {
            return Err("the query has no word to rank by: add a word without a leading -".to_string());
        }
        Ok(spec)
    }

    pub fn has_filters(&self) -> bool {
        !(self.must.is_empty() && self.must_not.is_empty() && self.phrases.is_empty() && self.not_phrases.is_empty())
    }

    /// The weight of a query term.
    pub fn weight(&self, term: &str) -> f32 {
        if self.weights.is_empty() { 1.0 } else { self.weights.get(term).copied().unwrap_or(1.0) }
    }

    /// Every token a term filter reads, without duplicates.
    pub fn filter_tokens(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .must
            .iter()
            .flat_map(TokenGroup::all_tokens)
            .chain(self.must_not.iter().flatten().flat_map(TokenGroup::all_tokens))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The `+word` and `-word` filters (and the words of a required phrase) on one entry;
    /// `has` says if the entry holds a token.
    pub fn passes_terms(&self, has: impl Fn(&str) -> bool) -> bool {
        self.must.iter().all(|g| g.holds(&has)) && !self.must_not.iter().any(|w| w.iter().all(|g| g.holds(&has)))
    }

    /// True when a filter reads the entry's text (a phrase).
    pub fn needs_raw(&self) -> bool {
        !(self.phrases.is_empty() && self.not_phrases.is_empty())
    }

    /// The phrase filters on an entry's lowercased text. An ASCII phrase also matches text
    /// with diacritics, as the phrase boost does.
    pub fn passes_raw(&self, raw: &str) -> bool {
        let mut folded: Option<String> = None;
        self.phrases.iter().all(|p| raw_holds(raw, &mut folded, p)) && !self.not_phrases.iter().any(|p| raw_holds(raw, &mut folded, p))
    }
}

pub fn snippet_with_tok(tok: &Tokenizer, d: &Doc, s: Option<&Section>, q: &str, max: usize) -> String {
    let terms = tok.query_terms(q);
    let text = match s {
        Some(s) if !s.body.trim().is_empty() => s.body.clone(),
        _ => d.meta.description.clone(),
    };
    let mut best = (0usize, String::new());
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('|') && l.chars().all(|c| c == '|' || c == '-' || c == ' ' || c == ':') {
            continue;
        }
        let lt = tok.tokens(l);
        let n = terms
            .iter()
            .filter(|t| lt.contains(t) || tok.folded_fallback(t).is_some_and(|f| lt.contains(&f)))
            .count();
        if n > best.0 || best.1.is_empty() {
            best = (n, l.to_string());
        }
    }
    let mut s = best.1;
    if s.chars().count() > max {
        s = s.chars().take(max).collect::<String>() + "…";
    }
    s
}

fn add_meta(tf: &mut FxHashMap<String, f32>, toks: &[String], w: f32) {
    for t in toks {
        // Store negative while only file-level metadata has contributed.
        *tf.entry(t.clone()).or_insert(0.0) -= w;
    }
}

fn add_own(tf: &mut FxHashMap<String, f32>, toks: &[String], w: f32) {
    for t in toks {
        let e = tf.entry(t.clone()).or_insert(0.0);
        *e = e.abs() + w;
    }
}

impl Index {
    /// The index for these queries. A file that holds none of the query terms is
    /// only counted (its sections' lengths), never tokenized: BM25 needs every
    /// section's length, but a term's document frequency only from sections that
    /// contain it. Scores are the same as a full build; the replay checks it.
    /// `None` indexes every file.
    pub fn build(b: &Bundle, include_log: bool, queries: Option<&[String]>) -> Self {
        let tok0 = Tokenizer::new();
        let matcher = queries.map(|qs| {
            let mut terms: Vec<String> = qs.iter().flat_map(|q| tok0.query_terms(q)).collect();
            terms.sort();
            terms.dedup();
            let pats = prefilter_patterns(&terms);
            if pats.is_empty() { None } else { Some(aho_corasick::AhoCorasick::new(&pats).expect("prefilter patterns")) }
        });
        // One task per file, in parallel; collect keeps file order, so the index (and
        // every score) is the same as a serial build.
        let per_doc: Vec<(Vec<Entry>, Vec<f32>)> = b
            .docs
            .par_iter()
            .enumerate()
            .map_init(Tokenizer::new, |tok, (di, d)| {
            let mut entries = Vec::new();
            if d.is_log && !include_log {
                return (entries, Vec::new());
            }
            let keep = match &matcher {
                None => true,
                Some(None) => false,
                Some(Some(ac)) => {
                    let mut hay = format!(
                        "{} {} {} {} {} {}",
                        d.meta.title,
                        d.meta.description,
                        d.meta.tags.join(" "),
                        d.meta.keywords.join(" "),
                        d.meta.aliases.join(" "),
                        d.rel
                    );
                    for s in &d.sections {
                        hay.push(' ');
                        hay.push_str(&s.headings.join(" "));
                        hay.push(' ');
                        hay.push_str(&s.body);
                    }
                    ac.is_match(&normalize(&hay))
                }
            };
            if !keep {
                let lens: Vec<f32> = if d.sections.is_empty() {
                    vec![8.0]
                } else {
                    d.sections.iter().map(|s| (tok.count(&s.body) + tok.count(&s.headings.join(" "))) as f32 + 8.0).collect()
                };
                return (entries, lens);
            }
            let path_t = tok.tokens(&d.rel.trim_end_matches(".md").replace('/', " "));
            let title_t = tok.tokens(&d.meta.title);
            let desc_t = tok.tokens(&d.meta.description);
            let tags_t = tok.tokens(&d.meta.tags.join(" "));
            let keywords_t = tok.tokens(&d.meta.keywords.join(" "));
            let aliases_t = tok.tokens(&d.meta.aliases.join(" "));
            // File-level fields count once per file, spread thin over its sections:
            // a long file must not win just by having many sections.
            for (si, s) in d.sections.iter().enumerate() {
                let mut tf = FxHashMap::default();
                add_meta(&mut tf, &title_t, W_TITLE);
                add_meta(&mut tf, &desc_t, W_DESC);
                add_meta(&mut tf, &tags_t, W_TAGS);
                add_meta(&mut tf, &keywords_t, W_KEYWORDS);
                add_meta(&mut tf, &aliases_t, W_ALIASES);
                add_meta(&mut tf, &path_t, W_PATH);
                let head_t = tok.tokens(&s.headings.join(" "));
                add_own(&mut tf, &head_t, W_HEAD);
                let body_t = tok.tokens(&s.body);
                add_own(&mut tf, &body_t, W_BODY);
                let len = (tok.count(&s.body) + tok.count(&s.headings.join(" "))) as f32 + 8.0;
                let raw = format!("{} {} {} {}", d.meta.title, d.meta.description, s.headings.join(" "), s.body).to_lowercase();
                entries.push(Entry { doc: di, sec: si, tf, len, raw });
            }
            if d.sections.is_empty() {
                let mut tf = FxHashMap::default();
                add_meta(&mut tf, &title_t, W_TITLE);
                add_meta(&mut tf, &desc_t, W_DESC);
                add_meta(&mut tf, &tags_t, W_TAGS);
                add_meta(&mut tf, &keywords_t, W_KEYWORDS);
                add_meta(&mut tf, &aliases_t, W_ALIASES);
                add_meta(&mut tf, &path_t, W_PATH);
                let raw = format!("{} {}", d.meta.title, d.meta.description).to_lowercase();
                entries.push(Entry { doc: di, sec: usize::MAX, tf, len: 8.0, raw });
            }
            let lens = entries.iter().map(|e| e.len).collect();
            (entries, lens)
            })
            .collect();
        let mut entries: Vec<Entry> = Vec::new();
        let mut lens: Vec<f32> = Vec::new();
        for (e, l) in per_doc {
            entries.extend(e);
            lens.extend(l);
        }
        let tok = Tokenizer::new();
        let mut df = FxHashMap::default();
        for e in &entries {
            for t in e.tf.keys() {
                *df.entry(t.clone()).or_insert(0) += 1;
            }
        }
        let n_entries = lens.len();
        let avglen = if lens.is_empty() { 1.0 } else { lens.iter().sum::<f32>() / n_entries as f32 };
        let graph = Graph::build(b);
        Index { graph, entries, n_entries, df, avglen, tok }
    }

    pub fn query_terms(&self, q: &str) -> Vec<String> {
        self.tok.query_terms(q)
    }

    /// The query words that no indexed entry holds (see `unmatched_words`).
    pub fn unmatched_words(&self, q: &str) -> Vec<String> {
        unmatched_words(&self.tok, q, |t| self.resolve_term(t).is_some())
    }

    fn resolve_term<'a>(&'a self, t: &'a str) -> Option<(String, usize)> {
        let df = *self.df.get(t)?;
        (df > 0).then(|| (t.to_string(), df))
    }

    fn expand_oov(&self, term: &str, allow_substr: bool) -> Vec<(String, usize, f32)> {
        if !term.is_ascii() {
            if let Some(fb) = self.tok.folded_fallback(term) {
                if let Some(&df) = self.df.get(&fb) {
                    if df > 0 {
                        return vec![(fb, df, 0.7)];
                    }
                }
            }
            return Vec::new();
        }
        let mut selected: Vec<(String, usize, f32)> = Vec::new();
        if term.len() >= PREFIX_MIN_LEN {
            let mut prefs: Vec<(String, usize)> = self
                .df
                .iter()
                .filter(|(c, df)| **df > 0 && c.starts_with(term) && *c != term)
                .map(|(c, df)| (c.clone(), *df))
                .collect();
            prefs.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
            for (c, df) in prefs.into_iter().take(PREFIX_CAP) {
                selected.push((c, df, PREFIX_WEIGHT));
            }
        }
        if term.len() >= DL1_MIN_LEN {
            let mut typs: Vec<(String, usize)> = self
                .df
                .iter()
                .filter(|(c, df)| {
                    **df > 0
                        && c.len().abs_diff(term.len()) <= 1
                        && !selected.iter().any(|(s, _, _)| s == *c)
                        && damerau_levenshtein_le1(term, c)
                })
                .map(|(c, df)| (c.clone(), *df))
                .collect();
            typs.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.len().cmp(&b.0.len())).then(a.0.cmp(&b.0)));
            for (c, df) in typs.into_iter().take(DL1_CAP) {
                selected.push((c, df, DL1_WEIGHT));
            }
        }
        if allow_substr && term.len() >= SUBSTR_MIN_LEN {
            let mut subs: Vec<(String, usize)> = self
                .df
                .iter()
                .filter(|(c, df)| {
                    **df > 0
                        && c.len() > term.len()
                        && c.is_ascii()
                        && c.contains(term)
                        && !selected.iter().any(|(s, _, _)| s == *c)
                })
                .map(|(c, df)| (c.clone(), *df))
                .collect();
            subs.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
            for (c, df) in subs.into_iter().take(SUBSTR_CAP) {
                selected.push((c, df, SUBSTR_WEIGHT));
            }
        }
        selected
    }

    pub fn search(&self, b: &Bundle, q: &str, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_spec(b, &QuerySpec::plain(q), limit, per_file)
    }

    /// `search` for a parsed `--query`: a term's weight multiplies its IDF (in the score and
    /// in the coverage factor), and an entry that fails a filter is not a hit. A plain spec
    /// (weight 1.0, no filter) gives the same floats as before.
    pub fn search_spec(&self, b: &Bundle, spec: &QuerySpec, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_spec_with_mode(b, spec, limit, per_file, false).0
    }

    pub fn search_spec_fuzzy(&self, b: &Bundle, spec: &QuerySpec, limit: usize, per_file: usize) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        self.search_spec_with_mode(b, spec, limit, per_file, true)
    }

    fn search_spec_with_mode(&self, b: &Bundle, spec: &QuerySpec, limit: usize, per_file: usize, fuzzy: bool) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        let q = spec.text.as_str();
        let filtered = spec.has_filters();
        let terms = self.query_terms(q);
        if terms.is_empty() {
            return (vec![], vec![]);
        }
        let n = self.n_entries as f32;

        enum TermPlan {
            Exact { key: String, idf: f32 },
            Oov { cands: Vec<(String, f32, f32)> },
        }

        let build_plans = |allow_substr: bool| -> (Vec<TermPlan>, f32, Vec<(String, Vec<String>)>) {
            let mut plans = Vec::with_capacity(terms.len());
            let mut idf_sum = 0.0f32;
            let mut approx = Vec::new();
            for t in &terms {
                let wm = spec.weight(t);
                if let Some((key, df)) = self.resolve_term(t) {
                    let df_f = df as f32;
                    let idf = ((n - df_f + 0.5) / (df_f + 0.5) + 1.0).ln() * wm;
                    idf_sum += idf;
                    plans.push(TermPlan::Exact { key, idf });
                } else {
                    let fb_idf = ((n + 0.5) / 0.5 + 1.0).ln() * wm;
                    idf_sum += fb_idf;
                    let exps = if fuzzy { self.expand_oov(t, allow_substr) } else { Vec::new() };
                    if !exps.is_empty() {
                        let matched_names: Vec<String> = exps.iter().map(|(c, _, _)| c.clone()).collect();
                        approx.push((t.clone(), matched_names));
                    }
                    let cands = exps
                        .into_iter()
                        .map(|(c, df, w)| {
                            let df_f = df as f32;
                            let idf = ((n - df_f + 0.5) / (df_f + 0.5) + 1.0).ln() * wm;
                            (c, idf, w)
                        })
                        .collect();
                    plans.push(TermPlan::Oov { cands });
                }
            }
            (plans, idf_sum.max(1e-6), approx)
        };

        let score_with = |plans: &[TermPlan], idf_sum: f32| -> (Vec<Hit>, FxHashMap<(usize, usize), SmallVec<[(u16, f32); 8]>>) {
            let mut hits: Vec<Hit> = Vec::new();
            let mut sec_terms: FxHashMap<(usize, usize), SmallVec<[(u16, f32); 8]>> = FxHashMap::default();
            for e in &self.entries {
                let mut s = 0.0;
                let mut matched_idf = 0.0;
                let mut matched = 0;
                let mut own_matched = false;
                let mut terms_hit: SmallVec<[(u16, f32); 8]> = SmallVec::new();
                let norm = K1 * (1.0 - B + B * e.len / self.avglen);
                for (pi, plan) in plans.iter().enumerate() {
                    match plan {
                        TermPlan::Exact { key, idf } => {
                            if let Some(&raw_f) = e.tf.get(key.as_str()) {
                                if raw_f > 0.0 {
                                    own_matched = true;
                                }
                                let f = raw_f.abs();
                                s += idf * f * (K1 + 1.0) / (f + norm);
                                matched_idf += idf;
                                matched += 1;
                                terms_hit.push((pi as u16, *idf));
                            }
                        }
                        TermPlan::Oov { cands, .. } => {
                            let mut best: Option<(f32, f32, bool)> = None;
                            for (c, idf, w) in cands {
                                if let Some(&raw_f) = e.tf.get(c.as_str()) {
                                    let f = raw_f.abs();
                                    let contrib = w * idf * f * (K1 + 1.0) / (f + norm);
                                    let own = raw_f > 0.0;
                                    match best {
                                        None => best = Some((contrib, idf * w, own)),
                                        Some((bc, _, bown)) if contrib > bc => best = Some((contrib, idf * w, bown || own)),
                                        Some((bc, bidf, bown)) => best = Some((bc, bidf, bown || own)),
                                    }
                                }
                            }
                            if let Some((contrib, idf_share, own)) = best {
                                s += contrib;
                                matched_idf += idf_share;
                                matched += 1;
                                terms_hit.push((pi as u16, idf_share));
                                if own {
                                    own_matched = true;
                                }
                            }
                        }
                    }
                }
                if matched == 0 {
                    continue;
                }
                if filtered
                    && !(spec.passes_terms(|t| e.tf.contains_key(t)) && spec.passes_raw(&e.raw))
                {
                    continue;
                }
                s *= 0.5 + 0.5 * (matched_idf / idf_sum);
                if !own_matched && e.sec != usize::MAX {
                    s *= META_ONLY_SEC_PENALTY;
                }
                hits.push(Hit { doc: e.doc, sec: e.sec, score: s });
                sec_terms.insert((e.doc, e.sec), terms_hit);
            }
            (hits, sec_terms)
        };

        let (mut plans, mut idf_sum, mut approx) = build_plans(false);
        let (mut hits, mut sec_terms) = score_with(&plans, idf_sum);
        if fuzzy
            && hits.is_empty()
            && !filtered
            && terms.iter().any(|t| t.len() >= SUBSTR_MIN_LEN && self.resolve_term(t).is_none())
        {
            (plans, idf_sum, approx) = build_plans(true);
            (hits, sec_terms) = score_with(&plans, idf_sum);
        }
        let _ = (&plans, idf_sum);
        if hits.is_empty() {
            if !filtered && terms.len() >= crate::usage::ZERO_HIT_MIN_TERMS {
                if let Some(usage) = UsagePrior::load(&b.root) {
                    let mut out = Vec::new();
                    for (rel, _) in usage.recent_fallback(limit.min(5)) {
                        if let Ok(di) = b.docs.binary_search_by(|d| d.rel.as_str().cmp(rel)) {
                            let d = &b.docs[di];
                            if !d.is_index
                                && !d.meta.is_superseded()
                                && !d.meta.status.eq_ignore_ascii_case("deprecated")
                            {
                                let sec = if d.sections.is_empty() { usize::MAX } else { 0 };
                                out.push(Hit { doc: di, sec, score: 0.0 });
                                if out.len() >= limit {
                                    break;
                                }
                            }
                        }
                    }
                    return (out, approx);
                }
            }
            return (vec![], vec![]);
        }

        // Exact phrases: the whole query when it is short, and every alternative of a
        // grep pattern. Identifiers (with _ - . or digits) count as phrases on their own.
        let mut phrases: Vec<String> = Vec::new();
        for alt in q.split('|') {
            let a = alt.trim().trim_matches(|c| c == '(' || c == ')' || c == '^' || c == '$').to_lowercase();
            if a.len() >= 4 && (a.contains(' ') || a.contains('_') || a.contains('-') || a.contains('.') || a.chars().any(|c| c.is_ascii_digit())) {
                phrases.push(a.replace("\\", ""));
            }
        }
        for w in q.split_whitespace() {
            let w = w.to_lowercase();
            if w.len() >= 4 && (w.contains('_') || w.contains('.') || w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_alphabetic())) {
                phrases.push(w);
            }
        }
        let q_exact = norm_exact(q);
        let mut doc_named_or_exact: FxHashMap<usize, bool> = FxHashMap::default();
        for h in &mut hits {
            let e = self.entries.iter().find(|en| en.doc == h.doc && en.sec == h.sec).expect("entry exists");
            if !phrases.is_empty() {
                let mut matched_phrase = phrases.iter().any(|p| e.raw.contains(p.as_str()));
                if !matched_phrase && !e.raw.is_ascii() && phrases.iter().any(|p| p.is_ascii()) {
                    let folded_raw = fold_diacritics(&e.raw);
                    matched_phrase = phrases.iter().any(|p| p.is_ascii() && folded_raw.contains(p.as_str()));
                }
                if matched_phrase {
                    h.score *= PHRASE_BOOST;
                }
            }
            let d = &b.docs[e.doc];
            let mut is_stem_or_exact = false;
            // The query names this file: its stem or a folder in its path.
            let stem = d.rel.trim_end_matches(".md").to_lowercase();
            let file_stem = stem.rsplit('/').next().unwrap_or("");
            let (name_boosted, stem_matched) = match_name_boost(&self.tok, q, spec, &d.rel);
            if name_boosted {
                h.score *= NAME_BOOST;
            }
            if stem_matched {
                is_stem_or_exact = true;
            }
            if !d.is_index && q_exact.len() >= 2 {
                if norm_exact(&d.meta.title) == q_exact || norm_exact(file_stem) == q_exact {
                    h.score *= EXACT_MATCH_BOOST;
                    is_stem_or_exact = true;
                }
            }
            if is_stem_or_exact {
                doc_named_or_exact.insert(e.doc, true);
            }
            if d.is_index {
                h.score *= INDEX_PENALTY;
            }
            if d.meta.is_superseded() {
                h.score *= SUPERSEDED_PENALTY;
            } else if d.meta.status.eq_ignore_ascii_case("deprecated") {
                h.score *= DEPRECATED_PENALTY;
            }
        }
        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let mut fscore: FxHashMap<usize, (f32, usize)> = FxHashMap::default();
        let mut doc_best_idf: FxHashMap<usize, f32> = FxHashMap::default();
        let mut doc_union_idf: FxHashMap<usize, FxHashMap<u16, f32>> = FxHashMap::default();
        for h in &hits {
            let e = fscore.entry(h.doc).or_insert((0.0, 0));
            if e.1 == 0 { e.0 = h.score; } else if e.1 == 1 { e.0 += SECOND_SECTION_SHARE * h.score; }
            if let Some(th) = sec_terms.get(&(h.doc, h.sec)) {
                if e.1 == 0 {
                    doc_best_idf.insert(h.doc, th.iter().map(|&(_, idf)| idf).sum());
                }
                let u = doc_union_idf.entry(h.doc).or_default();
                for &(ti, idf) in th {
                    u.entry(ti).and_modify(|cur| *cur = cur.max(idf)).or_insert(idf);
                }
            }
            e.1 += 1;
        }
        let allow_doc_cov = !q.contains('|');
        for (d, v) in fscore.iter_mut() {
            if allow_doc_cov {
                let best_idf = doc_best_idf.get(d).copied().unwrap_or(0.0);
                let union_idf: f32 = doc_union_idf.get(d).map(|m| m.values().sum()).unwrap_or(0.0);
                if union_idf > best_idf {
                    let sec_cov = 0.5 + 0.5 * (best_idf / idf_sum);
                    let doc_cov = 0.5 + 0.5 * (union_idf / idf_sum);
                    v.0 *= (doc_cov / sec_cov).min(DOC_COV_BONUS_MAX);
                }
            }
            v.0 *= self.graph.rank[*d].clamp(0.25, 8.0).powf(PR_ALPHA);
        }
        if let Some(usage) = UsagePrior::load(&b.root) {
            let mut lex_order: Vec<(usize, f32)> = fscore.iter().map(|(&d, &(s, _))| (d, s)).collect();
            lex_order.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.0.cmp(&b.0))
            });
            if let Some(&(top_doc, top_lex)) = lex_order.first() {
                let second_lex = lex_order.get(1).map(|&(_, s)| s).unwrap_or(0.0);
                let denom = top_lex.max(1e-6);
                let anchors: Vec<(&str, f32)> = lex_order
                    .iter()
                    .take(3)
                    .enumerate()
                    .map(|(i, &(d, s))| (b.docs[d].rel.as_str(), (s / denom) / ((i + 1) as f32)))
                    .collect();
                let ctx = usage.prepare_rerank(
                    &anchors,
                    RerankParams {
                        top_lex_score: top_lex,
                        second_lex_score: second_lex,
                        raw_word_count: crate::usage::raw_query_words(q),
                        idf_sum,
                        top_has_name_or_exact: doc_named_or_exact.contains_key(&top_doc),
                    },
                );
                for (d, v) in fscore.iter_mut() {
                    let doc = &b.docs[*d];
                    let suppressed = doc.is_index || doc.meta.is_superseded();
                    v.0 = ctx.score_doc(&doc.rel, v.0, suppressed);
                }
                if !filtered {
                    for (rel, z_score) in ctx.zero_lex_candidates() {
                        if let Ok(di) = b.docs.binary_search_by(|d| d.rel.as_str().cmp(rel)) {
                            if fscore.contains_key(&di) {
                                continue;
                            }
                            let doc = &b.docs[di];
                            if doc.is_index
                                || doc.meta.is_superseded()
                                || doc.meta.status.eq_ignore_ascii_case("deprecated")
                            {
                                continue;
                            }
                            let sec = if doc.sections.is_empty() { usize::MAX } else { 0 };
                            fscore.insert(di, (z_score, 1));
                            hits.push(Hit { doc: di, sec, score: 0.0 });
                        }
                    }
                }
            }
        }
        hits.sort_by(|a, b| {
            let fa = fscore[&a.doc].0; let fb = fscore[&b.doc].0;
            fb.partial_cmp(&fa).unwrap_or(std::cmp::Ordering::Equal).then(a.doc.cmp(&b.doc)).then(b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut per: FxHashMap<usize, usize> = FxHashMap::default();
        let mut out = Vec::new();
        for h in hits {
            let c = per.entry(h.doc).or_insert(0);
            if *c >= per_file {
                continue;
            }
            *c += 1;
            out.push(h);
            if out.len() >= limit {
                break;
            }
        }
        (out, approx)
    }
}

/// How deep the primary ranking is read when a context query is fused with it. The first
/// `limit * 2` hits rank as before; the rest only tell where a context hit stands for the
/// primary query, so a section that matches both is not scored as a context-only hit.
pub const CONTEXT_POOL: usize = 200;

/// Reciprocal-rank fusion of a primary ranking (weight 1.0, its first `limit * 2` hits) with a
/// context ranking (weight 0.45). A context hit that the primary query ranks deeper than that
/// also gets its primary share.
pub fn fuse_context(deep: Vec<Hit>, secondary: Vec<Hit>, limit: usize, per_file: usize) -> Vec<Hit> {
    if secondary.is_empty() {
        return deep.into_iter().take(limit).collect();
    }
    let head = limit * 2;
    let mut fused: FxHashMap<(usize, usize), f32> = FxHashMap::default();
    for (rank, h) in deep.iter().take(head).enumerate() {
        *fused.entry((h.doc, h.sec)).or_insert(0.0) += 1.0 / (10.0 + rank as f32);
    }
    for (rank, h) in secondary.iter().enumerate() {
        *fused.entry((h.doc, h.sec)).or_insert(0.0) += 0.45 / (10.0 + rank as f32);
    }
    for (rank, h) in deep.iter().enumerate().skip(head) {
        if secondary.iter().any(|s| s.doc == h.doc && s.sec == h.sec) {
            *fused.entry((h.doc, h.sec)).or_insert(0.0) += 1.0 / (10.0 + rank as f32);
        }
    }
    let mut file_best: FxHashMap<usize, f32> = FxHashMap::default();
    for ((d, _), s) in &fused {
        let e = file_best.entry(*d).or_insert(0.0);
        *e = e.max(*s);
    }
    let mut v: Vec<Hit> = fused.into_iter().map(|((doc, sec), score)| Hit { doc, sec, score }).collect();
    v.sort_by(|a, c| {
        file_best[&c.doc].partial_cmp(&file_best[&a.doc]).unwrap_or(std::cmp::Ordering::Equal)
            .then(a.doc.cmp(&c.doc))
            .then(c.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut per: FxHashMap<usize, usize> = FxHashMap::default();
    let mut out = Vec::new();
    for h in v {
        let cnt = per.entry(h.doc).or_insert(0);
        if *cnt >= per_file {
            continue;
        }
        *cnt += 1;
        out.push(h);
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// The words of a query that the bundle holds nowhere: every token of the word is absent
/// (`has` says whether a token is in the index). A word with no token (a stopword) is not listed.
pub fn unmatched_words(tok: &Tokenizer, q: &str, has: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in q.split(|c: char| c.is_whitespace() || c == '|') {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        if w.is_empty() || out.iter().any(|o| o.eq_ignore_ascii_case(w)) {
            continue;
        }
        let toks = tok.query_terms(w);
        if !toks.is_empty() && toks.iter().all(|t| !has(t)) {
            out.push(w.to_string());
        }
    }
    out
}

impl Index {
    /// Several phrasings in one call: each query is ranked on its own, then the
    /// rankings are fused by reciprocal rank, so a section found by more phrasings,
    /// or ranked higher by one, comes first. Each section appears once.
    pub fn search_many_fuzzy(&self, b: &Bundle, queries: &[String], limit: usize, per_file: usize) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        let fuzzy = true;
        if queries.len() == 1 {
            return self.search_spec_with_mode(b, &QuerySpec::plain(&queries[0]), limit, per_file, fuzzy);
        }
        let mut fused: FxHashMap<(usize, usize), f32> = FxHashMap::default();
        let mut approx: Vec<(String, Vec<String>)> = Vec::new();
        for q in queries {
            let (qh, qa) = self.search_spec_with_mode(b, &QuerySpec::plain(q), limit * 2, per_file, fuzzy);
            for (qt, ms) in qa {
                if !approx.iter().any(|(x, _)| x == &qt) {
                    approx.push((qt, ms));
                }
            }
            for (rank, h) in qh.iter().enumerate() {
                *fused.entry((h.doc, h.sec)).or_insert(0.0) += 1.0 / (10.0 + rank as f32);
            }
        }
        let mut file_best: FxHashMap<usize, f32> = FxHashMap::default();
        for ((d, _), s) in &fused {
            let e = file_best.entry(*d).or_insert(0.0);
            *e = e.max(*s);
        }
        let mut v: Vec<Hit> = fused.into_iter().map(|((doc, sec), score)| Hit { doc, sec, score }).collect();
        v.sort_by(|a, c| {
            file_best[&c.doc].partial_cmp(&file_best[&a.doc]).unwrap_or(std::cmp::Ordering::Equal)
                .then(a.doc.cmp(&c.doc))
                .then(c.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut per: FxHashMap<usize, usize> = FxHashMap::default();
        let mut out = Vec::new();
        for h in v {
            let c = per.entry(h.doc).or_insert(0);
            if *c >= per_file {
                continue;
            }
            *c += 1;
            out.push(h);
            if out.len() >= limit {
                break;
            }
        }
        (out, approx)
    }

    /// Short-query follow-up context: when the current query has <= 3 content terms
    /// and a previous message `ctx` is supplied, fuse primary hits (1.0) with context
    /// hits (0.45) via reciprocal rank fusion. Ignored for queries with >= 4 terms.
    pub fn search_with_context(&self, b: &Bundle, q: &str, ctx: Option<&str>, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_with_context_mode(b, q, ctx, limit, per_file, false).0
    }

    pub fn search_with_context_fuzzy(&self, b: &Bundle, q: &str, ctx: Option<&str>, limit: usize, per_file: usize) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        self.search_with_context_mode(b, q, ctx, limit, per_file, true)
    }

    pub fn search_files(&self, b: &Bundle, q: &str, limit: usize) -> Vec<FileHit> {
        let hits = self.search(b, q, limit, 1);
        dedup_file_hits(&hits, |d| b.docs[d].rel.clone())
    }

    pub fn search_files_fuzzy(&self, b: &Bundle, q: &str, limit: usize) -> (Vec<FileHit>, Vec<(String, Vec<String>)>) {
        let (hits, approx) = self.search_spec_fuzzy(b, &QuerySpec::plain(q), limit, 1);
        (dedup_file_hits(&hits, |d| b.docs[d].rel.clone()), approx)
    }

    fn search_with_context_mode(&self, b: &Bundle, q: &str, ctx: Option<&str>, limit: usize, per_file: usize, fuzzy: bool) -> (Vec<Hit>, Vec<(String, Vec<String>)>) {
        let Some(c) = ctx.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.search_spec_with_mode(b, &QuerySpec::plain(q), limit, per_file, fuzzy);
        };
        if self.query_terms(q).len() > 3 {
            return self.search_spec_with_mode(b, &QuerySpec::plain(q), limit, per_file, fuzzy);
        }
        let (deep, approx) = self.search_spec_with_mode(b, &QuerySpec::plain(q), (limit * 2).max(CONTEXT_POOL), per_file, fuzzy);
        let secondary = self.search(b, c, limit * 2, per_file);
        (fuse_context(deep, secondary, limit, per_file), approx)
    }

    /// Decisions and architecture concepts linked to the top hits but not among them:
    /// the rules an agent should check before it changes what those hits describe.
    /// Scored by the rank of the hit that links to them (1, 1/2, 1/3), scaled by
    /// the square root of their PageRank. Deprecated ones are left out.
    pub fn related(&self, b: &Bundle, hits: &[Hit], top_files: usize, max: usize) -> Vec<usize> {
        let mut shown: Vec<usize> = Vec::new();
        for h in hits {
            if !shown.contains(&h.doc) {
                shown.push(h.doc);
            }
        }
        let mut cand: FxHashMap<usize, f32> = FxHashMap::default();
        for (rank, d) in shown.iter().take(top_files).enumerate() {
            // Rank-based, not score-based: scores are not comparable across queries.
            let w = 1.0 / (rank as f32 + 1.0);
            for &n in &self.graph.near[*d] {
                if shown.contains(&n)
                    || b.docs[n].meta.status.eq_ignore_ascii_case("deprecated")
                    || b.docs[n].meta.is_superseded()
                {
                    continue;
                }
                if matches!(self.graph.roles[n], Role::Decision | Role::Architecture) {
                    *cand.entry(n).or_insert(0.0) += w * self.graph.rank[n].clamp(0.25, 8.0).powf(0.5);
                }
            }
        }
        let mut v: Vec<(usize, f32)> = cand.into_iter().collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        v.into_iter().take(max).map(|(d, _)| d).collect()
    }

    pub fn n_entries(&self) -> usize {
        self.n_entries
    }
}

/// A one-line snippet: the sentence of the section that holds the most query terms.
pub fn snippet(tok: &Index, d: &Doc, s: Option<&Section>, q: &str, max: usize) -> String {
    let terms = tok.query_terms(q);
    let text = match s {
        Some(s) if !s.body.trim().is_empty() => s.body.clone(),
        _ => d.meta.description.clone(),
    };
    let mut best = (0usize, String::new());
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('|') && l.chars().all(|c| c == '|' || c == '-' || c == ' ' || c == ':') {
            continue;
        }
        let lt = tok.tok.tokens(l);
        let n = terms
            .iter()
            .filter(|t| lt.contains(t) || tok.tok.folded_fallback(t).is_some_and(|f| lt.contains(&f)))
            .count();
        if n > best.0 || best.1.is_empty() {
            best = (n, l.to_string());
        }
    }
    let mut s = best.1;
    if s.chars().count() > max {
        s = s.chars().take(max).collect::<String>() + "…";
    }
    s
}

/// Edge provenance attached to a hit returned by [`expand_hits_epistemic`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViaEdge {
    pub from: String,
    pub kind: &'static str,
    pub direction: &'static str,
}

/// A hit after opt-in 1-hop typed epistemic graph expansion.
#[derive(Debug, Clone)]
pub struct ExpandedHit {
    pub hit: Hit,
    pub base_score: f32,
    pub graph_boost: f32,
    pub graph_expanded: bool,
    pub via_edges: Vec<ViaEdge>,
}

/// Alert surfaced for `SUPERSEDES` or `CONTRADICTS` edges connected to top hits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EpistemicAlert {
    pub kind: &'static str,
    pub source: String,
    pub target: String,
}

fn epistemic_edge_weight(kind: &str) -> f32 {
    match kind {
        "SUPERSEDES" => 0.85,
        "CONTRADICTS" => 0.48,
        "CORROBORATES" => 0.42,
        "EXTENDS" => 0.38,
        "COMPLEMENTS" => 0.28,
        _ => 0.10,
    }
}

fn is_anchor_rel(rel: &str) -> bool {
    let base = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    matches!(
        base.as_str(),
        "index.md" | "log.md" | "purpose.md" | "readme.md" | "agents.md" | "claude.md" | "gemini.md"
    )
}

fn epistemic_priority(kind: &str) -> u8 {
    match kind {
        "SUPERSEDES" => 5,
        "CONTRADICTS" => 4,
        "CORROBORATES" => 3,
        "EXTENDS" => 2,
        "COMPLEMENTS" => 1,
        _ => 0,
    }
}

/// Opt-in 1-hop typed epistemic graph expansion over `base_hits`.
///
/// Leaves all standard BM25 scoring untouched. Promotes active `SUPERSEDES` replacements
/// over deprecated traps, surfaces active `CONTRADICTS` guardrails, and returns
/// deduplicated `EpistemicAlert`s incident to the final hits.
pub const RAW_PENALTY: f32 = 0.7;

/// Pick the best section index in `doc` for `q_terms` (else the first section with a heading,
/// avoiding empty preamble section 0 when possible).
pub fn best_section_for_query(doc: &crate::bundle::Doc, tok: &Tokenizer, q_terms: &[String]) -> usize {
    if doc.sections.is_empty() {
        return usize::MAX;
    }
    let mut best_idx: Option<(usize, usize)> = None;
    for (si, s) in doc.sections.iter().enumerate() {
        let mut hits = 0usize;
        if !q_terms.is_empty() {
            let mut text = s.body.clone();
            if let Some(h) = s.headings.last() {
                text.push(' ');
                text.push_str(h);
            }
            let st: std::collections::HashSet<String> = tok.query_terms(&text).into_iter().collect();
            hits = q_terms.iter().filter(|t| st.contains(*t)).count();
        }
        if hits > 0 {
            if best_idx.is_none_or(|(_, bh)| hits > bh) {
                best_idx = Some((si, hits));
            }
        }
    }
    if let Some((si, _)) = best_idx {
        return si;
    }
    doc.sections
        .iter()
        .position(|s| !s.headings.is_empty())
        .unwrap_or(0)
}

/// True when `doc` satisfies every `QuerySpec` required/excluded term and phrase constraint.
pub fn doc_matches_spec(doc: &crate::bundle::Doc, tok: &Tokenizer, spec: &QuerySpec) -> bool {
    let mut full = format!(
        "{} {} {} {} {}",
        doc.rel,
        doc.meta.title,
        doc.meta.description,
        doc.meta.tags.join(" "),
        doc.meta.aliases.join(" ")
    );
    for s in &doc.sections {
        if let Some(h) = s.headings.last() {
            full.push(' ');
            full.push_str(h);
        }
        full.push(' ');
        full.push_str(&s.body);
    }
    let low = full.to_lowercase();
    let doc_terms: std::collections::HashSet<String> = tok.query_terms(&full).into_iter().collect();
    spec.passes_terms(|t| doc_terms.contains(t)) && spec.passes_raw(&low)
}

/// Filter expanded hits by `QuerySpec`, `include_raw`, and pick a meaningful section for
/// graph-expanded neighbors. Returns `(filtered_hits, skipped_raw_count)`.
pub fn filter_expanded_hits(
    b: &Bundle,
    hits: Vec<ExpandedHit>,
    query_text: &str,
    spec: Option<&QuerySpec>,
    include_raw: bool,
    limit: usize,
) -> (Vec<ExpandedHit>, usize) {
    let tok = Tokenizer::new();
    let q_terms = tok.query_terms(query_text);
    let mut out = Vec::new();
    let mut skipped_raw = 0usize;
    for mut eh in hits {
        let d = &b.docs[eh.hit.doc];
        if !include_raw && crate::bundle::is_raw_rel(&d.rel) {
            skipped_raw += 1;
            continue;
        }
        if let Some(sp) = spec {
            if !doc_matches_spec(d, &tok, sp) {
                continue;
            }
        }
        if eh.graph_expanded {
            eh.hit.sec = best_section_for_query(d, &tok, &q_terms);
        }
        if include_raw && crate::bundle::is_raw_rel(&d.rel) {
            eh.hit.score *= RAW_PENALTY;
        }
        out.push(eh);
        if out.len() >= limit {
            break;
        }
    }
    (out, skipped_raw)
}

pub fn expand_hits_epistemic(
    b: &Bundle,
    base_hits: &[Hit],
    limit: usize,
    per_file: usize,
) -> (Vec<ExpandedHit>, Vec<EpistemicAlert>) {
    expand_hits_epistemic_with_opts(b, base_hits, limit, per_file, false)
}

pub fn expand_hits_epistemic_with_opts(
    b: &Bundle,
    base_hits: &[Hit],
    limit: usize,
    per_file: usize,
    include_raw: bool,
) -> (Vec<ExpandedHit>, Vec<EpistemicAlert>) {
    if base_hits.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let at: FxHashMap<&str, usize> = b.docs.iter().enumerate().map(|(i, d)| (d.rel.as_str(), i)).collect();
    let eligible = |i: usize| {
        let d = &b.docs[i];
        !d.is_index
            && !d.is_log
            && !is_anchor_rel(&d.rel)
            && (include_raw || !crate::bundle::is_raw_rel(&d.rel))
    };
    let is_dep = |i: usize| {
        let m = &b.docs[i].meta;
        m.is_superseded() || m.status.eq_ignore_ascii_case("deprecated")
    };

    // Track strongest typed directed edge per (src, dst) pair.
    let mut directed: FxHashMap<(usize, usize), &'static str> = FxHashMap::default();
    let mut insert_edge = |src: usize, dst: usize, kind: &'static str| {
        if src == dst || !eligible(src) || !eligible(dst) {
            return;
        }
        directed
            .entry((src, dst))
            .and_modify(|cur| {
                if epistemic_priority(kind) > epistemic_priority(cur) {
                    *cur = kind;
                }
            })
            .or_insert(kind);
    };

    for (i, d) in b.docs.iter().enumerate() {
        if !eligible(i) {
            continue;
        }
        if !d.meta.superseded_by.is_empty() {
            if let Some(&rep) = at.get(d.meta.superseded_by.as_str()) {
                // Replacement supersedes deprecated doc.
                insert_edge(rep, i, "SUPERSEDES");
            }
        }
        for (kind, target) in &d.meta.epistemic {
            if let Some(&j) = at.get(target.as_str()) {
                insert_edge(i, j, kind.as_str());
            }
        }
        for l in &d.links {
            if let Some(&j) = at.get(l.as_str()) {
                insert_edge(i, j, "LINKS_TO");
            }
        }
    }

    // Build undirected adjacency list with direction metadata and non-anchor degrees.
    let mut adj: Vec<Vec<(usize, &'static str, &'static str)>> = vec![Vec::new(); b.docs.len()];
    let mut degree: Vec<usize> = vec![0; b.docs.len()];
    let mut typed_degree: Vec<usize> = vec![0; b.docs.len()];
    for (&(src, dst), &kind) in &directed {
        adj[src].push((dst, kind, "outbound"));
        adj[dst].push((src, kind, "inbound"));
        degree[src] += 1;
        degree[dst] += 1;
        if kind != "LINKS_TO" {
            typed_degree[src] += 1;
            typed_degree[dst] += 1;
        }
    }

    // Per-doc base score using the same best + SECOND_SECTION_SHARE rule as BM25 ranking.
    let mut base_doc_score: FxHashMap<usize, (f32, usize)> = FxHashMap::default();
    let mut seed_docs: Vec<(usize, f32)> = Vec::new();
    for h in base_hits {
        if !include_raw && crate::bundle::is_raw_rel(&b.docs[h.doc].rel) {
            continue;
        }
        let entry = base_doc_score.entry(h.doc).or_insert((0.0, 0));
        if entry.1 == 0 {
            entry.0 = h.score;
        } else if entry.1 == 1 {
            entry.0 += SECOND_SECTION_SHARE * h.score;
        }
        entry.1 += 1;
        if eligible(h.doc) && seed_docs.len() < 3 && !seed_docs.iter().any(|(d, _)| *d == h.doc) {
            seed_docs.push((h.doc, h.score));
        }
    }

    let mut contribs: FxHashMap<usize, Vec<f32>> = FxHashMap::default();
    let mut via_map: FxHashMap<usize, Vec<ViaEdge>> = FxHashMap::default();
    let mut promoted_supersedes: std::collections::HashSet<usize> = std::collections::HashSet::new();

    for (rank_idx, (seed_doc, _)) in seed_docs.iter().enumerate() {
        let seed_score = base_doc_score.get(seed_doc).map(|x| x.0).unwrap_or(0.0);
        if seed_score <= 0.0 {
            continue;
        }
        let seed_dep = is_dep(*seed_doc);
        let seed_sup = b.docs[*seed_doc].meta.is_superseded();
        let rank_decay = 1.0 / (1.0 + 0.35 * rank_idx as f32);

        for &(nbr, kind, direction) in &adj[*seed_doc] {
            let nbr_dep = is_dep(nbr);
            let weight = epistemic_edge_weight(kind);
            let mut eff_score = seed_score;
            if kind == "SUPERSEDES" {
                if seed_dep && !nbr_dep {
                    let pen = if seed_sup { SUPERSEDED_PENALTY } else { DEPRECATED_PENALTY };
                    eff_score = seed_score / pen;
                    promoted_supersedes.insert(nbr);
                } else if nbr_dep {
                    continue;
                }
            } else if kind == "CONTRADICTS" && seed_dep && !nbr_dep {
                let pen = if seed_sup { SUPERSEDED_PENALTY } else { DEPRECATED_PENALTY };
                eff_score = seed_score / pen;
            }
            let deg = if kind == "LINKS_TO" { degree[nbr] } else { typed_degree[nbr] };
            let deg_damp = 1.0 / (2.5 + deg.max(1) as f32).log2();
            let mut c = eff_score * weight * rank_decay * deg_damp;
            if nbr_dep {
                let pen = if b.docs[nbr].meta.is_superseded() { SUPERSEDED_PENALTY } else { DEPRECATED_PENALTY };
                c *= pen;
            }
            if c <= 0.0 {
                continue;
            }
            contribs.entry(nbr).or_default().push(c);
            let via = via_map.entry(nbr).or_default();
            let edge = ViaEdge { from: b.docs[*seed_doc].rel.clone(), kind, direction };
            if !via.contains(&edge) {
                via.push(edge);
            }
        }
    }

    // Collect every candidate doc (from base_hits and 1-hop graph reach).
    let mut doc_scores: FxHashMap<usize, (f32, f32, bool)> = FxHashMap::default();
    for (&doc, &(bs, _)) in &base_doc_score {
        doc_scores.insert(doc, (bs, 0.0, false));
    }
    for (nbr, cs) in contribs {
        let mut sorted = cs;
        sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        let boost = sorted[0] + 0.15 * sorted[1..].iter().sum::<f32>();
        if let Some(entry) = doc_scores.get_mut(&nbr) {
            entry.1 = boost;
        } else {
            doc_scores.insert(nbr, (0.0, boost, true));
        }
    }
    // Ensure a promoted active SUPERSEDES replacement strictly beats the deprecated seed it replaces.
    for &rep in &promoted_supersedes {
        let max_dep_score = adj[rep]
            .iter()
            .filter(|&&(nbr, kind, _)| kind == "SUPERSEDES" && is_dep(nbr))
            .filter_map(|&(nbr, _, _)| doc_scores.get(&nbr).map(|x| x.0 + x.1))
            .fold(0.0f32, f32::max);
        if let Some(entry) = doc_scores.get_mut(&rep) {
            let total = entry.0 + entry.1;
            if max_dep_score > 0.0 && total <= max_dep_score {
                entry.1 = (max_dep_score - entry.0) + 0.01;
            }
        }
    }

    let mut doc_order: Vec<(usize, f32, f32, f32, bool)> = doc_scores
        .into_iter()
        .map(|(doc, (bs, gb, exp))| (doc, bs + gb, bs, gb, exp))
        .collect();
    doc_order.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));

    let mut all_hits: Vec<ExpandedHit> = Vec::new();
    let mut seen_docs: std::collections::HashSet<usize> = std::collections::HashSet::new();

    for (doc, total, bs, gb, exp) in doc_order {
        if all_hits.len() >= limit {
            break;
        }
        let via_edges = via_map.remove(&doc).unwrap_or_default();
        if exp {
            let sec = if b.docs[doc].sections.is_empty() { usize::MAX } else { 0 };
            all_hits.push(ExpandedHit {
                hit: Hit { doc, sec, score: total },
                base_score: bs,
                graph_boost: gb,
                graph_expanded: true,
                via_edges,
            });
            seen_docs.insert(doc);
        } else {
            let mut count = 0usize;
            for h in base_hits.iter().filter(|h| h.doc == doc) {
                if count >= per_file || all_hits.len() >= limit {
                    break;
                }
                all_hits.push(ExpandedHit {
                    hit: Hit { doc: h.doc, sec: h.sec, score: if count == 0 { total } else { h.score } },
                    base_score: bs,
                    graph_boost: gb,
                    graph_expanded: false,
                    via_edges: via_edges.clone(),
                });
                count += 1;
            }
            if count > 0 {
                seen_docs.insert(doc);
            }
        }
    }

    let mut alerts: Vec<EpistemicAlert> = Vec::new();
    for &doc in &seen_docs {
        for &(nbr, kind, direction) in &adj[doc] {
            if !matches!(kind, "SUPERSEDES" | "CONTRADICTS") {
                continue;
            }
            let (src, dst) = if direction == "outbound" { (doc, nbr) } else { (nbr, doc) };
            alerts.push(EpistemicAlert {
                kind,
                source: b.docs[src].rel.clone(),
                target: b.docs[dst].rel.clone(),
            });
        }
    }
    alerts.sort();
    alerts.dedup();
    (all_hits, alerts)
}

/// One near-duplicate candidate returned by [`check_duplicate`].
#[derive(Debug, Clone)]
pub struct DupMatch {
    pub path: String,
    pub title: String,
    pub similarity: f32,
    pub bm25_score: f32,
    pub reason: String,
}

/// Pre-authoring near-duplicate check result.
#[derive(Debug, Clone)]
pub struct DuplicateReport {
    pub query: String,
    pub create_safety: &'static str,
    pub matches: Vec<DupMatch>,
}

fn atomic_leaves(text: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let folded = fold_diacritics(&text.to_lowercase());
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut std::collections::HashSet<String>| {
        if cur.is_empty() {
            return;
        }
        let s = std::mem::take(cur);
        if (s.len() >= 2 || s.chars().any(is_cjk_or_hangul)) && !STOP.contains(&s.as_str()) {
            out.insert(s);
        }
    };
    for c in folded.chars() {
        if c.is_alphanumeric() {
            if is_cjk_or_hangul(c) {
                flush(&mut cur, &mut out);
                out.insert(c.to_string());
            } else {
                cur.push(c);
            }
        } else {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn jaccard(a: &std::collections::HashSet<String>, b: &std::collections::HashSet<String>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.iter().filter(|x| b.contains(*x)).count();
    if inter == 0 {
        return 0.0;
    }
    let union = a.len() + b.len() - inter;
    if union == 0 { 0.0 } else { inter as f32 / union as f32 }
}

/// Evaluate a candidate title/topic against all non-index, non-log concepts before authoring.
pub fn check_duplicate(b: &Bundle, ix: &Index, candidate: &str, limit: usize) -> DuplicateReport {
    let cand_norm = norm_exact(candidate);
    let cand_full: std::collections::HashSet<String> = ix.tok.tokens(candidate).into_iter().collect();
    let cand_leaf = atomic_leaves(candidate);
    if cand_norm.is_empty() && cand_full.is_empty() {
        return DuplicateReport {
            query: candidate.to_string(),
            create_safety: "unknown",
            matches: Vec::new(),
        };
    }
    let bm25_by_rel: FxHashMap<String, f32> = ix
        .search_files(b, candidate, b.docs.len().max(1))
        .into_iter()
        .map(|fh| (fh.rel, fh.score))
        .collect();

    let mut evaluated: Vec<(u8, f32, f32, String, String, String, &'static str)> = Vec::new();
    for d in &b.docs {
        if d.is_index || d.is_log || crate::bundle::is_raw_rel(&d.rel) {
            continue;
        }
        let title = d.meta.title.as_str();
        let file_stem = d.rel.rsplit('/').next().unwrap_or(&d.rel).trim_end_matches(".md");
        let mut exact = false;
        let mut best_sim = 0.0f32;
        for target in std::iter::once(title)
            .chain(std::iter::once(file_stem))
            .chain(d.meta.aliases.iter().map(String::as_str))
        {
            let tn = norm_exact(target);
            if !cand_norm.is_empty() && !tn.is_empty() && cand_norm == tn {
                exact = true;
                best_sim = 1.0;
                break;
            }
            let tl = atomic_leaves(target);
            let tf: std::collections::HashSet<String> = ix.tok.tokens(target).into_iter().collect();
            let sim = jaccard(&cand_leaf, &tl).max(jaccard(&cand_full, &tf));
            if sim > best_sim {
                best_sim = sim;
            }
        }
        let combined = format!("{title} {file_stem} {}", d.meta.aliases.join(" "));
        let combined_leaf = atomic_leaves(&combined);
        best_sim = best_sim.max(jaccard(&cand_leaf, &combined_leaf));

        let mut structural_leaf = combined_leaf;
        for s in &d.sections {
            if let Some(h) = s.headings.last() {
                structural_leaf.extend(atomic_leaves(h));
            }
        }
        let coverage = if cand_leaf.is_empty() {
            0.0
        } else {
            cand_leaf.iter().filter(|x| structural_leaf.contains(*x)).count() as f32 / cand_leaf.len() as f32
        };
        let bm25_score = bm25_by_rel.get(&d.rel).copied().unwrap_or(0.0);
        if !exact && best_sim == 0.0 && bm25_score <= 0.0 {
            continue;
        }
        let (tier, tier_rank, reason) = if exact {
            ("exists", 2u8, "exact normalized title/stem/alias match".to_string())
        } else if best_sim >= 0.85 {
            ("exists", 2u8, format!("high title/alias token overlap ({best_sim:.2} >= 0.85)"))
        } else if best_sim >= 0.45 {
            ("probable", 1u8, format!("partial title/alias token overlap ({best_sim:.2} >= 0.45)"))
        } else if cand_leaf.len() >= 2 && bm25_score > 0.0 && coverage >= 0.60 {
            (
                "probable",
                1u8,
                format!("strong BM25 hit ({bm25_score:.2}) with {:.0}% query-token coverage in title/headings/aliases", coverage * 100.0),
            )
        } else {
            ("unknown", 0u8, "low token overlap".to_string())
        };
        let cov_boost = if cand_leaf.len() >= 2 { coverage * 0.85 } else { 0.0 };
        let sim_out = if exact { 1.0 } else { (best_sim.max(cov_boost) * 10_000.0).round() / 10_000.0 };
        evaluated.push((tier_rank, sim_out, (bm25_score * 10_000.0).round() / 10_000.0, d.rel.clone(), d.meta.title.clone(), reason, tier));
    }
    evaluated.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.3.cmp(&b.3))
    });
    let create_safety = evaluated
        .first()
        .map(|e| e.6)
        .filter(|t| matches!(*t, "exists" | "probable"))
        .unwrap_or("unknown");
    let matches = evaluated
        .into_iter()
        .take(limit.max(1))
        .map(|(_, similarity, bm25_score, path, title, reason, _)| DupMatch { path, title, similarity, bm25_score, reason })
        .collect();
    DuplicateReport { query: candidate.to_string(), create_safety, matches }
}

#[cfg(test)]
mod fuzzy_i18n_tests {
    use super::*;

    #[test]
    fn dl1_handles_substitutions_transpositions_and_indels() {
        assert!(damerau_levenshtein_le1("okfcahce", "okfcache")); // transposition
        assert!(damerau_levenshtein_le1("rankign", "ranking")); // transposition
        assert!(damerau_levenshtein_le1("deicision", "decision")); // insertion
        assert!(damerau_levenshtein_le1("worktre", "worktree")); // deletion
        assert!(damerau_levenshtein_le1("okfcacbe", "okfcache")); // substitution
        assert!(!damerau_levenshtein_le1("okfcache", "okfcache")); // exact != le1
        assert!(!damerau_levenshtein_le1("abcdef", "abxyef")); // d=2
        assert!(!damerau_levenshtein_le1("hóa", "hoa")); // non-ASCII ignored
    }

    #[test]
    fn compound_stem_and_multilingual_cjk_hangul_tokens() {
        let tok = Tokenizer::new();
        // stat-validated indexes `statvalidated`; query `statvalidated` stems to `statvalid`,
        // which matches `statvalidated` via OOV prefix expansion in `okf find`.
        let doc_toks = tok.tokens("stat-validated");
        assert!(doc_toks.contains(&"statvalidated".to_string()), "{doc_toks:?}");
        let q_toks = tok.query_terms("statvalidated");
        assert_eq!(q_toks, vec!["statvalid".to_string()]);
        assert!("statvalidated".starts_with(&q_toks[0]));

        // Bidirectional Vietnamese: folded_fallback converts marked query terms
        let vi_q = tok.query_terms("hóa đơn");
        assert_eq!(tok.folded_fallback(&vi_q[0]).as_deref(), Some("hoa"));
        assert_eq!(tok.folded_fallback(&vi_q[1]).as_deref(), Some("don"));

        // Chinese, Japanese, Korean bigrams + 1-char CJK + mixed ASCII/CJK + count parity
        for sample in ["全文搜索算法", "日本語テスト", "인증을 처리한다", "okf全文搜索", "表"] {
            let base = tok.tokens_base(sample);
            assert_eq!(tok.count(sample), base.len(), "count mismatch on {sample:?}: {base:?}");
        }
        assert!(tok.tokens("全文搜索算法").contains(&"搜索".to_string()));
        assert!(tok.tokens("日本語テスト").contains(&"テス".to_string()));
        assert!(tok.tokens("인증을 처리한다").contains(&"인증".to_string()));
        assert_eq!(tok.tokens("表"), vec!["表".to_string()]);
    }

    #[test]
    fn rrf_fuse_rewards_agreement_and_keeps_both_scores() {
        let fused = rrf_fuse(&[("a", 0.9), ("c", 0.7)], &[("c", 8.0), ("b", 5.0)], 60.0, 3);
        assert_eq!(fused[0].0, "c");
        assert_eq!(fused[0].1.primary, Some(0.7));
        assert_eq!(fused[0].1.secondary, Some(8.0));
        assert_eq!(fused.len(), 3);
    }

    #[test]
    fn match_name_boost_prevents_entity_hijack_but_keeps_short_grep_and_weighted() {
        let tok = Tokenizer::new();
        let plain_long = QuerySpec::plain("How do I enforce mandatory partition filters on BigQuery event tables?");
        assert_eq!(match_name_boost(&tok, &plain_long.text, &plain_long, "wiki/entities/BigQuery.md"), (false, false));

        // Multi-word stem named inside a long sentence still boosts.
        let named_multi = QuerySpec::plain("What IAM permissions are required by the BigQuery Partition Pruning Check?");
        assert_eq!(
            match_name_boost(&tok, &named_multi.text, &named_multi, "wiki/concepts/BigQuery Partition Pruning Check.md"),
            (true, true)
        );

        // Short query and multi-alternative grep query keep exact stem boost.
        let short_q = QuerySpec::plain("BigQuery partition");
        assert_eq!(match_name_boost(&tok, &short_q.text, &short_q, "wiki/entities/BigQuery.md"), (true, true));
        let grep_q = QuerySpec::plain("auth|billing|sessions|tokens|bigquery");
        assert_eq!(match_name_boost(&tok, &grep_q.text, &grep_q, "wiki/entities/BigQuery.md"), (true, true));

        // Explicitly weighted term in --query keeps single-word stem boost even on long queries.
        let weighted = QuerySpec::parse(&tok, "bigquery^3 how do i enforce mandatory partition filters on event tables").unwrap();
        assert_eq!(match_name_boost(&tok, &weighted.text, &weighted, "wiki/entities/BigQuery.md"), (true, true));
    }
}
