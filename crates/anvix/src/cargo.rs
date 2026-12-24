//! Cargo owns dependency resolution and compilation. Anvix imports workspace
//! targets and declared path edges, without fetching the registry during plan.
use super::*;
#[cfg(target_os = "linux")]
mod records;
use allocative::Allocative;
use cargo_metadata::{Message, Metadata, MetadataCommand, Package, Target};
use graph::{Kind, Rule};
use std::sync::{Arc, LazyLock, Mutex};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Builder {
    Zigbuild { glibc: Option<String> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freshness: Option<Freshness>,
    pub manifest: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub external_sources: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    pub package: Option<String>,
    pub bin: Option<String>,
    pub test: Option<String>,
    pub locked: bool,
    pub features: Vec<String>,
    pub all_features: bool,
    pub no_default_features: bool,
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub builder: Option<Builder>,
    pub profile: Option<String>,
    #[serde(skip_deserializing)]
    pub package_id: String,
    #[serde(skip)]
    pub non_default: bool,
    #[serde(skip)]
    pub skip_run: bool,
    #[serde(skip)]
    pub gated: bool,
    #[serde(skip)]
    pub direct: bool,
    #[serde(skip)]
    pub diagnostics: Option<LinkDiagnostics>,
    #[serde(skip)]
    manifests: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase")]
pub enum Freshness {
    Cargo,
    DepInfo,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    name: String,
    pub(crate) manifest: PathBuf,
    targets: Vec<Target>,
    features: BTreeMap<String, Vec<String>>,
    pub(crate) local_dependencies: Vec<LocalDependency>,
}
#[derive(Serialize)]
pub(crate) struct LocalDependency {
    pub(crate) id: String,
    name: String,
    kind: String,
    optional: bool,
    platform: Option<String>,
}

// Metadata and artifact reuse share the same configuration dependencies.
fn configuration(state: &mut incremental::Snapshot, dir: &Path) -> Option<()> {
    for name in ["cargo", "rustc"] {
        state.file(&find(name).ok()?)?;
    }
    let home = PathBuf::from(env::var_os("HOME")?);
    let cargo = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cargo"));
    let rustup = env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".rustup"));
    state.add(&rustup.join("settings.toml"))?;
    let tools = rustup.join("toolchains");
    state.add(&tools)?;
    if tools.is_dir() {
        for item in fs::read_dir(&tools).ok()? {
            let dir = item.ok()?.path();
            state.add(&dir.join("bin/rustc"))?;
            state.add(&dir.join("bin/cargo"))?;
        }
    }
    for file in ["config", "config.toml"] {
        state.add(&cargo.join(file))?;
    }
    for parent in dir.ancestors() {
        for file in [
            ".cargo/config",
            ".cargo/config.toml",
            ".anvix/cargo-sources/config.toml",
            "rust-toolchain",
            "rust-toolchain.toml",
            ".mise.toml",
            "mise.toml",
            ".tool-versions",
        ] {
            state.add(&parent.join(file))?;
        }
    }
    Some(())
}

fn manifests(meta: &Metadata, state: &mut incremental::Snapshot) -> Option<Vec<PathBuf>> {
    let cwd = env::current_dir().ok()?;
    let root = meta.workspace_root.as_std_path();
    root.strip_prefix(&cwd).ok()?;
    let mut paths = vec![root.join("Cargo.toml")];
    for p in meta.workspace_packages() {
        let file = p.manifest_path.as_std_path();
        if files::ignored(file.strip_prefix(&cwd).ok()?)
            || platform::canonicalize(file).ok()? != file
        {
            return None;
        }
        paths.push(file.to_owned());
    }
    for path in &paths {
        state.file(path)?;
    }
    paths.push(root.join("Cargo.lock"));
    state.add(paths.last()?)?;
    configuration(state, &cwd)?;
    Some(paths)
}

struct Artifact {
    epoch: u64,
    path: PathBuf,
    inputs: incremental::Snapshot,
}

fn remember_artifact(opts: &Options, dir: &Path, binary: &Path) -> Option<Artifact> {
    let mut inputs = incremental::Snapshot::default();
    configuration(&mut inputs, dir)?;
    for p in &opts.manifests {
        inputs.file(p)?;
    }
    let depfile = binary.with_extension("d");
    inputs.add(&depfile)?;
    let paths = incremental::dependencies(&depfile, binary.to_str()?)?;
    for p in paths {
        if !p.is_absolute() {
            return None;
        }
        inputs.file(&p)?;
    }
    if !binary.is_file() {
        return None;
    }
    inputs.add(binary)?;
    Some(Artifact {
        epoch: incremental::epoch()?,
        path: binary.to_owned(),
        inputs,
    })
}

struct Workspace {
    layout: u64,
    config: incremental::Snapshot,
    meta: Arc<Metadata>,
}

pub fn metadata(
    manifest: &Path,
    locked: bool,
    config: &workspace::Config,
) -> Result<Arc<Metadata>> {
    type WorkspaceKey = (PathBuf, bool, Option<PathBuf>);
    static WORKSPACES: LazyLock<quick_cache::sync::Cache<WorkspaceKey, Arc<Workspace>>> =
        LazyLock::new(|| quick_cache::sync::Cache::new(16));
    let cargo = config.resolve("cargo")?;
    let id = (manifest.to_owned(), locked, cargo.clone());
    if let Some(layout) = incremental::structure()
        && let Some(entry) = WORKSPACES.get(&id)
        && entry.layout == layout
        && entry.config.valid()
    {
        trace::span("cargo", "metadata reuse").record("outcome", "hit");
        return Ok(entry.meta.clone());
    }
    let _meta = trace::span("cargo", "metadata");
    let mut cmd = MetadataCommand::new();
    if let Some(exe) = cargo {
        cmd.env("PATH", workspace::tool_path(&exe)?).cargo_path(exe);
        if let Some(version) = config.rust_version() {
            cmd.env("RUSTUP_TOOLCHAIN", version);
        }
    }
    cmd.manifest_path(manifest).no_deps();
    if locked {
        cmd.other_options(vec!["--locked".into()]);
    }
    let meta = Arc::new(
        cmd.exec()
            .with_context(|| format!("cargo metadata for {}", manifest.display()))?,
    );
    let mut config = incremental::Snapshot::default();
    if let Some(layout) = incremental::structure()
        && manifests(&meta, &mut config).is_some()
    {
        WORKSPACES.insert(
            id,
            Arc::new(Workspace {
                layout,
                config,
                meta: meta.clone(),
            }),
        );
    }
    Ok(meta)
}

fn library(t: &Target) -> bool {
    t.is_lib()
        || t.is_rlib()
        || t.is_staticlib()
        || t.is_cdylib()
        || t.is_dylib()
        || t.is_proc_macro()
}

fn describe(meta: &Metadata, map: &mut BTreeMap<String, PackageInfo>) {
    let by_dir: BTreeMap<_, _> = meta
        .workspace_packages()
        .into_iter()
        .filter_map(|p| Some((p.manifest_path.parent()?, p.id.to_string())))
        .collect();
    for p in meta.workspace_packages() {
        let local_dependencies = p
            .dependencies
            .iter()
            .filter_map(|dep| {
                let id = by_dir.get(dep.path.as_deref()?)?.clone();
                Some(LocalDependency {
                    id,
                    name: dep.rename.clone().unwrap_or_else(|| dep.name.clone()),
                    kind: dep.kind.to_string(),
                    optional: dep.optional,
                    platform: dep.target.as_ref().map(ToString::to_string),
                })
            })
            .collect();
        map.insert(
            p.id.to_string(),
            PackageInfo {
                name: p.name.to_string(),
                manifest: p.manifest_path.clone().into_std_path_buf(),
                targets: p.targets.clone(),
                features: p.features.clone(),
                local_dependencies,
            },
        );
    }
}

fn selected(mut options: Options, p: &Package) -> Result<Options> {
    options.package = Some(p.name.to_string());
    options.package_id = p.id.to_string();
    ensure!(
        !options.all_features || options.features.is_empty(),
        "choose features or allFeatures"
    );
    for feature in &options.features {
        ensure!(
            p.features.contains_key(feature) || feature.contains('/'),
            "unknown Cargo feature {feature} for {}",
            p.name
        );
    }
    Ok(options)
}

// Only estimate local required-features for wildcard selection. Cargo handles
// actual feature resolution, including dependency features, when compiling.
fn enabled_features<'a>(opts: &'a Options, p: &'a Package) -> std::collections::BTreeSet<&'a str> {
    let mut pending = opts.features.iter().map(String::as_str).collect::<Vec<_>>();
    if !opts.no_default_features {
        pending.push("default");
    }
    let mut enabled = std::collections::BTreeSet::new();
    while let Some(name) = pending.pop() {
        if enabled.insert(name)
            && let Some(more) = p.features.get(name)
        {
            pending.extend(more.iter().map(String::as_str));
        }
    }
    enabled
}

fn import_workspace(
    opts: &Options,
    meta: &Metadata,
    manifest: &Path,
    out: &mut Vec<Rule>,
) -> Result<()> {
    let packages = meta.workspace_packages();
    let mut count = BTreeMap::new();
    for t in packages
        .iter()
        .flat_map(|p| &p.targets)
        .filter(|t| t.is_bin())
    {
        *count.entry(&t.name).or_insert(0) += 1;
    }
    for p in &packages {
        let mut base = selected(opts.clone(), p)?;
        base.non_default = if manifest == meta.workspace_root.join("Cargo.toml").as_std_path() {
            !meta.workspace_default_members.contains(&p.id)
        } else {
            manifest != p.manifest_path.as_std_path()
        };
        let enabled = enabled_features(opts, p);
        let mut add = |name: String, kind: Kind| {
            out.push(Rule {
                cross: None,
                native: None,
                unsafe_bash: None,
                after: vec![],
                visibility: None,
                name,
                kind,
                srcs: vec![],
                deps: vec![],
            });
        };
        for target in &p.targets {
            if target.is_bin() {
                let mut options = base.clone();
                options.bin = Some(target.name.clone());
                options.gated = !opts.all_features
                    && target
                        .required_features
                        .iter()
                        .any(|f| !enabled.contains(f.as_str()));
                options.skip_run = p.default_run.as_ref().is_some_and(|s| s != &target.name);
                let name = if count[&target.name] > 1 || target.name == "all" {
                    format!("{}.{}", p.name, target.name)
                } else {
                    target.name.clone()
                };
                add(name, Kind::CargoBinary(options));
            } else if library(target) {
                add(format!("{}.lib", p.name), Kind::CargoLibrary(base.clone()));
            }
        }
        add(format!("{}.test", p.name), Kind::CargoTest(base));
    }
    Ok(())
}

pub fn implicit(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file() && !files::has_graph(dir) && !dir.join("build.ts").exists()
}

pub fn discover() -> Rule {
    Rule {
        cross: None,
        native: None,
        unsafe_bash: None,
        after: vec![],
        visibility: None,
        name: String::new(),
        srcs: vec![],
        deps: vec![],
        kind: Kind::CargoWorkspace(Options::default()),
    }
}

pub fn expand(
    pkg: &Path,
    rules: Vec<Rule>,
    info: &mut BTreeMap<String, PackageInfo>,
    config: &workspace::Config,
) -> Result<Vec<Rule>> {
    let mut workspaces = BTreeMap::new();
    let mut out = vec![];
    for mut rule in rules {
        let Some(opts) = rule.kind.cargo() else {
            out.push(rule);
            continue;
        };
        let path = opts.manifest.as_deref().unwrap_or("Cargo.toml");
        safe(path)?;
        let manifest = platform::canonicalize(pkg.join(path))
            .with_context(|| format!("missing Cargo manifest {path}"))?;
        let meta = match workspaces.entry((manifest.clone(), opts.locked)) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let meta = metadata(&manifest, opts.locked, config)?;
                describe(&meta, info);
                e.insert(meta)
            }
        };
        let mut options = opts.clone();
        incremental::track(|state| {
            let paths = manifests(meta, state)?;
            // Custom scripts may read undeclared inputs. The rule author
            // must explicitly opt in to relying on their Cargo declarations.
            if meta.packages.iter().all(|p| {
                (opts.freshness == Some(Freshness::DepInfo)
                    || !p.targets.iter().any(|t| t.is_custom_build()))
                    && p.dependencies.iter().all(|dep| {
                        dep.path.as_ref().is_none_or(|path| {
                            meta.packages
                                .iter()
                                .any(|other| other.manifest_path.parent() == Some(path.as_path()))
                        })
                    })
            }) {
                options.manifests = paths;
            }
            Some(())
        });
        let opts = &options;
        if matches!(rule.kind, Kind::CargoWorkspace(_)) {
            let start = out.len();
            import_workspace(opts, meta, &manifest, &mut out)?;
            for target in &mut out[start..] {
                target.visibility.clone_from(&rule.visibility);
                target.native.clone_from(&rule.native);
            }
            continue;
        }
        let mut candidates = meta.workspace_packages();
        if let Some(package) = &opts.package {
            candidates.retain(|p| p.name.as_str() == package);
        } else if candidates
            .iter()
            .any(|p| p.manifest_path.as_std_path() == manifest)
        {
            candidates.retain(|p| p.manifest_path.as_std_path() == manifest);
        }
        if matches!(rule.kind, Kind::CargoBinary(_)) && candidates.len() > 1 {
            let bin = opts.bin.as_ref().unwrap_or(&rule.name);
            candidates.retain(|p| p.targets.iter().any(|t| t.is_bin() && &t.name == bin));
        }
        ensure!(
            candidates.len() == 1,
            "{}: select one workspace package with package (requested {:?})",
            rule.name,
            opts.package
        );
        let p = candidates[0];
        let mut opts = selected(opts.clone(), p)?;
        rule.kind = match rule.kind {
            Kind::CargoBinary(_) => {
                let bins = p.targets.iter().filter(|t| t.is_bin()).collect::<Vec<_>>();
                let bin = opts
                    .bin
                    .as_ref()
                    .or_else(|| bins.iter().find(|t| t.name == rule.name).map(|t| &t.name))
                    .or(p.default_run.as_ref())
                    .or({
                        if let [one] = bins.as_slice() {
                            Some(&one.name)
                        } else {
                            None
                        }
                    })
                    .with_context(|| format!("specify bin for {}", p.name))?;
                ensure!(
                    bins.iter().any(|t| &t.name == bin),
                    "unknown binary {bin} in {}",
                    p.name
                );
                opts.bin = Some(bin.clone());
                Kind::CargoBinary(opts)
            }
            Kind::CargoLibrary(_) => {
                ensure!(
                    p.targets.iter().any(library),
                    "package {} has no library",
                    p.name
                );
                Kind::CargoLibrary(opts)
            }
            Kind::CargoTest(_) => {
                if let Some(test) = &opts.test {
                    ensure!(
                        p.targets.iter().any(|t| t.is_test() && &t.name == test),
                        "unknown integration test {test} in {}",
                        p.name
                    );
                }
                Kind::CargoTest(opts)
            }
            _ => unreachable!(),
        };
        out.push(rule);
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Allocative)]
pub struct LinkDiagnostics {
    pub dir: PathBuf,
    pub why_live: Option<String>,
}

impl Options {
    pub fn args(&self, subcommand: &str, release: bool) -> Vec<String> {
        let mut args = vec![
            subcommand.to_owned(),
            "--package".into(),
            self.package.clone().unwrap(),
            "--profile".into(),
            self.profile
                .clone()
                .unwrap_or_else(|| if release { "release" } else { "dev" }.into()),
        ];
        for (flag, value) in [
            ("--manifest-path", &self.manifest),
            ("--bin", &self.bin),
            ("--test", &self.test),
            ("--target", &self.target),
        ] {
            if let Some(value) = value {
                args.extend([flag.into(), value.clone()]);
            }
        }
        if self.locked {
            args.push("--locked".into());
        }
        if self.no_default_features {
            args.push("--no-default-features".into());
        }
        if self.all_features {
            args.push("--all-features".into());
        }
        if !self.features.is_empty() {
            args.extend(["--features".into(), self.features.join(",")]);
        }
        args
    }
}

// Cargo releases its target-directory lock before we copy its artifact. Two
// members can export binaries with the same name, so serialize through snapshot.
static CARGO_OUTPUT: Mutex<()> = Mutex::new(());

pub fn build(
    name: &str,
    opts: &Options,
    release: bool,
    mut cmd: Command,
    links: native::Links<'_>,
    fingerprint: &str,
    zig: bool,
) -> Result<PathBuf> {
    let waiting = trace::span("cargo", "output lock");
    let _guard = CARGO_OUTPUT
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    drop(waiting);
    let native = opts.diagnostics.is_some()
        || !links.files.is_empty()
        || !links.flags.is_empty()
        || !links.trailing.is_empty();
    // Both cargo and cargo-zigbuild expose rustc for final-target link arguments.
    cmd.args(opts.args(
        if native {
            "rustc"
        } else if zig {
            "zigbuild"
        } else {
            "build"
        },
        release,
    ))
    .arg(
        if opts
            .diagnostics
            .as_ref()
            .is_some_and(|d| d.why_live.is_some())
        {
            "--message-format=json"
        } else {
            "--message-format=json-render-diagnostics"
        },
    );
    if opts.bin.is_none() {
        cmd.arg("--lib");
    }
    if native {
        cmd.arg("--");
        if let Some(diag) = &opts.diagnostics {
            // A unique map path forces Cargo to rerun the final link even on a warm build.
            let map = diag.dir.join("link.map");
            let path = map.to_str().context("non-UTF8 link map path")?;
            ensure!(!path.contains(','), "link map path cannot contain commas");
            cmd.arg("-C").arg(format!("link-arg=-Wl,-Map={path}"));
            if let Some(query) = &diag.why_live {
                cmd.arg("-C")
                    .arg(format!("link-arg=-Wl,--why-live=*{query}*"));
            }
        }
        for flag in links.flags {
            cmd.arg("-C").arg(format!("link-arg={flag}"));
        }
        for lib in links.files {
            cmd.arg("-C").arg(format!("link-arg={}", lib.display()));
        }
        for flag in links.trailing {
            cmd.arg("-C").arg(format!("link-arg={flag}"));
        }
        if links.legacy {
            cmd.args([
                "-C",
                if zig {
                    "link-arg=-lc++"
                } else {
                    "link-arg=-lstdc++"
                },
            ]);
        }
    }
    static ARTIFACTS: LazyLock<quick_cache::sync::Cache<String, Arc<Artifact>>> =
        LazyLock::new(|| quick_cache::sync::Cache::new(128));
    let explicit = opts.freshness == Some(Freshness::DepInfo);
    let eligible = opts.freshness != Some(Freshness::Cargo)
        && incremental::epoch().is_some()
        && opts.external_sources.is_empty()
        && !opts.manifests.is_empty()
        && !native
        && !links.has_sdk
        && !zig
        && opts.target.is_none()
        && (explicit
            || (opts.env.is_empty()
                && cmd
                    .get_envs()
                    .all(|(k, _)| k == "PATH" || k == "RUSTUP_TOOLCHAIN")))
        && ["RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"]
            .iter()
            .all(|k| env::var_os(k).is_none() && !opts.env.contains_key(*k))
        && [
            "CARGO_HOME",
            "RUSTUP_HOME",
            "HOME",
            "PATH",
            "RUSTUP_TOOLCHAIN",
        ]
        .iter()
        .all(|k| !opts.env.contains_key(*k));
    // Use expanded environment values, including ANVIX_DEP_n SDK paths.
    // Never persist the environment itself.
    let environment = cmd
        .get_envs()
        .map(|(k, v)| (k.as_encoded_bytes(), v.map(|v| v.as_encoded_bytes())))
        .collect::<Vec<_>>();
    let id = key(
        "cargo-artifact",
        (
            name,
            config_digest(opts)?,
            release,
            fingerprint,
            cmd.get_program().as_encoded_bytes(),
            environment,
        ),
    )?;
    let dir = cmd
        .get_current_dir()
        .and_then(|d| platform::canonicalize(d).ok());
    let memory = eligible.then(|| ARTIFACTS.get(&id)).flatten();
    let hit = memory
        .as_ref()
        .filter(|entry| Some(entry.epoch) == incremental::epoch() && entry.inputs.valid())
        .cloned();
    #[cfg(target_os = "linux")]
    let probe = if eligible && explicit && hit.is_none() {
        records::Probe::new(name, release, &id)
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let hit = hit.or_else(|| {
        // A failed live validation must go back to Cargo, even if a
        // previous process has left a record in the database.
        if memory.is_some() {
            return None;
        }
        let entry = Arc::new(probe.as_ref()?.restore(opts, dir.as_ref()?)?);
        ARTIFACTS.insert(id.clone(), entry.clone());
        Some(entry)
    });
    let binary = if let Some(hit) = hit {
        trace::span("cargo-target", name).record("outcome", "dep-info");
        trace::span("cargo", "dep-info").record("outcome", "hit");
        progress!("HIT", "{}", hit.path.display());
        hit.path.clone()
    } else {
        let binary = artifact_with_diagnostics(
            &mut cmd,
            name,
            Some(&opts.package_id),
            opts.bin.as_deref(),
            opts.diagnostics.as_ref().filter(|d| d.why_live.is_some()),
        )?;
        if eligible
            && let Some(dir) = dir
            && let Some(entry) = remember_artifact(opts, &dir, &binary)
        {
            #[cfg(target_os = "linux")]
            if let Some(probe) = probe {
                probe.store(&entry);
            }
            ARTIFACTS.insert(id, Arc::new(entry));
        }
        binary
    };
    if opts.direct {
        return Ok(binary);
    }
    let file = binary
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid Cargo output")?;
    cache::snapshot_file(name, &binary, file)
}

pub fn artifact(
    cmd: &mut Command,
    label: &str,
    package_id: Option<&str>,
    bin: Option<&str>,
) -> Result<PathBuf> {
    artifact_with_diagnostics(cmd, label, package_id, bin, None)
}

fn artifact_with_diagnostics(
    cmd: &mut Command,
    label: &str,
    package_id: Option<&str>,
    bin: Option<&str>,
    diagnostics: Option<&LinkDiagnostics>,
) -> Result<PathBuf> {
    let target = trace::span("cargo-target", label);
    target.record("outcome", "failed");
    let event = trace::span("cargo", "compile");
    event.record("outcome", "failed");
    let mode = progress::mode();
    if mode.verbose {
        progress!(
            "CARGO",
            "{:?} {:?}",
            cmd.get_program(),
            cmd.get_args().collect::<Vec<_>>()
        );
    } else {
        progress!("CARGO", "{}", bin.or(package_id).unwrap_or("build"));
    }
    if let Some(color) = mode.cargo_color {
        cmd.env("CARGO_TERM_COLOR", if color { "always" } else { "never" });
    }
    if mode.quiet || mode.json {
        cmd.env("CARGO_TERM_QUIET", "true");
    }
    let _slot = scheduler::command(cmd)?;
    let out = cmd.stderr(std::process::Stdio::inherit()).output()?;
    if let Some(diag) = diagnostics {
        let mut text = String::new();
        for msg in Message::parse_stream(out.stdout.as_slice()) {
            if let Message::CompilerMessage(m) = msg? {
                if m.message.message.starts_with("linker stdout: ")
                    && Some(m.package_id.repr.as_str()) == package_id
                {
                    text.push_str(&m.message.message);
                    text.push('\n');
                } else if !out.status.success()
                    && let Some(rendered) = m.message.rendered
                {
                    eprint!("{rendered}");
                }
            }
        }
        ensure!(
            out.status.success(),
            "Cargo build failed; --why-live requires an ELF linker supporting LLD --why-live"
        );
        fs::write(diag.dir.join("references"), text)?;
    }
    ensure!(out.status.success(), "Cargo build failed");
    for msg in Message::parse_stream(out.stdout.as_slice()) {
        let Message::CompilerArtifact(a) = msg? else {
            continue;
        };
        if package_id.is_some_and(|id| id != a.package_id.repr) {
            continue;
        }
        let path = match bin {
            Some(b) if a.target.is_bin() && a.target.name == b => a.executable,
            None if library(&a.target) => a.filenames.into_iter().find(|p| {
                matches!(
                    p.extension(),
                    Some("rlib" | "a" | "so" | "dylib" | "dll" | "lib")
                )
            }),
            _ => None,
        };
        if let Some(p) = path {
            target.record("outcome", if a.fresh { "fresh" } else { "built" });
            event.record("outcome", if a.fresh { "fresh" } else { "built" });
            if a.fresh {
                progress!("HIT", "{p}");
            } else {
                progress!("BUILT", "{p}");
            }
            return Ok(p.into_std_path_buf());
        }
    }
    bail!("Cargo did not report the requested artifact for {package_id:?} {bin:?}")
}
