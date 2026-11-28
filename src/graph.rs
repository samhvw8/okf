//! The link graph of a bundle and a weighted PageRank over it.
//!
//! Nodes are concept files (log.md is left out). An edge is a markdown link.
//! The teleport vector gives index files half the weight of a concept, so a rank
//! comes mostly from links, not from being a table of contents.

use crate::bundle::Bundle;
use rustc_hash::FxHashMap;

/// What a concept is, from its folder or its type.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    Decision,
    Architecture,
    Index,
    Other,
}

pub fn role(rel: &str, kind: &str, is_index: bool) -> Role {
    let k = kind.to_lowercase();
    let top = rel.split('/').next().unwrap_or("").to_lowercase();
    if is_index {
        Role::Index
    } else if k.contains("decision") || k == "adr" || top.contains("decision") || top == "adr" || top == "adrs" {
        Role::Decision
    } else if k.contains("architecture") || top.contains("architect") {
        Role::Architecture
    } else {
        Role::Other
    }
}

pub struct Graph {
    /// Neighbours by doc index, both directions, index files left out.
    pub near: Vec<Vec<usize>>,
    /// PageRank scaled so the mean concept is 1.0.
    pub rank: Vec<f32>,
    pub roles: Vec<Role>,
}

pub const DAMPING: f32 = 0.85;

impl Graph {
    pub fn build(b: &Bundle) -> Self {
        let n = b.docs.len();
        let at: FxHashMap<&str, usize> = b.docs.iter().enumerate().map(|(i, d)| (d.rel.as_str(), i)).collect();
        let roles: Vec<Role> = b.docs.iter().map(|d| role(&d.rel, &d.meta.kind, d.is_index)).collect();
        let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut near: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, d) in b.docs.iter().enumerate() {
            if d.is_log {
                continue;
            }
            for l in &d.links {
                let Some(&j) = at.get(l.as_str()) else { continue };
                if j == i || b.docs[j].is_log {
                    continue;
                }
                if !out[i].contains(&j) {
                    out[i].push(j);
                }
                if !d.is_index && !b.docs[j].is_index {
                    if !near[i].contains(&j) {
                        near[i].push(j);
                    }
                    if !near[j].contains(&i) {
                        near[j].push(i);
                    }
                }
            }
        }
        // Teleport: where a reader starts. Index files half; log.md never.
        let mut tele: Vec<f32> = (0..n)
            .map(|i| {
                if b.docs[i].is_log {
                    return 0.0;
                }
                if roles[i] == Role::Index { 0.5 } else { 1.0 }
            })
            .collect();
        let ts: f32 = tele.iter().sum::<f32>().max(1e-9);
        tele.iter_mut().for_each(|t| *t /= ts);
        let mut pr = tele.clone();
        for _ in 0..40 {
            let mut next = vec![0.0f32; n];
            let mut dangling = 0.0;
            for i in 0..n {
                if out[i].is_empty() {
                    dangling += pr[i];
                    continue;
                }
                let share = DAMPING * pr[i] / out[i].len() as f32;
                for &j in &out[i] {
                    next[j] += share;
                }
            }
            let base = 1.0 - DAMPING + DAMPING * dangling;
            for i in 0..n {
                next[i] += base * tele[i];
            }
            let delta: f32 = next.iter().zip(&pr).map(|(a, b)| (a - b).abs()).sum();
            pr = next;
            if delta < 1e-6 {
                break;
            }
        }
        let live = b.docs.iter().filter(|d| !d.is_log).count().max(1) as f32;
        let rank = pr.iter().map(|p| p * live).collect();
        Graph { near, rank, roles }
    }
}
