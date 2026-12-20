//! Project-scoped declarations. Never change the process environment: a worker
//! can retain graphs for several independent selections and tool versions.
use super::*;
mod archive;
mod bazel;
pub(crate) use bazel::Rule as BazelRule;
mod external;
pub mod prebuilt;
use anvix_sources as git;
mod lock;
pub mod npm;
use std::{collections::BTreeSet, sync::Mutex};

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Declaration {
    External(external::Source),
    Cache {
        remote: cache::Settings,
    },
    Workspace {
        name: String,
        #[serde(default)]
        members: Vec<String>,
        #[serde(default)]
        dependencies: Vec<npm::Dependency>,
    },
    Toolchain {
        name: String,
        version: String,
        provider: Provider,
    },
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Provider {
    Mise {
        #[serde(skip_serializing_if = "Option::is_none")]
        package: Option<String>,
    },
    Rustup {
        #[serde(default)]
        profile: Profile,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        components: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        targets: Vec<String>,
    },
    System {
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<PathBuf>,
    },
    Archive(archive::Archive),
    Bazel {
        rule: bazel::Rule,
    },
}

#[derive(Default, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    #[default]
    Minimal,
    Default,
    Complete,
}
impl Profile {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Default => "default",
            Self::Complete => "complete",
        }
    }
}

#[derive(Serialize)]
pub struct Pin {
    version: String,
    provider: Provider,
    #[serde(skip)]
    executable: Mutex<Option<(PathBuf, [u8; 56])>>,
}

#[derive(Default, Serialize)]
pub struct Config {
    #[serde(skip)]
    pub npm: std::sync::Arc<npm::Packages>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sources: BTreeMap<String, external::Source>,
    pub name: String,
    pub members: Vec<String>,
    pub toolchains: BTreeMap<String, Pin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<cache::Settings>,
}

pub fn load() -> Result<Config> {
    let Some(file) = frontend::workspace_file()? else {
        return Ok(Config::default());
    };
    incremental::track(|s| s.add(Path::new("anvix.lock")));
    let mut config = Config::default();
    let mut deps = Vec::new();
    for declaration in
        frontend::workspace(file).with_context(|| format!("loading {}", file.display()))?
    {
        match declaration {
            Declaration::External(source) => {
                source.validate()?;
                let name = source.name.clone();
                ensure!(
                    !config.sources.contains_key(&name),
                    "duplicate external source {name}"
                );
                config.sources.insert(name, source);
            }
            Declaration::Cache { remote } => {
                ensure!(config.remote.is_none(), "duplicate cache declaration");
                remote.validate()?;
                config.remote = Some(remote);
            }
            Declaration::Workspace {
                name,
                members,
                dependencies,
            } => {
                ensure!(config.name.is_empty(), "duplicate workspace declaration");
                ensure!(graph::valid(&name), "invalid workspace name {name}");
                let mut seen = BTreeSet::new();
                for member in &members {
                    graph::label(member, ":all")?;
                    ensure!(
                        !member.is_empty()
                            && seen.insert(member)
                            && !files::ignored(Path::new(member)),
                        "invalid or duplicate workspace member {member}"
                    );
                    ensure!(
                        files::has_graph(Path::new(member)),
                        "missing {member}/BUILD.ts or BUILD.tyl"
                    );
                }
                config.name = name;
                config.members = members;
                deps = dependencies;
            }
            Declaration::Toolchain {
                name,
                version,
                provider,
            } => {
                ensure!(
                    graph::valid(&name)
                        && !name.starts_with('-')
                        && graph::valid(&version)
                        && !version.starts_with('-'),
                    "invalid toolchain {name}@{version}"
                );
                ensure!(
                    !config.toolchains.contains_key(&name),
                    "duplicate toolchain {name}"
                );
                if name == "bun" && version != "canary" {
                    let parts = version.split('.').collect::<Vec<_>>();
                    ensure!(
                        parts.len() == 3
                            && parts
                                .iter()
                                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
                        "pin a complete Bun version, e.g. 1.4.5"
                    );
                }
                let pin = Pin {
                    version,
                    provider,
                    executable: Mutex::default(),
                };
                pin.validate(&name)?;
                config.toolchains.insert(name, pin);
            }
        }
    }
    ensure!(
        !config.name.is_empty(),
        "{} must declare workspace() once",
        file.display()
    );
    ensure!(
        !config.toolchains.contains_key("rust")
            || !["cargo", "rustc"]
                .iter()
                .any(|n| config.toolchains.contains_key(*n)),
        "conflicting Rust toolchain declarations"
    );
    config.load_overrides()?;
    config.npm = lock::packages(deps)?.into();
    Ok(config)
}

impl Pin {
    fn validate(&self, name: &str) -> Result<()> {
        match &self.provider {
            Provider::Rustup {
                components,
                targets,
                ..
            } => {
                ensure!(name == "rust", "rustup requires name 'rust'");
                ensure!(
                    components
                        .iter()
                        .chain(targets)
                        .all(|s| graph::valid(s) && !s.starts_with('-')),
                    "invalid component or target"
                );
                if let Some((channel, date)) = self.version.split_once('-')
                    && matches!(channel, "nightly" | "beta")
                {
                    let parts = date.split('-').collect::<Vec<_>>();
                    ensure!(
                        parts.len() == 3
                            && parts
                                .iter()
                                .zip([4, 2, 2])
                                .all(|(p, len)| p.len() == len
                                    && p.bytes().all(|b| b.is_ascii_digit())),
                        "invalid Rust toolchain date"
                    );
                    let year = parts[0].parse::<u32>()?;
                    let leap = year.is_multiple_of(4)
                        && (!year.is_multiple_of(100) || year.is_multiple_of(400));
                    let days = match parts[1] {
                        "02" => 28 + u32::from(leap),
                        "04" | "06" | "09" | "11" => 30,
                        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
                        _ => 0,
                    };
                    ensure!(
                        (1..=days).contains(&parts[2].parse::<u32>()?),
                        "invalid Rust toolchain date"
                    );
                }
            }
            Provider::System { path } => ensure!(
                path.as_ref().is_none_or(|p| p.is_absolute()),
                "system path must be absolute"
            ),
            _ if name == "rust" => bail!("use rustup or system for the Rust toolchain"),
            Provider::Mise { package } => ensure!(
                package.as_ref().is_none_or(|p| !p.is_empty()
                    && !p.starts_with('-')
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-+.:/".contains(&b))),
                "invalid mise package"
            ),
            Provider::Archive(a) => a.validate()?,
            Provider::Bazel { rule } => ensure!(
                rule.tool() == name,
                "Bazel provider requires name '{}'",
                rule.tool()
            ),
        }
        Ok(())
    }

    fn resolve(&self, name: &str) -> Result<PathBuf> {
        let mut cached = self.executable.lock().unwrap();
        if let Some((path, stamp)) = cached.as_ref()
            && path
                .metadata()
                .is_ok_and(|m| fingerprint::stamp(&m) == *stamp)
        {
            return Ok(path.clone());
        }
        let version = self.version.as_str();
        let spec = format!("{name}@{version}");
        let path = match &self.provider {
            Provider::System { path } => {
                let exe = if name == "rust" { "cargo" } else { name };
                let p = match path {
                    Some(p) => p.clone(),
                    None if name == "python" => find("python").or_else(|_| find("python3"))?,
                    None => find(exe)?,
                };
                let mut cmd = Command::new(&p);
                if name == "go" {
                    cmd.env_remove("GOROOT")
                        .env("GOTOOLCHAIN", "local")
                        .arg("version");
                } else {
                    cmd.arg("--version");
                }
                let out = cmd.output()?;
                let value = String::from_utf8_lossy(&out.stdout);
                ensure!(
                    out.status.success()
                        && value.split_whitespace().any(|v| v == version
                            || v.strip_prefix("v") == Some(version)
                            || (name == "go" && v.strip_prefix("go") == Some(version))),
                    "expected {spec}, got {}",
                    value.trim()
                );
                p
            }
            Provider::Archive(a) => a.install(&spec)?,
            Provider::Bazel { rule } => bazel::resolve(rule, version)?.install(&spec)?,
            Provider::Mise { package } => {
                let tool = format!("{}@{version}", package.as_deref().unwrap_or(name));
                managed(
                    "mise",
                    &spec,
                    &["which", name, "--tool", &tool],
                    &["install", &tool],
                )?
            }
            Provider::Rustup {
                profile,
                components,
                targets,
            } => {
                let path = managed(
                    "rustup",
                    &spec,
                    &["which", "--toolchain", version, "cargo"],
                    &[
                        "toolchain",
                        "install",
                        version,
                        "--profile",
                        profile.as_str(),
                    ],
                )?;
                for (kind, items) in [("component", components), ("target", targets)] {
                    if items.is_empty() {
                        continue;
                    }
                    let rustup = find("rustup")?;
                    let out = Command::new(&rustup)
                        .args([kind, "list", "--toolchain", version, "--installed"])
                        .output()?;
                    ensure!(
                        out.status.success(),
                        "rustup {kind} list: {}",
                        String::from_utf8_lossy(&out.stderr)
                    );
                    let list = std::str::from_utf8(&out.stdout)?;
                    let missing = items
                        .iter()
                        .filter(|item| {
                            !list.lines().any(|l| {
                                l == *item
                                    || (kind == "component"
                                        && l.strip_prefix(item.as_str())
                                            .is_some_and(|suffix| suffix.starts_with('-')))
                            })
                        })
                        .collect::<Vec<_>>();
                    if !missing.is_empty() {
                        progress!("INSTALL", "{spec} {kind} {missing:?}");
                        let add = Command::new(&rustup)
                            .args([kind, "add", "--toolchain", version])
                            .args(missing)
                            .output()?;
                        ensure!(
                            add.status.success(),
                            "rustup {kind} add: {}",
                            String::from_utf8_lossy(&add.stderr)
                        );
                    }
                }
                path
            }
        };
        ensure!(
            path.is_absolute() && path.is_file(),
            "invalid path for {spec}: {}",
            path.display()
        );
        if name == "bun" && !matches!(self.provider, Provider::System { .. }) {
            let out = Command::new(&path).arg("--version").output()?;
            let actual = std::str::from_utf8(&out.stdout)?.trim();
            ensure!(
                out.status.success()
                    && (actual == version || (version == "canary" && actual.contains("canary"))),
                "expected {spec}, got {actual}"
            );
        }
        lock::verify(name, self, &path)?;
        incremental::track(|s| {
            if name == "rust" {
                s.file(&path.with_file_name(format!("rustc{}", env::consts::EXE_SUFFIX)))?;
            }
            s.file(&path)
        });
        *cached = Some((path.clone(), fingerprint::stamp(&path.metadata()?)));
        Ok(path)
    }
}

fn managed(provider: &str, spec: &str, lookup: &[&str], install: &[&str]) -> Result<PathBuf> {
    let manager =
        find(provider).with_context(|| format!("install {provider} to provision {spec}"))?;
    let query = || Command::new(&manager).args(lookup).output();
    let mut output = query()?;
    if !output.status.success() {
        progress!("INSTALL", "{spec}");
        let _span = trace::span("toolchain", spec);
        let result = Command::new(&manager).args(install).output()?;
        ensure!(
            result.status.success(),
            "installing {spec} with {provider}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        output = query()?;
    }
    ensure!(
        output.status.success(),
        "resolving {spec}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(PathBuf::from(std::str::from_utf8(&output.stdout)?.trim()))
}

impl Config {
    pub fn is_empty(&self) -> bool {
        self.name.is_empty()
    }
    pub fn rust_version(&self) -> Option<&str> {
        self.toolchains
            .get("rust")
            .filter(|p| matches!(p.provider, Provider::Rustup { .. }))
            .map(|pin| pin.version.as_str())
    }

    fn alias<'a>(&self, tool: &'a str) -> &'a str {
        if tool == "python3"
            && !self.toolchains.contains_key(tool)
            && self.toolchains.contains_key("python")
        {
            "python"
        } else {
            tool
        }
    }

    pub fn identity(&self, tool: &str, digest: String) -> Result<String> {
        let name = if matches!(tool, "cargo" | "rustc" | "cargo-zigbuild")
            && self.toolchains.contains_key("rust")
        {
            "rust"
        } else {
            self.alias(tool)
        };
        match self.toolchains.get(name) {
            Some(pin) => key("toolchain", (tool, config_digest(pin)?, digest)),
            None => Ok(digest),
        }
    }

    pub fn resolve(&self, tool: &str) -> Result<Option<PathBuf>> {
        if matches!(tool, "cargo" | "rustc")
            && let Some(pin) = self.toolchains.get("rust")
        {
            let cargo = pin.resolve("rust")?;
            return Ok(Some(if tool == "rustc" {
                cargo.with_file_name(format!("rustc{}", env::consts::EXE_SUFFIX))
            } else {
                cargo
            }));
        }
        let tool = self.alias(tool);
        self.toolchains
            .get(tool)
            .map(|pin| pin.resolve(tool))
            .transpose()
    }

    // Run once per selected package, under the workspace lock. Bun verifies
    // node_modules even on a DICE hit, so deleting it cannot leave a stale marker.
    pub fn prepare(&self, graph: &graph::Graph) -> Result<()> {
        if !self.toolchains.contains_key("bun") {
            return Ok(());
        }
        let dirs = graph
            .nodes
            .values()
            .filter_map(|rule| match &rule.kind {
                graph::Kind::JsTask(script) if script.project => Some(script.dir.as_str()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for dir in dirs {
            let pkg = Path::new(".").join(dir);
            ensure!(
                pkg.join("bun.lock").is_file(),
                "missing {dir}/bun.lock; generate and commit a Bun lockfile"
            );
            let bun = self.resolve("bun")?.context(
                "bun.project() requires a bun toolchain in WORKSPACE.ts or WORKSPACE.tyl",
            )?;
            let package_name = if dir.is_empty() { "." } else { dir };
            let _install = trace::span("install", package_name);
            progress!("INSTALL", "{package_name} (frozen Bun lockfile)");
            let mut cmd = Command::new(&bun);
            cmd.current_dir(&pkg)
                .args(["install", "--frozen-lockfile", "--no-progress"]);
            cmd.env("PATH", tool_path(&bun)?);
            let out = cmd.output()?;
            ensure!(
                out.status.success(),
                "bun install in {} failed: {}{}",
                pkg.display(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    }
}

pub fn tool_path(exe: &Path) -> Result<std::ffi::OsString> {
    Ok(env::join_paths(
        std::iter::once(exe.parent().context("missing tool directory")?.to_owned())
            .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
    )?)
}
