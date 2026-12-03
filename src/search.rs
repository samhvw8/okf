//! Ranked section search: BM25 over sections, with each file's title,
//! description, tags and path folded into every one of its sections.

use crate::bundle::{Bundle, Doc, Section};
use crate::graph::{Graph, Role};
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
                    if emit_folded && !joined.is_ascii() {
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
                if p.is_empty() || STOP.contains(&p.as_str()) {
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
                if p.is_empty() || STOP.contains(&p.as_str()) {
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
                && ((c.is_uppercase() && cs[i - 1].is_lowercase())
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

#[derive(Clone)]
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
#[derive(Clone, Debug, Default)]
pub struct QuerySpec {
    /// The words that rank, without the syntax: what the scorer, the snippets and the
    /// unmatched-word line read.
    pub text: String,
    /// Stemmed token to weight; a token not listed weighs 1.0.
    weights: FxHashMap<String, f32>,
    /// Each group is the tokens of one word piece: a hit must hold every group.
    must: Vec<Vec<String>>,
    /// Each excluded word is its pieces: a hit that holds every piece of one is dropped.
    must_not: Vec<Vec<Vec<String>>>,
    /// Lowercased phrases the hit's text must hold.
    phrases: Vec<String>,
    /// Lowercased phrases the hit's text must not hold.
    not_phrases: Vec<String>,
    /// The filters as written (`+pkce`, `-jwt`, `"a b"`), for messages.
    pub filters: Vec<String>,
}

/// True when an entry holds the word piece these tokens came from: a single token must be
/// there; a compound (`task-lifecycle`) is there as its joined form or as all of its parts.
fn holds(toks: &[String], has: &impl Fn(&str) -> bool) -> bool {
    match toks {
        [] => false,
        [t] => has(t),
        _ => {
            let joined = toks.iter().max_by_key(|t| t.chars().count()).expect("not empty");
            has(joined) || toks.iter().filter(|t| *t != joined).all(|t| has(t))
        }
    }
}

/// The token groups of a word, one per piece the tokenizer splits it into (`a.b` is 2 pieces).
fn word_groups(tok: &Tokenizer, word: &str) -> Vec<Vec<String>> {
    word.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .map(|piece| tok.query_terms(piece))
        .filter(|g| !g.is_empty())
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
                for t in groups.iter().flatten() {
                    let e = spec.weights.entry(t.clone()).or_insert(w);
                    *e = e.max(w);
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
        let mut v: Vec<&str> = self.must.iter().flatten().chain(self.must_not.iter().flatten().flatten()).map(String::as_str).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The `+word` and `-word` filters (and the words of a required phrase) on one entry;
    /// `has` says if the entry holds a token.
    pub fn passes_terms(&self, has: impl Fn(&str) -> bool) -> bool {
        self.must.iter().all(|g| holds(g, &has)) && !self.must_not.iter().any(|w| w.iter().all(|g| holds(g, &has)))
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
        let n = terms.iter().filter(|t| lt.contains(t)).count();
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
        unmatched_words(&self.tok, q, |t| self.df.get(t).is_some_and(|n| *n > 0))
    }

    pub fn search(&self, b: &Bundle, q: &str, limit: usize, per_file: usize) -> Vec<Hit> {
        self.search_spec(b, &QuerySpec::plain(q), limit, per_file)
    }

    /// `search` for a parsed `--query`: a term's weight multiplies its IDF (in the score and
    /// in the coverage factor), and an entry that fails a filter is not a hit. A plain spec
    /// (weight 1.0, no filter) gives the same floats as before.
    pub fn search_spec(&self, b: &Bundle, spec: &QuerySpec, limit: usize, per_file: usize) -> Vec<Hit> {
        let q = spec.text.as_str();
        let filtered = spec.has_filters();
        let terms = self.query_terms(q);
        if terms.is_empty() {
            return vec![];
        }
        let n = self.n_entries as f32;
        let idf: Vec<f32> = terms
            .iter()
            .map(|t| {
                let df = *self.df.get(t).unwrap_or(&0) as f32;
                ((n - df + 0.5) / (df + 0.5) + 1.0).ln() * spec.weight(t)
            })
            .collect();
        let idf_sum: f32 = idf.iter().sum::<f32>().max(1e-6);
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
        let name_alts: Vec<String> = q
            .split(|c: char| c == '|' || c.is_whitespace())
            .map(|a| crate::bundle::slugify(a.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')).replace('_', "-"))
            .filter(|a| a.len() >= 3)
            .collect();
        let q_exact = norm_exact(q);
        let mut hits: Vec<Hit> = Vec::new();
        for e in &self.entries {
            let mut s = 0.0;
            let mut matched_idf = 0.0;
            let mut matched = 0;
            let mut own_matched = false;
            let norm = K1 * (1.0 - B + B * e.len / self.avglen);
            for (ti, t) in terms.iter().enumerate() {
                if let Some(&raw_f) = e.tf.get(t) {
                    if raw_f > 0.0 {
                        own_matched = true;
                    }
                    let f = raw_f.abs();
                    s += idf[ti] * f * (K1 + 1.0) / (f + norm);
                    matched_idf += idf[ti];
                    matched += 1;
                }
            }
            if matched == 0 {
                continue;
            }
            if filtered && !(spec.passes_terms(|t| e.tf.contains_key(t)) && spec.passes_raw(&e.raw)) {
                continue;
            }
            // Reward covering the query, not repeating one word of it.
            s *= 0.5 + 0.5 * (matched_idf / idf_sum);
            if !own_matched && e.sec != usize::MAX {
                s *= META_ONLY_SEC_PENALTY;
            }
            if !phrases.is_empty() {
                let mut matched_phrase = phrases.iter().any(|p| e.raw.contains(p.as_str()));
                if !matched_phrase && !e.raw.is_ascii() && phrases.iter().any(|p| p.is_ascii()) {
                    let folded_raw = fold_diacritics(&e.raw);
                    matched_phrase = phrases.iter().any(|p| p.is_ascii() && folded_raw.contains(p.as_str()));
                }
                if matched_phrase {
                    s *= PHRASE_BOOST;
                }
            }
            let d = &b.docs[e.doc];
            // The query names this file: its stem or a folder in its path.
            let stem = d.rel.trim_end_matches(".md").to_lowercase();
            if name_alts.iter().any(|a| stem.rsplit('/').next() == Some(a.as_str()) || stem.split('/').any(|seg| seg == a)) {
                s *= NAME_BOOST;
            }
            if !d.is_index && q_exact.len() >= 2 {
                let file_stem = stem.rsplit('/').next().unwrap_or("");
                if norm_exact(&d.meta.title) == q_exact || norm_exact(file_stem) == q_exact {
                    s *= EXACT_MATCH_BOOST;
                }
            }
            if d.is_index {
                s *= INDEX_PENALTY;
            }
            if d.meta.is_superseded() {
                s *= SUPERSEDED_PENALTY;
            } else if d.meta.status.eq_ignore_ascii_case("deprecated") {
                s *= 0.7;
            }
            hits.push(Hit { doc: e.doc, sec: e.sec, score: s });
        }
        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        // A file's score is its best section plus a share of its second best, so a file
        // about the topic beats a file with one stray mention. Sections keep their order
        // inside the file; files are ordered by file score.
        let mut fscore: FxHashMap<usize, (f32, usize)> = FxHashMap::default();
        for h in &hits {
            let e = fscore.entry(h.doc).or_insert((0.0, 0));
            if e.1 == 0 { e.0 = h.score; } else if e.1 == 1 { e.0 += SECOND_SECTION_SHARE * h.score; }
            e.1 += 1;
        }
        // A static PageRank prior: concepts many others link to rank a little higher.
        for (d, v) in fscore.iter_mut() {
            v.0 *= self.graph.rank[*d].clamp(0.25, 8.0).powf(PR_ALPHA);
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
        out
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
    pub fn search_many(&self, b: &Bundle, queries: &[String], limit: usize, per_file: usize) -> Vec<Hit> {
        if queries.len() == 1 {
            return self.search(b, &queries[0], limit, per_file);
        }
        let mut fused: FxHashMap<(usize, usize), f32> = FxHashMap::default();
        for q in queries {
            for (rank, h) in self.search(b, q, limit * 2, per_file).iter().enumerate() {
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
        out
    }

    /// Short-query follow-up context: when the current query has <= 3 content terms
    /// and a previous message `ctx` is supplied, fuse primary hits (1.0) with context
    /// hits (0.45) via reciprocal rank fusion. Ignored for queries with >= 4 terms.
    pub fn search_with_context(&self, b: &Bundle, q: &str, ctx: Option<&str>, limit: usize, per_file: usize) -> Vec<Hit> {
        let Some(c) = ctx.map(str::trim).filter(|s| !s.is_empty()) else {
            return self.search(b, q, limit, per_file);
        };
        if self.query_terms(q).len() > 3 {
            return self.search(b, q, limit, per_file);
        }
        let deep = self.search(b, q, (limit * 2).max(CONTEXT_POOL), per_file);
        let secondary = self.search(b, c, limit * 2, per_file);
        fuse_context(deep, secondary, limit, per_file)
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
        let n = terms.iter().filter(|t| lt.contains(t)).count();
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
