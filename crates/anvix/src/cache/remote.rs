//! Trusted directory, HTTP and S3 object stores. Reads fail open to local execution.
use super::*;
mod reapi;
use futures_util::TryStreamExt;
use opendal::{Operator, services};
use std::{io::Read, sync::OnceLock, time::Duration};

pub(super) enum Outputs<'a> {
    Script(&'a [String], &'a [String]),
    Generated(&'a str),
}

struct Remote {
    backend: Backend,
    writable: bool,
}

enum Backend {
    Reapi(reapi::Client),
    Directory(PathBuf),
    Network {
        operator: Operator,
        // OpenDAL's HTTP service is read-only. PUT uses the same pool.
        http_put: Option<(reqwest::Client, String)>,
    },
}

impl Outputs<'_> {
    fn remote(&self) -> Option<&'static Remote> {
        // Worker processes restart when the client environment changes.
        static SHARED: OnceLock<Option<Remote>> = OnceLock::new();
        static JS: OnceLock<Option<Remote>> = OnceLock::new();
        if matches!(self, Self::Script(..)) && env::var_os("ANVIX_JS_CACHE_URL").is_some() {
            return JS
                .get_or_init(|| Remote::configured("ANVIX_JS_CACHE"))
                .as_ref();
        }
        if matches!(self, Self::Generated(_))
            && env::var("ANVIX_CACHE_GENRULES").as_deref() != Ok("1")
        {
            return None;
        }
        SHARED
            .get_or_init(|| Remote::configured("ANVIX_CACHE"))
            .as_ref()
    }
}

pub(super) fn shared(
    label: &str,
    id: &str,
    name: &str,
    outputs: Outputs<'_>,
    build: impl FnOnce(&Path) -> Result<Manifest>,
) -> Result<(PathBuf, Manifest)> {
    let Some(remote) = outputs.remote() else {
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
    fn configured(prefix: &str) -> Option<Self> {
        let url = env::var(format!("{prefix}_URL")).ok()?;
        let writable = env::var(format!("{prefix}_WRITE")).as_deref() == Ok("1");
        match Backend::open(&url) {
            Ok(backend) => Some(Self { backend, writable }),
            Err(err) => {
                eprintln!("warning: disabling {prefix}_URL: {err}");
                None
            }
        }
    }

    fn transfer(&self, key: &str, path: &Path, upload: bool) -> Result<()> {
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
            Backend::Network { operator, http_put } => tokio::runtime::Handle::try_current()?
                .block_on(async {
                    if !upload {
                        let mut stream = operator.reader(key).await?.into_bytes_stream(..).await?;
                        let mut dest = fs::File::create(path)?;
                        while let Some(bytes) = stream.try_next().await? {
                            dest.write_all(&bytes)?;
                        }
                    } else if let Some((client, base)) = http_put {
                        let file = tokio::fs::File::open(path).await?;
                        let response = client
                            .put(format!("{base}/{key}"))
                            .header(
                                reqwest::header::CONTENT_LENGTH,
                                file.metadata().await?.len(),
                            )
                            .body(file)
                            .send()
                            .await?;
                        ensure!(
                            response.status().is_success(),
                            "cache PUT returned {}",
                            response.status()
                        );
                    } else {
                        upload_s3(operator, key, path).await?;
                    }
                    Ok(())
                }),
        }
    }

    fn fetch(&self, id: &str, dir: &Path, outputs: &Outputs) -> Result<Manifest> {
        let (data, remote_files) = if let Backend::Reapi(client) = &self.backend {
            tokio::runtime::Handle::try_current()?.block_on(client.fetch(id))?
        } else {
            let tmp = NamedTempFile::new_in(".anvix")?;
            self.transfer(&format!("ac/{id}"), tmp.path(), false)?;
            (fs::read(tmp.path())?, BTreeMap::new())
        };
        let (checksum, entries): (String, Manifest) = serde_json::from_slice(&data)?;
        ensure!(
            key((id, &entries))? == checksum
                && entries.contains_key(Path::new(match outputs {
                    Outputs::Script(..) => "success",
                    Outputs::Generated(out) => out,
                })),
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
            safe(rel.to_str().context("invalid remote path")?)?;
            if let Outputs::Script(include, exclude) = outputs {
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
            }
            ensure!(entry.mode <= 0o777, "invalid remote mode");
            let src = blob(entry)?;
            let dest = dir.join(rel);
            if src.is_file() && hash(&src)? == entry.digest {
                copy_atomic(&src, &dest, entry.mode)?;
            } else {
                fs::create_dir_all(dest.parent().unwrap())?;
                if let Backend::Reapi(client) = &self.backend {
                    let digest = remote_files.get(rel).context("missing REAPI output")?;
                    tokio::runtime::Handle::try_current()?.block_on(client.read(digest, &dest))?;
                } else {
                    self.transfer(&format!("cas/{}", entry.digest), &dest, false)?;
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
        if let Backend::Reapi(client) = &self.backend {
            return tokio::runtime::Handle::try_current()?
                .block_on(client.upload(id, entries, dir));
        }
        let mut sent = std::collections::BTreeSet::new();
        for (file, entry) in entries {
            if !(matches!(outputs, Outputs::Script(..)) && file == Path::new("success"))
                && sent.insert(&entry.digest)
            {
                self.transfer(&format!("cas/{}", entry.digest), &blob(entry)?, true)?;
            }
        }
        self.transfer(&format!("ac/{id}"), &dir.with_extension("json"), true)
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
        opendal::install_default();
        let (operator, put) = if let Some(location) = url.strip_prefix("s3://") {
            let (bucket, prefix) = location.split_once('/').unwrap_or((location, ""));
            ensure!(
                !bucket.is_empty()
                    && bucket
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)),
                "invalid cache bucket"
            );
            if !prefix.is_empty() {
                safe(prefix)?;
            }
            let mut builder = services::S3::default()
                .bucket(bucket)
                .root(prefix)
                .default_region("us-east-1")
                .disable_ec2_metadata();
            if let Ok(endpoint) = env::var("AWS_ENDPOINT_URL_S3") {
                builder = builder.endpoint(&endpoint);
            }
            (
                Operator::new(builder).context("invalid S3 cache configuration")?,
                None,
            )
        } else {
            ensure!(
                url.starts_with("http://") || url.starts_with("https://"),
                "use file://, http(s)://, grpc(s):// or s3://"
            );
            let base = url.trim_end_matches('/');
            (
                Operator::new(services::Http::default().endpoint(base))
                    .context("invalid HTTP cache configuration")?,
                Some(base),
            )
        };
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(30))
            .build()
            .context("initializing cache client")?;
        let transport = opendal_http_transport_reqwest::ReqwestTransport::new(client.clone());
        let context = opendal::OperationContext::default()
            .with_http_transport(opendal::HttpTransporter::new(transport));
        Ok(Self::Network {
            operator: operator.with_context(context),
            http_put: put.map(|base| (client, base.to_owned())),
        })
    }
}

// Keep large artifacts bounded in memory. OpenDAL handles multipart writes.
async fn upload_s3(operator: &Operator, key: &str, path: &Path) -> Result<()> {
    let mut src = fs::File::open(path)?;
    let mut writer = operator.writer_with(key).chunk(8 << 20).await?;
    let result: Result<()> = async {
        let mut buf = vec![0; (src.metadata()?.len().clamp(1, 1 << 20)) as usize];
        loop {
            let len = src.read(&mut buf)?;
            if len == 0 {
                break;
            }
            writer.write_from(&buf[..len]).await?;
        }
        writer.close().await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = writer.abort().await;
    }
    result
}
