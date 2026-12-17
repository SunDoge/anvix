//! Editable checkouts own their Git history and survive cache eviction.
use super::*;

fn text(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git(dir, args)?)?.trim_end().to_owned())
}

impl Repository {
    pub fn vendor_create(&self, dir: &Path, commit: &str, branch: Option<&str>) -> Result<()> {
        ensure!(!offline(), "offline: cannot create a vendor checkout");
        ensure!(oid(commit), "invalid vendor commit");
        ensure!(
            self.sparse.is_empty()
                && self.submodules.is_none()
                && !self.lfs
                && self.symlinks.is_none(),
            "vendor requires a full Git source without submodules, LFS or symlink conversion"
        );
        let branch = branch.or(self.branch.as_deref()).unwrap_or("anvix-edit");
        ensure!(
            !branch.starts_with('-') && branch != "HEAD",
            "invalid vendor branch"
        );
        let parent = dir.parent().context("missing vendor parent")?;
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
        git(tmp, &["config", "anvix.vendor", "true"])?;
        self.vendor_verify(tmp)?;
        ensure!(
            !dir.try_exists()? && !dir.is_symlink(),
            "vendor path already exists"
        );
        fs::rename(tmp, dir)?;
        Ok(())
    }

    pub fn vendor_verify(&self, dir: &Path) -> Result<()> {
        let meta = dir.join(".git");
        ensure!(
            !dir.is_symlink()
                && !meta.is_symlink()
                && meta.is_dir()
                && text(dir, &["config", "--local", "--get", "anvix.vendor"])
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

    pub fn vendor_status(&self, dir: &Path) -> Result<String> {
        self.vendor_verify(dir)?;
        text(dir, &["status", "--short", "--branch"])
    }

    fn vendor_branch(&self, dir: &Path) -> Result<String> {
        self.vendor_verify(dir)?;

        ensure!(
            git(dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty(),
            "commit or stash changes in {} first",
            dir.display()
        );
        text(dir, &["symbolic-ref", "--short", "HEAD"]).context("expected a checked out branch")
    }

    pub fn vendor_push(&self, dir: &Path, dry_run: bool) -> Result<String> {
        ensure!(!offline(), "offline: cannot push vendor checkout");
        let branch = self.vendor_branch(dir)?;
        let target = format!("HEAD:refs/heads/{branch}");
        let mut args = vec!["push", "--porcelain", "--no-follow-tags"];
        if dry_run {
            args.push("--dry-run");
        }
        args.extend(["origin", &target]);
        text(dir, &args)
    }

    pub fn vendor_update(&self, dir: &Path) -> Result<Pin> {
        let branch = self.vendor_branch(dir)?;
        ensure!(
            self.branch.as_ref() == Some(&branch),
            "vendor update requires the declared branch"
        );
        let pin = self.resolve()?;
        git(dir, &["fetch", "--no-tags", "origin", &pin.commit])?;
        git(dir, &["merge-base", "--is-ancestor", "HEAD", &pin.commit])
            .context("vendor has local commits; push or reconcile them before updating")?;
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
    pub fn vendor_head(&self, dir: &Path) -> Result<String> {
        self.vendor_verify(dir)?;
        text(dir, &["rev-parse", "HEAD"])
    }

    pub fn vendor_save(&self, dir: &Path, base: String, stage: &Path) -> Result<Revision> {
        let branch = self.vendor_branch(dir)?;
        let head = text(dir, &["rev-parse", "HEAD"])?;
        ensure!(oid(&base) && oid(&head), "invalid vendor revision");
        let bundle = if head == base {
            None
        } else {
            git(dir, &["merge-base", "--is-ancestor", &base, &head])
                .context("vendor HEAD does not descend from the locked commit")?;
            let tmp = stage.canonicalize()?.join("pending.bundle");
            let file = tmp.to_str().context("invalid bundle path")?;
            git(dir, &["bundle", "create", file, &format!("{base}..HEAD")])?;
            ensure!(
                text(dir, &["bundle", "list-heads", file])? == format!("{head} HEAD"),
                "vendor HEAD changed while saving"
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

    pub fn vendor_restore(
        &self,
        dir: &Path,
        base: &str,
        rev: &Revision,
        root: &Path,
    ) -> Result<()> {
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
                "missing or damaged vendor bundle {id}"
            );
            Some(path.canonicalize()?)
        } else {
            None
        };
        if !dir.try_exists()? {
            self.vendor_create(dir, base, Some(&rev.branch))?;
        }
        ensure!(
            self.vendor_branch(dir)? == rev.branch,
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
            .context("refusing to overwrite local vendor commits")?;
        git(
            dir,
            &["merge", "--ff-only", "--no-overwrite-ignore", &rev.head],
        )?;
        Ok(())
    }
}
