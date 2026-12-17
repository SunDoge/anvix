//! Check the original bytes before extraction. Never create links in the
//! output tree: the action cache stores only directories and regular files.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256, Sha384};
use std::io::{self, Read, Write};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub executable: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blake3: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
}

fn update(digest: &mut impl Digest, path: &Path) -> Result<()> {
    let mut f = fs::File::open(path)?;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        digest.update(&buf[..n]);
    }
}
impl Archive {
    pub fn validate(&self) -> Result<()> {
        safe(&self.executable)?;
        self.validate_download()
    }

    pub fn validate_source(&self) -> Result<()> {
        self.validate_download()?;
        ensure!(
            self.executable.is_empty() && self.format() != "binary",
            "expected a source archive"
        );
        Ok(())
    }

    pub(super) fn validate_download(&self) -> Result<()> {
        ensure!(!self.urls.is_empty(), "archive requires download URLs");
        for url in &self.urls {
            let parsed = reqwest::Url::parse(url)?;
            ensure!(
                matches!(parsed.scheme(), "https" | "http" | "file"),
                "unsupported archive URL"
            );
        }
        match (&self.sha256, &self.blake3, &self.integrity) {
            (Some(d), None, None) | (None, Some(d), None) => ensure!(
                d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit()),
                "expected 64 hex digits"
            ),
            (None, None, Some(s)) => ensure!(
                STANDARD
                    .decode(
                        s.strip_prefix("sha384-")
                            .context("expected sha384 integrity")?
                    )?
                    .len()
                    == 48,
                "invalid sha384 integrity"
            ),
            _ => bail!("archive requires exactly one checksum"),
        }
        ensure!(
            matches!(
                self.format(),
                "zip" | "tar.gz" | "tar" | "tar.xz" | "tar.zst" | "deb" | "binary"
            ),
            "unknown archive format"
        );
        Ok(())
    }

    fn format(&self) -> &str {
        self.format.as_deref().unwrap_or_else(|| {
            let path = self.urls[0].split(['?', '#']).next().unwrap();
            if path.ends_with(".zip") {
                "zip"
            } else if path.ends_with(".tgz") || path.ends_with(".tar.gz") {
                "tar.gz"
            } else if path.ends_with(".tar.xz") {
                "tar.xz"
            } else if path.ends_with(".tar.zst") {
                "tar.zst"
            } else if path.ends_with(".deb") {
                "deb"
            } else if path.ends_with(".tar") {
                "tar"
            } else {
                "binary"
            }
        })
    }

    fn verify(&self, path: &Path) -> Result<()> {
        let ok = if let Some(expected) = &self.blake3 {
            let mut hasher = blake3::Hasher::new();
            hasher.update_reader(fs::File::open(path)?)?;
            blake3::Hasher::finalize(&hasher)
                .to_hex()
                .as_str()
                .eq_ignore_ascii_case(expected)
        } else if let Some(expected) = &self.sha256 {
            let mut digest = Sha256::new();
            update(&mut digest, path)?;
            hex::encode(digest.finalize()).eq_ignore_ascii_case(expected)
        } else {
            let mut digest = Sha384::new();
            update(&mut digest, path)?;
            self.integrity
                .as_ref()
                .is_some_and(|s| s == &format!("sha384-{}", STANDARD.encode(digest.finalize())))
        };
        ensure!(ok, "archive checksum mismatch");
        Ok(())
    }

    pub fn download(&self) -> Result<PathBuf> {
        self.validate_download()?;
        let downloads = cache::downloads();
        let root = downloads.as_path();
        fs::create_dir_all(root)?;
        let dest = root.join(key(
            "archive-content",
            (&self.sha256, &self.blake3, &self.integrity),
        )?);
        if dest.is_file() && self.verify(&dest).is_ok() {
            cache::maintenance::touch(&dest);
            return Ok(dest);
        }
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dest.with_extension("lock"))?;
        lock.lock()?;
        if dest.is_file() && self.verify(&dest).is_ok() {
            cache::maintenance::touch(&dest);
            return Ok(dest);
        }
        let mut errors = vec![];
        for url in &self.urls {
            let mut tmp = tempfile::NamedTempFile::new_in(root)?;
            match fetch(
                url,
                tmp.as_file_mut(),
                u64::MAX,
                reqwest::redirect::Policy::default(),
            )
            .and_then(|_| self.verify(tmp.path()))
            {
                Ok(()) => {
                    tmp.persist(&dest)?;
                    return Ok(dest);
                }
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        bail!("all download mirrors failed: {}", errors.join(", "))
    }

    pub fn extract(&self, dir: &Path) -> Result<()> {
        let file = fs::File::open(self.download()?)?;
        if self.format() == "binary" {
            return write_file(dir, Path::new(&self.executable), file, true);
        }
        let mut links = Links::new();
        unpack(self.format(), file, dir, &mut links)?;
        resolve_links(dir, &links)
    }

    pub fn install(&self, spec: &str) -> Result<PathBuf> {
        self.validate()?;
        let id = key("archive-v1", config_digest(self)?)?;
        let exe = &self.executable;
        action(&format!("toolchain {spec}"), &id, exe, |dir| {
            self.extract(dir)?;
            let path = dir.join(exe);
            ensure!(path.is_file(), "missing archive executable {exe}");
            platform::set_mode(&fs::File::open(path)?, 0o755)?;
            Ok(())
        })
    }
}

pub(super) fn registry_bytes(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fetch(url, &mut bytes, limit, reqwest::redirect::Policy::none())?;
    Ok(bytes)
}

fn fetch(
    url: &str,
    out: &mut (impl Write + Send),
    mut remaining: u64,
    redirects: reqwest::redirect::Policy,
) -> Result<()> {
    let parsed = reqwest::Url::parse(url)?;
    if parsed.scheme() == "file" {
        let path = parsed
            .to_file_path()
            .map_err(|_| anyhow::anyhow!("invalid file URL"))?;
        io::copy(&mut fs::File::open(path)?, out)?;
        return Ok(());
    }
    ensure!(
        env::var("ANVIX_OFFLINE").as_deref() != Ok("1"),
        "offline and download not cached"
    );
    progress!("DOWNLOAD", "{}", parsed.path());
    // Tool resolution is synchronous both during analysis and on Rayon.
    // Isolate network polling so neither context nests the main Tokio runtime.
    std::thread::scope(|scope| {
        scope
            .spawn(move || -> Result<()> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(async {
                        let mut response = reqwest::Client::builder()
                            .redirect(redirects)
                            .user_agent("anvix")
                            .timeout(std::time::Duration::from_secs(600))
                            .build()?
                            .get(parsed)
                            .send()
                            .await
                            .map_err(|e| e.without_url())?
                            .error_for_status()
                            .map_err(|e| e.without_url())?;
                        ensure!(
                            response.status().is_success(),
                            "unexpected HTTP status {}",
                            response.status()
                        );
                        while let Some(bytes) = response.chunk().await? {
                            remaining = remaining
                                .checked_sub(bytes.len() as u64)
                                .context("download too large")?;
                            out.write_all(&bytes)?;
                        }
                        Ok(())
                    })
            })
            .join()
            .map_err(|_| anyhow::anyhow!("download worker failed"))?
    })
}

pub(super) fn check(path: &Path) -> Result<()> {
    let s = path.to_str().context("non UTF-8 archive entry")?;
    ensure!(!s.contains(['\\', ':']), "invalid archive path {s}");
    safe(s)
}
fn write_file(root: &Path, path: &Path, mut src: impl Read, executable: bool) -> Result<()> {
    check(path)?;
    let dest = root.join(path);
    fs::create_dir_all(dest.parent().unwrap())?;
    let mut file = fs::File::create_new(dest)?;
    io::copy(&mut src, &mut file)?;
    platform::set_mode(&file, if executable { 0o755 } else { 0o644 })?;
    Ok(())
}

pub(super) type Links = BTreeMap<PathBuf, PathBuf>;

fn tar(format: &str, input: impl Read, root: &Path, links: &mut Links) -> Result<()> {
    match format {
        "tar" => unpack_tar(input, root, links),
        "tar.gz" => unpack_tar(flate2::read::GzDecoder::new(input), root, links),
        "tar.xz" => unpack_tar(lzma_rust2::XzReader::new(input, true), root, links),
        "tar.zst" => unpack_tar(ruzstd::decoding::StreamingDecoder::new(input)?, root, links),
        _ => bail!("unsupported data archive {format}"),
    }
}
fn deb(input: fs::File, root: &Path, links: &mut Links) -> Result<()> {
    let mut deb = ar::Archive::new(input);
    let mut found = false;
    while let Some(entry) = deb.next_entry() {
        let entry = entry?;
        if let Some(format) = entry.header().identifier().strip_prefix(b"data.") {
            ensure!(!found, "multiple deb data archives");
            let format = std::str::from_utf8(format)?.to_owned();
            tar(&format, entry, root, links)?;
            found = true;
        }
    }
    ensure!(found, "missing deb data archive");
    Ok(())
}

pub(super) fn unpack(format: &str, file: fs::File, root: &Path, links: &mut Links) -> Result<()> {
    match format {
        "zip" => unpack_zip(file, root, links),
        "deb" => deb(file, root, links),
        _ => tar(format, file, root, links),
    }
}

fn unpack_zip(file: fs::File, root: &Path, links: &mut Links) -> Result<()> {
    let mut zip = zip::ZipArchive::new(file)?;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let path = PathBuf::from(entry.name()?.as_ref());
        check(&path)?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            let mut to = String::new();
            entry.take(4097).read_to_string(&mut to)?;
            ensure!(to.len() <= 4096, "invalid zip symlink");
            record_link(links, &path, Path::new(&to), true)?;
            continue;
        }
        let executable = entry.unix_mode().unwrap_or_default() & 0o111 != 0;
        write_file(root, &path, entry, executable)?;
    }
    Ok(())
}

pub(super) fn record_link(links: &mut Links, path: &Path, to: &Path, relative: bool) -> Result<()> {
    let mut target = if relative {
        path.parent().unwrap().to_owned()
    } else {
        PathBuf::new()
    };
    for part in to.components() {
        use std::path::Component;
        match part {
            Component::Normal(s) => target.push(s),
            Component::CurDir => (),
            Component::ParentDir if target.pop() => (),
            _ => bail!("archive link outside root"),
        }
    }
    check(&target)?;
    ensure!(
        links.insert(path.to_owned(), target).is_none(),
        "duplicate archive link"
    );
    Ok(())
}

fn unpack_tar(reader: impl Read, root: &Path, links: &mut Links) -> Result<()> {
    for item in tar::Archive::new(reader).entries()? {
        let entry = item?;
        let path = entry.path()?.into_owned();
        let path = path.strip_prefix(".").unwrap_or(&path);
        let kind = entry.header().entry_type();
        // git archive records the commit in a global PAX metadata header.
        if kind.is_pax_global_extensions() || (kind.is_dir() && path.as_os_str().is_empty()) {
            continue;
        }
        check(path)?;
        if kind.is_dir() {
            continue;
        }
        if kind.is_symlink() || kind.is_hard_link() {
            let to = entry.link_name()?.context("missing link destination")?;
            record_link(links, path, &to, kind.is_symlink())?;
        } else {
            ensure!(kind.is_file(), "unsupported tar entry");
            let executable = entry.header().mode()? & 0o111 != 0;
            write_file(root, path, entry, executable)?;
        }
    }
    Ok(())
}

pub(super) fn resolve_links(root: &Path, links: &Links) -> Result<()> {
    let mut pending: Vec<_> = links.iter().collect();
    while !pending.is_empty() {
        let count = pending.len();
        let mut remaining = Vec::new();
        for (dst, src) in pending {
            let source = root.join(src);
            if source.is_file() {
                let f = fs::File::open(source)?;
                let executable = platform::mode(&f.metadata()?) & 0o111 != 0;
                write_file(root, dst, f, executable)?;
            } else {
                remaining.push((dst, src));
            }
        }
        ensure!(remaining.len() < count, "dangling or non-file tar link");
        pending = remaining;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_extracts_files_and_rejects_parent_paths() {
        for name in ["bin/tool", "../escape"] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("out");
            fs::create_dir(&root).unwrap();
            let path = temp.path().join("fixture.zip");
            let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"binary").unwrap();
            writer.finish().unwrap();
            let result = unpack_zip(fs::File::open(path).unwrap(), &root, &mut Links::new());
            if name == "bin/tool" {
                result.unwrap();
                assert_eq!(fs::read(root.join(name)).unwrap(), b"binary");
            } else {
                assert!(result.is_err());
                assert!(!temp.path().join("escape").exists());
            }
        }
    }

    #[test]
    fn resolve_forward_link_chains_and_reject_cycles() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("lib.so.1.2"), b"library")?;
        let links = Links::from([
            ("lib.so".into(), "lib.so.1".into()),
            ("lib.so.1".into(), "lib.so.1.2".into()),
        ]);
        resolve_links(root, &links)?;
        assert_eq!(fs::read(root.join("lib.so"))?, b"library");
        let cycle = Links::from([("a".into(), "b".into()), ("b".into(), "a".into())]);
        assert!(resolve_links(root, &cycle).is_err());
        Ok(())
    }

    #[test]
    fn tar_links_are_copied_only_within_the_archive() {
        for target in ["../tool", "../../escape"] {
            let mut tar = tar::Builder::new(Vec::new());
            let mut file = tar::Header::new_gnu();
            file.set_size(2);
            file.set_mode(0o755);
            tar.append_data(&mut file, "tool", &b"ok"[..]).unwrap();
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            tar.append_link(&mut link, "bin/alias", target).unwrap();
            let temp = tempfile::tempdir().unwrap();
            let mut links = Links::new();
            let result = unpack_tar(
                tar.into_inner().unwrap().as_slice(),
                temp.path(),
                &mut links,
            )
            .and_then(|_| resolve_links(temp.path(), &links));
            let path = temp.path().join("bin/alias");
            if target == "../tool" {
                result.unwrap();
                assert!(!path.is_symlink());
                assert_eq!(fs::read(path).unwrap(), b"ok");
            } else {
                assert!(result.is_err());
                assert!(!path.exists());
            }
        }
    }
}
