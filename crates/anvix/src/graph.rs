use super::*;
use allocative::Allocative;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
pub struct Rule {
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub cross: Option<Cross>,
    pub name: String,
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
    Genrule {
        tool: String,
        args: Vec<String>,
        out: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        publish: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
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
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Genrule { .. } => "genrule",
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
            Self::CcTest(_) | Self::UvTest(_) | Self::CargoTest(_) | Self::CommandTest { .. }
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
    #[serde(skip_serializing_if = "workspace::Config::is_empty")]
    pub workspace: workspace::Config,
    #[serde(rename = "cargoPackages", skip_serializing_if = "BTreeMap::is_empty")]
    pub cargo_packages: BTreeMap<String, cargo::PackageInfo>,
    #[serde(rename = "uvPackages", skip_serializing_if = "BTreeMap::is_empty")]
    pub uv_packages: BTreeMap<PathBuf, uv::Member>,
    pub roots: Vec<String>,
    pub nodes: BTreeMap<String, Rule>,
}

struct Loader<'a> {
    fetch_sources: bool,
    cross: Option<&'a Cross>,
    packages: BTreeSet<String>,
    declarations: BTreeMap<String, Rule>,
    graph: Graph,
    stack: Vec<String>,
}

impl Loader<'_> {
    fn load(&mut self, pkg: &str) -> Result<()> {
        if !self.packages.insert(pkg.to_owned()) {
            return Ok(());
        }
        let dir = Path::new(pkg);
        let rules = if cargo::implicit(dir) {
            vec![cargo::discover()]
        } else if uv::implicit(dir) {
            vec![uv::discover()]
        } else {
            frontend::load(dir, self.cross, &self.graph.workspace)
                .with_context(|| format!("loading //{pkg}:BUILD.ts"))?
        };
        let rules = cargo::expand(
            dir,
            rules,
            &mut self.graph.cargo_packages,
            &self.graph.workspace,
        )?;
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
                    ensure!(pkg.is_empty(), "declare js_workspace in the root BUILD.ts");
                }
                expanded.extend(js::expand(config, pkg)?);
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
            for dep in &mut rule.deps {
                *dep = label(pkg, dep)?;
            }
            for file in &rule.srcs {
                safe(file)?;
            }
            if let Some(cc) = rule.kind.cc() {
                ensure!(
                    rule.srcs.iter().collect::<BTreeSet<_>>().len() == rule.srcs.len(),
                    "duplicate source in {name}"
                );
                for file in cc
                    .hdrs
                    .iter()
                    .chain(&cc.includes)
                    .chain(&cc.public_includes)
                {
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
            let host = Graph::load(&[label.to_owned()], op, None)?;
            for (name, mut rule) in host.nodes {
                for dep in &mut rule.deps {
                    dep.push_str("[host]");
                }
                self.graph.nodes.insert(format!("{name}[host]"), rule);
            }
            self.graph.cargo_packages.extend(host.cargo_packages);
            self.graph.uv_packages.extend(host.uv_packages);
        }
        Ok(key)
    }

    fn visit(&mut self, name: &str) -> Result<()> {
        if self.graph.nodes.contains_key(name) {
            return Ok(());
        }
        ensure!(
            !self.stack.iter().any(|n| n == name),
            "dependency cycle: {} -> {name}",
            self.stack.join(" -> ")
        );
        if !self.declarations.contains_key(name) {
            self.load(package(name))?;
        }
        let mut rule = self
            .declarations
            .get(name)
            .with_context(|| format!("unknown target {name}"))?
            .clone();
        if let Some(cross) = self.cross {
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
        self.stack.push(name.into());
        for dep in &rule.deps {
            self.visit(dep)?;
            ensure!(
                !self.graph.nodes[dep].kind.service(),
                "persistent task {dep} cannot be a dependency"
            );
            ensure!(
                !matches!(
                    self.graph.nodes[dep].kind,
                    Kind::CommandTest { .. }
                        | Kind::CargoTest(_)
                        | Kind::UvTest(_)
                        | Kind::UvRun(_)
                        | Kind::UvSync(_)
                        | Kind::CommandRun { .. }
                        | Kind::ToolBuild { out: None, .. }
                ),
                "command {dep} does not produce a dependency artifact"
            );
        }
        self.stack.pop();
        self.graph.nodes.insert(name.into(), rule);
        Ok(())
    }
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
            && !name.starts_with('.')
            && !matches!(name.as_ref(), "node_modules" | "target")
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
        let root = self.nodes.get_mut(&self.roots[0]).unwrap();
        match &mut root.kind {
            Kind::CargoBinary(opts) | Kind::CargoLibrary(opts) => opts.direct = true,
            _ => bail!("--cargo-native requires a Cargo binary or library"),
        }
        Ok(())
    }

    pub fn load(requests: &[String], op: &str, cross: Option<&Cross>) -> Result<Self> {
        Self::selected(requests, op, cross, &affected::Scope::default())
    }

    pub fn selected(
        requests: &[String],
        op: &str,
        cross: Option<&Cross>,
        scope: &affected::Scope,
    ) -> Result<Self> {
        if let Some(c) = cross {
            c.validate(op)?;
            trace::platform(c);
        }
        let _analysis = trace::span("phase", "graph analysis");
        let tests = op == "test";
        let mut loader = Loader {
            fetch_sources: !matches!(op, "check" | "plan" | "query" | "affected"),
            cross,
            packages: Default::default(),
            declarations: Default::default(),
            graph: Self {
                workspace: workspace::load()?,
                ..Self::default()
            },
            stack: vec![],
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
        for request in requests {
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
                    expanded.sort();
                }
            } else {
                expanded.push(request.clone());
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
        for request in &expanded {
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
                            "compdb" => false,
                            _ => true,
                        };
                        if enabled && ((pkg.is_empty() && !s.project) || pkg == s.dir) {
                            loader.graph.roots.push(name.clone());
                        }
                        continue;
                    }
                    let selected = match op {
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
                                && !matches!(rule.kind, Kind::CommandTest { manual: true, .. })
                        }
                        "build" | "watch" | "compdb" => !matches!(
                            rule.kind,
                            Kind::CommandTest { .. }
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
        }
        let mut seen = BTreeSet::new();
        loader.graph.roots.retain(|name| seen.insert(name.clone()));
        ensure!(!loader.graph.roots.is_empty(), "no matching targets");
        scope.filter(&mut loader.graph.roots, &loader.declarations)?;
        for name in loader.graph.roots.clone() {
            loader.visit(&name)?;
            if matches!(op, "build" | "watch") {
                ensure!(
                    !loader.graph.nodes[&name].kind.service(),
                    "use run for {name}"
                );
                ensure!(
                    !matches!(
                        loader.graph.nodes[&name].kind,
                        Kind::UvRun(_) | Kind::CommandRun { .. }
                    ),
                    "use run for {name}"
                );
                ensure!(
                    !matches!(
                        loader.graph.nodes[&name].kind,
                        Kind::CommandTest { .. } | Kind::CargoTest(_) | Kind::UvTest(_)
                    ),
                    "use test for {name}"
                );
            }
            ensure!(
                !tests
                    || loader.graph.nodes[&name].kind.is_test()
                    || matches!(&loader.graph.nodes[&name].kind,Kind::JsTask(s) if !s.task.persistent),
                "{name} is not a test"
            );
        }
        if let Some(base) = &scope.since {
            affected::select(base, &mut loader.graph, &loader.declarations)?;
        }
        let _ = cli::index(
            &loader.declarations,
            &loader.packages,
            requests.iter().any(|r| r == "//..."),
        );
        loader
            .graph
            .workspace
            .resolve_sources(&mut loader.graph.nodes, loader.fetch_sources)?;
        trace::roots(&loader.graph.roots);
        Ok(loader.graph)
    }
}
