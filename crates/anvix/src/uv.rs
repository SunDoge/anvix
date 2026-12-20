//! Use uv's workspace discovery without resolving packages or writing uv.lock.
use super::*;
use allocative::Allocative;
use graph::{Kind, Rule};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub(crate) project: Option<String>,
    pub(crate) package: Option<String>,
    pub(crate) locked: bool,
    pub(crate) groups: Vec<String>,
    pub(crate) extras: Vec<String>,
    pub(crate) args: Vec<String>,
    #[serde(skip_deserializing)]
    pub(crate) directory: PathBuf,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    path: PathBuf,
    name: String,
    scripts: BTreeMap<String, String>,
    dependencies: Vec<String>,
    requires_python: Option<String>,
    packaged: bool,
    #[serde(skip)]
    pytest: bool,
}

pub fn implicit(dir: &Path) -> bool {
    dir.join("pyproject.toml").is_file()
        && !files::has_graph(dir)
        && !dir.join("build.ts").exists()
        && !dir.join("Cargo.toml").exists()
}

pub fn discover() -> Rule {
    rule("__uv".into(), Kind::UvWorkspace(Options::default()))
}
fn rule(name: String, kind: Kind) -> Rule {
    Rule {
        cross: None,
        native: None,
        unsafe_bash: None,
        after: vec![],
        visibility: None,
        name,
        kind,
        srcs: vec![],
        deps: vec![],
    }
}

// Inspect the member root and tests/ only. Descending into every source
// directory would also pick up tests from nested workspace members.
fn has_tests(dir: &Path, inside_tests: bool, pytest: bool) -> Result<bool> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if ty.is_file()
            && ((name.starts_with("test") && name.ends_with(".py"))
                || (pytest && name.ends_with("_test.py")))
        {
            return Ok(true);
        }
        if ty.is_dir()
            && (name == "tests" || inside_tests)
            && !files::ignored(Path::new(name.as_ref()))
            && has_tests(&entry.path(), true, pytest)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn members(root: &Path, config: &workspace::Config) -> Result<Vec<Member>> {
    let _meta = trace::span("uv", "workspace");
    let uv = match config.resolve("uv")? {
        Some(path) => path,
        None => find("uv")?,
    };
    incremental::track(|state| {
        state.file(&uv)?;
        state.add(&root.join("uv.toml"))?;
        state.file(&root.join("pyproject.toml"))
    });
    let output = Command::new(uv)
        .current_dir(root)
        .args(["workspace", "list", "--paths", "--offline"])
        .output()
        .context("uv workspace list requires uv on PATH")?;
    ensure!(
        output.status.success(),
        "uv workspace list failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut results = vec![];
    for line in std::str::from_utf8(&output.stdout)?.lines() {
        let path = root.join(line).canonicalize()?;
        let file = path.join("pyproject.toml");
        incremental::track(|state| state.file(&file));
        let data: toml::Table = toml::from_str(&fs::read_to_string(&file)?)
            .with_context(|| format!("reading {}", file.display()))?;
        let Some(project) = data.get("project") else {
            continue;
        };
        let name = project
            .get("name")
            .and_then(|v| v.as_str())
            .context("missing project.name")?
            .to_owned();
        let scripts = project
            .get("scripts")
            .cloned()
            .map(|v| v.try_into())
            .transpose()?
            .unwrap_or_default();
        let dependencies: Vec<String> = project
            .get("dependencies")
            .cloned()
            .map(|v| v.try_into())
            .transpose()?
            .unwrap_or_default();
        let requires_python = project
            .get("requires-python")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let uv = data.get("tool").and_then(|v| v.get("uv"));
        let packaged = uv
            .and_then(|v| v.get("package"))
            .and_then(|v| v.as_bool())
            .unwrap_or(data.contains_key("build-system"));
        let pytest = dependencies
            .iter()
            .map(String::as_str)
            .chain(
                data.get("dependency-groups")
                    .and_then(|v| v.get("dev"))
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str()),
            )
            .any(|s| {
                s.split([' ', '<', '>', '=', '!', '~', '[', ';', '@'])
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case("pytest"))
            });
        results.push(Member {
            path,
            name,
            scripts,
            dependencies,
            requires_python,
            packaged,
            pytest,
        });
    }
    ensure!(!results.is_empty(), "no uv projects in {}", root.display());
    Ok(results)
}

impl Options {
    fn select(&mut self, member: &Member) {
        self.directory = member.path.clone();
        self.package = Some(member.name.clone());
    }
    fn test_defaults(&mut self, member: &Member) {
        if self.args.is_empty() {
            self.args = if member.pytest {
                vec!["python", "-m", "pytest"]
            } else if member.path.join("tests").is_dir() {
                vec!["python", "-m", "unittest", "discover", "-s", "tests"]
            } else {
                vec!["python", "-m", "unittest", "discover"]
            }
            .into_iter()
            .map(str::to_owned)
            .collect();
        }
    }
    pub fn command(&self, op: &str) -> Vec<String> {
        let mut args = vec![
            op.into(),
            "--directory".into(),
            self.directory.display().to_string(),
            "--package".into(),
            self.package.clone().unwrap(),
        ];
        if self.locked {
            args.push("--locked".into());
        }
        for (flag, values) in [("--group", &self.groups), ("--extra", &self.extras)] {
            for value in values {
                args.extend([flag.into(), value.clone()]);
            }
        }
        if op == "run" {
            args.push("--".into());
            args.extend(self.args.clone());
        }
        args
    }
}

pub fn expand(
    dir: &Path,
    rules: Vec<Rule>,
    info: &mut BTreeMap<PathBuf, Member>,
    config: &workspace::Config,
) -> Result<Vec<Rule>> {
    let mut roots = BTreeMap::new();
    let mut out = vec![];
    for mut r in rules {
        let workspace = matches!(r.kind, Kind::UvWorkspace(_));
        let test = matches!(r.kind, Kind::UvTest(_));
        let run = matches!(r.kind, Kind::UvRun(_));
        let opts = match &mut r.kind {
            Kind::UvWorkspace(o)
            | Kind::UvRun(o)
            | Kind::UvTest(o)
            | Kind::UvWheel(o)
            | Kind::UvSync(o) => o,
            _ => {
                out.push(r);
                continue;
            }
        };
        let mut root = dir.to_owned();
        if let Some(path) = &opts.project
            && path != "."
        {
            safe(path)?;
            root.push(path);
        }
        let root = Path::new(".")
            .join(root)
            .canonicalize()
            .context("missing uv project directory")?;
        ensure!(
            root.join("pyproject.toml").is_file(),
            "missing pyproject.toml in {}",
            root.display()
        );
        if !roots.contains_key(&root) {
            let mut paths = vec![];
            for m in members(&root, config)? {
                paths.push(m.path.clone());
                info.insert(m.path.clone(), m);
            }
            roots.insert(root.clone(), paths);
        }
        let paths = &roots[&root];
        if workspace {
            let start = out.len();
            for path in paths {
                let m = &info[path];
                let mut base = opts.clone();
                base.select(m);
                if m.packaged {
                    out.push(rule(
                        format!("{}.wheel", m.name),
                        Kind::UvWheel(base.clone()),
                    ));
                } else {
                    out.push(rule(format!("{}.sync", m.name), Kind::UvSync(base.clone())));
                }
                if has_tests(path, false, m.pytest)? {
                    let mut suite = base.clone();
                    suite.test_defaults(m);
                    out.push(rule(format!("{}.test", m.name), Kind::UvTest(suite)));
                }
                if m.packaged && !m.scripts.is_empty() {
                    for script in m.scripts.keys() {
                        let mut launch = base.clone();
                        launch.args = vec![script.clone()];
                        let name = if script == "all"
                            || paths
                                .iter()
                                .filter(|p| info[*p].scripts.contains_key(script))
                                .count()
                                > 1
                        {
                            format!("{}.{script}", m.name)
                        } else {
                            script.clone()
                        };
                        out.push(rule(name, Kind::UvRun(launch)));
                    }
                } else if path.join("main.py").is_file() {
                    base.args = vec!["python".into(), "main.py".into()];
                    out.push(rule(format!("{}.run", m.name), Kind::UvRun(base)));
                }
            }
            for target in &mut out[start..] {
                target.visibility.clone_from(&r.visibility);
            }
        } else {
            let m = paths
                .iter()
                .map(|p| &info[p])
                .find(|m| match &opts.package {
                    Some(name) => &m.name == name,
                    None => m.path == root || paths.len() == 1,
                })
                .with_context(|| {
                    format!(
                        "{}: select a uv workspace member with package ({:?})",
                        r.name, opts.package
                    )
                })?;
            opts.select(m);
            if test {
                opts.test_defaults(m);
            }
            ensure!(!run || !opts.args.is_empty(), "{} needs uvRun args", r.name);
            out.push(r);
        }
    }
    Ok(out)
}

pub fn sync(mut cmd: Command, opts: &Options) -> Result<PathBuf> {
    let _sync = trace::span("uv", "sync");
    run(cmd.args(opts.command("sync")).arg("--inexact"))?;
    Ok(opts.directory.clone())
}

pub fn wheel(name: &str, mut cmd: Command, opts: &Options) -> Result<PathBuf> {
    let _wheel = trace::span("uv", "wheel");
    let temp = tempfile::tempdir()?;
    run(cmd
        .current_dir(&opts.directory)
        .args(["build", "--wheel", "--out-dir"])
        .arg(temp.path()))?;
    let mut files = vec![];
    for entry in fs::read_dir(temp.path())? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "whl") {
            files.push(path);
        }
    }
    ensure!(files.len() == 1, "expected one wheel for {name}");
    let file = &files[0];
    let filename = file
        .file_name()
        .unwrap()
        .to_str()
        .context("non-UTF8 wheel")?;
    cache::snapshot_file(name, file, filename)
}
