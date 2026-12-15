//! Shared counters reset at each build boundary.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
static BYTES: AtomicU64 = AtomicU64::new(0);
static HASHED: AtomicU64 = AtomicU64::new(0);
static MEMORY_HITS: AtomicU64 = AtomicU64::new(0);
static SQLITE_HITS: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
pub struct Hits {
    pub memory: u64,
    pub sqlite: u64,
}

impl Hits {
    pub fn total(&self) -> u64 {
        self.memory + self.sqlite
    }
}

pub fn stats() -> (u64, u64, Hits) {
    let hits = Hits {
        memory: MEMORY_HITS.load(Relaxed),
        sqlite: SQLITE_HITS.load(Relaxed),
    };
    (HASHED.load(Relaxed), BYTES.load(Relaxed), hits)
}

pub fn reset_stats() {
    BYTES.store(0, Relaxed);
    HASHED.store(0, Relaxed);
    MEMORY_HITS.store(0, Relaxed);
    SQLITE_HITS.store(0, Relaxed);
}

pub fn memory_hit() {
    memory_hits(1);
}
pub fn memory_hits(count: u64) {
    MEMORY_HITS.fetch_add(count, Relaxed);
}
pub fn sqlite_hit() {
    SQLITE_HITS.fetch_add(1, Relaxed);
}
pub fn hashed(bytes: u64) {
    HASHED.fetch_add(1, Relaxed);
    BYTES.fetch_add(bytes, Relaxed);
}
