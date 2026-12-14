//! Persistent fingerprints for a single Linux workspace. The project lock
//! serializes writers across processes. Only the SQLite connection needs a global lock.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

// The worker handles exactly one workspace. Keep a bounded set of stable
// fingerprints between requests, without keeping a SQLite connection open.
const HOT_CAPACITY: usize = 16_384;
type HotIndex = quick_cache::sync::Cache<[u8; 56], blake3::Hash>;
static HOT: OnceLock<HotIndex> = OnceLock::new();

pub fn enable_memory_index() {
    HOT.get_or_init(|| HotIndex::new(HOT_CAPACITY));
}

fn remember(stamp: [u8; 56], digest: blake3::Hash) {
    if let Some(index) = HOT.get() {
        index.insert(stamp, digest);
    }
}

static DB: Mutex<Option<Connection>> = Mutex::new(None);
// Linux timestamps can be coarser than a process lifetime. Never persist
// metadata from the same filesystem tick as the start of this build.
static CUTOFF: AtomicU64 = AtomicU64::new(0);

fn ctime(meta: &fs::Metadata) -> u64 {
    (meta.ctime() as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.ctime_nsec() as u64)
}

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

pub fn begin(lock: &fs::File) -> Result<()> {
    reset_stats();
    lock.set_len(0)?;
    CUTOFF.store(ctime(&lock.metadata()?), Relaxed);
    Ok(())
}

pub struct Index;

impl Index {
    pub fn open() -> Result<Self> {
        let db = Connection::open(".anvix/fingerprints-v2.sqlite")?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS files (
                path BLOB PRIMARY KEY, stamp BLOB NOT NULL, digest BLOB NOT NULL
            ) WITHOUT ROWID;",
        )?;
        *DB.lock().unwrap() = Some(db);
        Ok(Self)
    }
}
impl Drop for Index {
    fn drop(&mut self) {
        DB.lock().unwrap().take();
        if env::var_os("ANVIX_STATS").is_some() {
            let (hashed, _, hits) = stats();
            eprintln!(
                " BLAKE3  reused={} hashed={hashed} memory={} sqlite={}",
                hits.total(),
                hits.memory,
                hits.sqlite
            );
        }
    }
}

pub(super) fn stamp(meta: &fs::Metadata) -> [u8; 56] {
    let mut bytes = [0; 56];
    for (dst, n) in bytes.as_chunks_mut::<8>().0.iter_mut().zip([
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
    ]) {
        dst.copy_from_slice(&n.to_le_bytes());
    }
    bytes
}

pub(super) fn recent(meta: &fs::Metadata) -> bool {
    ctime(meta) >= CUTOFF.load(Relaxed)
}

pub fn hash(path: &Path) -> Result<String> {
    let meta = fs::metadata(path).with_context(|| path.display().to_string())?;
    Ok(digest(path, &meta)?.to_string())
}

pub fn digest(path: &Path, meta: &fs::Metadata) -> Result<blake3::Hash> {
    ensure!(meta.is_file(), "expected file: {}", path.display());
    let name = path.as_os_str().as_bytes();
    let before = stamp(meta);
    let stable = !recent(meta);
    if stable && env::var_os("ANVIX_REHASH").is_none() {
        if let Some(digest) = HOT.get().and_then(|index| index.get(&before)) {
            MEMORY_HITS.fetch_add(1, Relaxed);
            return Ok(digest);
        }
        let guard = DB.lock().unwrap();
        let db = guard.as_ref().unwrap();
        let mut lookup = db.prepare_cached("SELECT digest FROM files WHERE path=? AND stamp=?")?;
        if let Some(bytes) = lookup
            .query_row(params![name, &before[..]], |row| row.get::<_, Vec<u8>>(0))
            .optional()?
            && let Ok(digest) = blake3::Hash::from_slice(&bytes)
        {
            remember(before, digest);
            SQLITE_HITS.fetch_add(1, Relaxed);
            return Ok(digest);
        }
    }

    let mut span = trace::span("hash", "BLAKE3");
    span.bytes = Some(meta.len());
    let mut file = fs::File::open(path)?;
    let digest = blake3::Hasher::new().update_reader(&mut file)?.finalize();
    ensure!(
        before == stamp(&file.metadata()?) && before == stamp(&fs::metadata(path)?),
        "file changed while hashing: {}",
        path.display()
    );
    HASHED.fetch_add(1, Relaxed);
    BYTES.fetch_add(meta.len(), Relaxed);
    if !stable {
        return Ok(digest);
    }
    let guard = DB.lock().unwrap();
    guard
        .as_ref()
        .unwrap()
        .prepare_cached("INSERT OR REPLACE INTO files VALUES(?,?,?)")?
        .execute(params![name, &before[..], digest.as_bytes().as_slice()])?;
    remember(before, digest);
    Ok(digest)
}
