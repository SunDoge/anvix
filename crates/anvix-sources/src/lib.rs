//! System Git transport and isolated source exports. No build graph dependency.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
mod export;
mod repo;
pub use export::{export_files, local_snapshot};
pub use repo::{Publication, Revision};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    url: String,
    #[serde(rename = "pushUrl", skip_serializing_if = "Option::is_none")]
    push_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    submodules: Option<Submodules>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sparse: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lfs: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    symlinks: Option<Symlinks>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Submodules {
    Recursive,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Symlinks {
    Copy,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    url: String,
    reference: String,
    pub commit: String,
}

fn offline() -> bool {
    env::var("ANVIX_OFFLINE").as_deref() == Ok("1")
}
fn oid(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    git_index(dir, args, None)
}
fn git_index(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env(
            "GIT_CEILING_DIRECTORIES",
            anvix_platform::canonicalize(dir)?
                .parent()
                .context("missing Git parent")?,
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .args(["-c", "core.autocrlf=false", "-c", "core.symlinks=true"])
        .args(args);
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    if offline() {
        // Partial clone operations can otherwise perform implicit fetches.
        cmd.env("GIT_NO_LAZY_FETCH", "1");
        if matches!(
            args.first(),
            Some(&("checkout" | "sparse-checkout" | "worktree" | "ls-files"))
        ) {
            cmd.env("GIT_ALLOW_PROTOCOL", "");
        }
    }
    let out = cmd.output().context("running system Git")?;
    ensure!(
        out.status.success(),
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}
// GIT_CEILING_DIRECTORIES keeps git apply out of the parent workspace.
pub fn apply(root: &Path, patch: &Path) -> Result<()> {
    let patch = anvix_platform::canonicalize(patch)?;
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

impl Repository {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [&self.commit, &self.branch, &self.tag]
                .iter()
                .filter(|v| v.is_some())
                .count()
                == 1,
            "Git source requires exactly one of commit, branch or tag"
        );
        if let Some(commit) = &self.commit {
            ensure!(
                oid(commit),
                "Git source requires a full 40-digit commit SHA"
            );
        }
        if let Some(reference) = self.reference() {
            git(Path::new("."), &["check-ref-format", &reference])
                .context("invalid Git reference")?;
        }
        for endpoint in std::iter::once(&self.url).chain(&self.push_url) {
            ensure!(!endpoint.contains(['\n', '\r', '\0']), "invalid Git URL");
            let url = url::Url::parse(endpoint).context("expected an absolute Git URL")?;
            ensure!(
                matches!(url.scheme(), "https" | "ssh" | "file" | "http")
                    && url.password().is_none()
                    && (url.scheme() == "ssh" || url.username().is_empty())
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "use a Git URL without embedded credentials"
            );
        }
        for path in &self.sparse {
            ensure!(
                path.split('/')
                    .all(|p| !matches!(p, "" | "." | ".." | ".git"))
                    && !path.contains(['\\', '\n', '\r', ':', '*', '?', '[', ']']),
                "invalid sparse directory {path}"
            );
        }
        ensure!(
            self.sparse.is_empty() || self.submodules.is_none(),
            "sparse checkout with recursive submodules is unsupported"
        );
        Ok(())
    }

    fn reference(&self) -> Option<String> {
        self.branch
            .as_ref()
            .map(|b| format!("refs/heads/{b}"))
            .or_else(|| self.tag.as_ref().map(|t| format!("refs/tags/{t}")))
    }

    pub fn matches(&self, pin: &Pin) -> bool {
        self.url == pin.url && self.reference().as_ref() == Some(&pin.reference) && oid(&pin.commit)
    }

    pub fn resolve(&self) -> Result<Pin> {
        let reference = self.reference().context("cannot update a fixed commit")?;
        ensure!(!offline(), "offline: cannot resolve {reference}");
        let peeled = format!("{reference}^{{}}");
        let out = git(
            Path::new("."),
            &[
                "ls-remote",
                "--exit-code",
                "--",
                &self.url,
                &reference,
                &peeled,
            ],
        )
        .with_context(|| format!("resolving {reference}"))?;
        let refs: std::collections::BTreeMap<_, _> = std::str::from_utf8(&out)?
            .lines()
            .filter_map(|l| l.split_once('\t').map(|(id, r)| (r, id)))
            .collect();
        let commit = refs
            .get(peeled.as_str())
            .or_else(|| refs.get(reference.as_str()))
            .context("missing remote Git ref")?
            .to_string();
        ensure!(oid(&commit), "invalid remote commit SHA");
        Ok(Pin {
            url: self.url.clone(),
            reference,
            commit,
        })
    }

    pub fn pinned(&self, pin: &Pin) -> Result<Self> {
        ensure!(self.matches(pin), "invalid Git pin");
        Ok(Self {
            commit: Some(pin.commit.clone()),
            branch: None,
            tag: None,
            ..self.clone()
        })
    }

    pub fn staged_patch(&self, path: &Path, previous: &[String]) -> Result<Vec<u8>> {
        let head = git(path, &["rev-parse", "HEAD"])?;
        ensure!(
            self.commit
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case(String::from_utf8_lossy(&head).trim())),
            "patch HEAD must match the locked commit"
        );
        // Construct the base tree for this patch without touching the developer's index.
        let base = if previous.is_empty() {
            "HEAD".to_owned()
        } else {
            let tmp = tempfile::tempdir()?;
            let index = tmp.path().join("index");
            git_index(path, &["read-tree", "HEAD"], Some(&index))?;
            for file in previous {
                let file = anvix_platform::canonicalize(Path::new(file))?;
                git_index(
                    path,
                    &[
                        "apply",
                        "--cached",
                        "--whitespace=nowarn",
                        "-p1",
                        "--",
                        file.to_str().context("invalid patch path")?,
                    ],
                    Some(&index),
                )?;
            }
            String::from_utf8(git_index(path, &["write-tree"], Some(&index))?)?
                .trim()
                .to_owned()
        };
        let patch = git(
            path,
            &[
                "diff",
                "--cached",
                "--binary",
                "--no-ext-diff",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                &base,
                "--",
            ],
        )?;
        ensure!(!patch.is_empty(), "no staged changes");
        Ok(patch)
    }

    fn cache_root() -> PathBuf {
        env::var_os("ANVIX_GIT_CACHE")
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
                    .map(|p| p.join("anvix/git"))
            })
            .unwrap_or_else(|| PathBuf::from(".anvix/external/mirrors"))
    }

    fn locked_mirror(&self, partial: bool) -> Result<(PathBuf, fs::File)> {
        let mut base = Self::cache_root();
        if partial {
            // Keep promisor repositories separate from complete shallow snapshots.
            base.push("partial-v1");
        }
        let dir = base.join(blake3::hash(self.url.as_bytes()).to_string());
        fs::create_dir_all(&dir)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("anvix.lock"))?;
        lock.lock()?;
        if !dir.join("HEAD").exists() {
            git(
                &dir,
                &[
                    "init",
                    "--bare",
                    "--quiet",
                    "--template=",
                    "--object-format=sha1",
                ],
            )?;
        }
        Ok((anvix_platform::canonicalize(dir)?, lock))
    }

    // Each workspace gets a private checkout and index. The shared bare
    // repository contains only objects and immutable per-commit refs.
    fn objects(&self, commit: &str, checkout: &Path) -> Result<()> {
        let (dir, _lock) = self.locked_mirror(false)?;
        let reference = format!("refs/anvix/{commit}");
        if git(&dir, &["show-ref", "--verify", "--quiet", &reference]).is_err() {
            ensure!(!offline(), "offline and Git source {commit} not cached");
            git(
                &dir,
                &[
                    "fetch",
                    "--no-tags",
                    "--depth=1",
                    "--no-auto-maintenance",
                    "--",
                    &self.url,
                    &format!("{commit}:{reference}"),
                ],
            )?;
        }
        let path = anvix_platform::canonicalize(dir.join("objects"))?;
        let path = path.to_str().context("invalid Git cache path")?;
        ensure!(!path.contains(['\n', '\r']), "invalid Git cache path");
        fs::write(
            checkout.join(".git/objects/info/alternates"),
            format!("{path}\n"),
        )?;
        // A shallow boundary prevents Git from following unavailable parents.
        fs::write(checkout.join(".git/shallow"), format!("{commit}\n"))?;
        Ok(())
    }

    fn sparse_export(&self, name: &str, commit: &str, tmp: &Path, dest: &Path) -> Result<()> {
        let (mirror, _lock) = self.locked_mirror(true)?;
        for (key, value) in [
            ("remote.origin.url", self.url.as_str()),
            ("remote.origin.promisor", "true"),
            ("remote.origin.partialclonefilter", "blob:none"),
        ] {
            git(&mirror, &["config", key, value])?;
        }
        let reference = format!("refs/anvix/{commit}");
        if git(&mirror, &["show-ref", "--verify", "--quiet", &reference]).is_err() {
            ensure!(
                !offline(),
                "offline and sparse Git source {commit} not cached"
            );
            git(
                &mirror,
                &[
                    "fetch",
                    "--no-tags",
                    "--depth=1",
                    "--filter=blob:none",
                    "--no-auto-maintenance",
                    "origin",
                    &format!("{commit}:{reference}"),
                ],
            )?;
        }
        let dir = anvix_platform::canonicalize(tmp)?.join("sparse-worktree");
        let path = dir.to_str().context("invalid sparse checkout path")?;
        git(
            &mirror,
            &["worktree", "add", "--detach", "--no-checkout", path, commit],
        )?;
        let result = (|| {
            let mut args = vec!["sparse-checkout", "set", "--cone", "--"];
            args.extend(self.sparse.iter().map(String::as_str));
            git(&dir, &args)?;
            self.checkout(name, &dir, commit)?;
            fs::create_dir(dest)?;
            export::copy_tree(&dir, dest, self.symlinks.is_some())
        })();
        let cleanup = git(&mirror, &["worktree", "remove", "--force", path]);
        result.context("materializing sparse Git source (offline requires cached blobs)")?;
        cleanup?;
        Ok(())
    }

    fn checkout(&self, name: &str, dir: &Path, commit: &str) -> Result<()> {
        git(dir, &["checkout", "--detach", "--quiet", commit])?;
        let head = git(dir, &["rev-parse", "HEAD"])?;
        ensure!(
            std::str::from_utf8(&head)?
                .trim()
                .eq_ignore_ascii_case(commit),
            "unexpected Git commit for {name}"
        );
        if self.submodules.is_some() {
            ensure!(!offline(), "offline and submodules for {name} not cached");
            git(
                dir,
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
            let index = git(dir, &["ls-files", "--stage", "-z"])?;
            ensure!(
                !index.split(|&b| b == 0).any(|e| e.starts_with(b"160000 ")),
                "{name} contains submodules, set submodules to recursive"
            );
        }
        if self.lfs {
            ensure!(!offline(), "offline and LFS objects for {name} not cached");
            git(dir, &["lfs", "pull", "origin"]).context("fetching Git LFS objects")?;
        }
        Ok(())
    }

    pub fn export(&self, name: &str, tmp: &Path, stage: &Path) -> Result<()> {
        let commit = self.commit.as_deref().context("unresolved Git source")?;
        let cache = Path::new(".anvix/external/git")
            .join(blake3::hash(&serde_json::to_vec(&("checkout-v1", self))?).to_string());
        if !cache.is_dir() {
            let dir = tmp.join("repo");
            if self.sparse.is_empty() {
                fs::create_dir(&dir)?;
                git(
                    &dir,
                    &["init", "--quiet", "--template=", "--object-format=sha1"],
                )?;
                git(&dir, &["remote", "add", "origin", &self.url])?;
                self.objects(commit, &dir)
                    .with_context(|| format!("fetching {name} at {commit}"))?;
                self.checkout(name, &dir, commit)?;
                fs::rename(dir.join(".git"), tmp.join("metadata"))?;
            } else {
                self.sparse_export(name, commit, tmp, &dir)?;
            }
            fs::create_dir_all(cache.parent().unwrap())?;
            fs::rename(&dir, &cache)?;
        }
        export::copy_tree(&cache, stage, self.symlinks.is_some())
    }
}
