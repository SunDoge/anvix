//! Linux release tooling. No Anvix CLI or BUILD file is needed to produce an archive.
use anyhow::{Context, Result, bail, ensure};
use std::{env, fs, path::Path, process::Command};

const GLIBC: (u32, u32) = (2, 35);
const NOTICES: [&str; 3] = ["LICENSE", "notices/tsrs-LICENSE", "notices/tsrs-NOTICE"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Platform {
    Linux,
    Darwin,
    Windows,
}

struct Target {
    triple: &'static str,
    platform: Platform,
    format: &'static str,
}

use Platform::*;
const TARGETS: [Target; 5] = [
    Target {
        triple: "aarch64-apple-darwin",
        platform: Darwin,
        format: "Mach-O 64-bit arm64 executable",
    },
    Target {
        triple: "aarch64-unknown-linux-gnu",
        platform: Linux,
        format: "aarch64",
    },
    Target {
        triple: "x86_64-apple-darwin",
        platform: Darwin,
        format: "Mach-O 64-bit x86_64 executable",
    },
    Target {
        triple: "x86_64-pc-windows-gnu",
        platform: Windows,
        format: "x86-64",
    },
    Target {
        triple: "x86_64-unknown-linux-gnu",
        platform: Linux,
        format: "x86-64",
    },
];

fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd.status().with_context(|| format!("running {cmd:?}"))?;
    ensure!(status.success(), "{cmd:?} failed with {status}");
    Ok(())
}

fn output(cmd: &mut Command) -> Result<String> {
    let result = cmd.output().with_context(|| format!("running {cmd:?}"))?;
    ensure!(
        result.status.success(),
        "{cmd:?} failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(String::from_utf8(result.stdout)?)
}

fn glibc_requirement(info: &str) -> Result<(u32, u32, u32)> {
    let mut highest = None;
    for line in info.lines().filter(|line| !line.contains("Flags: WEAK")) {
        let Some((_, tail)) = line.split_once("Name: GLIBC_") else {
            continue;
        };
        let name = tail
            .split_whitespace()
            .next()
            .context("missing GLIBC version")?;
        if !name.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let mut parts = name.split('.');
        let major = parts.next().unwrap().parse()?;
        let minor = parts.next().context("missing GLIBC minor")?.parse()?;
        let patch = parts.next().unwrap_or("0").parse()?;
        ensure!(parts.next().is_none(), "invalid GLIBC version {name}");
        highest = highest.max(Some((major, minor, patch)));
    }
    highest.context("no required GLIBC version found")
}

impl Target {
    fn archive(&self) -> String {
        format!("anvix-{}.tar.gz", self.triple)
    }
    fn binary(&self) -> &'static str {
        if self.platform == Windows {
            "anvix.exe"
        } else {
            "anvix"
        }
    }
    fn cargo_target(&self) -> String {
        if self.platform == Linux {
            format!("{}.{}.{}", self.triple, GLIBC.0, GLIBC.1)
        } else {
            self.triple.into()
        }
    }

    fn release(&self, dest: &Path) -> Result<()> {
        let mut cargo = Command::new("cargo");
        if self.platform == Darwin {
            let mut flags = env::var_os("RUSTFLAGS").unwrap_or_default();
            flags.push(" -Lframework=crates/anvix-platform/darwin");
            cargo.env("RUSTFLAGS", flags);
        }
        run(cargo.args([
            "zigbuild",
            "--locked",
            "--release",
            "--package",
            "anvix",
            "--bin",
            "anvix",
            "--target",
            &self.cargo_target(),
            "--target-dir",
            "target",
        ]))?;
        let raw = Path::new("target")
            .join(self.triple)
            .join("release")
            .join(self.binary());
        fs::create_dir_all(dest)?;
        let work = tempfile::tempdir_in(dest)?;
        let stage = work.path().join("stage");
        fs::create_dir(&stage)?;
        let binary = stage.join(self.binary());
        // Mach-O rejects --strip-unneeded.
        let mode = if self.platform == Darwin {
            "--strip-all"
        } else {
            "--strip-unneeded"
        };
        let strip = env::var_os("LLVM_STRIP").unwrap_or_else(|| "llvm-strip".into());
        run(Command::new(strip)
            .args([mode, "-o"])
            .arg(&binary)
            .arg("--")
            .arg(raw))?;
        run(Command::new("chmod").arg("755").arg(&binary))?;
        let mut files = vec![self.binary()];
        for notice in NOTICES {
            let name = notice.rsplit('/').next().unwrap();
            fs::copy(notice, stage.join(name))?;
            files.push(name);
        }
        let archive = work.path().join(self.archive());
        run(Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(stage)
            .args(files))?;
        let unpack = work.path().join("verify");
        fs::create_dir(&unpack)?;
        run(Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&unpack))?;
        for notice in NOTICES {
            ensure!(
                fs::read(notice)? == fs::read(unpack.join(Path::new(notice).file_name().unwrap()))?,
                "mismatched {notice}"
            );
        }
        self.verify(&unpack.join(self.binary()))?;
        let path = dest.join(self.archive());
        fs::rename(archive, &path)?;
        println!("{}", path.display());
        Ok(())
    }

    fn verify(&self, cli: &Path) -> Result<()> {
        let format = output(Command::new("file").arg("-b").arg(cli))?;
        let prefix = match self.platform {
            Linux => "ELF 64-bit",
            Darwin => "Mach-O",
            Windows => "PE32+",
        };
        ensure!(
            format.starts_with(prefix) && format.contains(self.format),
            "unexpected {} binary: {format}",
            self.triple
        );
        if self.platform == Linux {
            let required = glibc_requirement(&output(
                Command::new("readelf").arg("--version-info").arg(cli),
            )?)?;
            ensure!(
                required <= (GLIBC.0, GLIBC.1, 0),
                "requires GLIBC {required:?}, exceeds {GLIBC:?}"
            );
            println!(
                "Required glibc: {}.{}.{}",
                required.0, required.1, required.2
            );
        }
        if self.triple == "x86_64-unknown-linux-gnu" {
            let meta: serde_json::Value =
                serde_json::from_str(&output(Command::new("cargo").args([
                    "metadata",
                    "--locked",
                    "--no-deps",
                    "--format-version",
                    "1",
                ]))?)?;
            let version = meta["packages"]
                .as_array()
                .context("missing packages")?
                .iter()
                .find(|pkg| pkg["name"] == "anvix")
                .and_then(|pkg| pkg["version"].as_str())
                .context("missing Anvix version")?;
            let actual = output(Command::new(cli).env_clear().arg("--version"))?;
            ensure!(
                actual.trim() == format!("anvix {version}"),
                "unexpected version: {actual}"
            );
        }
        Ok(())
    }
}

fn checksums(dir: &Path) -> Result<()> {
    let mut files = fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    files.retain(|name| name != "SHA256SUMS");
    let mut expected = TARGETS
        .each_ref()
        .map(|t| std::ffi::OsString::from(t.archive()));
    expected.sort();
    ensure!(files == expected, "expected {expected:?}, got {files:?}");
    let sums = output(Command::new("sha256sum").current_dir(dir).args(expected))?;
    fs::write(dir.join("SHA256SUMS"), sums)?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, triple, dir] if cmd == "release" => TARGETS
            .iter()
            .find(|t| t.triple == triple)
            .with_context(|| format!("unsupported release target {triple}"))?
            .release(Path::new(dir)),
        [cmd, dir] if cmd == "checksums" => checksums(Path::new(dir)),
        _ => bail!("usage: cargo xtask release <target> <output-dir> | checksums <archive-dir>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glibc_uses_numeric_order_and_ignores_weak_symbols() {
        let info = "Name: GLIBC_2.9 Flags: none\nName: GLIBC_2.35 Flags: none\nName: GLIBC_2.40 Flags: WEAK";
        assert_eq!(glibc_requirement(info).unwrap(), (2, 35, 0));
        assert!(
            glibc_requirement("Name: GLIBC_2.35.1 Flags: none").unwrap() > (GLIBC.0, GLIBC.1, 0)
        );
        assert!(glibc_requirement("Name: GLIBC_PRIVATE").is_err());
        assert!(glibc_requirement("Name: GLIBC_2.bad").is_err());
    }

    #[test]
    fn only_linux_has_a_glibc_suffix() {
        for t in TARGETS {
            let expected = if t.triple.ends_with("-linux-gnu") {
                format!("{}.2.35", t.triple)
            } else {
                t.triple.to_owned()
            };
            assert_eq!(t.cargo_target(), expected);
            assert_eq!(t.binary().ends_with(".exe"), t.triple.contains("windows"));
        }
    }

    #[test]
    fn complete_set_required_before_writing_checksums() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for t in &TARGETS[..4] {
            fs::write(root.join(t.archive()), t.triple)?;
        }
        assert!(checksums(root).is_err());
        let sums = root.join("SHA256SUMS");
        assert!(!sums.exists());
        fs::write(root.join(TARGETS[4].archive()), "last")?;
        let extra = root.join("anvix-unknown.tar.gz");
        fs::write(&extra, "other")?;
        assert!(checksums(root).is_err());
        fs::remove_file(extra)?;
        checksums(root)?;
        let first = fs::read(&sums)?;
        checksums(root)?;
        assert_eq!(fs::read(sums)?, first);
        run(Command::new("sha256sum")
            .current_dir(root)
            .args(["--check", "SHA256SUMS"]))
    }
}
