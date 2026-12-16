//! Cross builds use Rust target triples at the CLI boundary. Translate only
//! platforms understood by the selected backend, never guess a native fallback.
use super::*;
use graph::{Kind, Rule};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, allocative::Allocative)]
pub struct Cross {
    pub target: String,
    pub zig: bool,
    pub glibc: Option<String>,
}

impl Cross {
    pub fn new(target: &str, zig: bool, glibc: Option<&str>) -> Result<Self> {
        let (triple, suffix) = match target.split_once("-linux-gnu.") {
            Some((prefix, version)) => (format!("{prefix}-linux-gnu"), Some(version)),
            None => (target.to_owned(), None),
        };
        ensure!(
            suffix.is_none() || glibc.is_none(),
            "specify glibc only once"
        );
        let glibc = suffix.or(glibc);
        if let Some(version) = glibc {
            ensure!(
                zig && triple.ends_with("-linux-gnu"),
                "glibc requires --zig and a Linux GNU target"
            );
            let component = |s: &str| s.parse::<u16>().is_ok_and(|n| n.to_string() == s);
            ensure!(
                version
                    .split_once('.')
                    .is_some_and(|(major, minor)| major == "2" && component(minor)),
                "invalid glibc version {version}: expected 2.MINOR, e.g. 2.35"
            );
        }
        Ok(Self {
            target: triple,
            zig,
            glibc: glibc.map(str::to_owned),
        })
    }

    // Keep the Rust triple stable for BUILD.ts, Go, and package names.
    pub fn backend_target(&self) -> String {
        match &self.glibc {
            Some(version) => format!("{}.{version}", self.target),
            None => self.target.clone(),
        }
    }

    pub fn validate(&self, op: &str) -> Result<()> {
        ensure!(
            !matches!(op, "run" | "test"),
            "cross targets cannot run on the host; use build --target and a target runner"
        );
        ensure!(
            self.target.contains('-')
                && self.target.split('-').all(|p| !p.is_empty()
                    && p.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.".contains(&c))),
            "invalid target triple: {}",
            self.target
        );
        Ok(())
    }

    pub fn zig_target(&self) -> String {
        self.backend_target()
            .replacen("i686-", "x86-", 1)
            .replacen("riscv64gc-", "riscv64-", 1)
            .replacen("-unknown-", "-", 1)
            .replacen("-pc-", "-", 1)
            .replace("-apple-darwin", "-macos")
    }

    pub fn go_env(&self) -> Result<[(&'static str, &'static str); 3]> {
        let (arch, os) = self
            .target
            .split_once('-')
            .context("expected target triple")?;
        let arch = match arch {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            "i686" => "386",
            "riscv64gc" => "riscv64",
            "wasm32" => "wasm",
            _ => bail!("unsupported Go architecture: {arch}"),
        };
        let os = match os {
            "unknown-linux-gnu" | "unknown-linux-musl" | "linux-gnu" | "linux-musl" => "linux",
            "apple-darwin" => "darwin",
            "pc-windows-gnu" | "pc-windows-msvc" => "windows",
            "wasip1" => "wasip1",
            "unknown-freebsd" => "freebsd",
            _ => bail!("unsupported Go target: {}", self.target),
        };
        Ok([("GOOS", os), ("GOARCH", arch), ("CGO_ENABLED", "0")])
    }

    pub fn configure(&self, name: &str, rule: &mut Rule) -> Result<()> {
        rule.cross = Some(self.clone());
        match &mut rule.kind {
            Kind::CargoBinary(o) | Kind::CargoLibrary(o) | Kind::CargoTest(o) => {
                ensure!(
                    o.target.as_ref().is_none_or(|t| t == &self.target),
                    "{name}: Cargo target conflicts with --target {}",
                    self.target
                );
                o.target = Some(self.backend_target());
            }
            Kind::CcBinary(cc) | Kind::CcTest(cc) | Kind::CcLibrary(cc) | Kind::CcShared(cc) => {
                ensure!(
                    !cc.flags.iter().chain(&cc.link_flags).any(|a| matches!(
                        a.as_str(),
                        "-target" | "--target" | "-m32" | "-m64"
                    ) || a.starts_with("--target=")
                        || a.starts_with("-target=")),
                    "{name}: compiler flags conflict with --target"
                );
            }
            Kind::ToolBuild {
                tool,
                args,
                env,
                out,
                executable,
                ..
            } if matches!(tool.as_ref(), "go" | "lis")
                && args.first().is_some_and(|a| a == "build") =>
            {
                let go_env = self.go_env()?;
                if tool.as_ref() == "lis" {
                    let [(_, os), (_, arch), _] = go_env;
                    let target = format!("{os}/{arch}");
                    if let Some(index) = args.iter().position(|arg| arg == "--target") {
                        ensure!(
                            args.get(index + 1) == Some(&target),
                            "{name}: Lisette target conflicts with --target {}",
                            self.target
                        );
                    } else {
                        std::sync::Arc::make_mut(args).extend(["--target".into(), target]);
                    }
                }
                if *executable
                    && self.target.contains("-windows-")
                    && let Some(file) = out
                    && !file.ends_with(".exe")
                {
                    *file = format!("{file}.exe").into();
                }
                for (k, v) in go_env {
                    ensure!(
                        env.get(k).is_none_or(|old| old == v),
                        "{name}: {k} conflicts with --target"
                    );
                    env.insert(k.into(), v.into());
                }
            }
            Kind::ToolBuild { tool, args, .. }
                if tool.as_ref() == "zig"
                    && args
                        .first()
                        .is_some_and(|a| a == "build-exe" || a == "build") =>
            {
                ensure!(
                    !args
                        .iter()
                        .any(|a| a == "-target" || a.starts_with("-Dtarget=")),
                    "{name}: duplicate Zig target"
                );
                if args[0] == "build" {
                    std::sync::Arc::make_mut(args).push(format!("-Dtarget={}", self.zig_target()));
                } else {
                    std::sync::Arc::make_mut(args).extend(["-target".into(), self.zig_target()]);
                }
            }
            Kind::ToolBuild { args, env, .. } => {
                ensure!(
                    args.iter()
                        .chain(env.values())
                        .any(|s| !s.starts_with("{literal}") && s.contains("{target}")),
                    "{name}: custom cross builds must explicitly use {{target}}"
                );
            }
            Kind::UvWheel(_) | Kind::UvSync(_) => {
                bail!("{name}: cross builds of uv targets are unsupported")
            }
            _ => {}
        }
        Ok(())
    }
}
