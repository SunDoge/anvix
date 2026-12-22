//! Expand package scripts into ordinary DICE targets. Package names belong
//! to the package manager; Anvix labels always use workspace-relative paths.
use super::*;
mod scripts;
use allocative::Allocative;
use graph::{Kind, Rule};
use serde_json::Value;
use std::collections::BTreeSet;

// Closed workspace choices stay textual at the SDK and cache boundaries.
#[derive(tyle::Tyle, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Allocative)]
#[serde(rename_all = "lowercase")]
pub enum Manager {
    Npm,
    Pnpm,
    Bun,
    Yarn,
}

impl Manager {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Bun => "bun",
            Self::Yarn => "yarn",
        }
    }

    fn detect(root: &Value) -> Result<Self> {
        if let Some(value) = root["packageManager"].as_str() {
            let name = value.split_once('@').map_or(value, |(name, _)| name);
            return Self::deserialize(
                serde::de::value::StrDeserializer::<serde::de::value::Error>::new(name),
            )
            .with_context(|| format!("unsupported workspace manager {name}"));
        }
        for (file, tool) in [
            ("pnpm-workspace.yaml", Self::Pnpm),
            ("pnpm-lock.yaml", Self::Pnpm),
            ("bun.lock", Self::Bun),
            ("bun.lockb", Self::Bun),
            ("yarn.lock", Self::Yarn),
        ] {
            if Path::new(file).is_file() {
                return Ok(tool);
            }
        }
        Ok(Self::Npm)
    }
}

impl Serialize for Manager {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Workspace {
    #[serde(default)]
    pub project: bool,
    pub(crate) manager: Option<Manager>,
    pub(crate) packages: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) global_inputs: Vec<String>,
    pub(crate) tasks: BTreeMap<String, Task>,
}

#[derive(tyle::Tyle, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[tyle(default = None)]
    script: Option<String>,
    #[tyle(default = false)]
    parse: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[tyle(default = [])]
    after: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[tyle(default = None)]
    visibility: Option<Vec<String>>,
    #[tyle(default = [])]
    depends_on: Vec<String>,
    #[tyle(default = [])]
    inputs: Vec<String>,
    #[tyle(default = [])]
    outputs: Vec<String>,
    #[tyle(default = [])]
    env: Vec<String>,
    #[tyle(default = None)]
    cache: Option<bool>,
    #[tyle(default = false)]
    pub persistent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Allocative)]
pub struct Script {
    #[serde(skip_serializing_if = "Option::is_none")]
    commands: Option<Vec<Vec<String>>>,
    pub project: bool,
    pub manager: Manager,
    pub package: String,
    pub dir: String,
    pub task: Task,
    pub global: Vec<String>,
    pub dependencies: Vec<String>,
}

struct Member {
    name: String,
    dir: String,
    scripts: BTreeMap<String, String>,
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
        platform::patterns::validate(path)?;
        if item.starts_with('!') {
            exc.push(path.to_owned())
        } else {
            inc.push(path.to_owned())
        }
    }
    Ok((inc, exc))
}

fn members(config: &Workspace, root: &Value, pkg: &str) -> Result<BTreeMap<String, Member>> {
    let workspaces = &root["workspaces"];
    let raw = if config.project {
        vec![]
    } else if let Some(p) = &config.packages {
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
        vec![pkg.to_owned()]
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
            .flat_map(|s| s.iter())
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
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

impl Task {
    fn script_name<'a>(&'a self, name: &'a str) -> &'a str {
        self.script.as_deref().unwrap_or(name)
    }
}

fn upstream(
    package: &Member,
    task: &str,
    script: &str,
    packages: &BTreeMap<String, Member>,
    seen: &mut BTreeSet<String>,
    deps: &mut BTreeSet<String>,
) -> Result<()> {
    for name in &package.deps {
        if let Some(other) = packages.get(name)
            && seen.insert(name.clone())
        {
            if other.scripts.contains_key(script) {
                deps.insert(graph::label(&other.dir, &format!(":{task}"))?);
            } else {
                upstream(other, task, script, packages, seen, deps)?;
            }
        }
    }
    Ok(())
}

pub fn expand(config: Workspace, pkg: &str) -> Result<Vec<Rule>> {
    let _span = trace::span("js", "workspace");
    let root = if !config.project && Path::new("package.json").is_file() {
        read(Path::new("package.json"))?
    } else {
        Value::Null
    };
    let manager = match config.manager {
        Some(manager) => manager,
        None => Manager::detect(&root)?,
    };
    let packages = members(&config, &root, pkg)?;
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
    let global = if config.project {
        ensure!(manager == Manager::Bun, "bun.project() requires Bun");
        vec![]
    } else {
        files::glob(Path::new(""), inc, exc)?
    };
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
        let script = task.script_name(name);
        ensure!(
            !script.is_empty() && !script.starts_with('-') && !script.contains(['\0', '\n', '\r']),
            "{name}: invalid package.json script key"
        );
        ensure!(
            !task.parse || !task.persistent,
            "{name}: services require the original script runner"
        );
        if task.script.is_some() || task.parse {
            ensure!(
                packages
                    .values()
                    .any(|member| member.scripts.contains_key(script)),
                "{name}: missing package.json script {script}"
            );
        }
        let (out, _) = patterns(&task.outputs)?;
        for pattern in &out {
            let first = pattern.split('/').next().unwrap();
            ensure!(
                !first.contains(['*', '?', '['])
                    && !files::ignored(Path::new(pattern))
                    && first != "package.json"
                    && !matches!(first, "BUILD.ts" | "BUILD.tyl"),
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
            let original = task.script_name(name);
            if !member.scripts.contains_key(original) {
                ensure!(
                    !config.project,
                    "{}: missing package.json script {original}",
                    member.name
                );
                continue;
            }
            let mut deps = BTreeSet::new();
            for dep in &task.depends_on {
                if let Some(script) = dep.strip_prefix('^') {
                    upstream(
                        member,
                        script,
                        config.tasks[script].script_name(script),
                        &packages,
                        &mut BTreeSet::new(),
                        &mut deps,
                    )?;
                } else if dep.starts_with("//") || dep.starts_with(':') {
                    deps.insert(graph::label(pkg, dep)?);
                } else {
                    ensure!(
                        member
                            .scripts
                            .contains_key(config.tasks[dep].script_name(dep)),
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
            if config.project {
                for path in ["bun.lock", "bunfig.toml", ".npmrc"] {
                    if Path::new(pkg).join(path).is_file() && !srcs.iter().any(|s| s == path) {
                        srcs.push(path.into());
                    }
                }
            }
            let commands = task
                .parse
                .then(|| {
                    scripts::parse(&member.scripts, original).with_context(|| {
                        format!(
                            "{}: cannot import {original}; omit parse to use the package runner",
                            member.name
                        )
                    })
                })
                .transpose()?;
            let script = Script {
                commands,
                project: config.project,
                manager,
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
                native: None,
                unsafe_bash: None,
                after: task
                    .after
                    .iter()
                    .map(|s| graph::label(pkg, s))
                    .collect::<Result<_>>()?,
                visibility: task.visibility.clone(),
                name: name.clone(),
                srcs,
                deps: deps.into_iter().collect(),
                kind: Kind::JsTask(script),
            });
        }
    }
    ensure!(
        !result.is_empty(),
        "no package scripts match jsWorkspace tasks"
    );
    Ok(result)
}

impl Script {
    pub fn fingerprint(&self, tool: &str) -> Result<String> {
        let global = self
            .global
            .iter()
            .map(|file| engine::SourceDigest::file(Path::new(file)))
            .collect::<Result<Vec<_>>>()?;
        let variables = self.task.env.iter().map(env::var_os).collect::<Vec<_>>();
        let values = variables
            .iter()
            .map(|v| v.as_ref().map(|s| s.as_encoded_bytes()))
            .collect::<Vec<_>>();
        let node = if self.project {
            None
        } else {
            find("node").ok().map(|exe| hash(&exe)).transpose()?
        };
        key(
            "js-env-v2",
            (
                tool,
                global,
                values,
                node,
                env::consts::OS,
                env::consts::ARCH,
            ),
        )
    }

    pub fn args(&self, script: &str) -> Vec<String> {
        let mut args = vec![];
        if self.project {
            args.push("--bun".into());
        }
        args.extend(["run".to_owned(), self.task.script_name(script).to_owned()]);
        args
    }

    pub fn build(
        &self,
        name: &str,
        exe: &Path,
        recipe: &str,
        deps: &[PathBuf],
        remote: Option<&cache::Settings>,
    ) -> Result<PathBuf> {
        let pkg = Path::new(".").join(&self.dir);
        let script = name.split_once(':').unwrap().1;
        let execute = || -> Result<()> {
            if let Some(commands) = &self.commands {
                return scripts::execute(commands, &pkg, exe, self.manager);
            }
            let mut cmd = Command::new(exe);
            cmd.current_dir(&pkg).args(self.args(script));
            if self.project {
                cmd.env("PATH", workspace::tool_path(exe)?);
            }
            run(&mut cmd)
        };
        let mut tokens = vec![];
        for dep in deps {
            if dep.is_dir() {
                // A non-cacheable dependency can have arbitrary side effects.
                execute()?;
                return Ok(platform::canonicalize(pkg)?);
            }
            tokens.push((
                dep.parent()
                    .and_then(Path::file_name)
                    .context("invalid dependency")?
                    .to_owned(),
                engine::SourceDigest::file(dep)?,
            ));
        }
        if self.task.cache == Some(false) {
            execute()?;
            return Ok(platform::canonicalize(pkg)?);
        }
        let id = key("js-script-v2", (name, recipe, tokens))?;
        let (inc, exc) = patterns(&self.task.outputs)?;
        cache::script(name, &id, &pkg, &inc, &exc, remote, execute)
    }
}

// Services are owned by the foreground client. Never hold the workspace
// lock or daemon socket for the lifetime of a development server.
pub fn services(outputs: &[(String, engine::Product)], args: &[String]) -> Result<()> {
    platform::services::run(
        outputs
            .iter()
            .map(|(name, product)| {
                let mut cmd = product.command(name);
                cmd.args(args);
                (name.as_str(), cmd)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_manager_keeps_string_config_and_cache_keys() {
        for name in ["npm", "pnpm", "bun", "yarn"] {
            let manager =
                Manager::detect(&serde_json::json!({"packageManager":format!("{name}@1.2.3")}))
                    .unwrap();
            assert_eq!(manager.as_str(), name);
            assert_eq!(serde_json::to_value(manager).unwrap(), name);
            assert_eq!(
                postcard::to_stdvec(&manager).unwrap(),
                postcard::to_stdvec(name).unwrap()
            );
        }
        assert!(Manager::detect(&serde_json::json!({"packageManager":"unknown@1"})).is_err());
    }
}
