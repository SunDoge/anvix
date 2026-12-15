//! Action manifests are committed last. CAS blobs never share a writable inode
//! with action outputs, even when two different actions generate identical bytes.
use anvix_platform as platform;
use anvix_platform::{files, files::safe};
use anvix_trace::{self as trace, progress};
use anyhow::{Context as _, Result, ensure};
use fingerprint::hash;
use progress::Action;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tempfile::NamedTempFile;

pub mod fingerprint;
mod remote;
pub use anvix_remote::Settings;
use remote::{Outputs, shared};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    digest: String,
    mode: u32,
}
type Manifest = BTreeMap<PathBuf, Entry>;

fn collect(root: &Path, dir: &Path, entries: &mut Manifest) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            "unsupported output {}",
            path.display()
        );
        if meta.is_dir() {
            collect(root, &path, entries)?;
        } else {
            let digest = fingerprint::digest(&path, &meta)?;
            entries.insert(
                path.strip_prefix(root)?.into(),
                Entry {
                    digest: digest.to_string(),
                    mode: platform::mode(&meta),
                },
            );
        }
    }
    Ok(())
}

fn manifest(dir: &Path) -> Result<Manifest> {
    let mut entries = Manifest::new();
    ensure!(dir.symlink_metadata()?.is_dir(), "invalid action directory");
    collect(dir, dir, &mut entries)?;
    Ok(entries)
}

fn blob(entry: &Entry) -> Result<PathBuf> {
    let digest = blake3::Hash::from_hex(&entry.digest)?.to_string();
    Ok(Path::new(".anvix/cas/blake3")
        .join(&digest[..2])
        .join(digest))
}

fn copy_atomic(src: &Path, dest: &Path, mode: u32) -> Result<()> {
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
    temp.persist(dest)?;
    Ok(())
}

fn store(dir: &Path, stamp: &Path, id: &str, entries: &Manifest) -> Result<()> {
    let _store = trace::span("io", "CAS store");
    for (path, entry) in entries {
        let dest = blob(entry)?;
        if !dest.is_file() || hash(&dest)? != entry.digest {
            copy_atomic(&dir.join(path), &dest, 0o444)?;
        }
    }
    let checksum = key((id, &entries))?;
    let mut temp = NamedTempFile::new_in(stamp.parent().unwrap())?;
    serde_json::to_writer(&mut temp, &(checksum, entries))?;
    temp.flush()?;
    temp.persist(stamp)?;
    Ok(())
}

// Restore an evicted output tree without executing the tool. A modified file,
// malformed manifest or missing/corrupt blob instead forces a fresh action.
fn lookup(dir: &Path, stamp: &Path, id: &str, name: &str) -> Result<(bool, Manifest)> {
    let (checksum, expected): (String, Manifest) = serde_json::from_slice(&fs::read(stamp)?)?;
    ensure!(
        key((id, &expected))? == checksum && expected.contains_key(Path::new(name)),
        "invalid manifest"
    );
    let actual = if dir.try_exists()? {
        manifest(dir)?
    } else {
        Manifest::new()
    };
    ensure!(
        actual.iter().all(|(p, e)| expected.get(p) == Some(e)),
        "modified outputs"
    );
    if actual.len() == expected.len() {
        return Ok((false, expected));
    }
    for (path, entry) in &expected {
        if actual.contains_key(path) {
            continue;
        }
        safe(path.to_str().context("invalid cached path")?)?;
        let src = blob(entry)?;
        ensure!(hash(&src)? == entry.digest, "invalid CAS blob");
        copy_atomic(&src, &dir.join(path), entry.mode & 0o777)?;
    }
    Ok((true, expected))
}

// An advisory pointer to the last successful action in a series. Resolve
// through the normal manifest checks before using any incremental inputs.
pub fn previous(series: &str, name: &str) -> Option<PathBuf> {
    let root = Path::new(".anvix/cache/blake3-v1");
    let revision = fs::read_to_string(root.join("previous").join(series)).ok()?;
    blake3::Hash::from_hex(&revision).ok()?;
    let id = key((series, revision)).ok()?;
    let dir = root.join(&id);
    lookup(&dir, &dir.with_extension("json"), &id, name).ok()?;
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
    let (restored, _) = lookup(&dir, &dir.with_extension("json"), id, name).ok()?;
    event.record("outcome", if restored { "restore" } else { "hit" });
    log_reuse(label, restored);
    dir.join(name).canonicalize().ok()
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
) -> Result<(PathBuf, Manifest)> {
    cached_with_fetch(label, id, name, |_| Ok(None), build)
}

fn cached_with_fetch(
    label: &str,
    id: &str,
    name: &str,
    fetch: impl FnOnce(&Path) -> Result<Option<Manifest>>,
    build: impl FnOnce(&Path) -> Result<Manifest>,
) -> Result<(PathBuf, Manifest)> {
    let dir = Path::new(".anvix/cache/blake3-v1").join(id);
    let cache = trace::span("cache", label);
    cache.record("key", id);
    cache.record("outcome", "failed");
    tracing::trace!(target: "anvix::cache", target_label = label, key = id, "checking action cache");
    let stamp = dir.with_extension("json");
    let output = dir.join(name);
    if stamp.is_file() {
        match lookup(&dir, &stamp, id, name) {
            Ok((restored, entries)) => {
                cache.record("outcome", if restored { "restore" } else { "hit" });
                log_reuse(label, restored);
                return Ok((output.canonicalize()?, entries));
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
    fs::create_dir_all(&dir)?;
    let (entries, outcome) = if let Some(entries) = fetch(&dir)? {
        progress::action(Action::Remote, label);
        (entries, "remote")
    } else {
        progress::action(Action::Run, label);
        (build(&dir)?, "run")
    };
    ensure!(output.is_file(), "missing output {}", output.display());
    store(&dir, &stamp, id, &entries)?;
    tracing::debug!(target: "anvix::cache", target_label = label, outcome, "action completed");
    cache.record("outcome", outcome);
    Ok((output.canonicalize()?, entries))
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
static GENERATED: Mutex<BTreeMap<String, Vec<String>>> = Mutex::new(BTreeMap::new());

// A verified product is a DICE hit only if the recipe was not evaluated
// again (a changed dependency may still invalidate a verified output).
type Verified = Vec<(String, bool)>;
static VERIFIED: Mutex<BTreeMap<String, Verified>> = Mutex::new(BTreeMap::new());

pub fn begin_verification() {
    VERIFIED.lock().unwrap().clear();
}

#[cfg(target_os = "linux")]
pub fn report_reuse() {
    for (name, restored) in std::mem::take(&mut *VERIFIED.lock().unwrap()) {
        for (i, (id, restored)) in restored.into_iter().enumerate() {
            let label = if i == 0 {
                name.clone()
            } else {
                format!("{name} publish")
            };
            trace::span("cache", &label)
                .record("key", id.as_str())
                .record("outcome", if restored { "restore" } else { "hit" });
            log_reuse(&label, restored);
        }
    }
}

pub fn dirty(label: &str, out: &str) -> bool {
    let Some(ids) = GENERATED.lock().unwrap().get(label).cloned() else {
        return true;
    };
    let mut restored = Vec::new();
    for id in ids {
        let dir = Path::new(".anvix/cache/blake3-v1").join(&id);
        let check = trace::span("verify", label);
        let result = lookup(&dir, &dir.with_extension("json"), &id, out);
        check.record(
            "outcome",
            match &result {
                Ok((true, _)) => "restore",
                Ok((false, _)) => "valid",
                Err(_) => "invalid",
            },
        );
        let Ok((changed, _)) = result else {
            return true;
        };
        restored.push((id, changed));
    }
    VERIFIED.lock().unwrap().insert(label.to_owned(), restored);
    false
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
    let (path, mut entries) = shared(label, id, out, Outputs::Generated(out), remote, |dir| {
        build(dir)?;
        manifest(dir)
    })?;
    if publish.is_empty() {
        GENERATED
            .lock()
            .unwrap()
            .insert(label.to_owned(), vec![id.to_owned()]);
        return Ok(path);
    }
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
    let view = key(("published-v1", label, out, &entries))?;
    let root = Path::new(".anvix/cache/blake3-v1").join(id);
    let (result, _) = cached(&format!("{label} publish"), &view, out, |dest| {
        for (file, entry) in &entries {
            copy_atomic(&root.join(file), &dest.join(file), entry.mode)?;
        }
        Ok(entries)
    })?;
    GENERATED
        .lock()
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
        digest: fingerprint::digest(src, &meta)?.to_string(),
        mode: platform::mode(&meta),
    };
    let id = key(("file-snapshot-v1", label, out, &entry))?;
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
    let id = key(("tool-v1", label, out, &entries))?;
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
    for (rel, entry) in entries {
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
        copy_atomic(&base.join(&rel), &dest, entry.mode)?;
        progress!("RESTORE", "{label} {}", file.display());
    }
    Ok(marker)
}

/// Stable action and manifest IDs share one canonical JSON encoding.
pub fn key(x: impl Serialize) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(&x)?).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_manifest_wire_format_stays_compatible() {
        let entries = Manifest::from([(
            PathBuf::from("out"),
            Entry {
                digest: "abc".into(),
                mode: 0o755,
            },
        )]);
        let legacy = br#"["action",{"out":{"digest":"abc","mode":493}}]"#;
        assert_eq!(
            key(("action", &entries)).unwrap(),
            blake3::hash(legacy).to_string()
        );
    }

    #[test]
    fn invalid_blob_identifiers_cannot_escape_the_cas() {
        for digest in ["../escape", "ab", "not a digest"] {
            assert!(
                blob(&Entry {
                    digest: digest.into(),
                    mode: 0o644
                })
                .is_err()
            );
        }
    }
}
