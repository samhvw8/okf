//! Library interface to `okf`: fast OKF v0.3 bundle loading, YAML 1.1 parsing,
//! stat-validated `.okfcache` indexing, field-weighted BM25 + OOV fuzzy search, RRF fusion,
//! validation, change journals, and monorepo config discovery.
//!
//! ```no_run
//! use std::path::Path;
//! use okf::{LoadOpts, LoadedCache};
//!
//! let cache = LoadedCache::open_or_build(
//!     Path::new(".okf"),
//!     LoadOpts { ignore: true, count_ignored: false },
//!     false,
//! )?;
//! let (hits, approx) = cache.search_files_fuzzy("positive feedback trap", 10);
//! for h in hits {
//!     println!("{}: {:.3}", h.rel, h.score);
//! }
//! # let _ = approx;
//! # Ok::<(), anyhow::Error>(())
//! ```

pub mod bundle;
pub mod cache;
pub mod changes;
pub mod config;
pub mod graph;
#[doc(hidden)]
pub mod pyc;
pub mod search;
pub mod timeline;
pub mod usage;
pub mod validate;
pub mod yaml11;

pub use bundle::{Bundle, Doc, EpistemicKind, LoadOpts, Meta, Section, TrustTier, is_raw_rel};
pub use cache::LoadedCache;
pub use search::{
    DupMatch, DuplicateReport, EpistemicAlert, ExpandedHit, FileHit, FusedScore, Hit, Index,
    QuerySpec, Tokenizer, ViaEdge, check_duplicate, expand_hits_epistemic,
    expand_hits_epistemic_with_opts, rrf_fuse,
};
