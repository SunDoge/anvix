//! Action manifests are committed last. CAS blobs never share a writable inode
//! with action outputs, even when two different actions generate identical bytes.
use anvix_platform as platform;
use anvix_platform::{files, files::safe};
use anvix_trace::{self as trace, progress};
use anyhow::{Context as _, Result, ensure};

use progress::Action;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};
use tempfile::NamedTempFile;

pub mod fingerprint;
mod global;
mod index;
pub mod maintenance;
mod remote;
mod verified;
pub use anvix_remote::Settings;
use remote::{Outputs, shared};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    digest: [u8; 32],
    mode: u32,
}
type Manifest = BTreeMap<PathBuf, Entry>;

fn collect(
    root: &Path,
    dir: &Path,
    entries: &mut Manifest,
    capture: &mut verified::Capture,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            "unsupported output {}",
            path.display()
        );
        capture.record(&path, &meta);
        if meta.is_dir() {
            collect(root, &path, entries, capture)?;
        } else {
            let digest = fingerprint::digest(&path, &meta)?;
            entries.insert(
                path.strip_prefix(root)?.into(),
                Entry {
                    digest: *digest.as_bytes(),
                    mode: platform::mode(&meta),
                },
            );
        }
    }
    Ok(())
}

pub fn manifest_path(dir: &Path) -> PathBuf {
    dir.with_extension("postcard")
}

fn manifest(dir: &Path) -> Result<Manifest> {
    scan(dir, &mut verified::Capture::default())
}

fn scan(dir: &Path, capture: &mut verified::Capture) -> Result<Manifest> {
    let mut entries = Manifest::new();
    let meta = dir.symlink_metadata()?;
    capture.record(dir, &meta);
    ensure!(meta.is_dir(), "invalid action directory");
    collect(dir, dir, &mut entries, capture)?;
    Ok(entries)
}

fn hash(path: &Path) -> Result<[u8; 32]> {
    Ok(*fingerprint::digest(path, &path.metadata()?)?.as_bytes())
}

pub fn global_enabled() -> bool {
    global::STORE.is_some()
}

/// Identify immutable dependency trees by recipe and verified contents.
/// Absolute paths outside Anvix's output tree remain workspace-specific.
pub fn dependency(root: &Path, path: &Path) -> Result<PathBuf> {
    let cache = root.join(".anvix/cache/blake3-v1");
    if let Ok(rel) = path.strip_prefix(&cache)
        && let Some(id) = rel.iter().next()
    {
        let stamp = manifest_path(&cache.join(id));
        return Ok(PathBuf::from(fingerprint::hash(&stamp)?).join(rel));
    }
    Ok(path.to_owned())
}

pub fn downloads() -> PathBuf {
    global::STORE.as_ref().map_or_else(
        || PathBuf::from(".anvix/downloads"),
        |s| s.root.join("downloads"),
    )
}

fn blob(entry: &Entry) -> PathBuf {
    let digest = blake3::Hash::from(entry.digest).to_hex();
    global::STORE
        .as_ref()
        .map_or(Path::new(".anvix"), |s| s.root.as_path())
        .join("cas/blake3")
        .join(&digest[..2])
        .join(digest.as_str())
}

fn staged_copy(src: &Path, dest: &Path, mode: u32) -> Result<NamedTempFile> {
    let copy = trace::span("io", "copy");
    let parent = dest.parent().unwrap();
    fs::create_dir_all(parent)?;
    let temp = NamedTempFile::new_in(parent)?;
    let input = fs::File::open(src)?;
    let meta = input.metadata()?;
    copy.record("bytes", meta.len());
    let outcome = platform::copy_data(&input, temp.as_file(), fingerprint::recent(&meta))?;
    copy.record("outcome", outcome);
    platform::set_mode(temp.as_file(), mode)?;
    Ok(temp)
}

fn copy_atomic(src: &Path, dest: &Path, mode: u32) -> Result<()> {
    staged_copy(src, dest, mode)?.persist(dest)?;
    Ok(())
}

fn store(dir: &Path, entries: &Manifest) -> Result<()> {
    let _store = trace::span("io", "CAS store");
    for (path, entry) in entries {
        let dest = blob(entry);
        if dest.is_file() && hash(&dest)? == entry.digest {
            continue;
        }
        // Independent actions may produce identical bytes concurrently. Keep
        // the first verified inode stable for readers, replacing only corruption.
        let staged = staged_copy(&dir.join(path), &dest, 0o444)?;
        if let Err(e) = staged.persist_noclobber(&dest) {
            if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
            if hash(&dest)? != entry.digest {
                e.file.persist(&dest)?;
            }
        }
    }

    Ok(())
}

fn write_index(stamp: &Path, id: &str, entries: &Manifest) -> Result<()> {
    let mut temp = NamedTempFile::new_in(stamp.parent().unwrap())?;
    temp.write_all(&index::encode(id, entries, &BTreeMap::new())?)?;
    temp.flush()?;
    temp.persist(stamp)?;
    Ok(())
}

// Restore an evicted output tree without executing the tool. A modified file,
// malformed manifest or missing/corrupt blob instead forces a fresh action.
fn lookup(dir: &Path, stamp: &Path, id: &str, name: &str) -> Result<(bool, Arc<Manifest>)> {
    if let Some(expected) = verified::get(id, name) {
        return Ok((false, expected));
    }
    let mut capture = verified::Capture::start(stamp);
    let expected = index::local(id, &fs::read(stamp)?)?;
    ensure!(expected.contains_key(Path::new(name)), "invalid manifest");
    let actual = if dir.try_exists()? {
        scan(dir, &mut capture)?
    } else {
        Manifest::new()
    };
    ensure!(
        actual.iter().all(|(p, e)| expected.get(p) == Some(e)),
        "modified outputs"
    );
    if actual.len() == expected.len() {
        capture.commit(id, &expected);
        return Ok((false, expected));
    }
    restore(dir, &expected, &actual)?;
    Ok((true, expected))
}

fn restore(dir: &Path, expected: &Manifest, actual: &Manifest) -> Result<()> {
    for (path, entry) in expected {
        if actual.contains_key(path) {
            continue;
        }
        safe(path.to_str().context("invalid cached path")?)?;
        let src = blob(entry);
        ensure!(hash(&src)? == entry.digest, "invalid CAS blob");
        copy_atomic(&src, &dir.join(path), entry.mode & 0o777)?;
    }
    Ok(())
}

// An advisory pointer to the last successful action in a series. Resolve
// through the normal manifest checks before using any incremental inputs.
pub fn previous(series: &str, name: &str) -> Option<PathBuf> {
    let root = Path::new(".anvix/cache/blake3-v1");
    let revision = fs::read_to_string(root.join("previous").join(series)).ok()?;
    blake3::Hash::from_hex(&revision).ok()?;
    let id = key("ts-revision", (series, revision)).ok()?;
    let dir = root.join(&id);
    lookup(&dir, &manifest_path(&dir), &id, name).ok()?;
    Some(dir)
}

pub fn remember(series: &str, revision: &str) -> Result<()> {
    let dir = Path::new(".anvix/cache/blake3-v1/previous");
    fs::create_dir_all(dir)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(revision.as_bytes())?;
    temp.persist(dir.join(series))?;
    Ok(())
}

// A remembered compiler result is only a recipe hint. Verify or restore
// the object exactly as for an ordinary action before skipping preprocessing.
pub fn reuse(label: &str, id: &str, name: &str) -> Option<PathBuf> {
    let dir = Path::new(".anvix/cache/blake3-v1").join(id);
    let event = trace::span("cache", label);
    event.record("outcome", "miss");
    let (restored, _) = lookup(&dir, &manifest_path(&dir), id, name).ok()?;
    event.record("outcome", if restored { "restore" } else { "hit" });
    log_reuse(label, restored);
    platform::canonicalize(dir.join(name)).ok()
}

fn log_reuse(label: &str, restored: bool) {
    tracing::debug!(target: "anvix::cache", target_label = label, restored, "reusing cached action");
    progress::action(
        if restored {
            Action::Restore
        } else {
            Action::Hit
        },
        label,
    );
}

fn cached(
    label: &str,
    id: &str,
    name: &str,
    build: impl FnOnce(&Path) -> Result<Manifest>,
) -> Result<(PathBuf, Arc<Manifest>)> {
    cached_with_fetch(label, id, name, |_| Ok(None), build)
}

fn cached_with_fetch(
    label: &str,
    id: &str,
    name: &str,
    fetch: impl FnOnce(&Path) -> Result<Option<Manifest>>,
    build: impl FnOnce(&Path) -> Result<Manifest>,
) -> Result<(PathBuf, Arc<Manifest>)> {
    let dir = Path::new(".anvix/cache/blake3-v1").join(id);
    let cache = trace::span("cache", label);
    cache.record("key", id);
    cache.record("outcome", "failed");
    tracing::trace!(target: "anvix::cache", target_label = label, key = id, "checking action cache");
    let stamp = manifest_path(&dir);
    let output = dir.join(name);
    let global = global::STORE.as_ref().map(|s| s.action(id));
    if stamp.is_file() {
        match lookup(&dir, &stamp, id, name) {
            Ok((restored, entries)) => {
                cache.record("outcome", if restored { "restore" } else { "hit" });
                log_reuse(label, restored);
                if let Some(action) = &global
                    && !action.reused()
                {
                    // Seed a newly configured store from an already verified worktree.
                    if let Err(e) = action.seed(&dir, id, &entries) {
                        tracing::warn!("global cache seed failed for {label}: {e}");
                    }
                }
                return Ok((platform::canonicalize(&output)?, entries));
            }
            Err(err) => {
                let reason = match err.to_string().as_str() {
                    "modified outputs" => "cached outputs were modified",
                    "invalid CAS blob" => "cached content failed checksum verification",
                    "invalid manifest" => "invalid local cache manifest",
                    _ => "local cache verification or restoration failed",
                };
                cache.record("reason", reason);
                progress!("MISS", "{label}: {err}");
            }
        }
        fs::remove_file(&stamp)?;
    }
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    let guard = global.as_ref().and_then(|action| {
        action
            .lock()
            .map_err(|err| {
                tracing::warn!("global cache lock failed for {label}: {err}");
            })
            .ok()
    });
    if let Some(action) = &global
        && guard.is_some()
        && action.exists()
    {
        fs::create_dir_all(dir.parent().unwrap())?;
        let stage = tempfile::tempdir_in(dir.parent().unwrap())?;
        match action.materialize(stage.path(), id, name) {
            Ok(entries) => {
                fs::rename(stage.path(), &dir)?;
                write_index(&stamp, id, &entries)?;
                cache
                    .record("outcome", "restore")
                    .record("reason", "restored from the global worktree cache");
                progress::action(Action::Restore, label);
                return Ok((platform::canonicalize(&output)?, entries));
            }
            Err(err) => {
                cache.record("reason", "global cache verification failed");
                progress!("MISS", "{label}: global cache: {err}");
            }
        }
    }
    fs::create_dir_all(&dir)?;
    let (entries, outcome) = if let Some(entries) = fetch(&dir)? {
        progress::action(Action::Remote, label);
        (entries, "remote")
    } else {
        progress::action(Action::Run, label);
        (build(&dir)?, "run")
    };
    ensure!(output.is_file(), "missing output {}", output.display());
    store(&dir, &entries)?;
    write_index(&stamp, id, &entries)?;
    if let Some(action) = &global
        && guard.is_some()
        && let Err(err) = action.publish(id, &entries)
    {
        tracing::warn!("global cache publication failed for {label}: {err}");
    }
    tracing::debug!(target: "anvix::cache", target_label = label, outcome, "action completed");
    cache.record("outcome", outcome);
    Ok((platform::canonicalize(&output)?, Arc::new(entries)))
}

pub fn action(
    label: &str,
    id: &str,
    out: &str,
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    cached(label, id, out, |dir| {
        build(dir)?;
        manifest(dir)
    })
    .map(|(path, _)| path)
}

// DICE remembers products across requests, but files can be deleted or
// edited behind its back. Check both the recipe and the published view.
static GENERATED: RwLock<BTreeMap<String, Vec<String>>> = RwLock::new(BTreeMap::new());

// A verified product is a DICE hit only if the recipe was not evaluated
// again (a changed dependency may still invalidate a verified output).
pub struct Verified(Vec<(String, bool)>);
static VERIFIED: Mutex<BTreeMap<String, Verified>> = Mutex::new(BTreeMap::new());

// Parallel checks do not compete for the reporting lock. Replace the entire
// report before DICE runs, discarding any entries from an interrupted build.
pub fn begin_execution(verified: Vec<(String, Verified)>) {
    *VERIFIED.lock().unwrap() = verified.into_iter().collect();
}

pub fn report_reuse() {
    let verified = std::mem::take(&mut *VERIFIED.lock().unwrap());
    for (name, Verified(restored)) in verified {
        for (i, (id, restored)) in restored.into_iter().enumerate() {
            let published;
            let label = if i == 0 {
                &name
            } else {
                published = format!("{name} publish");
                &published
            };
            trace::cache_reuse(label, &id, restored);
            log_reuse(label, restored);
        }
    }
}

pub fn verify_generated(label: &str, out: &str) -> Option<Verified> {
    let ids = GENERATED.read().unwrap().get(label).cloned()?;
    let mut restored = Vec::with_capacity(ids.len());
    for id in ids {
        let dir = Path::new(".anvix/cache/blake3-v1").join(&id);
        let check = trace::span("verify", label);
        let result = lookup(&dir, &manifest_path(&dir), &id, out);
        check.record(
            "outcome",
            match &result {
                Ok((true, _)) => "restore",
                Ok((false, _)) => "valid",
                Err(_) => "invalid",
            },
        );
        let Ok((changed, _)) = result else {
            return None;
        };
        restored.push((id, changed));
    }
    Some(Verified(restored))
}

// The recipe key tracks inputs. Consumers can opt into a separate key for
// precisely the files they see, so equal SDKs keep an immutable, stable path.
pub fn generated(
    label: &str,
    id: &str,
    out: &str,
    publish: &[String],
    remote: Option<&Settings>,
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    VERIFIED.lock().unwrap().remove(label);
    let (path, entries) = shared(label, id, out, Outputs::Generated(out), remote, |dir| {
        build(dir)?;
        manifest(dir)
    })?;
    if publish.is_empty() {
        GENERATED
            .write()
            .unwrap()
            .insert(label.to_owned(), vec![id.to_owned()]);
        return Ok(path);
    }
    let mut entries = Arc::unwrap_or_clone(entries);
    let main = Path::new(out);
    let parent = main.parent().context("missing output parent")?;
    let roots = publish.iter().map(|p| parent.join(p)).collect::<Vec<_>>();
    for root in &roots {
        ensure!(
            entries.keys().any(|p| p.starts_with(root)),
            "{label}: missing published path {}",
            root.display()
        );
    }
    entries.retain(|file, _| file == main || roots.iter().any(|r| file.starts_with(r)));
    let view = key("published-v1", (label, out, &entries))?;
    let root = Path::new(".anvix/cache/blake3-v1").join(id);
    let (result, _) = cached(&format!("{label} publish"), &view, out, |dest| {
        for (file, entry) in &entries {
            copy_atomic(&root.join(file), &dest.join(file), entry.mode)?;
        }
        Ok(entries)
    })?;
    GENERATED
        .write()
        .unwrap()
        .insert(label.to_owned(), vec![id.to_owned(), view]);
    Ok(result)
}

// The hash identifying an external artifact is also its manifest digest.
// Check the source stamp across hashing and cloning before committing it.
pub fn snapshot_file(label: &str, src: &Path, out: &str) -> Result<PathBuf> {
    let _snapshot = trace::span("snapshot", label);
    let meta = fs::metadata(src)?;
    let entry = Entry {
        digest: *fingerprint::digest(src, &meta)?.as_bytes(),
        mode: platform::mode(&meta),
    };
    let id = key("file-snapshot-v1", (label, out, &entry))?;
    cached(label, &id, out, |dest| {
        copy_atomic(src, &dest.join(out), entry.mode)?;
        ensure!(
            fingerprint::stamp(&meta) == fingerprint::stamp(&fs::metadata(src)?),
            "file changed while snapshotting {}",
            src.display()
        );
        Ok(BTreeMap::from([(PathBuf::from(out), entry)]))
    })
    .map(|(p, _)| p)
}

// The tool has finished writing into a private staging directory on the
// same filesystem. Move the complete tree, including runtime sidecars.
pub fn snapshot(label: &str, out: &str, dir: &Path) -> Result<PathBuf> {
    let _snapshot = trace::span("snapshot", label);
    let entries = manifest(dir)?;
    ensure!(
        entries.contains_key(Path::new(out)),
        "{label}: missing output {out}"
    );
    let id = key("tool-v1", (label, out, &entries))?;
    cached(label, &id, out, |dest| {
        fs::rename(dir, dest)?;
        Ok(entries)
    })
    .map(|(p, _)| p)
}

// A script writes in its package. Snapshot declared files and materialize
// them on cache hits, without copying node_modules or following symlinks.
pub fn script(
    label: &str,
    id: &str,
    pkg: &Path,
    include: &[String],
    exclude: &[String],
    remote: Option<&Settings>,
    build: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    let (marker, entries) = shared(
        label,
        id,
        "success",
        Outputs::Script(include, exclude),
        remote,
        |dir| {
            build()?;
            let paths = files::glob(pkg, include.to_vec(), exclude.to_vec())?;
            ensure!(
                include.is_empty() || !paths.is_empty(),
                "{label}: no files matched declared outputs"
            );
            for file in paths {
                let src = pkg.join(&file);
                copy_atomic(
                    &src,
                    &dir.join("files").join(&file),
                    platform::mode(&src.metadata()?),
                )?;
            }
            fs::write(dir.join("success"), id)?;
            manifest(dir)
        },
    )?;
    let base = marker.parent().unwrap();
    for (rel, entry) in entries.iter() {
        if rel == Path::new("success") {
            continue;
        }
        let file = rel.strip_prefix("files")?;
        safe(file.to_str().context("invalid output name")?)?;
        let mut dest = pkg.to_owned();
        for part in file.components() {
            dest.push(part);
            ensure!(
                !dest.is_symlink(),
                "refusing to restore through symlink {}",
                dest.display()
            );
        }
        if dest.is_file()
            && hash(&dest)? == entry.digest
            && platform::mode(&dest.metadata()?) == entry.mode
        {
            continue;
        }
        copy_atomic(&base.join(rel), &dest, entry.mode)?;
        progress!("RESTORE", "{label} {}", file.display());
    }
    Ok(marker)
}

/// Reject extra fields or concatenated messages from incompatible schemas.
pub fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let (value, tail) = postcard::take_from_bytes(bytes)?;
    ensure!(tail.is_empty(), "trailing Postcard data");
    Ok(value)
}

/// Use an explicit domain and schema version for positional binary keys.
pub fn key(domain: &'static str, value: impl Serialize) -> Result<String> {
    let hash = postcard::to_io(&(domain, value), blake3::Hasher::new())?;
    Ok(hash.finalize().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_keys_separate_schemas() {
        assert_ne!(key("first", false).unwrap(), key("second", 0u8).unwrap());
    }

    #[test]
    fn blob_paths_are_always_hex() {
        let entry = Entry {
            digest: [0xab; 32],
            mode: 0o644,
        };
        assert!(blob(&entry).ends_with(Path::new("cas/blake3/ab").join("ab".repeat(32))));
    }
}
