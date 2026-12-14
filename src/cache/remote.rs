//! Trusted directory, HTTP and rclone object stores. Reads fail open to local execution.
use super::*;

pub(super) enum Outputs<'a> {
    Script(&'a [String], &'a [String]),
    Generated(&'a str),
}

struct Remote(String, bool);

impl Outputs<'_> {
    fn remote(&self) -> Option<Remote> {
        if let Self::Script(..) = self {
            if let Ok(url) = env::var("ANVIX_JS_CACHE_URL") {
                return Some(Remote(
                    url,
                    env::var("ANVIX_JS_CACHE_WRITE").as_deref() == Ok("1"),
                ));
            }
        } else if env::var("ANVIX_CACHE_GENRULES").as_deref() != Ok("1") {
            return None;
        }
        Some(Remote(
            env::var("ANVIX_CACHE_URL").ok()?,
            env::var("ANVIX_CACHE_WRITE").as_deref() == Ok("1"),
        ))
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
            let mut event = trace::span("remote", label);
            let tmp = tempfile::tempdir_in(".anvix")?;
            if let Ok(entries) = remote.fetch(id, tmp.path(), &outputs) {
                fs::rename(tmp.path(), dir)?;
                event.outcome = "hit";
                return Ok(Some(entries));
            }
            event.outcome = "miss";
            Ok(None)
        },
        |dir| {
            fresh = true;
            build(dir)
        },
    )?;
    if fresh && remote.1 {
        let mut event = trace::span("remote", label);
        let base = Path::new(".anvix/cache/blake3-v1").join(id);
        event.outcome = match remote.upload(id, &result.1, &base, &outputs) {
            Ok(()) => "uploaded",
            Err(err) => {
                eprintln!("warning: remote upload failed for {label}: {err}");
                "failed"
            }
        };
    }
    Ok(result)
}

impl Remote {
    fn transfer(&self, key: &str, path: &Path, upload: bool) -> Result<()> {
        if let Some(root) = self.0.strip_prefix("file://") {
            let root = Path::new(root);
            ensure!(root.is_absolute(), "shared cache requires an absolute path");
            let object = root.join(key);
            if upload {
                copy_atomic(path, &object, 0o600)?;
            } else {
                // The caller already owns a private temporary file or directory.
                fs::copy(object, path)?;
            }
            return Ok(());
        }
        // Named remotes keep S3/R2 credentials out of URLs and arguments.
        if let Some(location) = self.0.strip_prefix("rclone://") {
            let (name, prefix) = location.split_once('/').context("missing cache prefix")?;
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "invalid rclone remote"
            );
            safe(prefix)?;
            let object = format!("{name}:{}/{key}", prefix.trim_end_matches('/'));
            let mut cmd = Command::new("rclone");
            cmd.args([
                "copyto",
                "--no-check-dest",
                "--retries",
                "1",
                "--low-level-retries",
                "1",
                "--contimeout",
                "3s",
                "--timeout",
                "30s",
                "--log-level",
                "EMERGENCY",
                "--",
            ]);
            if upload {
                cmd.arg(path).arg(object);
            } else {
                cmd.arg(object).arg(path);
            }
            let _slot = scheduler::command(&mut cmd)?;
            ensure!(cmd.status()?.success(), "rclone cache object unavailable");
            return Ok(());
        }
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

    fn fetch(&self, id: &str, dir: &Path, outputs: &Outputs) -> Result<Manifest> {
        let tmp = NamedTempFile::new_in(".anvix")?;
        self.transfer(&format!("ac/{id}"), tmp.path(), false)?;
        let (checksum, entries): (String, Manifest) =
            serde_json::from_reader(fs::File::open(tmp.path())?)?;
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
                self.transfer(&format!("cas/{}", entry.digest), &dest, false)?;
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
