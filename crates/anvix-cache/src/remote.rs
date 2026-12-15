//! Trusted directory, HTTP and S3 object stores. Reads fail open to local execution.
use super::{
    Manifest, Settings, blob, cached, cached_with_fetch, copy_atomic, hash, index, key, manifest,
};
use anvix_platform::{
    self as platform,
    files::{self, safe},
};
use anvix_remote::{Network, compression, reapi};
use anvix_trace as trace;
use anyhow::bail;
use anyhow::{Context as _, Result, ensure};
use std::io::Write;
use std::sync::{Arc, LazyLock};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(super) enum Outputs<'a> {
    Script(&'a [String], &'a [String]),
    Generated(&'a str),
}

struct Remote {
    backend: Backend,
    writable: bool,
    level: u8,
}

enum Backend {
    Reapi(reapi::Client),
    Directory(PathBuf),
    Network(Network),
}

impl Outputs<'_> {
    fn remote(&self, settings: Option<&Settings>) -> Option<Arc<Remote>> {
        if matches!(self, Self::Generated(_))
            && env::var("ANVIX_CACHE_GENRULES").as_deref() != Ok("1")
        {
            return None;
        }
        let prefix =
            if matches!(self, Self::Script(..)) && env::var_os("ANVIX_JS_CACHE_URL").is_some() {
                "ANVIX_JS_CACHE"
            } else {
                "ANVIX_CACHE"
            };
        let url = env::var(format!("{prefix}_URL"))
            .ok()
            .or_else(|| settings.map(|s| s.url.clone()))?;
        let writable = env::var(format!("{prefix}_WRITE")).as_deref() == Ok("1");
        let level = match env::var(format!("{prefix}_ZSTD_LEVEL")) {
            Ok(value) => match value.parse::<u8>() {
                Ok(level @ 0..=9) => level,
                _ => {
                    eprintln!("warning: invalid {prefix}_ZSTD_LEVEL; expected 0..9");
                    return None;
                }
            },
            Err(_) => settings.map_or(3, |s| s.level),
        };
        // A daemon may see several WORKSPACE.ts revisions. Pool connections
        // by effective settings without including transport options in action keys.
        type Pool = quick_cache::sync::Cache<(Settings, bool), Option<Arc<Remote>>>;
        static CLIENTS: LazyLock<Pool> = LazyLock::new(|| Pool::new(8));
        let key = (Settings { url, level }, writable);
        CLIENTS
            .get_or_insert_with(&key, || {
                Ok::<_, std::convert::Infallible>(match Backend::open(&key.0.url) {
                    Ok(backend) => Some(Arc::new(Remote {
                        backend,
                        writable,
                        level,
                    })),
                    Err(err) => {
                        eprintln!("warning: disabling remote cache: {err}");
                        None
                    }
                })
            })
            .unwrap()
    }
}

pub(super) fn shared(
    label: &str,
    id: &str,
    name: &str,
    outputs: Outputs<'_>,
    settings: Option<&Settings>,
    build: impl FnOnce(&Path) -> Result<Manifest>,
) -> Result<(PathBuf, Arc<Manifest>)> {
    let Some(remote) = outputs.remote(settings) else {
        return cached(label, id, name, build);
    };
    let mut fresh = false;
    let result = cached_with_fetch(
        label,
        id,
        name,
        |dir| {
            let event = trace::span("remote", label);
            let tmp = tempfile::tempdir_in(".anvix")?;
            if let Ok(entries) = remote.fetch(id, tmp.path(), &outputs) {
                fs::rename(tmp.path(), dir)?;
                event.record("outcome", "hit");
                return Ok(Some(entries));
            }
            event.record("outcome", "miss");
            Ok(None)
        },
        |dir| {
            fresh = true;
            build(dir)
        },
    )?;
    if fresh && remote.writable {
        let event = trace::span("remote", label);
        let base = Path::new(".anvix/cache/blake3-v1").join(id);
        let outcome = match remote.upload(id, &result.1, &base, &outputs) {
            Ok(()) => "uploaded",
            Err(err) => {
                eprintln!("warning: remote upload failed for {label}: {err}");
                "failed"
            }
        };
        event.record("outcome", outcome);
    }
    Ok(result)
}

impl Remote {
    fn transfer(
        &self,
        key: &str,
        path: &Path,
        upload: bool,
        decoded_size: Option<u64>,
    ) -> Result<()> {
        match &self.backend {
            Backend::Reapi(_) => bail!("REAPI requires a digest"),
            Backend::Directory(root) => {
                let object = root.join(key);
                if upload {
                    copy_atomic(path, &object, 0o600)?;
                } else {
                    fs::copy(object, path)?;
                }
                Ok(())
            }
            Backend::Network(client) => {
                let runtime = tokio::runtime::Handle::try_current()?;
                if upload {
                    runtime.block_on(client.upload(key, path))
                } else {
                    runtime.block_on(client.download(key, path, decoded_size))
                }
            }
        }
    }

    fn fetch(&self, id: &str, dir: &Path, outputs: &Outputs) -> Result<Manifest> {
        let remote_id = key("remote-postcard-v1", id)?;
        let (data, remote_files) = if let Backend::Reapi(client) = &self.backend {
            tokio::runtime::Handle::try_current()?.block_on(client.fetch(&remote_id))?
        } else {
            let tmp = NamedTempFile::new_in(".anvix")?;
            self.transfer(&format!("ac/{remote_id}"), tmp.path(), false, None)?;
            (fs::read(tmp.path())?, BTreeMap::new())
        };
        let (entries, sizes) = index::remote(id, &data)?;
        ensure!(
            sizes.is_empty() || matches!(self.backend, Backend::Network(_)),
            "invalid zstd manifest"
        );
        ensure!(
            entries.contains_key(Path::new(match outputs {
                Outputs::Script(..) => "success",
                Outputs::Generated(out) => out,
            })),
            "invalid remote manifest"
        );
        let patterns = match outputs {
            Outputs::Generated(_) => None,
            Outputs::Script(inc, exc) => Some((
                platform::patterns::Patterns::remote_outputs(inc)?,
                platform::patterns::Patterns::remote_outputs(exc)?,
            )),
        };
        for (rel, entry) in &entries {
            safe(rel.to_str().context("invalid remote path")?)?;
            if let Some((include, exclude)) = &patterns {
                if rel == Path::new("success") {
                    fs::write(dir.join(rel), id)?;
                    continue;
                }
                let file = rel.strip_prefix("files")?;
                safe(file.to_str().context("invalid output path")?)?;
                ensure!(
                    !files::ignored(file) && include.matches(file) && !exclude.matches(file),
                    "undeclared remote output"
                );
            }
            ensure!(entry.mode <= 0o777, "invalid remote mode");
            let src = blob(entry);
            let dest = dir.join(rel);
            if src.is_file() && hash(&src)? == entry.digest {
                copy_atomic(&src, &dest, entry.mode)?;
            } else {
                fs::create_dir_all(dest.parent().unwrap())?;
                if let Backend::Reapi(client) = &self.backend {
                    let digest = remote_files.get(rel).context("missing REAPI output")?;
                    tokio::runtime::Handle::try_current()?.block_on(client.read(
                        digest,
                        &dest,
                        self.level != 0,
                    ))?;
                } else {
                    let size = sizes.get(&entry.digest).copied();
                    let prefix = if size.is_some() { "cas/zstd" } else { "cas" };
                    self.transfer(
                        &format!("{prefix}/{}", blake3::Hash::from(entry.digest)),
                        &dest,
                        false,
                        size,
                    )?;
                }
                ensure!(hash(&dest)? == entry.digest, "remote digest mismatch");
                platform::set_mode(&fs::File::open(dest)?, entry.mode)?;
            }
        }
        ensure!(
            manifest(dir)? == entries,
            "remote outputs do not match manifest"
        );
        Ok(entries)
    }

    // Publish the manifest only after every referenced blob.
    fn upload(&self, id: &str, entries: &Manifest, dir: &Path, outputs: &Outputs) -> Result<()> {
        let remote_id = key("remote-postcard-v1", id)?;
        if let Backend::Reapi(client) = &self.backend {
            let outputs = entries
                .iter()
                .map(|(path, entry)| reapi::Upload {
                    path,
                    source: blob(entry),
                    executable: entry.mode & 0o111 != 0,
                })
                .collect::<Vec<_>>();
            return tokio::runtime::Handle::try_current()?.block_on(client.upload(
                &remote_id,
                &outputs,
                &super::manifest_path(dir),
                self.level,
            ));
        }
        let mut sizes = BTreeMap::new();
        let mut encoder = compression::Encoder::new(self.level);
        let mut sent = std::collections::BTreeSet::new();
        for (file, entry) in entries {
            if !(matches!(outputs, Outputs::Script(..)) && file == Path::new("success"))
                && sent.insert(&entry.digest)
            {
                let src = blob(entry);
                if matches!(self.backend, Backend::Network(_))
                    && let Some(temp) = encoder.encode(&src)?
                {
                    self.transfer(
                        &format!("cas/zstd/{}", blake3::Hash::from(entry.digest)),
                        temp.path(),
                        true,
                        None,
                    )?;
                    sizes.insert(entry.digest, src.metadata()?.len());
                } else {
                    self.transfer(
                        &format!("cas/{}", blake3::Hash::from(entry.digest)),
                        &src,
                        true,
                        None,
                    )?;
                }
            }
        }
        let key_path = format!("ac/{remote_id}");
        if sizes.is_empty() {
            self.transfer(&key_path, &super::manifest_path(dir), true, None)
        } else {
            let mut tmp = NamedTempFile::new_in(".anvix")?;
            tmp.write_all(&index::encode(id, entries, &sizes)?)?;
            self.transfer(&key_path, tmp.path(), true, None)
        }
    }
}

impl Backend {
    fn open(url: &str) -> Result<Self> {
        if url.starts_with("grpc://") || url.starts_with("grpcs://") {
            return Ok(Self::Reapi(reapi::Client::open(url)?));
        }
        if let Some(root) = url.strip_prefix("file://") {
            ensure!(
                Path::new(root).is_absolute(),
                "shared cache requires an absolute path"
            );
            return Ok(Self::Directory(root.into()));
        }
        Ok(Self::Network(Network::open(url)?))
    }
}
