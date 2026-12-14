//! Expand package scripts into ordinary DICE targets. Package names belong
//! to the package manager; Anvix labels always use workspace-relative paths.
use super::*;
use allocative::Allocative;
use graph::{Kind, Rule};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Workspace {
    manager: Option<String>,
    packages: Option<Vec<String>>,
    #[serde(default)]
    global_inputs: Vec<String>,
    tasks: BTreeMap<String, Task>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    depends_on: Vec<String>,
    inputs: Vec<String>,
    outputs: Vec<String>,
    env: Vec<String>,
    cache: Option<bool>,
    pub persistent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Allocative)]
pub struct Script {
    pub manager: String,
    pub package: String,
    pub dir: String,
    pub task: Task,
    pub global: Vec<String>,
    pub dependencies: Vec<String>,
}

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    pub filter: Option<String>,
    pub since: Option<String>,
}

struct Member {
    name: String,
    dir: String,
    scripts: BTreeSet<String>,
    deps: BTreeSet<String>,
}

fn read(file: &Path) -> Result<Value> {
    incremental::track(|state| state.file(file));
    serde_json::from_slice(&fs::read(file)?).with_context(|| file.display().to_string())
}

fn strings(v: &Value) -> Result<Vec<String>> {
    serde_json::from_value(v.clone()).context("expected workspace directory patterns")
}

fn pnpm() -> Result<Vec<String>> {
    let file = Path::new("pnpm-workspace.yaml");
    incremental::track(|state| state.file(file));
    let docs = yaml_rust2::YamlLoader::load_from_str(&fs::read_to_string(file)?)?;
    docs.first()
        .and_then(|doc| doc["packages"].as_vec())
        .context("missing pnpm workspace packages")?
        .iter()
        .map(|v| {
            Ok(v.as_str()
                .context("invalid pnpm package pattern")?
                .to_owned())
        })
        .collect()
}

fn patterns(raw: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    let (mut inc, mut exc) = (vec![], vec![]);
    for item in raw {
        let path = item
            .strip_prefix('!')
            .unwrap_or(item)
            .trim_start_matches("./")
            .trim_end_matches('/');
        safe(path)?;
        glob::Pattern::new(path)?;
        if item.starts_with('!') {
            exc.push(path.to_owned())
        } else {
            inc.push(path.to_owned())
        }
    }
    Ok((inc, exc))
}

fn members(config: &Workspace, root: &Value) -> Result<BTreeMap<String, Member>> {
    let workspaces = &root["workspaces"];
    let raw = if let Some(p) = &config.packages {
        p.clone()
    } else if Path::new("pnpm-workspace.yaml").is_file() {
        pnpm()?
    } else if workspaces.is_object() {
        strings(&workspaces["packages"])?
    } else if workspaces.is_array() {
        strings(workspaces)?
    } else {
        vec![]
    };
    let dirs = if raw.is_empty() {
        vec![String::new()]
    } else {
        let (inc, exc) = patterns(&raw)?;
        ensure!(
            !inc.is_empty(),
            "workspace needs a positive package pattern"
        );
        let manifests = |patterns: Vec<String>| {
            patterns
                .into_iter()
                .map(|p| format!("{p}/package.json"))
                .collect()
        };
        files::glob(Path::new(""), manifests(inc), manifests(exc))?
            .into_iter()
            .map(|s| {
                Path::new(&s)
                    .parent()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    };
    let mut packages = BTreeMap::new();
    for dir in dirs {
        graph::label(&dir, ":build")?;
        let data = read(&Path::new(&dir).join("package.json"))?;
        let name = data["name"]
            .as_str()
            .unwrap_or(if dir.is_empty() { "root" } else { &dir })
            .to_owned();
        let scripts = data["scripts"]
            .as_object()
            .into_iter()
            .flat_map(|s| s.keys().cloned())
            .collect();
        let deps = [
            "dependencies",
            "devDependencies",
            "optionalDependencies",
            "peerDependencies",
        ]
        .iter()
        .filter_map(|k| data[*k].as_object())
        .flat_map(|d| d.keys().cloned())
        .collect();
        ensure!(
            packages
                .insert(
                    name.clone(),
                    Member {
                        name: name.clone(),
                        dir,
                        scripts,
                        deps
                    }
                )
                .is_none(),
            "duplicate workspace package {name}"
        );
    }
    ensure!(!packages.is_empty(), "no matching workspace packages");
    Ok(packages)
}

fn upstream(
    package: &Member,
    task: &str,
    packages: &BTreeMap<String, Member>,
    seen: &mut BTreeSet<String>,
    deps: &mut BTreeSet<String>,
) -> Result<()> {
    for name in &package.deps {
        if let Some(other) = packages.get(name)
            && seen.insert(name.clone())
        {
            if other.scripts.contains(task) {
                deps.insert(graph::label(&other.dir, &format!(":{task}"))?);
            } else {
                upstream(other, task, packages, seen, deps)?;
            }
        }
    }
    Ok(())
}

pub fn expand(config: Workspace) -> Result<Vec<Rule>> {
    let _span = trace::span("js", "workspace");
    let root = if Path::new("package.json").is_file() {
        read(Path::new("package.json"))?
    } else {
        Value::Null
    };
    let manager = config
        .manager
        .clone()
        .or_else(|| {
            root["packageManager"]
                .as_str()
                .map(|s| s.split('@').next().unwrap().to_owned())
        })
        .unwrap_or_else(|| {
            for (file, tool) in [
                ("pnpm-workspace.yaml", "pnpm"),
                ("pnpm-lock.yaml", "pnpm"),
                ("bun.lock", "bun"),
                ("bun.lockb", "bun"),
                ("yarn.lock", "yarn"),
            ] {
                if Path::new(file).is_file() {
                    return tool.to_owned();
                }
            }
            "npm".to_owned()
        });
    ensure!(
        matches!(manager.as_str(), "npm" | "pnpm" | "bun" | "yarn"),
        "unsupported workspace manager {manager}"
    );
    let packages = members(&config, &root)?;
    let (mut inc, exc) = patterns(&config.global_inputs)?;
    inc.extend(
        [
            "package.json",
            "pnpm-workspace.yaml",
            "pnpm-lock.yaml",
            "package-lock.json",
            "npm-shrinkwrap.json",
            "bun.lock",
            "bun.lockb",
            "yarn.lock",
            ".npmrc",
            ".yarnrc.yml",
        ]
        .map(String::from),
    );
    let global = files::glob(Path::new(""), inc, exc)?;
    let mut outputs = vec![];
    for (name, task) in &config.tasks {
        ensure!(
            graph::valid(name) && name != "all",
            "invalid task name {name}"
        );
        ensure!(
            !task.persistent || task.cache != Some(true),
            "{name}: persistent tasks cannot be cached"
        );
        ensure!(
            task.env
                .iter()
                .all(|k| !k.is_empty() && !k.contains(['=', '\0'])),
            "invalid environment key"
        );
        let (out, _) = patterns(&task.outputs)?;
        for pattern in &out {
            let first = pattern.split('/').next().unwrap();
            ensure!(
                !first.contains(['*', '?', '['])
                    && !files::ignored(Path::new(pattern))
                    && first != "package.json"
                    && first != "BUILD.ts",
                "unsafe output pattern {pattern}"
            );
        }
        outputs.extend(out);
        for dep in &task.depends_on {
            if !dep.starts_with("//") && !dep.starts_with(':') {
                let id = dep.strip_prefix('^').unwrap_or(dep);
                ensure!(config.tasks.contains_key(id), "{name}: unknown task {dep}");
            }
        }
    }
    let mut result = vec![];
    for member in packages.values() {
        for (name, task) in &config.tasks {
            if !member.scripts.contains(name) {
                continue;
            }
            let mut deps = BTreeSet::new();
            for dep in &task.depends_on {
                if let Some(script) = dep.strip_prefix('^') {
                    upstream(member, script, &packages, &mut BTreeSet::new(), &mut deps)?;
                } else if dep.starts_with("//") || dep.starts_with(':') {
                    deps.insert(graph::label("", dep)?);
                } else {
                    ensure!(
                        member.scripts.contains(dep),
                        "{}: missing script {dep}",
                        member.name
                    );
                    deps.insert(graph::label(&member.dir, &format!(":{dep}"))?);
                }
            }
            let (mut inc, mut exc) = patterns(&task.inputs)?;
            if inc.is_empty() {
                inc.push("**/*".into());
            }
            exc.extend(outputs.iter().cloned());
            for other in packages.values() {
                if let Ok(rel) = Path::new(&other.dir).strip_prefix(&member.dir)
                    && !rel.as_os_str().is_empty()
                {
                    exc.push(format!("{}/**", rel.display()));
                }
            }
            let mut srcs = files::glob(Path::new(&member.dir), inc, exc)?;
            if !srcs.iter().any(|p| p == "package.json") {
                srcs.push("package.json".into());
            }
            let script = Script {
                manager: manager.clone(),
                package: member.name.clone(),
                dir: member.dir.clone(),
                task: task.clone(),
                global: global.clone(),
                dependencies: member
                    .deps
                    .iter()
                    .filter_map(|n| packages.get(n).map(|m| m.dir.clone()))
                    .collect(),
            };
            result.push(Rule {
                cross: None,
                name: name.clone(),
                srcs,
                deps: deps.into_iter().collect(),
                kind: Kind::JsTask(script),
            });
        }
    }
    ensure!(
        !result.is_empty(),
        "no package scripts match js_workspace tasks"
    );
    Ok(result)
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
    pub fn apply(&self, roots: &mut Vec<String>, rules: &BTreeMap<String, Rule>) -> Result<()> {
        if !self.active() {
            return Ok(());
        }
        let scripts = rules
            .iter()
            .filter_map(|(label, r)| match &r.kind {
                Kind::JsTask(s) => Some((label, s)),
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        ensure!(
            !scripts.is_empty(),
            "--filter and --affected require js_workspace"
        );
        if let Some(pattern) = &self.filter {
            let p = glob::Pattern::new(pattern)?;
            roots.retain(|n| {
                scripts
                    .get(n)
                    .is_some_and(|s| p.matches(&s.package) || p.matches(&s.dir))
            });
            ensure!(!roots.is_empty(), "no workspace tasks match {pattern}");
        }
        if let Some(base) = &self.since {
            let changes = changed(base)?;
            let mut affected = BTreeSet::new();
            for path in changes {
                let owner = scripts
                    .values()
                    .filter(|s| path.starts_with(&s.dir))
                    .max_by_key(|s| s.dir.len());
                if let Some(owner) = owner {
                    affected.insert(owner.dir.clone());
                } else {
                    affected.extend(scripts.values().map(|s| s.dir.clone()));
                    break;
                }
            }
            loop {
                let before = affected.len();
                for s in scripts.values() {
                    if s.dependencies.iter().any(|d| affected.contains(d)) {
                        affected.insert(s.dir.clone());
                    }
                }
                if before == affected.len() {
                    break;
                }
            }
            roots.retain(|n| scripts.get(n).is_some_and(|s| affected.contains(&s.dir)));
        }
        Ok(())
    }
}

impl Script {
    pub fn fingerprint(&self, tool: &str) -> Result<String> {
        let global = self
            .global
            .iter()
            .map(|file| hash(Path::new(file)))
            .collect::<Result<Vec<_>>>()?;
        let variables = self.task.env.iter().map(env::var_os).collect::<Vec<_>>();
        let values = variables
            .iter()
            .map(|v| v.as_ref().map(|s| s.as_encoded_bytes()))
            .collect::<Vec<_>>();
        let node = find("node").ok().map(|exe| hash(&exe)).transpose()?;
        key((
            tool,
            global,
            values,
            node,
            env::consts::OS,
            env::consts::ARCH,
        ))
    }

    pub fn args(&self, script: &str) -> Vec<String> {
        vec!["run".to_owned(), script.to_owned()]
    }

    pub fn build(&self, name: &str, exe: &Path, recipe: &str, deps: &[PathBuf]) -> Result<PathBuf> {
        let pkg = Path::new(".").join(&self.dir);
        let script = name.split_once(':').unwrap().1;
        let mut cmd = Command::new(exe);
        cmd.current_dir(&pkg).args(self.args(script));
        let mut tokens = vec![];
        for dep in deps {
            if dep.is_dir() {
                // A non-cacheable dependency can have arbitrary side effects.
                run(&mut cmd)?;
                return Ok(pkg.canonicalize()?);
            }
            tokens.push((
                dep.parent()
                    .and_then(Path::file_name)
                    .context("invalid dependency")?
                    .to_owned(),
                hash(dep)?,
            ));
        }
        if self.task.cache == Some(false) {
            run(&mut cmd)?;
            return Ok(pkg.canonicalize()?);
        }
        let id = key(("js-script-v1", name, recipe, tokens))?;
        let (inc, exc) = patterns(&self.task.outputs)?;
        cache::script(name, &id, &pkg, &inc, &exc, || run(&mut cmd))
    }
}

// Services are owned by the foreground client. Never hold the workspace
// lock or daemon socket for the lifetime of a development server.
pub fn services(outputs: &[(String, engine::Product)], args: &[String]) -> Result<()> {
    use rustix::process::{Pid, Signal, kill_process_group};
    use std::{
        os::unix::process::CommandExt,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    struct Group(Vec<std::process::Child>);
    impl Drop for Group {
        fn drop(&mut self) {
            for child in &self.0 {
                if let Some(pid) = Pid::from_raw(child.id() as i32) {
                    let _ = kill_process_group(pid, Signal::TERM);
                }
            }
            std::thread::sleep(Duration::from_millis(150));
            for child in &mut self.0 {
                if let Some(pid) = Pid::from_raw(child.id() as i32) {
                    let _ = kill_process_group(pid, Signal::KILL);
                }
                let _ = child.wait();
            }
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(sig, stop.clone())?;
    }
    let mut group = Group(vec![]);
    for (name, product) in outputs {
        let child = product.command(name).args(args).process_group(0).spawn()?;
        group.0.push(child);
    }
    while !stop.load(Ordering::Relaxed) {
        for ((name, _), child) in outputs.iter().zip(&mut group.0) {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "{name} exited with {status}");
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}
