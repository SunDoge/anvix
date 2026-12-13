//! Action manifests are committed last. CAS blobs never share a writable inode
//! with action outputs, even when two different actions generate identical bytes.
use super::*;
use std::{io::Write, os::unix::fs::PermissionsExt};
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
    let parent = dest.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    let mut input = fs::File::open(src)?;
    if rustix::fs::ioctl_ficlone(temp.as_file(), &input).is_err() {
        std::io::copy(&mut input, &mut temp)?;
    }
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    temp.persist(dest)?;
    Ok(())
}

fn store(dir: &Path, stamp: &Path, id: &str) -> Result<()> {
    let entries = manifest(dir)?;
    for (path, entry) in &entries {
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
fn lookup(dir: &Path, stamp: &Path, id: &str, name: &str) -> Result<bool> {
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
        return Ok(false);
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
    Ok(true)
}

pub fn action(
    label: &str,
    id: &str,
    name: &str,
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let dir = Path::new(".anvix/cache/blake3-v1").join(id);
    let stamp = dir.with_extension("json");
    let output = dir.join(name);
    if stamp.is_file() {
        match lookup(&dir, &stamp, id, name) {
            Ok(restored) => {
                eprintln!(" {}  {label}", if restored { "RESTORE" } else { "HIT" });
                return Ok(output.canonicalize()?);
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
    build(&dir)?;
    ensure!(output.is_file(), "missing output {}", output.display());
    store(&dir, &stamp, id)?;
    Ok(output.canonicalize()?)
}
