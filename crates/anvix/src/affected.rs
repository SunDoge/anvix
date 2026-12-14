//! Select changed roots before execution, retaining their full dependency closure.
use super::*;
use graph::{Graph, Kind, Rule, package};
use std::collections::{BTreeSet, VecDeque};

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    pub filter: Option<String>,
    pub since: Option<String>,
}

fn changed(base: &str) -> Result<Vec<PathBuf>> {
    ensure!(
        !base.is_empty() && !base.starts_with('-'),
        "invalid Git base"
    );
    let mut files = vec![];
    for args in [
        vec![
            "diff",
            "--relative",
            "--no-renames",
            "--name-only",
            "-z",
            base,
            "--",
            ".",
        ],
        vec![
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
    ] {
        let out = Command::new("git").args(args).output()?;
        ensure!(
            out.status.success(),
            "git: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        files.extend(
            std::str::from_utf8(&out.stdout)?
                .split('\0')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .filter(|p| !files::ignored(p)),
        );
    }
    Ok(files)
}

impl Scope {
    pub fn active(&self) -> bool {
        self.filter.is_some() || self.since.is_some()
    }
    pub fn filter(&self, roots: &mut Vec<String>, rules: &BTreeMap<String, Rule>) -> Result<()> {
        if let Some(pattern) = &self.filter {
            let p = glob::Pattern::new(pattern)?;
            roots.retain(|n| match rules.get(n).map(|r| &r.kind) {
                Some(Kind::JsTask(s)) => p.matches(&s.package) || p.matches(&s.dir),
                _ => false,
            });
            ensure!(!roots.is_empty(), "no workspace tasks match {pattern}");
        }
        Ok(())
    }
}

fn closure<T: Ord + Clone>(
    mut selected: BTreeSet<T>,
    reverse: &BTreeMap<T, Vec<T>>,
) -> BTreeSet<T> {
    let mut queue: VecDeque<_> = selected.iter().cloned().collect();
    while let Some(node) = queue.pop_front() {
        for next in reverse.get(&node).into_iter().flatten() {
            if selected.insert(next.clone()) {
                queue.push_back(next.clone());
            }
        }
    }
    selected
}

pub fn select(base: &str, graph: &mut Graph, rules: &BTreeMap<String, Rule>) -> Result<()> {
    let changes = changed(base)?;
    let root = env::current_dir()?;
    let mut js = BTreeMap::new();
    let mut cargo = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    let mut global = BTreeSet::new();
    let mut reverse = BTreeMap::new();
    let mut owners: BTreeMap<PathBuf, Vec<&String>> = BTreeMap::new();
    for (id, info) in &graph.cargo_packages {
        manifests.insert(
            info.manifest
                .parent()
                .context("missing manifest directory")?,
            id,
        );
        cargo.entry(id).or_insert_with(Vec::new);
        for dep in &info.local_dependencies {
            cargo.entry(&dep.id).or_default().push(id);
        }
    }
    for (name, rule) in rules {
        if let Kind::JsTask(s) = &rule.kind {
            global.extend(s.global.iter().map(Path::new));
            js.entry(s.dir.as_str()).or_insert_with(Vec::new);
            for dep in &s.dependencies {
                js.entry(dep.as_str()).or_default().push(s.dir.as_str());
            }
        }
        for dep in &rule.deps {
            reverse.entry(dep).or_insert_with(Vec::new).push(name);
        }
        let pkg = Path::new(package(name));
        let headers = rule.kind.cc().into_iter().flat_map(|cc| &cc.hdrs);
        for file in rule.srcs.iter().chain(headers) {
            owners.entry(pkg.join(file)).or_default().push(name);
        }
        match &rule.kind {
            Kind::Genrule { tool, .. }
            | Kind::CommandTest { tool, .. }
            | Kind::CommandRun { tool, .. }
            | Kind::ToolBuild { tool, .. }
                if tool.contains('/') =>
            {
                owners.entry(pkg.join(tool)).or_default().push(name);
            }
            _ => {}
        }
    }
    let mut selected = BTreeSet::new();
    let mut packages = BTreeSet::new();
    let mut crates = BTreeSet::new();
    let mut python = false;
    for file in changes {
        let path = root.join(&file);
        let mut known = false;
        if let Some(names) = owners.get(&file) {
            selected.extend(names);
            known = true;
        }
        if let Some(dir) = file.ancestors().find_map(|p| {
            p.to_str()
                .and_then(|s| js.get_key_value(s).map(|(k, _)| *k))
        }) && !global.contains(file.as_path())
        {
            packages.insert(dir);
            known = true;
        } else {
            packages.extend(js.keys().copied());
        }
        if let Some(id) = path.ancestors().find_map(|p| manifests.get(p)) {
            crates.insert(*id);
            known = true;
        }
        if path
            .ancestors()
            .any(|dir| graph.uv_packages.contains_key(dir))
        {
            python = true;
            known = true;
        }
        // A removed glob match, shared rule or undeclared header may affect
        // more than its nearest package. Never guess that it is irrelevant.
        if !known
            || graph.workspace.is_patch(&file)
            || matches!(
                file.file_name().and_then(|s| s.to_str()),
                Some(
                    "BUILD.ts"
                        | "WORKSPACE.ts"
                        | "anvix.lock"
                        | "build.ts"
                        | "Cargo.lock"
                        | "Cargo.toml"
                        | "rust-toolchain.toml"
                        | "uv.lock"
                        | "pyproject.toml"
                )
            )
            || file.starts_with("rules")
            || file.starts_with(".cargo")
        {
            return Ok(());
        }
    }
    let packages = closure(packages, &js);
    let crates = closure(crates, &cargo);
    for (name, rule) in rules {
        if match &rule.kind {
            Kind::JsTask(s) => packages.contains(s.dir.as_str()),
            Kind::UvWheel(_) | Kind::UvSync(_) | Kind::UvTest(_) | Kind::UvRun(_) => python,
            kind => kind
                .cargo()
                .is_some_and(|opts| crates.contains(&opts.package_id)),
        } {
            selected.insert(name);
        }
    }
    let selected = closure(selected, &reverse);
    graph.roots.retain(|name| selected.contains(name));
    // Dependencies of selected roots still need to build, even if unchanged.
    let mut needed = BTreeSet::new();
    let mut pending = graph.roots.clone();
    while let Some(name) = pending.pop() {
        if needed.insert(name.clone()) {
            pending.extend(graph.nodes[&name].deps.iter().cloned());
        }
    }
    graph.nodes.retain(|name, _| needed.contains(name));
    Ok(())
}
