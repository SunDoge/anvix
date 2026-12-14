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
    let mut event = trace::span("cache", label);
    event.outcome = "miss";
    let (restored, _) = lookup(&dir, &dir.with_extension("json"), id, name).ok()?;
    event.outcome = if restored { "restore" } else { "hit" };
    eprintln!(" {}  {label}", if restored { "RESTORE" } else { "HIT" });
    dir.join(name).canonicalize().ok()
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
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    let (entries, outcome) = if let Some(entries) = fetch(&dir)? {
        eprintln!(" REMOTE  {label}");
        (entries, "remote")
    } else {
        eprintln!(" RUN  {label}");
        (build(&dir)?, "run")
    };
    ensure!(output.is_file(), "missing output {}", output.display());
    store(&dir, &stamp, id, &entries)?;
    cache.outcome = outcome;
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

// Optional trusted HTTP object store. Publish the action manifest last,
// so an interrupted upload can never advertise a complete action.
struct Remote(String);

impl Remote {
    fn transfer(&self, key: &str, path: &Path, upload: bool) -> Result<()> {
        ensure!(
            self.0.starts_with("https://") || self.0.starts_with("http://"),
            "expected HTTP cache URL"
        );
        let mut cmd = Command::new("curl");
        cmd.args([
            "--disable",
            "--globoff",
            "--silent",
            "--fail",
            "--connect-timeout",
            "2",
            "--max-time",
            "30",
        ]);
        if upload {
            cmd.arg("--upload-file")
                .arg(path)
                .args(["--output", "/dev/null"]);
        } else {
            cmd.arg("--output").arg(path);
        }
        cmd.arg(format!("{}/{}", self.0.trim_end_matches('/'), key));
        let _slot = scheduler::command(&mut cmd)?;
        ensure!(cmd.status()?.success(), "remote cache object unavailable");
        Ok(())
    }

    fn fetch(
        &self,
        id: &str,
        dir: &Path,
        include: &[String],
        exclude: &[String],
    ) -> Result<Manifest> {
        let tmp = NamedTempFile::new_in(".anvix")?;
        self.transfer(&format!("ac/{id}"), tmp.path(), false)?;
        let (checksum, entries): (String, Manifest) =
            serde_json::from_reader(fs::File::open(tmp.path())?)?;
        ensure!(
            key((id, &entries))? == checksum && entries.contains_key(Path::new("success")),
            "invalid remote manifest"
        );
        let matches = |list: &[String], file: &Path| {
            list.iter().any(|pat| {
                glob::Pattern::new(pat).is_ok_and(|p| {
                    p.matches_path_with(
                        file,
                        glob::MatchOptions {
                            require_literal_separator: true,
                            ..Default::default()
                        },
                    )
                })
            })
        };
        for (rel, entry) in &entries {
            if rel == Path::new("success") {
                fs::write(dir.join(rel), id)?;
                continue;
            }
            let file = rel.strip_prefix("files")?;
            safe(file.to_str().context("invalid output path")?)?;
            ensure!(
                !files::ignored(file) && matches(include, file) && !matches(exclude, file),
                "undeclared remote output"
            );
            ensure!(entry.mode <= 0o777, "invalid remote mode");
            let src = blob(entry)?;
            let dest = dir.join(rel);
            if src.is_file() && hash(&src)? == entry.digest {
                copy_atomic(&src, &dest, entry.mode)?;
            } else {
                fs::create_dir_all(dest.parent().unwrap())?;
                self.transfer(&format!("cas/{}", entry.digest), &dest, false)?;
                ensure!(hash(&dest)? == entry.digest, "remote digest mismatch");
                fs::set_permissions(dest, fs::Permissions::from_mode(entry.mode))?;
            }
        }
        ensure!(
            manifest(dir)? == entries,
            "remote outputs do not match manifest"
        );
        Ok(entries)
    }

    fn upload(&self, id: &str, entries: &Manifest, dir: &Path) -> Result<()> {
        for (file, entry) in entries {
            if file != Path::new("success") {
                self.transfer(&format!("cas/{}", entry.digest), &blob(entry)?, true)?;
            }
        }
        self.transfer(&format!("ac/{id}"), &dir.with_extension("json"), true)
    }
}

// A script writes in its package. Snapshot declared files and materialize
// them on cache hits, without copying node_modules or following symlinks.
pub fn script(
    label: &str,
    id: &str,
    pkg: &Path,
    include: &[String],
    exclude: &[String],
    build: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    let remote = env::var("ANVIX_JS_CACHE_URL").ok().map(Remote);
    let mut fresh = false;
    let (marker, entries) = cached_with_fetch(
        label,
        id,
        "success",
        |dir| {
            if let Some(remote) = &remote {
                let mut event = trace::span("remote", label);
                let tmp = tempfile::tempdir_in(".anvix")?;
                if let Ok(entries) = remote.fetch(id, tmp.path(), include, exclude) {
                    fs::rename(tmp.path(), dir)?;
                    event.outcome = "hit";
                    return Ok(Some(entries));
                }
                event.outcome = "miss";
            }
            Ok(None)
        },
        |dir| {
            fresh = true;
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
                    src.metadata()?.permissions().mode() & 0o777,
                )?;
            }
            fs::write(dir.join("success"), id)?;
            manifest(dir)
        },
    )?;
    let base = marker.parent().unwrap();
    if fresh
        && env::var("ANVIX_JS_CACHE_WRITE").as_deref() == Ok("1")
        && let Some(remote) = remote
        && let Err(err) = remote.upload(id, &entries, base)
    {
        eprintln!("warning: remote upload failed for {label}: {err}");
    }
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
            && dest.metadata()?.permissions().mode() & 0o777 == entry.mode
        {
            continue;
        }
        copy_atomic(&base.join(&rel), &dest, entry.mode)?;
        eprintln!(" RESTORE  {label} {}", file.display());
    }
    Ok(marker)
}
