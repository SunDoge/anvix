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
        ensure!(!offline(), "offline: cannot sync vendor checkout");
        ensure!(
            git(dir, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty(),
            "commit or stash changes in {} first",
            dir.display()
        );
        text(dir, &["symbolic-ref", "--short", "HEAD"]).context("expected a checked out branch")
    }

    pub fn vendor_push(&self, dir: &Path, dry_run: bool) -> Result<String> {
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
