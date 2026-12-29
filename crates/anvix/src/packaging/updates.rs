//! Opt-in signed release metadata. Credentials never participate in the graph.
use super::*;
use anvix_update::{Algorithm, Delta, Version, sign};
use tempfile::NamedTempFile;

pub(super) struct Signing {
    key: PathBuf,
    publisher: sign::Publisher,
    manifest: String,
    previous: Option<Version>,
}

impl Signing {
    pub(super) fn load(options: cli::UpdateOptions, has_delta: bool) -> Result<Option<Self>> {
        let cli::UpdateOptions {
            update_app,
            update_platform,
            update_version,
            delta_from_version,
        } = options;
        let (app, platform, version) = match (update_app, update_platform, update_version) {
            (None, None, None) if delta_from_version.is_none() => return Ok(None),
            (Some(a), Some(p), Some(v)) => (
                a,
                p,
                Version::parse(&v).context("invalid --update-version")?,
            ),
            _ => {
                bail!("signed updates require --update-app, --update-platform and --update-version")
            }
        };
        ensure!(
            has_delta == delta_from_version.is_some(),
            "--delta-from-version is required exactly when signing a delta"
        );
        let previous = delta_from_version
            .as_deref()
            .map(Version::parse)
            .transpose()
            .context("invalid --delta-from-version")?;
        if let Some(prev) = &previous {
            ensure!(
                prev.cmp_precedence(&version).is_lt(),
                "--delta-from-version must precede --update-version"
            );
        }
        let key = PathBuf::from(
            env::var_os("ANVIX_UPDATE_KEY_FILE")
                .context("set ANVIX_UPDATE_KEY_FILE to an Ed25519 PKCS#8 PEM file")?,
        )
        .canonicalize()
        .context("cannot locate ANVIX_UPDATE_KEY_FILE")?;
        ensure!(key.is_file(), "ANVIX_UPDATE_KEY_FILE must be a file");
        let publisher = sign::Publisher::load(&key, &app, &platform, version)?;
        Ok(Some(Self {
            key,
            publisher,
            manifest: format!("update-{platform}.json"),
            previous,
        }))
    }

    pub(super) fn sign(
        self,
        out: &Path,
        files: &[(NamedTempFile, String)],
        full: &str,
        patch: Option<&str>,
        delta: Option<(&Path, &str, anvix_delta::Algorithm)>,
    ) -> Result<Vec<(NamedTempFile, String)>> {
        ensure!(
            !self.key.starts_with(out.canonicalize()?),
            "keep ANVIX_UPDATE_KEY_FILE outside the output directory"
        );
        let signature = format!("{}.sig", self.manifest);
        for name in [&self.manifest, &signature] {
            ensure!(
                !files
                    .iter()
                    .any(|(_, file)| file.eq_ignore_ascii_case(name)),
                "update filename collision: {name}"
            );
            if let Some((base, _, _)) = delta {
                ensure!(
                    out.join(name).canonicalize().ok().as_ref() != Some(&base.canonicalize()?),
                    "refusing to overwrite delta base"
                );
            }
        }
        let artifact = |name: &str| -> Result<anvix_update::Artifact> {
            let (tmp, _) = files
                .iter()
                .find(|(_, n)| n == name)
                .context("missing staged update file")?;
            sign::artifact(name, File::open(tmp.path())?)
        };
        let delta = match (self.previous, patch, delta) {
            (None, None, None) => None,
            (Some(from_version), Some(file), Some((base, _, codec))) => Some(Delta {
                from_version,
                base_sha256: anvix_update::sha256(File::open(base)?)?,
                algorithm: match codec {
                    anvix_delta::Algorithm::Bsdiff => Algorithm::Bsdiff,
                    anvix_delta::Algorithm::Zstd => Algorithm::Zstd,
                },
                artifact: artifact(file)?,
            }),
            _ => bail!("incomplete update delta"),
        };
        let (json, sig) = self.publisher.sign(artifact(full)?, delta)?;
        let stage = |bytes: &[u8], name: String| -> Result<_> {
            let mut tmp = NamedTempFile::new_in(out)?;
            tmp.write_all(bytes)?;
            platform::set_mode(tmp.as_file(), 0o644)?;
            Ok((tmp, name))
        };
        Ok(vec![stage(&sig, signature)?, stage(&json, self.manifest)?])
    }
}
