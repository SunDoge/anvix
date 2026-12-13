//! Cargo owns dependency resolution and compilation. Anvix imports workspace
//! targets and declared path edges, without fetching the registry during plan.
use super::*;
use allocative::Allocative;
use cargo_metadata::{Message, Metadata, MetadataCommand, Package, Target};
use graph::{Kind, Rule};
use std::sync::Mutex;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub manifest: Option<String>,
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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInfo {
    name: String,
    manifest: PathBuf,
    targets: Vec<Target>,
    features: BTreeMap<String, Vec<String>>,
    local_dependencies: Vec<LocalDependency>,
}
#[derive(Serialize)]
struct LocalDependency {
    id: String,
    name: String,
    kind: String,
    optional: bool,
    platform: Option<String>,
}

pub fn metadata(manifest: &Path, locked: bool) -> Result<Metadata> {
    let _meta = trace::span("cargo", "metadata");
    let mut cmd = MetadataCommand::new();
    cmd.manifest_path(manifest).no_deps();
    if locked {
        cmd.other_options(vec!["--locked".into()]);
    }
    cmd.exec()
        .with_context(|| format!("cargo metadata for {}", manifest.display()))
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
// actual feature resolution, including dependency features, on every build.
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
    dir.join("Cargo.toml").is_file()
        && !dir.join("BUILD.ts").exists()
        && !dir.join("build.ts").exists()
}

pub fn discover() -> Rule {
    Rule {
        cross: None,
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
        let manifest = pkg
            .join(path)
            .canonicalize()
            .with_context(|| format!("missing Cargo manifest {path}"))?;
        let meta = match workspaces.entry((manifest.clone(), opts.locked)) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let meta = metadata(&manifest, opts.locked)?;
                describe(&meta, info);
                e.insert(meta)
            }
        };
        if matches!(rule.kind, Kind::CargoWorkspace(_)) {
            import_workspace(opts, meta, &manifest, &mut out)?;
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
    links: &[&PathBuf],
    zig: bool,
) -> Result<PathBuf> {
    let waiting = trace::span("cargo", "output lock");
    let _guard = CARGO_OUTPUT.lock().unwrap();
    drop(waiting);
    let native = !links.is_empty();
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
    .arg("--message-format=json-render-diagnostics");
    if opts.bin.is_none() {
        cmd.arg("--lib");
    }
    if native {
        cmd.arg("--");
        for lib in links {
            cmd.arg("-C").arg(format!("link-arg={}", lib.display()));
        }
        cmd.args(["-C", "link-arg=-lstdc++"]);
    }
    let binary = artifact(&mut cmd, Some(&opts.package_id), opts.bin.as_deref())?;
    if opts.direct {
        return Ok(binary);
    }
    let file = binary
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid Cargo output")?;
    cache::snapshot_file(name, &binary, file)
}

pub fn artifact(cmd: &mut Command, package_id: Option<&str>, bin: Option<&str>) -> Result<PathBuf> {
    let mut event = trace::span("cargo", "compile");
    event.outcome = "failed";
    eprintln!(" CARGO  {cmd:?}");
    let out = cmd.stderr(std::process::Stdio::inherit()).output()?;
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
            event.outcome = if a.fresh { "fresh" } else { "built" };
            eprintln!(" {}  {p}", if a.fresh { "HIT" } else { "BUILT" });
            return Ok(p.into_std_path_buf());
        }
    }
    bail!("Cargo did not report the requested artifact for {package_id:?} {bin:?}")
}
