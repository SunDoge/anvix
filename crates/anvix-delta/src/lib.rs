//! Restore a file or directory from a trusted Anvix delta.
//!
//! Authenticate the patch (for example via a signed release manifest) before
//! calling [apply]. Embedded hashes detect corruption, not publisher identity.
//! Use immutable inputs and an application-owned staging directory.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};

#[cfg(feature = "generate")]
mod generate;
#[cfg(feature = "generate")]
pub use generate::create;

const MAGIC: &[u8; 8] = b"ANVXDLT\x01";
const MAX_FILE: usize = 256 << 20;
const MAX_RECORD: usize = 16384;
const MAX_COUNT: usize = 100_000;
const MAX_TREE: u64 = 8 << 30;
type Hash = [u8; 32];

/// Codec used for same-path changes. Full replacements are Zstd frames.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Algorithm {
    Bsdiff,
    Zstd,
}

#[derive(Serialize, Deserialize)]
struct Header {
    algorithm: Algorithm,
    directory: bool,
    base: Hash,
    count: u32,
}
#[derive(Serialize, Deserialize)]
enum Action {
    Reuse(String),
    Full,
    Diff { decoded: u32 },
}
#[derive(Serialize, Deserialize)]
struct Record {
    path: String,
    mode: u32,
    hash: Hash,
    size: u32,
    bytes: u32,
    action: Action,
}

// Use portable names even when creating a patch on a Unix host.
fn validate(name: &str) -> Result<()> {
    ensure!(name.len() <= 4096, "path too long");
    for part in name.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !part.is_empty()
                && !part.ends_with([' ', '.'])
                && !part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                && !part.chars().any(char::is_control)
                && !matches!(
                    stem.as_str(),
                    "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
                )
                && !["COM", "LPT"].iter().any(|prefix| stem
                    .strip_prefix(prefix)
                    .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))),
            "invalid delta path {name:?}"
        );
    }
    Ok(())
}

struct Tree {
    root: PathBuf,
    directory: bool,
    files: BTreeMap<String, Hash>,
    total: u64,
}
impl Tree {
    fn scan(root: &Path) -> Result<Self> {
        let meta = root.symlink_metadata()?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            "expected regular file or directory"
        );
        let mut tree = Self {
            root: root.into(),
            directory: meta.is_dir(),
            files: BTreeMap::new(),
            total: 0,
        };
        tree.visit("", 0)?;
        Ok(tree)
    }
    fn path(&self, name: &str) -> PathBuf {
        if self.directory {
            self.root.join(name)
        } else {
            self.root.clone()
        }
    }
    fn visit(&mut self, name: &str, depth: usize) -> Result<()> {
        ensure!(depth <= 128, "directory nesting too deep");
        let path = self.path(name);
        let meta = path.symlink_metadata()?;
        if meta.is_dir() {
            for entry in fs::read_dir(path)? {
                let part = entry?
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("non-UTF8 filename"))?;
                validate(&part)?;
                let child = if name.is_empty() {
                    part
                } else {
                    format!("{name}/{part}")
                };
                validate(&child)?;
                self.visit(&child, depth + 1)?;
            }
        } else {
            ensure!(
                meta.is_file(),
                "unsupported link or special file: {}",
                path.display()
            );
            ensure!(
                meta.len() <= MAX_FILE as u64,
                "file exceeds 256 MiB: {}",
                path.display()
            );
            self.total += meta.len();
            ensure!(
                self.total <= MAX_TREE && self.files.len() < MAX_COUNT,
                "delta input too large"
            );
            let hash = blake3::Hasher::new()
                .update_reader(File::open(path)?)?
                .finalize();
            self.files.insert(name.into(), *hash.as_bytes());
        }
        Ok(())
    }
    fn fingerprint(&self) -> Hash {
        let mut h = blake3::Hasher::new();
        for (path, hash) in &self.files {
            h.update(path.as_bytes()).update(&[0]).update(hash);
        }
        *h.finalize().as_bytes()
    }
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let hash = self.files.get(name).context("missing delta source")?;
        let data = fs::read(self.path(name))?;
        ensure!(
            blake3::hash(&data).as_bytes() == hash,
            "delta source changed"
        );
        Ok(data)
    }
}

fn record<T: serde::de::DeserializeOwned>(reader: &mut impl Read) -> Result<T> {
    let mut len = [0; 4];
    reader.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    ensure!(n <= MAX_RECORD, "oversize delta record");
    let mut buf = vec![0; n];
    reader.read_exact(&mut buf)?;
    let (value, extra) = postcard::take_from_bytes(&buf)?;
    ensure!(extra.is_empty(), "invalid record length");
    Ok(value)
}

fn decompress(bytes: &[u8], len: usize, base: Option<&[u8]>) -> Result<Vec<u8>> {
    use mzstd::dictionary::{DecodeDictionary, DictionaryContent};
    let mut data = vec![0; len];
    let limits = mzstd::DecodeLimits::default().with_max_window_log(29)?;
    let mut decoder = mzstd::Decompressor::new(mzstd::DecoderConfig::default().with_limits(limits));
    let written = if let Some(old) = base {
        let dict = DecodeDictionary::new(old, DictionaryContent::Raw)?;
        decoder.decompress_with_dictionary_to_slice(&dict, bytes, &mut data)?
    } else {
        decoder.decompress_to_slice(bytes, &mut data)?
    };
    ensure!(written == len, "incorrect decoded length");
    Ok(data)
}

fn restore(src: &Tree, algorithm: Algorithm, r: &Record, bytes: &[u8]) -> Result<Vec<u8>> {
    let size = r.size as usize;
    let data = match &r.action {
        Action::Reuse(name) => {
            ensure!(bytes.is_empty(), "unexpected reuse payload");
            src.read(name)?
        }
        Action::Full => decompress(bytes, size, None)?,
        Action::Diff { decoded } => {
            let old = src.read(&r.path)?;
            match algorithm {
                Algorithm::Zstd => {
                    ensure!(*decoded == r.size, "invalid zstd length");
                    decompress(bytes, size, Some(&old))?
                }
                Algorithm::Bsdiff => {
                    ensure!((*decoded as usize) <= 2 * MAX_FILE, "oversize bsdiff");
                    let diff = decompress(bytes, *decoded as usize, None)?;
                    let mut output = Vec::with_capacity(size);
                    bsdiff::patch(&old, &mut &diff[..], &mut output)?;
                    output
                }
            }
        }
    };
    ensure!(
        data.len() == size && blake3::hash(&data).as_bytes() == &r.hash,
        "restored file verification failed: {}",
        r.path
    );
    Ok(data)
}

fn write_file(file: &mut File, data: &[u8], mode: u32) -> Result<()> {
    file.write_all(data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

/// Restore into a new path. Never modifies the base or replaces an existing
/// destination. A directory represents regular files only, without empty dirs.
/// Returns the codec specified by the patch.
pub fn apply(
    base: impl AsRef<Path>,
    patch: impl AsRef<Path>,
    destination: impl AsRef<Path>,
) -> Result<Algorithm> {
    let dst = destination.as_ref();
    ensure!(!dst.try_exists()?, "destination already exists");
    let mut file = File::open(patch)?;
    let len = file
        .metadata()?
        .len()
        .checked_sub(32)
        .context("truncated delta")?;
    let digest = blake3::Hasher::new()
        .update_reader((&mut file).take(len))?
        .finalize();
    let mut expected = [0; 32];
    file.read_exact(&mut expected)?;
    ensure!(digest.as_bytes() == &expected, "delta checksum mismatch");
    file.rewind()?;
    let mut input = file.take(len);
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "unsupported delta format");
    let header: Header = record(&mut input)?;
    let src = Tree::scan(base.as_ref())?;
    ensure!(
        src.directory == header.directory && src.fingerprint() == header.base,
        "wrong delta base"
    );
    ensure!(
        header.count as usize <= MAX_COUNT && (src.directory || header.count == 1),
        "invalid delta count"
    );
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if src.directory {
        ensure!(
            !parent.canonicalize()?.starts_with(src.root.canonicalize()?),
            "destination inside base directory"
        );
    }
    let stage = tempfile::tempdir_in(parent)?;
    let mut total = 0u64;
    let mut last = None;
    for _ in 0..header.count {
        let r: Record = record(&mut input)?;
        let path = if header.directory {
            validate(&r.path)?;
            ensure!(
                last.as_ref().is_none_or(|p| p < &r.path),
                "unsorted or duplicate delta path"
            );
            last = Some(r.path.clone());
            stage.path().join(&r.path)
        } else {
            ensure!(r.path.is_empty(), "unexpected file name");
            stage.path().join("file")
        };
        total += r.size as u64;
        ensure!(
            total <= MAX_TREE
                && r.size as usize <= MAX_FILE
                && r.bytes as usize <= MAX_FILE + (4 << 20),
            "oversize delta entry"
        );
        let mut bytes = vec![0; r.bytes as usize];
        input.read_exact(&mut bytes)?;
        let data = restore(&src, header.algorithm, &r, &bytes)?;
        fs::create_dir_all(path.parent().unwrap())?;
        write_file(&mut File::create_new(path)?, &data, r.mode)?;
    }
    ensure!(input.limit() == 0, "trailing delta data");
    if header.directory {
        fs::rename(stage.path(), dst)?;
    } else {
        fs::hard_link(stage.path().join("file"), dst)?;
    }
    Ok(header.algorithm)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reject_nonportable_paths() {
        for path in [
            "",
            ".",
            "..",
            "/root",
            "a//b",
            "file/../escape",
            "C:/dir",
            "dir\\file",
            "a/b:stream",
            "dir/aux.txt",
            "com1",
            "trailing.",
        ] {
            assert!(super::validate(path).is_err(), "{path:?}");
        }
        assert!(super::validate("lib/插件.so").is_ok());
    }
}
