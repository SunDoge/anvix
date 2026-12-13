//! Action manifests are committed last. CAS blobs never share a writable inode
//! with action outputs, even when two different actions generate identical bytes.
use super::*;
use std::{
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    sync::Mutex,
};
use tempfile::NamedTempFile;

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
                    mode: meta.permissions().mode() & 0o777,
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
    let mut copy = trace::span("io", "copy");
    let parent = dest.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    let mut input = fs::File::open(src)?;
    // Cloning a large, freshly linked file on Btrfs waits for dirty extents
    // to reach disk. Explicit reads avoid the same wait in copy_file_range.
    const BTRFS_SUPER_MAGIC: u32 = 0x9123_683e;
    let meta = input.metadata()?;
    copy.bytes = Some(meta.len());
    if meta.len() >= 64 * 1024 * 1024
        && fingerprint::recent(&meta)
        && rustix::fs::fstatfs(&input).is_ok_and(|s| s.f_type as u32 == BTRFS_SUPER_MAGIC)
    {
        copy.outcome = "buffered";
        let mut buf = vec![0; 1024 * 1024];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            temp.write_all(&buf[..n])?;
        }
    } else if rustix::fs::ioctl_ficlone(temp.as_file(), &input).is_err() {
        copy.outcome = "fallback";
        std::io::copy(&mut input, &mut temp)?;
    } else {
        copy.outcome = "reflink";
    }
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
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

fn cached(
    label: &str,
    id: &str,
    name: &str,
    build: impl FnOnce(&Path) -> Result<Manifest>,
) -> Result<(PathBuf, Manifest)> {
    let dir = Path::new(".anvix/cache/blake3-v1").join(id);
    let mut cache = trace::span("cache", label);
    cache.outcome = "failed";
    let stamp = dir.with_extension("json");
    let output = dir.join(name);
    if stamp.is_file() {
        match lookup(&dir, &stamp, id, name) {
            Ok((restored, entries)) => {
                cache.outcome = if restored { "restore" } else { "hit" };
                eprintln!(" {}  {label}", if restored { "RESTORE" } else { "HIT" });
                return Ok((output.canonicalize()?, entries));
            }
            Err(err) => eprintln!(" MISS  {label}: {err}"),
        }
        fs::remove_file(&stamp)?;
    }
    eprintln!(" RUN  {label}");
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    let entries = build(&dir)?;
    ensure!(output.is_file(), "missing output {}", output.display());
    store(&dir, &stamp, id, &entries)?;
    cache.outcome = "run";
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
static VERIFIED: Mutex<BTreeMap<String, Vec<bool>>> = Mutex::new(BTreeMap::new());

pub fn begin_verification() {
    VERIFIED.lock().unwrap().clear();
}

pub fn report_reuse() {
    for (name, restored) in std::mem::take(&mut *VERIFIED.lock().unwrap()) {
        for (i, restored) in restored.into_iter().enumerate() {
            let label = if i == 0 {
                name.clone()
            } else {
                format!("{name} publish")
            };
            trace::span("cache", &label).outcome = if restored { "restore" } else { "hit" };
            eprintln!(" {}  {label}", if restored { "RESTORE" } else { "HIT" });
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
        let mut check = trace::span("verify", label);
        let result = lookup(&dir, &dir.with_extension("json"), &id, out);
        check.outcome = match &result {
            Ok((true, _)) => "restore",
            Ok((false, _)) => "valid",
            Err(_) => "invalid",
        };
        let Ok((changed, _)) = result else {
            return true;
        };
        restored.push(changed);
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
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    VERIFIED.lock().unwrap().remove(label);
    let (path, mut entries) = cached(label, id, out, |dir| {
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
        mode: meta.permissions().mode() & 0o777,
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
