//! Global cache accounting and mark/sweep. A shared build lease protects
//! staged blobs until their manifest is durable. GC never waits for a build.
use super::{global, index};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::HashMap,
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const DAY: Duration = Duration::from_secs(86400);
pub const DEFAULT_AGE: Duration = Duration::from_secs(30 * 86400);
type Digest = [u8; 32];

fn lock(root: &Path) -> Result<File> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "invalid global cache root"
    );
    let path = root.join("gc.lock");
    ensure!(!path.is_symlink(), "refusing symlinked GC lock");
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

pub(super) fn lease() -> Result<Option<File>> {
    let Some(store) = global::STORE.as_ref() else {
        return Ok(None);
    };
    let file = lock(&store.root)?;
    if env::var("ANVIX_CACHE_AUTO_GC").as_deref() != Ok("0")
        && file
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|age| age >= DAY)
        && file.try_lock().is_ok()
    {
        // Recheck after taking the lock in case another collector just finished.
        if file
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|age| age >= DAY)
        {
            file.set_modified(SystemTime::now())?;
            if let Err(e) = collect_locked(&store.root, Some(DEFAULT_AGE), None, false, true) {
                tracing::warn!("automatic cache GC skipped: {e:#}");
            }
        }
        file.unlock()?;
    }
    file.lock_shared()?;
    Ok(Some(file))
}

// Filesystem atime may be disabled. Refresh a coarse last-use timestamp
// only on global restores or workspace hits, never rewrite blob content.
pub fn touch(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    if meta
        .modified()
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age >= Duration::from_secs(3600))
        && let Ok(file) = File::options().write(true).open(path)
    {
        let _ = file.set_modified(SystemTime::now());
    }
    true
}

#[derive(Default, Serialize, Clone)]
pub struct Stats {
    pub root: PathBuf,
    pub actions: u64,
    pub invalid_actions: u64,
    pub manifest_bytes: u64,
    pub blobs: u64,
    pub blob_bytes: u64,
    pub orphan_blobs: u64,
    pub orphan_bytes: u64,
    pub downloads: u64,
    pub download_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Serialize)]
pub struct Report {
    pub dry_run: bool,
    pub before: Stats,
    pub after: Stats,
    pub reclaimed_bytes: u64,
}

struct Item {
    path: PathBuf,
    size: u64,
    used: SystemTime,
}
impl Item {
    fn read(path: PathBuf) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file(),
            "not a regular cache file: {}",
            path.display()
        );
        Ok(Self {
            path,
            size: meta.len(),
            used: meta.modified()?,
        })
    }
    fn remove(&self, dry_run: bool) -> Result<()> {
        if !dry_run {
            #[cfg(windows)]
            {
                let mut mode = self.path.symlink_metadata()?.permissions();
                if mode.readonly() {
                    mode.set_readonly(false);
                    fs::set_permissions(&self.path, mode)?;
                }
            }
            fs::remove_file(&self.path)
                .with_context(|| format!("removing {}", self.path.display()))?;
        }
        Ok(())
    }
}

struct Blob {
    file: Item,
    refs: usize,
}
enum Kind {
    Action(Vec<Digest>),
    Invalid,
    Download,
}
#[derive(Default)]
struct Inventory {
    stats: Stats,
    blobs: HashMap<Digest, Blob>,
    entries: Vec<(Item, Kind)>,
    locks: Vec<PathBuf>,
}

// Only traverse the exact build-v1 layout. Never follow links or sweep
// unknown files, other backends, Git mirrors or worktree output trees.
fn children(path: &Path, dirs: bool) -> Result<Vec<PathBuf>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        meta => ensure!(
            meta?.is_dir(),
            "invalid cache directory: {}",
            path.display()
        ),
    }
    let mut out = vec![];
    for e in fs::read_dir(path)? {
        let e = e?;
        let ty = e.file_type()?;
        if (dirs && ty.is_dir()) || (!dirs && ty.is_file()) {
            out.push(e.path());
        }
    }
    Ok(out)
}
fn hex(path: &Path, n: usize) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
        s.len() == n
            && s.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}
fn files(dir: &Path, extension: Option<&str>) -> Result<Vec<PathBuf>> {
    let mut out = vec![];
    for p in children(dir, false)? {
        let stem = p.with_extension("");
        if !hex(&stem, 64) {
            continue;
        }
        let id = stem.file_name().unwrap().to_str().unwrap();
        if extension.is_some() && dir.file_name().unwrap() != &id[..2] {
            continue;
        }
        if p.extension() == extension.map(std::ffi::OsStr::new)
            || p.extension().is_some_and(|s| s == "lock")
        {
            out.push(p);
        }
    }
    Ok(out)
}

impl Inventory {
    fn scan(root: &Path) -> Result<Self> {
        let mut inv = Self::default();
        inv.stats.root = root.to_owned();
        for dir in children(&root.join("cas"), true)? {
            if dir.file_name().unwrap() != "blake3" {
                continue;
            }
            for shard in children(&dir, true)?.into_iter().filter(|p| hex(p, 2)) {
                for path in children(&shard, false)?.into_iter().filter(|p| hex(p, 64)) {
                    let id = path.file_name().unwrap().to_str().unwrap();
                    if shard.file_name().unwrap() != &id[..2] {
                        continue;
                    }
                    let digest = *blake3::Hash::from_hex(id)?.as_bytes();
                    let file = Item::read(path)?;
                    inv.stats.blob_bytes += file.size;
                    inv.blobs.insert(digest, Blob { file, refs: 0 });
                }
            }
        }
        inv.stats.blobs = inv.blobs.len() as u64;
        for ns in children(&root.join("actions"), true)?
            .into_iter()
            .filter(|p| hex(p, 64))
        {
            for shard in children(&ns, true)?.into_iter().filter(|p| hex(p, 2)) {
                for path in files(&shard, Some("postcard"))? {
                    if path.extension().unwrap() == "lock" {
                        inv.locks.push(path);
                        continue;
                    }
                    let file = Item::read(path)?;
                    let id = file.path.file_stem().unwrap().to_str().unwrap();
                    let data = fs::read(&file.path)?;
                    let kind = match index::local(id, &data) {
                        Ok(entries)
                            if entries.values().all(|e| inv.blobs.contains_key(&e.digest)) =>
                        {
                            let refs = entries
                                .values()
                                .map(|e| {
                                    inv.blobs.get_mut(&e.digest).unwrap().refs += 1;
                                    e.digest
                                })
                                .collect();
                            Kind::Action(refs)
                        }
                        _ => {
                            inv.stats.invalid_actions += 1;
                            Kind::Invalid
                        }
                    };
                    inv.stats.actions += 1;
                    inv.stats.manifest_bytes += file.size;
                    inv.entries.push((file, kind));
                }
            }
        }
        for path in files(&root.join("downloads"), None)? {
            if path.extension().is_some() {
                inv.locks.push(path);
                continue;
            }
            let file = Item::read(path)?;
            inv.stats.downloads += 1;
            inv.stats.download_bytes += file.size;
            inv.entries.push((file, Kind::Download));
        }
        for blob in inv.blobs.values().filter(|b| b.refs == 0) {
            inv.stats.orphan_blobs += 1;
            inv.stats.orphan_bytes += blob.file.size;
        }
        inv.stats.total_bytes =
            inv.stats.blob_bytes + inv.stats.download_bytes + inv.stats.manifest_bytes;
        Ok(inv)
    }
}

pub fn stats() -> Result<Stats> {
    let root = global::root()?;
    if !root.try_exists()? {
        return Ok(Stats {
            root,
            ..Default::default()
        });
    }
    let file = lock(&root)?;
    file.lock_shared()?;
    Ok(Inventory::scan(&root)?.stats)
}

pub fn gc(age: Option<Duration>, limit: Option<u64>, dry_run: bool) -> Result<Report> {
    let root = global::root()?;
    if !root.try_exists()? {
        let before = Stats {
            root,
            ..Default::default()
        };
        return Ok(Report {
            dry_run,
            reclaimed_bytes: 0,
            after: before.clone(),
            before,
        });
    }
    let file = lock(&root)?;
    file.try_lock()
        .context("global cache is busy, retry after active builds finish")?;
    collect_locked(&root, age, limit, dry_run, false)
}

fn collect_locked(
    root: &Path,
    age: Option<Duration>,
    limit: Option<u64>,
    dry_run: bool,
    automatic: bool,
) -> Result<Report> {
    let Inventory {
        stats: before,
        mut blobs,
        mut entries,
        locks,
    } = Inventory::scan(root)?;
    let mut after = before.clone();
    let now = SystemTime::now();
    let expired = |item: &Item| {
        age.is_some_and(|age| now.duration_since(item.used).unwrap_or_default() >= age)
    };
    // Invalid actions first, then least recently used. Count the size of
    // shared content only when the last referencing action is evicted.
    entries.sort_unstable_by(|(a, k), (b, l)| {
        (!matches!(k, Kind::Invalid), a.used, &a.path).cmp(&(
            !matches!(l, Kind::Invalid),
            b.used,
            &b.path,
        ))
    });
    let mut bytes = before.total_bytes;
    for blob in blobs.values_mut().filter(|b| b.refs == 0) {
        if automatic && !expired(&blob.file) {
            // Local-only outputs can still restore from these recent blobs.
            blob.refs = 1;
            continue;
        }
        bytes -= blob.file.size;
        after.orphan_blobs -= 1;
        after.orphan_bytes -= blob.file.size;
    }
    for (item, kind) in entries {
        if !matches!(kind, Kind::Invalid)
            && !expired(&item)
            && !limit.is_some_and(|size| bytes > size)
        {
            continue;
        }
        item.remove(dry_run)?;
        bytes -= item.size;
        match kind {
            Kind::Download => {
                after.downloads -= 1;
                after.download_bytes -= item.size;
            }
            Kind::Action(refs) => {
                after.actions -= 1;
                after.manifest_bytes -= item.size;
                for digest in refs {
                    let blob = blobs.get_mut(&digest).unwrap();
                    blob.refs -= 1;
                    if blob.refs == 0 {
                        bytes -= blob.file.size;
                    }
                }
            }
            Kind::Invalid => {
                after.actions -= 1;
                after.invalid_actions -= 1;
                after.manifest_bytes -= item.size;
            }
        }
    }
    for blob in blobs.into_values().filter(|b| b.refs == 0) {
        blob.file.remove(dry_run)?;
        after.blobs -= 1;
        after.blob_bytes -= blob.file.size;
    }
    if !dry_run {
        for path in locks {
            if path.symlink_metadata()?.len() == 0 {
                fs::remove_file(path)?;
            }
        }
    }
    after.total_bytes = after.manifest_bytes + after.blob_bytes + after.download_bytes;
    Ok(Report {
        dry_run,
        reclaimed_bytes: before.total_bytes - after.total_bytes,
        before,
        after,
    })
}
