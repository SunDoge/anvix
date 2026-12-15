//! Persistent fingerprints for one workspace. The project lock
//! serializes writers across processes. Only the SQLite connection needs a global lock.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

// The worker handles exactly one workspace. Keep a bounded set of stable
// fingerprints between requests, without keeping a SQLite connection open.
#[cfg(target_os = "linux")]
const HOT_CAPACITY: usize = 16_384;
type HotIndex = quick_cache::sync::Cache<[u8; 56], blake3::Hash>;
static HOT: OnceLock<HotIndex> = OnceLock::new();

#[cfg(target_os = "linux")]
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

use platform::ctime;
pub(super) use platform::stamp;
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
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS cargo_artifacts (
                slot TEXT PRIMARY KEY, checksum BLOB NOT NULL, record BLOB NOT NULL
            ) WITHOUT ROWID;
            BEGIN;",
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
            progress!(
                "BLAKE3",
                "reused={} hashed={hashed} memory={} sqlite={}",
                hits.total(),
                hits.memory,
                hits.sqlite
            );
        }
    }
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
    let name = path.as_os_str().as_encoded_bytes();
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

    let span = trace::span("hash", "BLAKE3");
    span.record("bytes", meta.len());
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
    let db = guard.as_ref().unwrap();
    end_read(db)?;
    db.prepare_cached("INSERT OR REPLACE INTO files VALUES(?,?,?)")?
        .execute(params![name, &before[..], digest.as_bytes().as_slice()])?;
    remember(before, digest);
    Ok(digest)
}

fn end_read(db: &Connection) -> Result<()> {
    // One read snapshot avoids reopening the WAL for every cache hit.
    // End it before writing so fresh digests still persist immediately.
    if !db.is_autocommit() {
        db.execute_batch("ROLLBACK")?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn cargo_record(slot: &str) -> Option<Vec<u8>> {
    let guard = DB.lock().unwrap();
    let (checksum, record): (Vec<u8>, Vec<u8>) = guard
        .as_ref()?
        .query_row(
            "SELECT checksum, record FROM cargo_artifacts WHERE slot=?",
            [slot],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()?;
    (blake3::hash(&record).as_bytes().as_slice() == checksum).then_some(record)
}

#[cfg(target_os = "linux")]
pub fn save_cargo_record(slot: &str, record: &[u8]) -> Result<()> {
    let guard = DB.lock().unwrap();
    let db = guard.as_ref().unwrap();
    end_read(db)?;
    db.execute(
        "INSERT OR REPLACE INTO cargo_artifacts VALUES(?,?,?)",
        params![slot, blake3::hash(record).as_bytes().as_slice(), record],
    )?;
    Ok(())
}
