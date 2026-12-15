use super::*;
use crate::graph::Rule;
use anvix_runtime::evaluate;
use std::{cell::RefCell, rc::Rc};

// Cache checked ESM. Evaluate BUILD.ts on each analysis so adding or removing
// a glob match changes the graph without forcing another tsrs invocation.
fn compile<T: serde::de::DeserializeOwned>(
    package: &Path,
    entry: &str,
    generated: Option<String>,
    scripts: Option<&Rc<Scripts>>,
) -> Result<Vec<T>> {
    let _ts = trace::span("frontend", entry);
    let graph = entry != "build.ts";
    let (sdk_name, sdk) = if graph {
        ("anvix.ts", sdk::RULES)
    } else {
        ("anvix.d.ts", sdk::CARGO_DECLARATIONS)
    };
    let rules = package.join("rules");
    let mut files = if generated.is_none() && rules.is_dir() {
        tree(&rules)?
    } else {
        BTreeMap::new()
    };
    let script = package.join(entry);
    files.insert(
        script.clone(),
        match &generated {
            Some(text) => key("implicit", text)?,
            None => hash(&script)?,
        },
    );
    incremental::track(|state| {
        if generated.is_some() || files::ignored(package) {
            return None;
        }
        for file in files.keys() {
            if files::ignored(file) {
                return None;
            }
            state.file(file)?;
        }
        Some(())
    });
    let mut config: serde_json::Value = serde_json::from_str(sdk::TEMPLATE)?;
    config.as_object_mut().unwrap().remove("include");
    let rule_path = |file: &Path| -> Result<String> {
        let relative = file
            .strip_prefix(package)?
            .to_str()
            .context("non-UTF8 rule path")?;
        Ok(relative.replace(std::path::MAIN_SEPARATOR, "/"))
    };
    let mut sources = vec![sdk_name.to_string()];
    for file in files.keys() {
        ensure!(
            file.extension().is_some_and(|s| s == "ts"),
            "only .ts files are allowed in build rules: {}",
            file.display()
        );
        sources.push(rule_path(file)?);
    }
    if graph {
        config["compilerOptions"]["paths"] = serde_json::json!({"anvix/*":["./anvix/*.ts"]});
        sources.extend(sdk::MODULES.iter().map(|(path, _)| format!("anvix/{path}")));
    }
    config["files"] = serde_json::to_value(sources)?;
    config["compilerOptions"]["outDir"] = "/js".into();
    config["compilerOptions"]["incremental"] = true.into();
    config["compilerOptions"]["tsBuildInfoFile"] = "/src/anvix.tsbuildinfo".into();
    // A different set of input paths starts cold so deleted modules can
    // never survive a rename or be imported by a different package.
    let series = key(
        "strict-v7",
        (
            &script,
            toolchain::compiler_fingerprint()?,
            sdk,
            graph.then_some(sdk::MODULES),
            config_digest(&config)?,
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
            for file in files.keys() {
                let mut text = match &generated {
                    Some(text) => text.clone(),
                    None => fs::read_to_string(file)?,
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
                // QuickJS evaluates user scripts as ESM even without imports.
                // Keep local helpers out of the SDK's global declaration scope.
                if !file.to_string_lossy().ends_with(".d.ts") {
                    text.push_str("\nexport {};\n");
                }
                src.insert(dest, text);
            }
            if graph {
                for &(path, body) in sdk::MODULES {
                    src.insert(format!("anvix/{path}"), body.into());
                }
            }
            src.insert(sdk_name.into(), sdk.into());
            src.insert("tsconfig.json".into(), serde_json::to_string(&config)?);
            let previous = cache::previous(&series, typescript::MODULES_FILE)
                .and_then(|dir| typescript::Snapshot::read(&dir).ok());
            let snapshot = typescript::compile(src, previous, |relative, reused| {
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
    if modules
        .values()
        .any(|body| body.contains("Date") || body.contains("random"))
    {
        incremental::track(|_| None);
    }
    let external = scripts.cloned();
    let settings = scripts.cloned();
    let caller = package
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/");
    let cross = scripts.and_then(|s| s.cross.as_ref());
    Ok(serde_json::from_str(&evaluate(
        &modules,
        &js,
        package,
        graph,
        anvix_runtime::Configuration {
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
    )?)?)
}

// A select may consult a different package before the normal target walk
// reaches it. Share the checked evaluation within this one configuration.
type ExternalLoader = dyn Fn(&str) -> Result<String>;

pub struct Scripts {
    cross: Option<Cross>,
    release: bool,
    external: Box<ExternalLoader>,
    active: RefCell<Vec<PathBuf>>,
    conditions: RefCell<BTreeMap<PathBuf, BTreeMap<String, Rule>>>,
    pending: RefCell<BTreeMap<PathBuf, Vec<Rule>>>,
}

impl Scripts {
    pub fn new(cross: Option<&Cross>, release: bool, config: &workspace::Config) -> Rc<Self> {
        Rc::new(Self {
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
        let rules = compile::<Rule>(package, "BUILD.ts", generated, Some(self));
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
    let mut calls = compile(Path::new(""), "build.ts", None, None)?;
    ensure!(calls.len() == 1, "build.ts must call build() once");
    Ok(calls.remove(0))
}

pub fn workspace() -> Result<Vec<workspace::Declaration>> {
    compile(Path::new(""), "WORKSPACE.ts", None, None)
}
