//! Bounded per-bundle usage log (`.okfcache/usage.log`) and usage-prior scoring.
//!
//! Updated silently on `okf show`; read on `okf find` and hook retrieval.
//! Opt out completely with `OKF_NO_USAGE=1`.

use rustc_hash::{FxHashMap, FxHashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const USAGE_LOG_FILE: &str = "usage.log";
/// Hard upper bound on `.okfcache/usage.log` size (strictly under 16 KB).
pub const MAX_LOG_BYTES: usize = 12 * 1024;
/// Target tail size kept after compaction.
pub const COMPACT_TARGET_BYTES: usize = 8 * 1024;
/// Maximum number of recent events parsed on read.
const MAX_EVENTS: usize = 256;

/// Fast working-set decay per event step (sharp spike on age=0..2).
const FAST_STEP_DECAY: f32 = 0.38;
/// Slow session/bundle memory decay per event step.
const SLOW_STEP_DECAY: f32 = 0.88;
/// Share of fast vs slow recency component.
const FAST_SHARE: f32 = 0.78;
/// Co-access event decay per step.
const CO_STEP_DECAY: f32 = 0.94;
/// Adjacent-event co-access relative weight vs same-invocation co-access (1.0).
const CO_ADJACENT_WEIGHT: f32 = 0.45;
/// Wall-clock half-life (72 hours): fades stale sessions over days while staying
/// responsive within a working session.
const HALF_LIFE_SECS: f32 = 72.0 * 3600.0;

/// Usage weights in normalized lexical-score space (high vs low lexical density).
const W_REC_HIGH_DENSITY: f32 = 0.22;
const W_REC_LOW_DENSITY: f32 = 1.35;
const W_CO_HIGH_DENSITY: f32 = 0.16;
const W_CO_LOW_DENSITY: f32 = 0.35;
/// Midpoint of `top_lex_score / raw_query_words`: crisp targeted queries carry
/// high lexical score per raw query word (>= 2.5), while conversational/vague
/// prompts carry stopwords and filler (<= 1.2).
const PER_WORD_MID: f32 = 1.8;
/// Dimensionless IDF-normalized density threshold for short (<= 3 raw words) lookups,
/// protecting crisp targeted searches in small bundles where raw BM25 IDF is compressed.
const SHORT_LOOKUP_MAX_WORDS: usize = 3;
const SHORT_IDF_DENSITY_MID: f32 = 0.85;
/// Soft damper on high absolute lexical scores (rich detailed prompts).
const LEX_STRENGTH_DAMP: f32 = 80.0;
/// Cold-topic guard multiplier on recency when the top lexical hit directly matches
/// the file stem or exact title.
const NAME_GUARD_FACTOR: f32 = 0.45;
/// Guard multiplier on recency when lexical rank 1 beats rank 2 by >= 2.0x.
const MARGIN_GUARD_RATIO: f32 = 2.0;
const MARGIN_GUARD_FACTOR: f32 = 0.65;
/// Maximum score for a zero-lexical working-set candidate on crisp/named/high-margin queries
/// (strictly < 1.0 so it never outranks lexical rank 1).
const ZERO_LEX_CAP_GUARDED: f32 = 0.55;
/// Maximum score for an active working-set zero-lexical candidate on diffuse/vague prompts.
const ZERO_LEX_CAP_DIFFUSE: f32 = 1.15;
/// Cap for non-immediate zero-lexical candidates (`recency < 0.40`) on diffuse prompts.
const ZERO_LEX_CAP_STALE: f32 = 0.82;
/// Minimum zero-lexical prior score required to surface a working-set candidate.
const ZERO_LEX_MIN_SCORE: f32 = 0.18;
/// Minimum query term count to surface working-set docs when lexical search returns 0 hits
/// (keeps short 1-3 word `okf find nonexistent` queries returning empty / log fallback).
pub const ZERO_HIT_MIN_TERMS: usize = 4;
const ZERO_HIT_MIN_RECENCY: f32 = 0.35;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

// --- Standalone xxh64 & cache dir helpers (leaf module, zero crate cycles) ---

const P1: u64 = 0x9E37_79B1_85EB_CA87;
const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const P3: u64 = 0x1656_67B1_9E37_79F9;
const P4: u64 = 0x85EB_CA77_C2B2_AE63;
const P5: u64 = 0x27D4_EB2F_1656_67C5;

#[inline]
fn xxh64_round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(P2))
        .rotate_left(31)
        .wrapping_mul(P1)
}

#[inline]
fn xxh64_merge(acc: u64, val: u64) -> u64 {
    let v = xxh64_round(0, val);
    (acc ^ v).wrapping_mul(P1).wrapping_add(P4)
}

pub fn xxh64(data: &[u8], seed: u64) -> u64 {
    let len = data.len();
    let mut i = 0usize;
    let mut h: u64 = if len >= 32 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while i + 32 <= len {
            v1 = xxh64_round(v1, u64::from_le_bytes(data[i..i + 8].try_into().unwrap()));
            v2 = xxh64_round(v2, u64::from_le_bytes(data[i + 8..i + 16].try_into().unwrap()));
            v3 = xxh64_round(v3, u64::from_le_bytes(data[i + 16..i + 24].try_into().unwrap()));
            v4 = xxh64_round(v4, u64::from_le_bytes(data[i + 24..i + 32].try_into().unwrap()));
            i += 32;
        }
        let mut h = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        h = xxh64_merge(h, v1);
        h = xxh64_merge(h, v2);
        h = xxh64_merge(h, v3);
        h = xxh64_merge(h, v4);
        h
    } else {
        seed.wrapping_add(P5)
    };
    h = h.wrapping_add(len as u64);
    while i + 8 <= len {
        let k1 = xxh64_round(0, u64::from_le_bytes(data[i..i + 8].try_into().unwrap()));
        h ^= k1;
        h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        i += 8;
    }
    if i + 4 <= len {
        let v = u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as u64;
        h ^= v.wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        i += 4;
    }
    while i < len {
        h ^= (data[i] as u64).wrapping_mul(P5);
        h = h.rotate_left(11).wrapping_mul(P1);
        i += 1;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^= h >> 32;
    h
}

pub fn cache_dir(bundle_root: &Path) -> PathBuf {
    if let Ok(d) = std::env::var("OKF_CACHE_DIR") {
        let trimmed = d.trim();
        if !trimmed.is_empty() {
            let abs = std::fs::canonicalize(bundle_root).unwrap_or_else(|_| bundle_root.to_path_buf());
            let h = xxh64(abs.to_string_lossy().as_bytes(), 0);
            return PathBuf::from(trimmed).join(format!("{h:016x}"));
        }
    }
    bundle_root.join(".okfcache")
}

pub(crate) fn ensure_cache_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let gi = dir.join(".gitignore");
    if !gi.exists() {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".tmp.gi.{}.{}", std::process::id(), seq));
        if std::fs::write(&tmp, "*\n").is_ok() {
            let _ = std::fs::rename(&tmp, &gi);
        }
    }
    Ok(())
}

pub(crate) fn atomic_write(dir: &Path, path: &Path, bytes: &[u8]) {
    if ensure_cache_dir(dir).is_err() {
        return;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".tmp.{}.{}", std::process::id(), seq));
    if std::fs::write(&tmp, bytes).is_ok() {
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn enabled() -> bool {
    std::env::var("OKF_NO_USAGE").ok().as_deref() != Some("1")
}

pub fn log_path(bundle_root: &Path) -> PathBuf {
    cache_dir(bundle_root).join(USAGE_LOG_FILE)
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_trackable_rel(rel: &str) -> bool {
    if rel.is_empty()
        || rel.contains('\t')
        || rel.contains('\n')
        || rel.contains('\r')
        || rel.starts_with('/')
    {
        return false;
    }
    let base = rel.rsplit('/').next().unwrap_or(rel);
    !base.eq_ignore_ascii_case("index.md") && !base.eq_ignore_ascii_case("log.md")
}

/// Record one or more concept paths shown in a single `okf show` invocation.
/// Silently ignores all I/O errors (e.g. read-only bundle folders).
pub fn record_shows(bundle_root: &Path, rels: &[&str]) {
    if !enabled() || rels.is_empty() {
        return;
    }
    record_shows_at(bundle_root, rels, now_unix_secs());
}

/// Internal timestamped recorder (exposed for deterministic unit tests).
pub(crate) fn record_shows_at(bundle_root: &Path, rels: &[&str], ts: u64) {
    let mut clean: Vec<String> = Vec::with_capacity(rels.len());
    let mut seen: FxHashSet<String> = FxHashSet::default();
    for r in rels {
        let norm = r.replace('\\', "/");
        let norm = norm.trim_start_matches("./");
        if is_trackable_rel(norm) && seen.insert(norm.to_string()) {
            clean.push(norm.to_string());
        }
    }
    if clean.is_empty() {
        return;
    }
    let dir = cache_dir(bundle_root);
    if ensure_cache_dir(&dir).is_err() {
        return;
    }
    let path = dir.join(USAGE_LOG_FILE);
    let mut line = String::with_capacity(16 + clean.iter().map(|s| s.len() + 1).sum::<usize>());
    line.push_str(&ts.to_string());
    for rel in &clean {
        line.push('\t');
        line.push_str(rel);
    }
    line.push('\n');
    let line_bytes = line.as_bytes();
    if line_bytes.len() > COMPACT_TARGET_BYTES {
        return;
    }

    let cur_len = std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0);
    if cur_len + line_bytes.len() <= MAX_LOG_BYTES {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(line_bytes);
        }
        return;
    }

    // Ring/tail compaction: keep newest complete lines fitting within COMPACT_TARGET_BYTES.
    let mut buf = std::fs::read(&path).unwrap_or_default();
    if !buf.is_empty() && !buf.ends_with(b"\n") {
        buf.push(b'\n');
    }
    buf.extend_from_slice(line_bytes);
    let compacted = compact_tail(&buf, COMPACT_TARGET_BYTES);
    atomic_write(&dir, &path, compacted);
}

fn compact_tail(bytes: &[u8], target: usize) -> &[u8] {
    if bytes.len() <= target {
        return bytes;
    }
    let start = bytes.len() - target;
    if let Some(pos) = bytes[start..].iter().position(|&b| b == b'\n') {
        let next = start + pos + 1;
        if next < bytes.len() {
            return &bytes[next..];
        }
    }
    let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if let Some(pos) = trimmed.iter().rposition(|&b| b == b'\n') {
        &bytes[pos + 1..]
    } else {
        bytes
    }
}

struct UsageEvent {
    co_weight: f32,
    rels: Vec<String>,
}

pub struct UsagePrior {
    recency: FxHashMap<String, f32>,
    events: Vec<UsageEvent>,
}

/// Count raw alphanumeric word tokens (len >= 2, preserving stopwords) in a query.
/// Stopwords and filler words naturally dilute `top_lex_score / raw_query_words`
/// for conversational prompts while keeping targeted lookups high-density.
pub fn raw_query_words(q: &str) -> usize {
    let mut count = 0usize;
    let mut cur_len = 0usize;
    for c in q.chars() {
        if c.is_alphanumeric() || c == '_' {
            cur_len += 1;
        } else {
            if cur_len >= 2 {
                count += 1;
            }
            cur_len = 0;
        }
    }
    if cur_len >= 2 {
        count += 1;
    }
    count.max(1)
}

pub struct RerankParams {
    pub top_lex_score: f32,
    pub second_lex_score: f32,
    pub raw_word_count: usize,
    pub idf_sum: f32,
    pub top_has_name_or_exact: bool,
}

pub struct RerankContext<'a> {
    prior: &'a UsagePrior,
    coaccess: FxHashMap<&'a str, f32>,
    denom: f32,
    w_rec: f32,
    w_co: f32,
    guarded: bool,
}

impl<'a> RerankContext<'a> {
    #[inline]
    pub fn bonus(&self, rel: &str, suppressed: bool) -> f32 {
        if suppressed {
            return 0.0;
        }
        let r = self.prior.recency.get(rel).copied().unwrap_or(0.0);
        let c = self.coaccess.get(rel).copied().unwrap_or(0.0);
        self.w_rec * r + self.w_co * c
    }

    #[inline]
    pub fn score_doc(&self, rel: &str, lex_score: f32, suppressed: bool) -> f32 {
        (lex_score / self.denom) + self.bonus(rel, suppressed)
    }

    /// Working-set candidates (recency or co-access) that had no lexical match.
    /// Strictly capped below lexical rank 1 (`1.0`) whenever the query is crisp, named,
    /// or has a strong lexical margin.
    pub fn zero_lex_candidates(&self) -> Vec<(&'a str, f32)> {
        let mut out: Vec<(&'a str, f32)> = Vec::new();
        for (rel, &r) in &self.prior.recency {
            let c = self.coaccess.get(rel.as_str()).copied().unwrap_or(0.0);
            let mut s = self.w_rec * r + self.w_co * c;
            let cap = if self.guarded {
                s *= 0.80;
                ZERO_LEX_CAP_GUARDED
            } else if r >= 0.40 {
                ZERO_LEX_CAP_DIFFUSE
            } else {
                ZERO_LEX_CAP_STALE
            };
            let s = s.min(cap);
            if s > ZERO_LEX_MIN_SCORE {
                out.push((rel.as_str(), s));
            }
        }
        for (&rel, &c) in &self.coaccess {
            if self.prior.recency.contains_key(rel) {
                continue;
            }
            let mut s = self.w_co * c;
            let cap = if self.guarded {
                s *= 0.80;
                ZERO_LEX_CAP_GUARDED
            } else {
                ZERO_LEX_CAP_STALE
            };
            let s = s.min(cap);
            if s > ZERO_LEX_MIN_SCORE {
                out.push((rel, s));
            }
        }
        out.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(b.0))
        });
        out
    }
}

impl UsagePrior {
    /// Load `.okfcache/usage.log` for `bundle_root`. Returns `None` when disabled,
    /// missing, unreadable, or empty (zero work on static bundles without usage logs).
    pub fn load(bundle_root: &Path) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let path = log_path(bundle_root);
        let bytes = std::fs::read(&path).ok()?;
        if bytes.is_empty() {
            return None;
        }
        Self::parse(&bytes, now_unix_secs())
    }

    pub(crate) fn parse(bytes: &[u8], now: u64) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut raw_events: Vec<(u64, Vec<&str>)> = Vec::new();
        for line in text.lines() {
            let mut parts = line.split('\t');
            let Some(ts_str) = parts.next() else {
                continue;
            };
            let Ok(ts) = ts_str.trim().parse::<u64>() else {
                continue;
            };
            let mut rels: Vec<&str> = Vec::new();
            for p in parts {
                let p = p.trim();
                if is_trackable_rel(p) && !rels.contains(&p) {
                    rels.push(p);
                }
            }
            if !rels.is_empty() {
                raw_events.push((ts, rels));
            }
        }
        if raw_events.is_empty() {
            return None;
        }
        let start = raw_events.len().saturating_sub(MAX_EVENTS);
        let slice = &raw_events[start..];
        let n = slice.len();

        let mut rec_fast: FxHashMap<&str, f32> = FxHashMap::default();
        let mut rec_slow: FxHashMap<&str, f32> = FxHashMap::default();
        let mut events: Vec<UsageEvent> = Vec::with_capacity(n);

        for (idx, (ts, rels)) in slice.iter().enumerate() {
            let age_steps = (n - 1 - idx) as f32;
            let age_secs = now.saturating_sub(*ts) as f32;
            let time_decay = 0.5_f32.powf(age_secs / HALF_LIFE_SECS);
            let wf = FAST_STEP_DECAY.powf(age_steps) * time_decay;
            let ws = SLOW_STEP_DECAY.powf(age_steps) * time_decay;
            let co_w = CO_STEP_DECAY.powf(age_steps) * time_decay;

            for &rel in rels {
                if wf > 1e-6 {
                    let e = rec_fast.entry(rel).or_insert(0.0);
                    if wf > *e {
                        *e = wf + 0.15 * *e;
                    } else {
                        *e += 0.15 * wf;
                    }
                }
                if ws > 1e-6 {
                    *rec_slow.entry(rel).or_insert(0.0) += ws;
                }
            }
            if co_w > 1e-5 {
                events.push(UsageEvent {
                    co_weight: co_w,
                    rels: rels.iter().map(|s| (*s).to_string()).collect(),
                });
            }
        }

        let mut recency: FxHashMap<String, f32> =
            FxHashMap::with_capacity_and_hasher(rec_slow.len().max(rec_fast.len()), Default::default());
        for (&rel, &rs_raw) in &rec_slow {
            let rf_raw = rec_fast.get(rel).copied().unwrap_or(0.0);
            let rf = rf_raw.min(1.15) / 1.15;
            let rs = 1.0 - (-0.45 * rs_raw).exp();
            let val = (FAST_SHARE * rf + (1.0 - FAST_SHARE) * rs).clamp(0.0, 1.0);
            if val > 1e-5 {
                recency.insert(rel.to_string(), val);
            }
        }
        for (&rel, &rf_raw) in &rec_fast {
            if !recency.contains_key(rel) {
                let rf = rf_raw.min(1.15) / 1.15;
                let val = (FAST_SHARE * rf).clamp(0.0, 1.0);
                if val > 1e-5 {
                    recency.insert(rel.to_string(), val);
                }
            }
        }
        if recency.is_empty() {
            return None;
        }
        Some(Self { recency, events })
    }

    /// Build query-conditioned rerank context from up to 3 top lexical anchors
    /// (`(rel, normalized_anchor_weight)`).
    pub fn prepare_rerank<'a>(
        &'a self,
        anchors: &[(&str, f32)],
        params: RerankParams,
    ) -> RerankContext<'a> {
        let mut co_raw: FxHashMap<&'a str, f32> = FxHashMap::default();
        if !anchors.is_empty() && !self.events.is_empty() {
            let anchor_w = |rel: &str| -> f32 {
                for &(a, w) in anchors {
                    if a == rel {
                        return w;
                    }
                }
                0.0
            };
            let n = self.events.len();
            for i in 0..n {
                let ev = &self.events[i];
                let tw = ev.co_weight;
                // Same-invocation co-access
                for a in &ev.rels {
                    let aw = anchor_w(a);
                    if aw > 0.0 {
                        let contrib = aw * tw;
                        for b in &ev.rels {
                            if b != a {
                                *co_raw.entry(b.as_str()).or_insert(0.0) += contrib;
                            }
                        }
                    }
                }
                // Adjacent-event co-access (1 step apart)
                if i + 1 < n {
                    let ev2 = &self.events[i + 1];
                    let dw = tw * CO_ADJACENT_WEIGHT;
                    for a in &ev.rels {
                        let aw = anchor_w(a);
                        if aw > 0.0 {
                            let contrib = aw * dw;
                            for b in &ev2.rels {
                                if b != a {
                                    *co_raw.entry(b.as_str()).or_insert(0.0) += contrib;
                                }
                            }
                        }
                    }
                    for a in &ev2.rels {
                        let aw = anchor_w(a);
                        if aw > 0.0 {
                            let contrib = aw * dw;
                            for b in &ev.rels {
                                if b != a {
                                    *co_raw.entry(b.as_str()).or_insert(0.0) += contrib;
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut coaccess: FxHashMap<&'a str, f32> =
            FxHashMap::with_capacity_and_hasher(co_raw.len(), Default::default());
        for (rel, v) in co_raw {
            let sat = (1.0 - (-0.9 * v).exp()).clamp(0.0, 1.0);
            if sat > 1e-5 {
                coaccess.insert(rel, sat);
            }
        }

        let top_s = params.top_lex_score.max(0.0);
        let qn = params.raw_word_count.max(1) as f32;
        let per_word = top_s / qn;
        let mut low_density = if params.raw_word_count <= SHORT_LOOKUP_MAX_WORDS {
            // Short 1-3 word lookups: use bundle-size-invariant IDF density so small bundles
            // (compressed ln(N)) stay guarded on crisp topic lookups.
            let idf_density = top_s / params.idf_sum.max(1e-6);
            let d_idf = 1.0 / (1.0 + (idf_density / SHORT_IDF_DENSITY_MID).powi(3));
            let d_word = 1.0 / (1.0 + (per_word / PER_WORD_MID).powi(3));
            d_idf.min(d_word)
        } else {
            1.0 / (1.0 + (per_word / PER_WORD_MID).powi(3))
        };
        if top_s > 0.0 {
            low_density *= 1.0 / (1.0 + (top_s / LEX_STRENGTH_DAMP).powf(1.5));
        }
        let strong_margin = params.second_lex_score > 0.0
            && top_s >= MARGIN_GUARD_RATIO * params.second_lex_score;
        let name_guard = if params.top_has_name_or_exact { NAME_GUARD_FACTOR } else { 1.0 };
        let margin_guard = if strong_margin { MARGIN_GUARD_FACTOR } else { 1.0 };
        let w_rec = (W_REC_HIGH_DENSITY + (W_REC_LOW_DENSITY - W_REC_HIGH_DENSITY) * low_density)
            * name_guard
            * margin_guard;
        let w_co = W_CO_HIGH_DENSITY + (W_CO_LOW_DENSITY - W_CO_HIGH_DENSITY) * low_density;
        let guarded = low_density < 0.5 || params.top_has_name_or_exact || strong_margin;

        RerankContext {
            prior: self,
            coaccess,
            denom: top_s.max(1e-6),
            w_rec,
            w_co,
            guarded,
        }
    }

    /// Top recent working-set docs for long natural-language prompts that had 0 lexical matches.
    pub fn recent_fallback(&self, max_docs: usize) -> Vec<(&str, f32)> {
        let mut out: Vec<(&str, f32)> = self
            .recency
            .iter()
            .filter(|(_, r)| **r >= ZERO_HIT_MIN_RECENCY)
            .map(|(rel, &r)| (rel.as_str(), r))
            .collect();
        out.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(b.0))
        });
        out.truncate(max_docs);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_tail_keeps_complete_newest_lines_under_target() {
        let mut raw = String::new();
        for i in 0..400 {
            raw.push_str(&format!("{}\tdocs/concept-{i:04}.md\n", 1_700_000_000 + i));
        }
        let compacted = compact_tail(raw.as_bytes(), COMPACT_TARGET_BYTES);
        assert!(compacted.len() <= COMPACT_TARGET_BYTES, "len={}", compacted.len());
        let text = std::str::from_utf8(compacted).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.last().unwrap().contains("docs/concept-0399.md"));
        for l in &lines {
            assert!(l.split('\t').next().unwrap().parse::<u64>().is_ok(), "partial line: {l:?}");
        }
    }

    #[test]
    fn time_decay_fades_old_entries_below_recent_entries() {
        let now = 1_796_400_000u64;
        let two_weeks_ago = now - 14 * 24 * 3600;
        let log = format!(
            "{two_weeks_ago}\told.md\n{two_weeks_ago}\told.md\n{two_weeks_ago}\told.md\n{}\tfresh.md\n",
            now - 60
        );
        let p = UsagePrior::parse(log.as_bytes(), now).expect("parsed");
        let r_old = p.recency.get("old.md").copied().unwrap_or(0.0);
        let r_fresh = p.recency.get("fresh.md").copied().unwrap_or(0.0);
        assert!(r_fresh > 0.7, "fresh recency too low: {r_fresh}");
        assert!(r_old < 0.05, "14-day-old recency did not decay: {r_old}");
    }

    #[test]
    fn coaccess_boosts_paired_doc_for_matching_anchor_only() {
        let now = 1_796_400_000u64;
        let log = format!(
            "{t1}\tauth.md\tsessions.md\n{t2}\tauth.md\tsessions.md\n{t3}\tbilling.md\tinvoices.md\n",
            t1 = now - 300,
            t2 = now - 200,
            t3 = now - 100
        );
        let p = UsagePrior::parse(log.as_bytes(), now).expect("parsed");
        let ctx_auth = p.prepare_rerank(
            &[("auth.md", 1.0)],
            RerankParams {
                top_lex_score: 12.0,
                second_lex_score: 9.0,
                raw_word_count: 3,
                idf_sum: 8.0,
                top_has_name_or_exact: false,
            },
        );
        let co_sess = ctx_auth.coaccess.get("sessions.md").copied().unwrap_or(0.0);
        let co_inv = ctx_auth.coaccess.get("invoices.md").copied().unwrap_or(0.0);
        assert!(co_sess > 0.7, "expected strong auth->sessions co-access, got {co_sess}");
        assert!(co_sess > co_inv + 0.5, "sessions ({co_sess}) must exceed unrelated invoices ({co_inv})");
    }

    #[test]
    fn ignores_index_log_and_corrupt_lines() {
        let now = 1_796_400_000u64;
        let log = format!("not-a-ts\tfoo.md\n{now}\tindex.md\tlog.md\tsub/index.md\n{now}\treal.md\n");
        let p = UsagePrior::parse(log.as_bytes(), now).expect("parsed");
        assert!(p.recency.contains_key("real.md"));
        assert!(!p.recency.contains_key("index.md"));
        assert!(!p.recency.contains_key("log.md"));
        assert!(!p.recency.contains_key("sub/index.md"));
        assert!(!p.recency.contains_key("foo.md"));
    }
}
