use super::*;
use allocative::Allocative;
mod arguments;
pub use arguments::Arguments;
mod rules;
pub(crate) use rules::Setting;
mod topology;
use indexmap::IndexMap;
use lasso::{Key as _, Rodeo};
use petgraph::graph::{DiGraph, NodeIndex};
use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
pub struct BashSource {
    pub file: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
pub struct Rule {
    #[serde(
        rename = "unsafeBash",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub unsafe_bash: Option<Box<BashSource>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<Box<native::Spec>>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub cross: Option<Cross>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Vec<String>>,
    #[serde(default)]
    pub srcs: Vec<String>,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ZigCc {
    pub target: String,
    pub glibc: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zig: Option<ZigCc>,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub link_flags: Vec<String>,
    #[serde(default)]
    pub hdrs: Vec<String>,
    #[serde(default)]
    pub includes: Vec<String>,
    #[serde(default)]
    pub public_includes: Vec<String>,
    pub standard: Option<String>,
    #[serde(default)]
    pub clang: bool,
    #[serde(skip)]
    pub tools: BTreeMap<String, PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    Filegroup,
    Alias,
    ConfigSetting {
        values: BTreeMap<String, rules::Setting>,
        matches: bool,
    },
    Genrule {
        tool: Arc<str>,
        args: Arguments,
        out: Arc<str>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        publish: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        package: bool,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    RuleTest {
        #[serde(default)]
        manual: bool,
    },
    CommandTest {
        #[serde(default)]
        manual: bool,
        tool: Arc<str>,
        args: Arc<Vec<String>>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    ToolBuild {
        tool: Arc<str>,
        args: Arc<Vec<String>>,
        out: Option<Arc<str>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        package: bool,
        #[serde(default)]
        executable: bool,
        #[serde(default)]
        launcher: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    CommandRun {
        tool: Arc<str>,
        args: Arc<Vec<String>>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    JsWorkspace(js::Workspace),
    #[serde(skip_deserializing)]
    JsTask(js::Script),
    UvWorkspace(uv::Options),
    UvRun(uv::Options),
    UvTest(uv::Options),
    UvWheel(uv::Options),
    UvSync(uv::Options),
    CargoBinary(cargo::Options),
    CargoLibrary(cargo::Options),
    CargoTest(cargo::Options),
    CargoWorkspace(cargo::Options),
    CcBinary(Cc),
    CcTest(Cc),
    CcLibrary(Cc),
    CcShared(Cc),
}

impl Kind {
    pub fn is_app(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if tool.as_ref() == runtime_libs::TOOL)
    }
    pub fn is_bundle(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if matches!(tool.as_ref(), archive::BUNDLE | signing::BUNDLE))
    }
    pub fn is_signing(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if matches!(tool.as_ref(), signing::FILE | signing::BUNDLE))
    }
    pub fn is_deployment(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if tool.as_ref() == deploy::TOOL)
    }
    pub fn is_package(&self) -> bool {
        self.is_builtin_package()
            || matches!(
                self,
                Self::Genrule { package: true, .. }
                    | Self::ToolBuild {
                        package: true,
                        out: Some(_),
                        ..
                    }
            )
    }
    // Only built-in packagers have positional inputs and emit a checksum themselves.
    pub fn is_builtin_package(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if matches!(tool.as_ref(), archive::TOOL | signing::FILE))
    }

    pub fn tag(&self) -> &'static str {
        match self {
            Self::Filegroup => "filegroup",
            Self::Alias => "alias",
            Self::ConfigSetting { .. } => "config_setting",
            Self::Genrule { .. } => "genrule",
            Self::RuleTest { .. } => "rule_test",
            Self::CommandTest { .. } => "command_test",
            Self::ToolBuild { .. } => "tool_build",
            Self::CommandRun { .. } => "command_run",
            Self::JsWorkspace { .. } => "js_workspace",
            Self::JsTask { .. } => "js_task",
            Self::UvWorkspace { .. } => "uv_workspace",
            Self::UvRun { .. } => "uv_run",
            Self::UvTest { .. } => "uv_test",
            Self::UvWheel { .. } => "uv_wheel",
            Self::UvSync { .. } => "uv_sync",
            Self::CargoBinary { .. } => "cargo_binary",
            Self::CargoLibrary { .. } => "cargo_library",
            Self::CargoTest { .. } => "cargo_test",
            Self::CargoWorkspace { .. } => "cargo_workspace",
            Self::CcBinary { .. } => "cc_binary",
            Self::CcTest { .. } => "cc_test",
            Self::CcLibrary { .. } => "cc_library",
            Self::CcShared { .. } => "cc_shared",
        }
    }
    pub fn cargo(&self) -> Option<&cargo::Options> {
        match self {
            Self::CargoBinary(o)
            | Self::CargoLibrary(o)
            | Self::CargoTest(o)
            | Self::CargoWorkspace(o) => Some(o),
            _ => None,
        }
    }
    pub fn service(&self) -> bool {
        matches!(self,Self::JsTask(s) if s.task.persistent)
    }
    pub fn runnable(&self) -> bool {
        if self.service() {
            return true;
        }
        matches!(
            self,
            Self::CcBinary(_)
                | Self::CcTest(_)
                | Self::CargoBinary(_)
                | Self::CommandRun { .. }
                | Self::UvRun(_)
                | Self::Genrule { .. }
                | Self::ToolBuild {
                    executable: true,
                    ..
                }
        )
    }
    pub fn is_test(&self) -> bool {
        matches!(
            self,
            Self::CcTest(_)
                | Self::UvTest(_)
                | Self::CargoTest(_)
                | Self::CommandTest { .. }
                | Self::RuleTest { .. }
        )
    }
    pub fn cc(&self) -> Option<&Cc> {
        match self {
            Self::CcBinary(c) | Self::CcTest(c) | Self::CcLibrary(c) | Self::CcShared(c) => Some(c),
            _ => None,
        }
    }
}

pub fn valid(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
}
pub fn label(package: &str, target: &str) -> Result<String> {
    let (pkg, name) = if let Some(local) = target.strip_prefix(':') {
        (package, local)
    } else {
        target
            .strip_prefix("//")
            .and_then(|s| s.split_once(':'))
            .context("expected //package:name or :name")?
    };
    ensure!(
        (pkg.is_empty() || pkg.split('/').all(valid)) && valid(name),
        "invalid label {target}"
    );
    Ok(format!("//{pkg}:{name}"))
}

pub fn package(label: &str) -> &str {
    label[2..].split_once(':').unwrap().0
}

#[derive(Default, Serialize)]
pub struct Graph {
    #[serde(skip)]
    pub checked: BTreeMap<PathBuf, typescript::Modules>,
    #[serde(skip_serializing_if = "workspace::Config::is_empty")]
    pub workspace: workspace::Config,
    #[serde(rename = "cargoPackages", skip_serializing_if = "BTreeMap::is_empty")]
    pub cargo_packages: BTreeMap<String, cargo::PackageInfo>,
    #[serde(rename = "uvPackages", skip_serializing_if = "BTreeMap::is_empty")]
    pub uv_packages: BTreeMap<PathBuf, uv::Member>,
    pub roots: Vec<String>,
    // Capture each query operand before merging overlapping root selections.
    #[serde(skip)]
    pub query_roots: BTreeMap<String, Vec<String>>,
    pub nodes: IndexMap<String, Arc<Rule>>,
    #[serde(skip)]
    pub edges: DiGraph<(), ()>,
    #[serde(skip)]
    actuals: Vec<NodeIndex>,
}

// Many rules expand from one command template. Intern the complete argument
// list so an action clone needs only one reference count update for all args.
// The lookup tables die with the loader. Only reachable rules keep the data.
#[derive(Default)]
struct StringPool {
    ids: Rodeo,
    // Rules outlive the loader and must own the original text for hashing.
    strings: Vec<Arc<str>>,
    arguments: HashSet<Arc<Vec<String>>>,
}

impl StringPool {
    fn share(&mut self, kind: &mut Kind) {
        let (tool, args, out) = match kind {
            Kind::Genrule {
                tool,
                args: Arguments::Plain(args),
                out,
                ..
            } => (tool, args, Some(out)),
            Kind::ToolBuild {
                tool, args, out, ..
            } => (tool, args, out.as_mut()),
            Kind::CommandRun { tool, args, .. } | Kind::CommandTest { tool, args, .. } => {
                (tool, args, None)
            }
            _ => return,
        };
        for value in std::iter::once(tool).chain(out) {
            let index = self.ids.get_or_intern(value.as_ref()).into_usize();
            if let Some(text) = self.strings.get(index) {
                *value = text.clone();
            } else {
                debug_assert_eq!(index, self.strings.len());
                self.strings.push(value.clone());
            }
        }
        if let Some(existing) = self.arguments.get(args) {
            *args = existing.clone();
        } else {
            self.arguments.insert(args.clone());
        }
    }
}

// Sorted canonical labels allow package scans without visiting siblings.
pub(crate) type Declarations = BTreeMap<String, Arc<Rule>>;

fn package_rules<'a>(
    rules: &'a Declarations,
    pkg: &str,
) -> std::collections::btree_map::Range<'a, String, Arc<Rule>> {
    // ':' and ';' are consecutive bytes. Only //pkg:<name> falls in this range.
    rules.range(format!("//{pkg}:")..format!("//{pkg};"))
}

struct Loader<'a> {
    pool: StringPool,
    scripts: std::rc::Rc<frontend::Scripts>,
    fetch_sources: bool,
    defer_cargo: bool,
    release: bool,
    cross: Option<&'a Cross>,
    packages: BTreeSet<String>,
    declarations: Declarations,
    graph: Graph,
}

impl Loader<'_> {
    fn load(&mut self, pkg: &str) -> Result<()> {
        if !self.packages.insert(pkg.to_owned()) {
            return Ok(());
        }
        let dir = Path::new(pkg);
        self.graph.workspace.prepare_package(dir)?;
        let rules = if cargo::implicit(dir) {
            vec![cargo::discover()]
        } else if uv::implicit(dir) {
            vec![uv::discover()]
        } else {
            let file = frontend::build_file(dir)?;
            self.scripts
                .load(dir, &self.graph.workspace)
                .with_context(|| format!("loading //{pkg}:{file}"))?
        };
        // Explicit Cargo rules already declare their labels and edges. Only
        // workspace imports need metadata to discover targets up front.
        let rules = if self.defer_cargo
            && !rules
                .iter()
                .any(|r| matches!(r.kind, Kind::CargoWorkspace(_)))
        {
            rules
        } else {
            cargo::expand(
                dir,
                rules,
                &mut self.graph.cargo_packages,
                &self.graph.workspace,
            )?
        };
        let rules = uv::expand(
            dir,
            rules,
            &mut self.graph.uv_packages,
            &self.graph.workspace,
        )?;
        let expanded = if rules.iter().any(|r| matches!(r.kind, Kind::JsWorkspace(_))) {
            let mut expanded = vec![];
            for rule in rules {
                if let Kind::JsWorkspace(config) = rule.kind {
                    if config.project {
                        ensure!(
                            self.graph.workspace.toolchains.contains_key("bun"),
                            "bun.project() requires a bun toolchain in WORKSPACE.ts or WORKSPACE.tyl"
                        );
                    } else {
                        ensure!(
                            pkg.is_empty(),
                            "declare jsWorkspace in the root BUILD.ts or BUILD.tyl"
                        );
                    }
                    for mut task in js::expand(config, pkg)? {
                        if task.visibility.is_none() {
                            task.visibility.clone_from(&rule.visibility);
                        }
                        expanded.push(task);
                    }
                } else {
                    expanded.push(rule);
                }
            }
            expanded
        } else {
            rules
        };
        for mut rule in expanded {
            let pkg = match &rule.kind {
                Kind::JsTask(s) => s.dir.as_str(),
                _ => pkg,
            };
            ensure!(rule.name != "all", "target name 'all' is reserved");
            let name = label(pkg, &format!(":{}", rule.name))?;
            if matches!(rule.kind, Kind::RuleTest { .. }) {
                ensure!(
                    !rule.srcs.is_empty() && rule.deps.is_empty(),
                    "{name}: ruleTest needs test sources and no build dependencies"
                );
                let mut seen = BTreeSet::new();
                for file in &rule.srcs {
                    if file == "BUILD.tyl" && frontend::build_file(dir)? == "BUILD.tyl" {
                        ensure!(rule.srcs.len() == 1, "expected a single Tyle test module");
                        continue;
                    }
                    ensure!(
                        file.starts_with("rules/")
                            && file.ends_with(".ts")
                            && !file.ends_with(".d.ts")
                            && !file.contains('\\')
                            && file.split('/').all(|p| !matches!(p, "" | "." | ".."))
                            && seen.insert(file)
                            && Path::new(pkg).join(file).is_file(),
                        "{name}: expected a unique test file under rules/, got {file}"
                    );
                }
            }
            self.pool.share(&mut rule.kind);
            rule.prepare_edges(&name)?;
            if let Kind::Genrule {
                tool, args, out, ..
            } = &rule.kind
            {
                match tool.as_ref() {
                    tool if workspace::prebuilt::handles(tool) => {
                        workspace::prebuilt::validate(tool, &args.strings(), out, rule.deps.len())
                            .with_context(|| format!("prebuilt {name}"))?
                    }
                    runtime_libs::TOOL => {
                        runtime_libs::validate(&args.strings(), out, rule.deps.len())
                            .with_context(|| format!("app {name}"))?
                    }
                    archive::TOOL | archive::BUNDLE => {
                        archive::validate(&args.strings(), &rule.srcs)
                            .with_context(|| format!("package {name}"))?
                    }
                    _ if rule.kind.is_signing() => {
                        signing::validate(tool, &args.strings(), out, &rule.srcs)
                            .with_context(|| format!("signing {name}"))?
                    }
                    deploy::TOOL => {
                        deploy::spec(&rule).with_context(|| format!("deployment {name}"))?;
                    }
                    _ => {}
                }
            }
            if let Some(cc) = rule.kind.cc() {
                ensure!(
                    rule.srcs.iter().collect::<BTreeSet<_>>().len() == rule.srcs.len(),
                    "duplicate source in {name}"
                );
                for file in cc.includes.iter().chain(&cc.public_includes) {
                    if file != "." {
                        safe(file)?;
                    }
                }
                ensure!(
                    !rule.srcs.is_empty() || !rule.deps.is_empty(),
                    "{name} needs sources"
                );
            }
            if let Kind::Genrule { out, .. } | Kind::ToolBuild { out: Some(out), .. } = &rule.kind {
                safe(out)?;
            }
            if let Kind::Genrule { publish, .. } = &rule.kind {
                for path in publish {
                    safe(path)?;
                }
            }
            if let Kind::ToolBuild {
                out,
                package,
                executable,
                launcher,
                ..
            } = &rule.kind
            {
                ensure!(!package || out.is_some(), "{name} needs a package output");
                ensure!(
                    !executable || out.is_some(),
                    "{name} needs an executable output"
                );
                ensure!(
                    launcher.is_empty() || *executable,
                    "{name} requires executable: true with launcher"
                );
            }
            ensure!(
                self.declarations
                    .insert(name.clone(), Arc::new(rule))
                    .is_none(),
                "duplicate target {name}"
            );
        }
        Ok(())
    }

    // Evaluate tool dependencies in a separate host configuration. The same
    // label may also be requested as a target artifact in this graph.
    fn host_tool(&mut self, label: &str) -> Result<String> {
        let key = format!("{label}[host]");
        if !self.graph.nodes.contains_key(&key) {
            let op = if self.fetch_sources { "build" } else { "plan" };
            let host = Graph::selected(
                &[label.to_owned()],
                op,
                None,
                &affected::Scope::default(),
                self.release,
            )?;
            for (name, mut shared) in host.nodes {
                let rule = Arc::make_mut(&mut shared);
                if let Some(inputs) = &mut rule.native {
                    for sdk in inputs.labels() {
                        sdk.push_str("[host]");
                    }
                }
                for dep in rule.deps.iter_mut().chain(&mut rule.after) {
                    dep.push_str("[host]");
                }
                let headers = rule.kind.cc_mut().into_iter().flat_map(|cc| &mut cc.hdrs);
                for file in rule
                    .srcs
                    .iter_mut()
                    .chain(headers)
                    .filter(|p| p.starts_with("//"))
                {
                    file.push_str("[host]");
                }
                self.graph.nodes.insert(format!("{name}[host]"), shared);
            }
            self.graph.cargo_packages.extend(host.cargo_packages);
            self.graph.uv_packages.extend(host.uv_packages);
        }
        Ok(key)
    }

    // Resolve a package together so several binaries share one metadata call.
    fn resolve_cargo(&mut self, pkg: &str) -> Result<()> {
        let rules = package_rules(&self.declarations, pkg)
            .filter(|(_, rule)| rule.kind.cargo().is_some())
            .map(|(_, rule)| Rule::clone(rule))
            .collect();
        for rule in cargo::expand(
            Path::new(pkg),
            rules,
            &mut self.graph.cargo_packages,
            &self.graph.workspace,
        )? {
            self.declarations
                .insert(label(pkg, &format!(":{}", rule.name))?, Arc::new(rule));
        }
        Ok(())
    }

    fn load_reachable(&mut self) -> Result<()> {
        self.graph.nodes.reserve(self.graph.roots.len());
        let mut pending: Vec<_> = self.graph.roots.iter().rev().cloned().collect();
        while let Some(label) = pending.pop() {
            let name = label.as_str();
            if self.graph.nodes.contains_key(name) {
                continue;
            }
            let mut declaration = self.declarations.get(name);
            if declaration.is_none() {
                self.load(package(name))?;
                declaration = self.declarations.get(name);
            }
            if self.defer_cargo
                && declaration
                    .and_then(|r| r.kind.cargo())
                    .is_some_and(|o| o.package_id.is_empty())
            {
                self.resolve_cargo(package(name))?;
                declaration = self.declarations.get(name);
            }
            let mut rule = declaration
                .with_context(|| format!("unknown target {name}"))?
                .clone();
            let zig = if let Some(cc) = rule.kind.cc() {
                cc.zig
                    .as_ref()
                    .map(|z| (Some(z.target.as_str()), Some(z.glibc.as_str())))
            } else {
                rule.kind
                    .cargo()
                    .and_then(|opts| match opts.builder.as_ref()? {
                        cargo::Builder::Zigbuild { glibc } => {
                            Some((opts.target.as_deref(), glibc.as_deref()))
                        }
                    })
            };
            if let Some((declared, glibc)) = zig {
                let target = self
                    .cross
                    .map(|c| c.target.as_str())
                    .or(declared)
                    .context("zigbuild requires a target in BUILD.ts, BUILD.tyl or --target")?;
                ensure!(
                    declared.is_none_or(|t| t == target),
                    "{name}: declared target conflicts with --target {target}"
                );
                let requested = self.cross.and_then(|c| c.glibc.as_deref());
                if let (Some(cli), Some(version)) = (requested, glibc) {
                    ensure!(
                        cli == version,
                        "{name}: glibc {version} conflicts with requested {cli}"
                    );
                }
                let cross = Cross::new(target, true, glibc.or(requested))?;
                cross.validate("build")?;
                cross.configure(name, Arc::make_mut(&mut rule))?;
            } else if let Some(cross) = self.cross {
                ensure!(
                    !matches!(rule.kind, Kind::JsTask(_)),
                    "{name}: JS tasks do not support --target"
                );
                cross.configure(name, Arc::make_mut(&mut rule))?;
                if let Kind::Genrule { tool, .. }
                | Kind::ToolBuild { tool, .. }
                | Kind::CommandRun { tool, .. }
                | Kind::CommandTest { tool, .. } = &rule.kind
                    && let Some(i) = engine::tool_index(tool)
                {
                    let dep = Arc::make_mut(&mut rule)
                        .deps
                        .get_mut(i)
                        .context("missing tool dependency")?;
                    *dep = self.host_tool(dep)?;
                }
            }
            pending.extend(rule.deps.iter().chain(&rule.after).rev().cloned());
            self.graph.nodes.insert(label, rule);
        }
        self.graph.nodes.sort_keys();
        self.graph.index_dependencies()
    }
}

fn traversable(name: &str) -> bool {
    !name.starts_with('.') && !matches!(name, "node_modules" | "target")
}

fn subtree(pkg: &str, expanded: &mut Vec<String>) -> Result<()> {
    label(pkg, ":all")?;
    let mut dir = PathBuf::from(".");
    for part in pkg.split('/') {
        dir.push(part);
        ensure!(
            traversable(part)
                && dir.symlink_metadata().is_ok_and(|m| m.is_dir())
                && !dir.join(".anvixroot").exists(),
            "not a workspace directory: {}",
            dir.display()
        );
    }
    collect_packages(&dir, expanded)
}

fn collect_packages(dir: &Path, requests: &mut Vec<String>) -> Result<()> {
    if files::has_graph(dir) {
        let path = dir
            .strip_prefix(".")?
            .to_str()
            .context("non-UTF8 package")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        requests.push(format!("//{path}:all"));
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type()?.is_dir()
            && !entry.path().join(".anvixroot").exists()
            && traversable(&name)
        {
            collect_packages(&entry.path(), requests)?;
        }
    }
    Ok(())
}

impl Graph {
    pub fn direct_output(&mut self) -> Result<()> {
        ensure!(
            self.roots.len() == 1,
            "--cargo-native requires one Cargo target"
        );
        let name = self.actual(&self.roots[0]).to_owned();
        let root = Arc::make_mut(self.nodes.get_mut(&name).unwrap());
        match &mut root.kind {
            Kind::CargoBinary(opts) | Kind::CargoLibrary(opts) => opts.direct = true,
            _ => bail!("--cargo-native requires a Cargo binary or library"),
        }
        Ok(())
    }

    pub fn selected(
        requests: &[String],
        op: &str,
        cross: Option<&Cross>,
        scope: &affected::Scope,
        release: bool,
    ) -> Result<Self> {
        if let Some(c) = cross {
            c.validate(op)?;
            trace::platform(&c.backend_target(), c.zig);
        }
        let _analysis = trace::span("phase", "graph analysis");
        let tests = op == "test";
        let workspace = workspace::load()?;
        let mut loader = Loader {
            pool: StringPool::default(),
            scripts: frontend::Scripts::new(cross, release, &workspace, tests),
            release,
            defer_cargo: matches!(op, "build" | "run" | "package" | "inspect")
                && !scope.active()
                && !requests.is_empty()
                && requests
                    .iter()
                    .all(|name| !name.ends_with(":all") && !name.ends_with("...")),
            fetch_sources: !matches!(
                op,
                "audit" | "check" | "plan" | "query" | "affected" | "rollback"
            ),
            cross,
            packages: Default::default(),
            declarations: Default::default(),
            graph: Self {
                workspace,
                ..Self::default()
            },
        };
        let defaults = requests.is_empty() && matches!(op, "run" | "build" | "watch" | "test");
        let mut expanded = vec![];
        let implicit = || {
            cargo::implicit(Path::new("."))
                || uv::implicit(Path::new("."))
                || projects::implicit(Path::new("."))
        };
        if requests.is_empty() {
            if files::has_graph(Path::new(".")) || implicit() {
                expanded.push("//:all".into());
            }
            if cross.is_none() && op != "run" {
                expanded.extend(
                    loader
                        .graph
                        .workspace
                        .members
                        .iter()
                        .map(|m| format!("//{m}:all")),
                );
            }
        }
        let mut operands = vec![];
        for request in requests {
            let start = expanded.len();
            if request == "//..." {
                if implicit() {
                    expanded.push("//:all".into());
                    expanded.extend(
                        loader
                            .graph
                            .workspace
                            .members
                            .iter()
                            .map(|m| format!("//{m}:all")),
                    );
                } else {
                    collect_packages(Path::new("."), &mut expanded)?;
                }
            } else if let Some(pkg) = request
                .strip_prefix("//")
                .and_then(|s| s.strip_suffix("/..."))
            {
                ensure!(!pkg.is_empty(), "invalid recursive pattern {request}");
                subtree(pkg, &mut expanded)?;
            } else {
                expanded.push(request.clone());
            }
            expanded[start..].sort();
            if op == "query" {
                operands.resize(expanded.len(), request.as_str());
            }
        }
        if files::has_graph(Path::new("."))
            && (scope.active()
                || requests
                    .iter()
                    .any(|t| t.starts_with(':') || t.starts_with("//:"))
                || Path::new("package.json").is_file()
                || Path::new("pnpm-workspace.yaml").is_file())
        {
            loader.load("")?;
        }
        for (i, request) in expanded.iter().enumerate() {
            let start = loader.graph.roots.len();
            if let Some(pkg) = request.strip_suffix(":all") {
                let pkg = pkg
                    .strip_prefix("//")
                    .or_else(|| pkg.is_empty().then_some(""))
                    .context("expected //package:all")?;
                label(pkg, ":all")?;
                if !package_rules(&loader.declarations, pkg)
                    .any(|(_, r)| matches!(r.kind, Kind::JsTask(_)))
                {
                    loader.load(pkg)?;
                }
                // Root :all also selects tasks from a JS workspace's member packages.
                let candidates = if pkg.is_empty() {
                    loader.declarations.range::<String, _>(..)
                } else {
                    package_rules(&loader.declarations, pkg)
                };
                for (name, rule) in candidates {
                    if defaults && rule.kind.cargo().is_some_and(|o| o.non_default) {
                        continue;
                    }
                    if matches!(op, "run" | "build" | "watch")
                        && rule.kind.cargo().is_some_and(|o| o.gated)
                    {
                        continue;
                    }
                    if let Kind::JsTask(s) = &rule.kind {
                        let enabled = match op {
                            "test" => rule.name == "test",
                            "run" => s.task.persistent,
                            "build" | "watch" => {
                                !s.task.persistent
                                    && (!defaults
                                        || rule.name == "build"
                                        || (s.project
                                            && rule.name == "check"
                                            && !loader
                                                .declarations
                                                .contains_key(&format!("//{}:build", s.dir))))
                            }
                            "compdb" | "package" | "deploy" | "rollback" => false,
                            _ => true,
                        };
                        if enabled && ((pkg.is_empty() && !s.project) || pkg == s.dir) {
                            loader.graph.roots.push(name.clone());
                        }
                        continue;
                    }
                    let selected = match op {
                        "package" => rule.kind.is_package(),
                        "deploy" | "rollback" => rule.kind.is_deployment(),
                        "build" | "watch"
                            if defaults
                                && (rule.kind.is_deployment()
                                    || rule.kind.is_package()
                                    || rule.kind.is_bundle()
                                    || rule.kind.is_app()) =>
                        {
                            false
                        }
                        "run" if defaults => {
                            matches!(&rule.kind,Kind::CargoBinary(o) if !o.skip_run)
                                || matches!(
                                    rule.kind,
                                    Kind::CcBinary(_)
                                        | Kind::UvRun(_)
                                        | Kind::CommandRun { .. }
                                        | Kind::ToolBuild {
                                            executable: true,
                                            ..
                                        }
                                )
                        }
                        "test" => {
                            rule.kind.is_test()
                                && !matches!(
                                    rule.kind,
                                    Kind::CommandTest { manual: true, .. }
                                        | Kind::RuleTest { manual: true }
                                )
                        }
                        "build" | "watch" | "compdb" => !matches!(
                            rule.kind,
                            Kind::Alias
                                | Kind::ConfigSetting { .. }
                                | Kind::CommandTest { .. }
                                | Kind::RuleTest { .. }
                                | Kind::CargoTest(_)
                                | Kind::UvTest(_)
                                | Kind::UvRun(_)
                                | Kind::CommandRun { .. }
                        ),
                        _ => true,
                    };
                    if package(name) == pkg && selected {
                        loader.graph.roots.push(name.clone());
                    }
                }
            } else {
                let target = label("", request)?;
                if let Some(task) = target.strip_prefix("//:")
                    && !loader.declarations.contains_key(&target)
                {
                    loader.graph.roots.extend(
                        loader
                            .declarations
                            .iter()
                            .filter(|(_, r)| matches!(r.kind, Kind::JsTask(_)) && r.name == task)
                            .map(|(name, _)| name.clone()),
                    );
                }
                if start == loader.graph.roots.len() {
                    loader.graph.roots.push(target);
                }
            }
            if let Some(operand) = operands.get(i) {
                loader
                    .graph
                    .query_roots
                    .entry((*operand).to_owned())
                    .or_default()
                    .extend_from_slice(&loader.graph.roots[start..]);
            }
        }
        // Recursive requests normally produce sorted labels already. Preserve
        // user order for overlapping explicit requests and JS task groups.
        let roots = &mut loader.graph.roots;
        if roots.is_sorted() {
            roots.dedup();
        } else {
            let mut seen = HashSet::with_capacity(roots.len());
            roots.retain(|name| seen.insert(name.clone()));
        }
        ensure!(!loader.graph.roots.is_empty(), "no matching targets");
        scope.filter(&mut loader.graph.roots, &loader.declarations)?;
        if op == "inspect" {
            ensure!(loader.graph.roots.len() == 1, "inspect expects one target");
            let root = loader.graph.roots[0].clone();
            if !loader.declarations.contains_key(&root) {
                loader.load(package(&root))?;
            }
            let apps: Vec<_> = package_rules(&loader.declarations, package(&root))
                .filter(|(_, r)| r.kind.is_app() && r.deps.first() == Some(&root))
                .map(|(label, _)| label.clone())
                .collect();
            ensure!(
                apps.len() <= 1,
                "multiple app policies, inspect one explicitly: {}",
                apps.join(", ")
            );
            if !apps.is_empty() {
                loader.graph.roots = apps;
            }
        }
        loader.load_reachable()?;
        for name in &loader.graph.roots {
            let target = &loader.graph.nodes[loader.graph.actual(name)];
            if loader.fetch_sources {
                ensure!(
                    !matches!(target.kind, Kind::ConfigSetting { .. }),
                    "{name} is a configuration condition, not a build target"
                );
            }
            if matches!(op, "deploy" | "rollback") {
                ensure!(
                    target.kind.is_deployment(),
                    "{name} is not a systemd deployment"
                );
            }
            if op == "package" {
                ensure!(target.kind.is_package(), "{name} is not a package target");
            }
            if matches!(op, "build" | "watch") {
                ensure!(!target.kind.service(), "use run for {name}");
                ensure!(
                    !matches!(target.kind, Kind::UvRun(_) | Kind::CommandRun { .. }),
                    "use run for {name}"
                );
                ensure!(
                    !matches!(
                        target.kind,
                        Kind::CommandTest { .. }
                            | Kind::RuleTest { .. }
                            | Kind::CargoTest(_)
                            | Kind::UvTest(_)
                    ),
                    "use test for {name}"
                );
            }
            ensure!(
                !tests
                    || target.kind.is_test()
                    || matches!(&target.kind,Kind::JsTask(s) if !s.task.persistent),
                "{name} is not a test"
            );
        }
        if let Some(base) = &scope.since {
            affected::select(base, &mut loader.graph, &loader.declarations)?;
        }
        let _ = cli::index(
            &loader.graph,
            &loader.declarations,
            &loader.packages,
            requests.iter().any(|r| r == "//..."),
        );
        // Release unselected rules and restore unique ownership before source resolution.
        drop(loader.declarations);
        drop(loader.pool);
        loader
            .graph
            .workspace
            .resolve_sources(&mut loader.graph.nodes, loader.fetch_sources)?;
        if matches!(op, "run" | "test") {
            let mut seen = HashSet::new();
            loader.graph.roots = loader
                .graph
                .roots
                .iter()
                .map(|name| loader.graph.actual(name))
                .filter(|name| seen.insert(*name))
                .map(str::to_owned)
                .collect();
        }
        if let Some(checked) = &loader.scripts.checked {
            loader.graph.checked = checked.take();
        }
        trace::roots(&loader.graph.roots);
        Ok(loader.graph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pooled_commands_are_isolated_when_cross_compiling() {
        let command = || -> Rule {
            serde_json::from_str(r#"{"name":"demo","kind":"tool_build","tool":"lis","args":["build"],"out":"demo","executable":true}"#).unwrap()
        };
        let mut host = command();
        let mut target = command();
        let mut pool = StringPool::default();
        pool.share(&mut host.kind);
        pool.share(&mut target.kind);
        drop(pool);
        let Kind::ToolBuild {
            tool, args, out, ..
        } = &host.kind
        else {
            unreachable!()
        };
        let Kind::ToolBuild {
            tool: t,
            args: a,
            out: o,
            ..
        } = &target.kind
        else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(tool, t) && Arc::ptr_eq(args, a));
        assert!(Arc::ptr_eq(out.as_ref().unwrap(), o.as_ref().unwrap()));
        assert_eq!(Arc::strong_count(args), 2);
        Cross::new("x86_64-pc-windows-msvc", false, None)
            .unwrap()
            .configure("//:demo", &mut target)
            .unwrap();
        assert_eq!(host, command());
        let Kind::ToolBuild { args, out, .. } = &target.kind else {
            unreachable!()
        };
        assert_eq!(args.as_slice(), ["build", "--target", "windows/amd64"]);
        assert_eq!(out.as_deref(), Some("demo.exe"));
    }
}
