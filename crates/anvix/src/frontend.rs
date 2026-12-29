pub mod tyle_build;
use super::*;
use crate::graph::Rule;
use anvix_runtime::evaluate;
use std::{cell::RefCell, rc::Rc};

// Capture the stamp before hashing. A later edit will invalidate the graph
// even if a compiled module for the original digest is already cached.
fn script_hash(path: &Path) -> Result<String> {
    incremental::track(|state| {
        if files::ignored(path) {
            return None;
        }
        state.file(path)
    });
    hash(path)
}

fn tree(p: &Path) -> Result<BTreeMap<PathBuf, String>> {
    let mut map = BTreeMap::new();
    for ent in fs::read_dir(p)? {
        let path = ent?.path();
        if path.is_dir() {
            map.extend(tree(&path)?)
        } else {
            map.insert(path.clone(), script_hash(&path)?);
        }
    }
    Ok(map)
}

// Cache checked ESM. Evaluate BUILD.ts on each analysis so adding or removing
// a glob match changes the graph without forcing another tsrs invocation.
fn compile(
    package: &Path,
    entry: &str,
    generated: Option<String>,
    scripts: Option<&Rc<Scripts>>,
) -> Result<anvix_runtime::Output> {
    let _ts = trace::span("frontend", entry);
    let graph = entry != "build.ts";
    let npm = scripts.map(|s| &s.npm).filter(|n| !n.entries.is_empty());
    let rules = package.join("rules");
    let script = package.join(entry);
    if generated.is_some() || files::ignored(package) {
        incremental::track(|_| None);
    }
    let mut files = if generated.is_none() && rules.is_dir() {
        tree(&rules)?
    } else {
        BTreeMap::new()
    };
    files.insert(
        script.clone(),
        match &generated {
            Some(text) => key("implicit", text)?,
            None => script_hash(&script)?,
        },
    );
    let mut config: serde_json::Value = serde_json::from_str(sdk::TEMPLATE)?;
    config.as_object_mut().unwrap().remove("include");
    let rule_path = |file: &Path| -> Result<String> {
        let relative = file
            .strip_prefix(package)?
            .to_str()
            .context("non-UTF8 rule path")?;
        Ok(relative.replace(std::path::MAIN_SEPARATOR, "/"))
    };
    let mut sources = Vec::new();
    for file in files.keys() {
        ensure!(
            file.extension().is_some_and(|s| s == "ts"),
            "only .ts files are allowed in build rules: {}",
            file.display()
        );
        // WORKSPACE.ts must resolve before packages exist. Its imported helpers
        // remain in the VFS, but BUILD-only helpers are not bootstrap roots.
        if entry != "WORKSPACE.ts" || *file == script || !files::has_graph(package) {
            sources.push(rule_path(file)?);
        }
    }
    if graph {
        config["compilerOptions"]["paths"] = serde_json::json!({"anvix/*":["./anvix/*.ts"]});
    } else {
        sources.extend(["anvix.d.ts".into(), "anvix/legacy.ts".into()]);
    }
    if let Some(npm) = npm {
        for (name, path) in &npm.types {
            config["compilerOptions"]["paths"][name] = serde_json::json!([format!("./{path}")]);
        }
    }
    config["files"] = serde_json::to_value(sources)?;
    config["compilerOptions"]["moduleDetection"] = "force".into();
    config["compilerOptions"]["outDir"] = "/js".into();
    config["compilerOptions"]["incremental"] = true.into();
    config["compilerOptions"]["tsBuildInfoFile"] = "/src/anvix.tsbuildinfo".into();
    // A different set of input paths starts cold so deleted modules can
    // never survive a rename or be imported by a different package.
    let series = key(
        "strict-esm-v9",
        (
            &script,
            toolchain::compiler_fingerprint()?,
            (!graph).then_some((sdk::CARGO_DECLARATIONS, sdk::LEGACY)),
            config_digest(&config)?,
            npm.map(|n| &n.digest),
        ),
    )?;
    let revision = key("ts-files", &files)?;
    let id = key("ts-revision", (&series, &revision))?;
    let js = format!("{}.js", entry.trim_end_matches(".ts"));
    let mut fresh = None;
    let path = action(
        &format!("tsrs {}", script.display()),
        &id,
        typescript::MODULES_FILE,
        |dir| {
            let mut src = BTreeMap::new();
            for (file, expected) in &files {
                let text = match &generated {
                    Some(text) => text.clone(),
                    None => {
                        let text = fs::read_to_string(file)?;
                        ensure!(
                            blake3::hash(text.as_bytes()).to_hex().as_str() == expected,
                            "source changed during analysis: {}",
                            file.display()
                        );
                        text
                    }
                };
                let lower = text.to_ascii_lowercase();
                for directive in ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"] {
                    ensure!(
                        !lower.contains(directive),
                        "{}: forbidden compiler directive {directive}",
                        file.display()
                    );
                }
                let dest = rule_path(file)?;
                src.insert(dest, text);
            }
            if !graph {
                src.insert("anvix.d.ts".into(), sdk::CARGO_DECLARATIONS.into());
                src.insert("anvix/legacy.ts".into(), sdk::LEGACY.into());
            }
            if let Some(npm) = npm {
                src.extend(npm.declarations.clone());
            }
            src.insert("tsconfig.json".into(), serde_json::to_string(&config)?);
            let previous = cache::previous(&series, typescript::MODULES_FILE)
                .and_then(|dir| typescript::Snapshot::read(&dir).ok());
            let sdk = if graph { sdk::MODULES } else { &[] };
            let snapshot = typescript::compile(src, sdk, previous, |relative, reused| {
                trace::span("ts-check", &package.join(relative).to_string_lossy())
                    .record("outcome", if reused { "reused" } else { "checked" });
            })
            .with_context(|| format!("checking {}", script.display()))?;
            snapshot.write(dir)?;
            fresh = Some(snapshot.modules);
            Ok(())
        },
    )?;
    if fresh.is_some() {
        let _ = cache::remember(&series, &revision);
    }
    // Treat the checked module tree as a graph input too. A clean, a
    // damaged manifest or a replaced module must go through CAS verification.
    incremental::track(|state| {
        let dir = path.parent()?;
        state.add(dir)?;
        state.file(&cache::manifest_path(dir))?;
        state.file(&dir.join("anvix.tsbuildinfo"))?;
        state.file(&path)
    });
    let modules = match fresh {
        Some(modules) => modules,
        None => typescript::read_modules(&path)?,
    };
    let external = scripts.cloned();
    let settings = scripts.cloned();
    let caller = package
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/");
    let cross = scripts.and_then(|s| s.cross.as_ref());
    let output = evaluate(
        &modules,
        &js,
        package,
        graph,
        anvix_runtime::Configuration {
            test_options: None,
            input_json: crate::input::json,
            track_read: |path| incremental::track(|state| state.file(path?)),
            npm: npm.map(|n| (&n.entries, &n.modules)),
            target: cross.map(|c| c.target.as_str()),
            release: scripts.is_none_or(|s| s.release),
            zig: cross.is_some_and(|c| c.zig),
        },
        move |name| {
            (external
                .as_ref()
                .context("external glob requires BUILD.ts")?
                .external)(name)
        },
        move |label| {
            settings
                .as_ref()
                .context("select requires BUILD.ts")?
                .setting(&caller, label)
        },
    )?;
    if let Some(s) = scripts
        && let Some(checked) = &s.checked
        && modules.keys().any(|path| path.starts_with("rules/"))
    {
        checked.borrow_mut().insert(package.to_owned(), modules);
    }
    Ok(output)
}

fn decode_rules(output: anvix_runtime::Output) -> Result<Vec<Rule>> {
    let plain: Vec<Rule> = serde_json::from_str(&output.json)?;
    let Some((commands, strings)) = output.into_commands() else {
        return Ok(plain);
    };
    let mut rules = Vec::with_capacity(plain.len() + commands.len());
    let mut plain = plain.into_iter();
    let strings = std::sync::Arc::new(strings);
    use anvix_runtime::CommandKind;
    for (index, c) in commands {
        rules.extend(plain.by_ref().take(index - rules.len()));
        rules.push(Rule {
            cross: None,
            native: None,
            unsafe_bash: None,
            after: vec![],
            visibility: None,
            name: c.name,
            srcs: c.srcs,
            deps: c.deps,
            kind: match c.kind {
                CommandKind::Filegroup => graph::Kind::Filegroup,
                CommandKind::Alias => graph::Kind::Alias,
                CommandKind::Genrule { tool, args, out } => graph::Kind::Genrule {
                    tool,
                    args: graph::Arguments::Packed {
                        ids: args,
                        strings: strings.clone(),
                    },
                    out,
                    publish: vec![],
                    package: false,
                    env: BTreeMap::new(),
                },
            },
        });
    }
    rules.extend(plain);
    Ok(rules)
}

// A select may consult a different package before the normal target walk
// reaches it. Share the checked evaluation within this one configuration.
type ExternalLoader = dyn Fn(&str) -> Result<String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, usage_rs::ValueEnum)]
pub enum Language {
    Ts,
    Tyle,
}

thread_local! {
    static OVERRIDE: std::cell::Cell<Option<Language>> = const { std::cell::Cell::new(None) };
}

// Synchronous analysis can run repeatedly in one worker. Never change its environment.
pub fn with_language<T>(language: Option<Language>, run: impl FnOnce() -> T) -> T {
    struct Reset(Option<Language>);
    impl Drop for Reset {
        fn drop(&mut self) {
            OVERRIDE.set(self.0);
        }
    }
    let _reset = Reset(OVERRIDE.replace(language));
    run()
}

pub fn preference() -> Result<Option<Language>> {
    if let Some(language) = OVERRIDE.get() {
        return Ok(Some(language));
    }
    match env::var("ANVIX_FRONTEND") {
        Ok(value) => <Language as usage_rs::spec::ValueEnum>::from_choice(&value)
            .map(Some)
            .context("ANVIX_FRONTEND must be ts or tyle"),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => bail!("ANVIX_FRONTEND must be ts or tyle"),
    }
}

fn prefer_tyle() -> Result<bool> {
    Ok(preference()? == Some(Language::Tyle))
}
pub fn build_file(package: &Path) -> Result<&'static str> {
    let prefer_tyle = prefer_tyle()?;
    Ok(
        if package.join("BUILD.tyl").is_file() && (prefer_tyle || !files::has_ts_graph(package)) {
            "BUILD.tyl"
        } else {
            "BUILD.ts"
        },
    )
}

pub struct Scripts {
    pub checked: Option<RefCell<BTreeMap<PathBuf, typescript::Modules>>>,
    npm: std::sync::Arc<workspace::npm::Packages>,
    cross: Option<Cross>,
    release: bool,
    external: Box<ExternalLoader>,
    active: RefCell<Vec<PathBuf>>,
    conditions: RefCell<BTreeMap<PathBuf, BTreeMap<String, Rule>>>,
    pending: RefCell<BTreeMap<PathBuf, Vec<Rule>>>,
}

impl Scripts {
    pub fn new(
        cross: Option<&Cross>,
        release: bool,
        config: &workspace::Config,
        tests: bool,
    ) -> Rc<Self> {
        Rc::new(Self {
            checked: tests.then(RefCell::default),
            npm: config.npm.clone(),
            cross: cross.cloned(),
            release,
            external: Box::new(config.external_loader()),
            active: Default::default(),
            conditions: Default::default(),
            pending: Default::default(),
        })
    }

    fn read(self: &Rc<Self>, package: &Path, generated: Option<String>) -> Result<Vec<Rule>> {
        {
            let mut active = self.active.borrow_mut();
            ensure!(
                !active.iter().any(|p| p == package),
                "configSetting package cycle at //{}",
                package.display()
            );
            ensure!(active.len() < 8, "configSetting package nesting too deep");
            active.push(package.to_owned());
        }
        incremental::track(|s| {
            s.add(&package.join("BUILD.ts"))?;
            s.add(&package.join("BUILD.tyl"))
        });
        let rules = if build_file(package)? == "BUILD.tyl" {
            tyle_build::load(package, self.cross.as_ref(), self.release)
        } else {
            compile(package, "BUILD.ts", generated, Some(self)).and_then(decode_rules)
        };
        self.active.borrow_mut().pop();
        let rules = rules?;
        let mut settings = BTreeMap::new();
        let mut names = std::collections::BTreeSet::new();
        for rule in &rules {
            if !matches!(rule.kind, graph::Kind::ConfigSetting { .. }) {
                continue;
            }
            let mut setting = rule.clone();
            let name = graph::label(
                package.to_str().context("invalid package")?,
                &format!(":{}", rule.name),
            )?;
            setting.prepare_edges(&name)?;
            names.insert(rule.name.as_str());
            settings.insert(name, setting);
        }
        if !settings.is_empty() {
            for rule in &rules {
                if !matches!(rule.kind, graph::Kind::ConfigSetting { .. }) {
                    ensure!(
                        !names.contains(rule.name.as_str()),
                        "duplicate configSetting {}",
                        rule.name
                    );
                }
            }
        }
        self.conditions
            .borrow_mut()
            .insert(package.to_owned(), settings);
        Ok(rules)
    }

    pub fn load(self: &Rc<Self>, package: &Path, config: &workspace::Config) -> Result<Vec<Rule>> {
        if let Some(rules) = self.pending.borrow_mut().remove(package) {
            return Ok(rules);
        }
        let generated = projects::implicit(package)
            .then(|| projects::script(package, self.cross.as_ref(), config))
            .transpose()?;
        self.read(package, generated)
    }

    fn setting(self: &Rc<Self>, caller: &str, key: &str) -> Result<String> {
        let name = graph::label(caller, key)?;
        let dir = Path::new(graph::package(&name));
        ensure!(
            !dir.starts_with(".anvix")
                || (caller.starts_with(".anvix/external/by-name/")
                    && dir
                        .starts_with(Path::new(caller).components().take(4).collect::<PathBuf>())),
            "external settings must be declared in their own package"
        );
        if !self.conditions.borrow().contains_key(dir) {
            let rules = self
                .read(dir, None)
                .with_context(|| format!("reading {name}"))?;
            self.pending.borrow_mut().insert(dir.to_owned(), rules);
        }
        let conditions = self.conditions.borrow();
        let setting = conditions[dir]
            .get(&name)
            .with_context(|| format!("unknown configSetting {name}"))?;
        setting.check_visible(&name, &format!("//{caller}:select"))?;
        Ok(serde_json::to_string(&setting.kind)?)
    }
}

pub fn plan() -> Result<Project> {
    let mut calls: Vec<Project> =
        serde_json::from_str(&compile(Path::new(""), "build.ts", None, None)?.json)?;
    ensure!(calls.len() == 1, "build.ts must call build() once");
    Ok(calls.remove(0))
}

pub fn workspace_file() -> Result<Option<&'static Path>> {
    let ts = Path::new("WORKSPACE.ts");
    let tyl = Path::new("WORKSPACE.tyl");
    incremental::track(|s| {
        s.add(ts)?;
        s.add(tyl)
    });
    if tyl.try_exists()? && (prefer_tyle()? || !ts.try_exists()?) {
        return Ok(Some(tyl));
    }
    Ok(ts.try_exists()?.then_some(ts))
}

pub fn workspace(path: &Path) -> Result<Vec<workspace::Declaration>> {
    if path.ends_with("WORKSPACE.tyl") {
        return tyle_build::load_workspace(path);
    }
    Ok(serde_json::from_str(
        &compile(Path::new(""), "WORKSPACE.ts", None, None)?.json,
    )?)
}
