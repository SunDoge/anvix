//! Editable checkouts own their Git history and survive cache eviction.
use super::*;

fn text(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git(dir, args)?)?.trim_end().to_owned())
}

impl Repository {
    pub fn repo_create(&self, dir: &Path, commit: &str, branch: Option<&str>) -> Result<()> {
        ensure!(!offline(), "offline: cannot create a repository checkout");
        ensure!(oid(commit), "invalid repo commit");
        ensure!(
            self.sparse.is_empty()
                && self.submodules.is_none()
                && !self.lfs
                && self.symlinks.is_none(),
            "repo requires a full Git source without submodules, LFS or symlink conversion"
        );
        let branch = branch.or(self.branch.as_deref()).unwrap_or("anvix-edit");
        ensure!(
            !branch.starts_with('-') && branch != "HEAD",
            "invalid repo branch"
        );
        let parent = dir.parent().context("missing repo parent")?;
        fs::create_dir_all(parent)?;
        let stage = tempfile::tempdir_in(parent)?;
        let tmp = stage.path();
        git(tmp, &["check-ref-format", &format!("refs/heads/{branch}")])?;
        git(
            tmp,
            &["init", "--quiet", "--template=", "--object-format=sha1"],
        )?;
        git(tmp, &["remote", "add", "origin", &self.url])?;
        if let Some(url) = &self.push_url {
            git(tmp, &["remote", "set-url", "--push", "origin", url])?;
        }
        git(tmp, &["fetch", "--no-tags", "origin", commit])?;
        git(tmp, &["checkout", "-q", "-b", branch, commit])?;
        git(tmp, &["config", "anvix.repo", "true"])?;
        self.repo_verify(tmp)?;
        ensure!(
            !dir.try_exists()? && !dir.is_symlink(),
            "repo path already exists"
        );
        fs::rename(tmp, dir)?;
        Ok(())
    }

    pub fn repo_verify(&self, dir: &Path) -> Result<()> {
        let meta = dir.join(".git");
        ensure!(
            !dir.is_symlink()
                && !meta.is_symlink()
                && meta.is_dir()
                && text(dir, &["config", "--local", "--get", "anvix.repo"])
                    .as_deref()
                    .ok()
                    == Some("true"),
            "expected an Anvix checkout at {}",
            dir.display()
        );
        // Check all effective URLs. Git can rewrite a configured URL or push to
        // multiple destinations when more than one pushurl is present.
        ensure!(
            text(dir, &["remote", "get-url", "--all", "origin"])? == self.url,
            "unexpected remote.origin.url in {}",
            dir.display()
        );
        ensure!(
            text(dir, &["remote", "get-url", "--push", "--all", "origin"])?
                == self.push_url.as_ref().unwrap_or(&self.url).as_str(),
            "unexpected remote.origin.pushurl in {}",
            dir.display()
        );
        Ok(())
    }

    pub fn repo_status(&self, dir: &Path) -> Result<String> {
        self.repo_verify(dir)?;
        text(dir, &["status", "--short", "--branch"])
    }

    fn repo_branch(&self, dir: &Path) -> Result<String> {
        self.repo_verify(dir)?;

        ensure!(
            git(dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty(),
            "commit or stash changes in {} first",
            dir.display()
        );
        text(dir, &["symbolic-ref", "--short", "HEAD"]).context("expected a checked out branch")
    }

    pub fn repo_push(&self, dir: &Path, dry_run: bool) -> Result<String> {
        ensure!(!offline(), "offline: cannot push repository checkout");
        let branch = self.repo_branch(dir)?;
        let target = format!("HEAD:refs/heads/{branch}");
        let mut args = vec!["push", "--porcelain", "--no-follow-tags"];
        if dry_run {
            args.push("--dry-run");
        }
        args.extend(["origin", &target]);
        text(dir, &args)
    }

    pub fn repo_update(&self, dir: &Path) -> Result<Pin> {
        let branch = self.repo_branch(dir)?;
        ensure!(
            self.branch.as_ref() == Some(&branch),
            "repo update requires the declared branch"
        );
        let pin = self.resolve()?;
        git(dir, &["fetch", "--no-tags", "origin", &pin.commit])?;
        git(dir, &["merge-base", "--is-ancestor", "HEAD", &pin.commit])
            .context("repo has local commits; push or reconcile them before updating")?;
        git(
            dir,
            &["merge", "--ff-only", "--no-overwrite-ignore", &pin.commit],
        )?;
        Ok(pin)
    }
}

/// The fetch URL and base identify the upstream history. The bundle carries
/// only the objects needed to advance that history to this exact commit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    url: String,
    pub base: String,
    pub branch: String,
    pub head: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = blake3::Hasher::new();
    hash.update_reader(fs::File::open(path)?)?;
    Ok(hash.finalize().to_string())
}

impl Repository {
    pub fn repo_head(&self, dir: &Path) -> Result<String> {
        self.repo_verify(dir)?;
        text(dir, &["rev-parse", "HEAD"])
    }

    pub fn repo_save(&self, dir: &Path, base: String, stage: &Path) -> Result<Revision> {
        let branch = self.repo_branch(dir)?;
        let head = text(dir, &["rev-parse", "HEAD"])?;
        ensure!(oid(&base) && oid(&head), "invalid repo revision");
        let bundle = if head == base {
            None
        } else {
            git(dir, &["merge-base", "--is-ancestor", &base, &head])
                .context("repo HEAD does not descend from the locked commit")?;
            let tmp = anvix_platform::canonicalize(stage)?.join("pending.bundle");
            let file = tmp.to_str().context("invalid bundle path")?;
            git(dir, &["bundle", "create", file, &format!("{base}..HEAD")])?;
            ensure!(
                text(dir, &["bundle", "list-heads", file])? == format!("{head} HEAD"),
                "repo HEAD changed while saving"
            );
            let id = digest(&tmp)?;
            fs::rename(tmp, stage.join(format!("{id}.bundle")))?;
            Some(id)
        };
        Ok(Revision {
            url: self.url.clone(),
            base,
            head,
            branch,
            bundle,
        })
    }

    pub fn repo_restore(&self, dir: &Path, base: &str, rev: &Revision, root: &Path) -> Result<()> {
        ensure!(
            self.url == rev.url
                && base == rev.base
                && oid(base)
                && oid(&rev.head)
                && rev.bundle.is_some() == (rev.head != rev.base),
            "saved revision does not match the locked Git source"
        );
        let file = if let Some(id) = &rev.bundle {
            ensure!(
                id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
                "invalid bundle digest"
            );
            let path = root.join(format!("{id}.bundle"));
            ensure!(
                !path.is_symlink() && path.is_file() && digest(&path)? == *id,
                "missing or damaged repo bundle {id}"
            );
            Some(anvix_platform::canonicalize(path)?)
        } else {
            None
        };
        if !dir.try_exists()? {
            self.repo_create(dir, base, Some(&rev.branch))?;
        }
        ensure!(
            self.repo_branch(dir)? == rev.branch,
            "switch to the saved branch {} before restoring",
            rev.branch
        );
        if let Some(file) = file {
            let path = file.to_str().context("invalid bundle path")?;
            ensure!(
                text(dir, &["bundle", "list-heads", path])? == format!("{} HEAD", rev.head),
                "bundle HEAD mismatch"
            );
            git(dir, &["bundle", "verify", path])?;
            git(dir, &["bundle", "unbundle", path])?;
            git(dir, &["merge-base", "--is-ancestor", base, &rev.head])?;
        }
        git(dir, &["merge-base", "--is-ancestor", "HEAD", &rev.head])
            .context("refusing to overwrite local repo commits")?;
        git(
            dir,
            &["merge", "--ff-only", "--no-overwrite-ignore", &rev.head],
        )?;
        Ok(())
    }
}

impl Repository {
    pub fn repo_pin(&self, dir: &Path) -> Result<Pin> {
        let branch = self.repo_branch(dir)?;
        ensure!(
            self.branch.as_ref() == Some(&branch),
            "repo pin requires the declared branch"
        );
        let commit = text(dir, &["rev-parse", "HEAD"])?;
        ensure!(oid(&commit), "invalid repo revision");
        Ok(Pin {
            url: self.url.clone(),
            reference: format!("refs/heads/{branch}"),
            commit,
        })
    }

    pub fn repo_distance(&self, dir: &Path, fetch: bool) -> Result<String> {
        self.repo_verify(dir)?;
        let branch = text(dir, &["branch", "--show-current"])?;
        if branch.is_empty() {
            return Ok("detached".into());
        }
        if fetch {
            ensure!(!offline(), "offline: cannot refresh repository status");
            git(
                dir,
                &[
                    "fetch",
                    "--no-tags",
                    "origin",
                    &format!("refs/heads/{branch}"),
                ],
            )?;
        }
        let Some(base) = tracking(dir, &branch)? else {
            return Ok("upstream=unknown (run repo status --fetch)".into());
        };
        let counts = text(
            dir,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("HEAD...{base}"),
            ],
        )?;
        let (ahead, behind) = counts
            .split_once('\t')
            .context("invalid Git revision counts")?;
        Ok(format!("origin/{branch} ahead={ahead} behind={behind}"))
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    // Verify fetchability from the read endpoint, even when pushes go elsewhere.
    pub fn verify_remote(&self, commit: &str) -> Result<()> {
        ensure!(!offline() && oid(commit), "invalid or offline remote check");
        let tmp = tempfile::tempdir()?;
        git(tmp.path(), &["init", "--bare", "--quiet", "--template="])?;
        git(
            tmp.path(),
            &["fetch", "--no-tags", "--depth=1", "--", &self.url, commit],
        )
        .with_context(|| format!("{commit} is unavailable from {}", self.url))?;
        git(
            tmp.path(),
            &["cat-file", "-e", &format!("{commit}^{{commit}}")],
        )?;
        Ok(())
    }
}

fn tracking(dir: &Path, branch: &str) -> Result<Option<String>> {
    let reference = format!("refs/remotes/origin/{branch}");
    let refs = text(
        dir,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            &reference,
        ],
    )?;
    Ok(refs
        .lines()
        .filter_map(|s| s.split_once(' '))
        .find(|(r, _)| *r == reference)
        .map(|(_, id)| id.into()))
}

impl Pin {
    pub fn url(&self) -> &str {
        &self.url
    }
}

/// Freeze the exact revision to publish. Never resolve a moving HEAD at push time.
pub struct Publication {
    dir: PathBuf,
    branch: String,
    pub head: String,
    destination: String,
}

impl Publication {
    pub fn new(dir: &Path) -> Result<Self> {
        ensure!(
            dir.join(".git").exists(),
            "expected Git root at {}",
            dir.display()
        );
        ensure!(
            git(dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty(),
            "commit or stash changes in {} first",
            dir.display()
        );
        let branch = text(dir, &["branch", "--show-current"])?;
        ensure!(!branch.is_empty(), "expected a checked out branch");
        let head = text(dir, &["rev-parse", "HEAD"])?;
        let destination = text(dir, &["remote", "get-url", "--push", "--all", "origin"])?;
        ensure!(
            !destination.contains('\n'),
            "expected one origin push destination"
        );
        ensure!(oid(&head), "invalid HEAD");
        Ok(Self {
            dir: dir.to_owned(),
            branch,
            head,
            destination,
        })
    }

    pub fn contains(&self, commit: &str) -> Result<()> {
        ensure!(oid(commit), "invalid pinned commit");
        git(
            &self.dir,
            &["merge-base", "--is-ancestor", commit, &self.head],
        )
        .with_context(|| format!("unreachable pin {commit} in {}", self.dir.display()))?;
        Ok(())
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    // Read committed locks, including intermediate pins in a batch of local commits.
    pub fn locks(&self) -> Result<Vec<Vec<u8>>> {
        let mut args = vec!["rev-list", "--full-history", &self.head];
        let exclude;
        if let Some(base) = tracking(&self.dir, &self.branch)? {
            self.contains(&base)
                .context("local branch is behind or diverged from origin")?;
            exclude = format!("^{base}");
            args.push(&exclude);
        }
        args.extend(["--", "anvix.lock"]);
        let changes = text(&self.dir, &args)?;
        let mut locks = Vec::new();
        for rev in
            std::iter::once(self.head.as_str()).chain(changes.lines().filter(|r| *r != self.head))
        {
            if !git(&self.dir, &["ls-tree", rev, "--", "anvix.lock"])?.is_empty() {
                locks.push(git(
                    &self.dir,
                    &["cat-file", "blob", &format!("{rev}:anvix.lock")],
                )?);
            }
        }
        Ok(locks)
    }

    pub fn push(&self, preview: bool) -> Result<()> {
        ensure!(!offline(), "offline: cannot publish");
        let current = Self::new(&self.dir)?;
        ensure!(
            self.head == current.head
                && self.branch == current.branch
                && self.destination == current.destination,
            "repository changed during publication"
        );
        let target = format!("{}:refs/heads/{}", self.head, self.branch);
        let mut args = vec![
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
        ];
        if preview {
            args.extend(["--dry-run", "--no-verify"]);
        }
        args.extend(["origin", &target]);
        git(&self.dir, &args)?;
        Ok(())
    }
}

impl Pin {
    pub fn use_local_git(&self, cmd: &mut Command, dir: &Path) -> Result<()> {
        let url = url::Url::from_file_path(anvix_platform::canonicalize(dir)?)
            .map_err(|_| anyhow::anyhow!("invalid checkout path"))?;
        let count = env::var("GIT_CONFIG_COUNT")
            .unwrap_or_else(|_| "0".into())
            .parse::<u32>()?;
        cmd.env("CARGO_NET_GIT_FETCH_WITH_CLI", "true")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env(
                "GIT_CONFIG_COUNT",
                count
                    .checked_add(1)
                    .context("invalid Git config count")?
                    .to_string(),
            )
            .env(
                format!("GIT_CONFIG_KEY_{count}"),
                format!("url.{url}.insteadOf"),
            )
            .env(format!("GIT_CONFIG_VALUE_{count}"), &self.url);
        Ok(())
    }
}
