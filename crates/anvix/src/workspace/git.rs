//! Keep the checkout (including submodules) separate from patched exports.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Repository {
    url: String,
    commit: String,
    submodules: Option<Submodules>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Submodules {
    Recursive,
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env(
            "GIT_CEILING_DIRECTORIES",
            dir.canonicalize()?.parent().context("missing Git parent")?,
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .args(["-c", "core.autocrlf=false", "-c", "core.symlinks=true"])
        .args(args)
        .output()
        .context("running system Git")?;
    ensure!(
        out.status.success(),
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

impl Repository {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.commit.len() == 40 && self.commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "Git source requires a full 40-digit commit SHA"
        );
        let url = reqwest::Url::parse(&self.url).context("expected an absolute Git URL")?;
        ensure!(
            matches!(url.scheme(), "https" | "ssh" | "file" | "http")
                && url.password().is_none()
                && (url.scheme() == "ssh" || url.username().is_empty()),
            "use a Git URL without embedded credentials"
        );
        Ok(())
    }

    pub(super) fn export(&self, name: &str, tmp: &Path, stage: &Path) -> Result<()> {
        let cache = Path::new(".anvix/external/git").join(key(("checkout-v1", self))?);
        if !cache.is_dir() {
            ensure!(
                env::var("ANVIX_OFFLINE").as_deref() != Ok("1"),
                "offline and Git source {name} not cached"
            );
            progress!("FETCH", "{name} {}", self.commit);
            let dir = tmp.join("repo");
            fs::create_dir(&dir)?;
            git(
                &dir,
                &["init", "--quiet", "--template=", "--object-format=sha1"],
            )?;
            git(&dir, &["remote", "add", "origin", &self.url])?;
            git(
                &dir,
                &["fetch", "--no-tags", "--depth=1", "origin", &self.commit],
            )
            .with_context(|| format!("fetching {name} at {}", self.commit))?;
            git(&dir, &["checkout", "--detach", "--quiet", &self.commit])?;
            let head = git(&dir, &["rev-parse", "HEAD"])?;
            ensure!(
                std::str::from_utf8(&head)?
                    .trim()
                    .eq_ignore_ascii_case(&self.commit),
                "unexpected Git commit for {name}"
            );
            if self.submodules.is_some() {
                git(
                    &dir,
                    &[
                        "submodule",
                        "update",
                        "--init",
                        "--checkout",
                        "--recursive",
                        "--depth=1",
                    ],
                )?;
            } else {
                let index = git(&dir, &["ls-files", "--stage", "-z"])?;
                ensure!(
                    !index.split(|&b| b == 0).any(|e| e.starts_with(b"160000 ")),
                    "{name} contains submodules, set submodules to recursive"
                );
            }
            // Only the pinned files are needed for offline re-patching. Drop
            // the pack, local config and submodule stores with the tempdir.
            fs::rename(dir.join(".git"), tmp.join("metadata"))?;
            fs::create_dir_all(cache.parent().unwrap())?;
            fs::rename(dir, &cache)?;
        }
        export_files(&cache, stage)
    }
}

pub(super) fn export_files(src: &Path, dest: &Path) -> Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let path = dest.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            fs::create_dir(&path)?;
            export_files(&entry.path(), &path)?;
        } else {
            ensure!(ty.is_file(), "unsupported Git link: {}", path.display());
            let input = fs::File::open(entry.path())?;
            let output = fs::File::create_new(path)?;
            platform::copy_data(&input, &output, true)?;
            platform::set_mode(&output, platform::mode(&input.metadata()?))?;
        }
    }
    Ok(())
}

// GIT_CEILING_DIRECTORIES keeps git apply out of the parent workspace.
pub(super) fn apply(root: &Path, patch: &Path) -> Result<()> {
    let patch = patch.canonicalize()?;
    git(
        root,
        &[
            "apply",
            "--no-index",
            "--whitespace=nowarn",
            "-p1",
            "--",
            patch.to_str().context("invalid patch path")?,
        ],
    )?;
    Ok(())
}
