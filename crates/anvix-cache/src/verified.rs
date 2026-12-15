//! Revalidate every inode, including the manifest and all directories. A
//! directory stamp detects added names, file stamps detect in-place edits.
use super::{Manifest, fingerprint};
use quick_cache::{Weighter, sync::Cache};
use rayon::prelude::*;
use std::{
    fs::Metadata,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

struct Tree {
    entries: Arc<Manifest>,
    paths: Vec<(PathBuf, [u8; 56])>,
}

#[derive(Clone)]
struct PathCount;
impl Weighter<String, Arc<Tree>> for PathCount {
    fn weight(&self, _: &String, tree: &Arc<Tree>) -> u64 {
        tree.paths.len() as u64
    }
}
static TREES: OnceLock<Cache<String, Arc<Tree>, PathCount>> = OnceLock::new();

#[cfg(target_os = "linux")]
pub(super) fn enable() {
    TREES.get_or_init(|| Cache::with_weighter(512, 32_768, PathCount));
}

pub(super) fn get(id: &str, name: &str) -> Option<Arc<Manifest>> {
    let tree = TREES.get()?.get(id)?;
    if std::env::var_os("ANVIX_REHASH").is_some() || !tree.entries.contains_key(Path::new(name)) {
        return None;
    }
    let same = |(path, stamp): &(PathBuf, [u8; 56])| {
        path.symlink_metadata()
            .is_ok_and(|m| fingerprint::stamp(&m) == *stamp)
    };
    let valid = if tree.paths.len() >= 128 {
        tree.paths.par_iter().with_min_len(48).all(same)
    } else {
        tree.paths.iter().all(same)
    };
    if !valid {
        return None;
    }
    anvix_trace::fingerprints::memory_hits(tree.entries.len() as u64);
    Some(tree.entries.clone())
}

#[derive(Default)]
pub(super) struct Capture(Option<Vec<(PathBuf, [u8; 56])>>);
impl Capture {
    pub fn start(stamp: &Path) -> Self {
        let mut capture = Self::default();
        if TREES.get().is_some()
            && std::env::var_os("ANVIX_REHASH").is_none()
            && let Ok(meta) = stamp.symlink_metadata()
            && meta.is_file()
        {
            capture.0 = Some(Vec::new());
            capture.record(stamp, &meta);
        }
        capture
    }

    // Record before enumeration or hashing, never by restatting afterwards.
    pub fn record(&mut self, path: &Path, meta: &Metadata) {
        if let Some(paths) = &mut self.0 {
            if fingerprint::recent(meta) || paths.len() >= 4096 {
                self.0 = None;
            } else {
                paths.push((path.to_path_buf(), fingerprint::stamp(meta)));
            }
        }
    }
    pub fn commit(self, id: &str, entries: &Arc<Manifest>) {
        if let (Some(paths), Some(cache)) = (self.0, TREES.get()) {
            cache.insert(
                id.to_owned(),
                Arc::new(Tree {
                    paths,
                    entries: entries.clone(),
                }),
            );
        }
    }
}
