use super::*;
use allocative::Allocative;
mod rules;
mod topology;
use indexmap::IndexMap;
use petgraph::graph::{DiGraph, NodeIndex};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
pub struct Rule {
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
pub struct Cc {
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
        tool: String,
        args: Vec<String>,
        out: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        publish: Vec<String>,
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
        tool: String,
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    ToolBuild {
        tool: String,
        args: Vec<String>,
        out: Option<String>,
        #[serde(default)]
        executable: bool,
        #[serde(default)]
        launcher: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    CommandRun {
        tool: String,
        args: Vec<String>,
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
        matches!(self, Self::Genrule {tool, ..} if tool == runtime_libs::TOOL)
    }
    pub fn is_bundle(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if matches!(tool.as_str(), archive::BUNDLE | signing::BUNDLE))
    }
    pub fn is_signing(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if matches!(tool.as_str(), signing::FILE | signing::BUNDLE))
    }
    pub fn is_package(&self) -> bool {
        matches!(self, Self::Genrule {tool, ..} if matches!(tool.as_str(), archive::TOOL | signing::FILE))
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
    pub nodes: IndexMap<String, Rule>,
    #[serde(skip)]
    pub edges: DiGraph<(), ()>,
    #[serde(skip)]
    actuals: Vec<NodeIndex>,
}

struct Loader<'a> {
    scripts: std::rc::Rc<frontend::Scripts>,
    fetch_sources: bool,
    defer_cargo: bool,
    release: bool,
    cross: Option<&'a Cross>,
    packages: BTreeSet<String>,
    declarations: BTreeMap<String, Rule>,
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
            self.scripts
                .load(dir, &self.graph.workspace)
                .with_context(|| format!("loading //{pkg}:BUILD.ts"))?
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
        let mut expanded = vec![];
        for rule in rules {
            if let Kind::JsWorkspace(config) = rule.kind {
                if config.project {
                    ensure!(
                        self.graph.workspace.toolchains.contains_key("bun"),
                        "bun.project() requires a bun toolchain in WORKSPACE.ts"
                    );
                } else {
                    ensure!(pkg.is_empty(), "declare jsWorkspace in the root BUILD.ts");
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
                    "{name}: ruleTest needs TypeScript sources and no build dependencies"
                );
                let mut seen = BTreeSet::new();
                for file in &rule.srcs {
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
            rule.prepare_edges(&name)?;
            if let Kind::Genrule {
                tool, args, out, ..
            } = &rule.kind
                && tool == runtime_libs::TOOL
            {
                runtime_libs::validate(args, out, rule.deps.len())
                    .with_context(|| format!("app {name}"))?;
            }
            if let Kind::Genrule { tool, args, .. } = &rule.kind
                && matches!(tool.as_str(), archive::TOOL | archive::BUNDLE)
            {
                archive::validate(args, &rule.srcs).with_context(|| format!("package {name}"))?;
            }
            if let Kind::Genrule {
                tool, args, out, ..
            } = &rule.kind
                && rule.kind.is_signing()
            {
                signing::validate(tool, args, out, &rule.srcs)
                    .with_context(|| format!("signing {name}"))?;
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
                executable,
                launcher,
                ..
            } = &rule.kind
            {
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
                self.declarations.insert(name.clone(), rule).is_none(),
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
            for (name, mut rule) in host.nodes {
                for dep in &mut rule.deps {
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
                self.graph.nodes.insert(format!("{name}[host]"), rule);
            }
            self.graph.cargo_packages.extend(host.cargo_packages);
            self.graph.uv_packages.extend(host.uv_packages);
        }
        Ok(key)
    }

    // Resolve a package together so several binaries share one metadata call.
    fn resolve_cargo(&mut self, pkg: &str) -> Result<()> {
        let rules = self
            .declarations
            .iter()
            .filter(|(name, rule)| package(name) == pkg && rule.kind.cargo().is_some())
            .map(|(_, rule)| rule.clone())
            .collect();
        for rule in cargo::expand(
            Path::new(pkg),
            rules,
            &mut self.graph.cargo_packages,
            &self.graph.workspace,
        )? {
            self.declarations
                .insert(label(pkg, &format!(":{}", rule.name))?, rule);
        }
        Ok(())
    }

    fn load_reachable(&mut self) -> Result<()> {
        let mut pending: Vec<_> = self.graph.roots.iter().rev().cloned().collect();
        while let Some(label) = pending.pop() {
            let name = label.as_str();
            if self.graph.nodes.contains_key(name) {
                continue;
            }
            if !self.declarations.contains_key(name) {
                self.load(package(name))?;
            }
            if self.defer_cargo
                && self
                    .declarations
                    .get(name)
                    .and_then(|r| r.kind.cargo())
                    .is_some_and(|o| o.package_id.is_empty())
            {
                self.resolve_cargo(package(name))?;
            }
            let mut rule = self
                .declarations
                .get(name)
                .with_context(|| format!("unknown target {name}"))?
                .clone();
            if let Some(opts) = rule.kind.cargo()
                && let Some(cargo::Builder::Zigbuild { glibc }) = &opts.builder
            {
                let target = self
                    .cross
                    .map(|c| c.target.as_str())
                    .or(opts.target.as_deref())
                    .context("zigbuild requires a target in BUILD.ts or --target")?;
                let requested = self.cross.and_then(|c| c.glibc.as_ref());
                if let (Some(cli), Some(version)) = (requested, glibc) {
                    ensure!(
                        cli == version,
                        "{name}: glibc {version} conflicts with requested {cli}"
                    );
                }
                let cross = Cross::new(
                    target,
                    true,
                    glibc.as_ref().or(requested).map(String::as_str),
                )?;
                cross.validate("build")?;
                cross.configure(name, &mut rule)?;
            } else if let Some(cross) = self.cross {
                ensure!(
                    !matches!(rule.kind, Kind::JsTask(_)),
                    "{name}: JS tasks do not support --target"
                );
                cross.configure(name, &mut rule)?;
                if let Kind::Genrule { tool, .. }
                | Kind::ToolBuild { tool, .. }
                | Kind::CommandRun { tool, .. }
                | Kind::CommandTest { tool, .. } = &rule.kind
                    && let Some(i) = engine::tool_index(tool)
                {
                    let dep = rule.deps.get_mut(i).context("missing tool dependency")?;
                    *dep = self.host_tool(dep)?;
                }
            }
            pending.extend(rule.deps.iter().rev().cloned());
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
        let root = self.nodes.get_mut(&name).unwrap();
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
            scripts: frontend::Scripts::new(cross, release, &workspace, tests),
            release,
            defer_cargo: matches!(op, "build" | "run" | "package" | "inspect")
                && !scope.active()
                && !requests.is_empty()
                && requests
                    .iter()
                    .all(|name| !name.ends_with(":all") && !name.ends_with("...")),
            fetch_sources: !matches!(op, "check" | "plan" | "query" | "affected"),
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
                if !loader
                    .declarations
                    .iter()
                    .any(|(n, r)| package(n) == pkg && matches!(r.kind, Kind::JsTask(_)))
                {
                    loader.load(pkg)?;
                }
                for (name, rule) in &loader.declarations {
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
                            "compdb" | "package" => false,
                            _ => true,
                        };
                        if enabled && ((pkg.is_empty() && !s.project) || pkg == s.dir) {
                            loader.graph.roots.push(name.clone());
                        }
                        continue;
                    }
                    let selected = match op {
                        "package" => rule.kind.is_package(),
                        "build" | "watch"
                            if defaults
                                && (rule.kind.is_package()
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
                let group = loader
                    .declarations
                    .iter()
                    .filter(|(_, r)| {
                        matches!(r.kind, Kind::JsTask(_)) && target == format!("//:{}", r.name)
                    })
                    .map(|(n, _)| n.clone())
                    .collect::<Vec<_>>();
                if group.is_empty() || loader.declarations.contains_key(&target) {
                    loader.graph.roots.push(target);
                } else {
                    loader.graph.roots.extend(group);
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
        let mut seen = BTreeSet::new();
        loader.graph.roots.retain(|name| seen.insert(name.clone()));
        ensure!(!loader.graph.roots.is_empty(), "no matching targets");
        scope.filter(&mut loader.graph.roots, &loader.declarations)?;
        if op == "inspect" {
            ensure!(loader.graph.roots.len() == 1, "inspect expects one target");
            let root = loader.graph.roots[0].clone();
            if !loader.declarations.contains_key(&root) {
                loader.load(package(&root))?;
            }
            let apps: Vec<_> = loader
                .declarations
                .iter()
                .filter(|(label, r)| {
                    package(label) == package(&root)
                        && r.kind.is_app()
                        && r.deps.first() == Some(&root)
                })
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
        loader
            .graph
            .workspace
            .resolve_sources(&mut loader.graph.nodes, loader.fetch_sources)?;
        if matches!(op, "run" | "test") {
            let mut seen = BTreeSet::new();
            loader.graph.roots = loader
                .graph
                .roots
                .iter()
                .map(|name| loader.graph.actual(name).to_owned())
                .filter(|name| seen.insert(name.clone()))
                .collect();
        }
        if let Some(checked) = &loader.scripts.checked {
            loader.graph.checked = checked.take();
        }
        trace::roots(&loader.graph.roots);
        Ok(loader.graph)
    }
}
