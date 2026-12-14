use super::*;
use crate::graph::Rule;
use rquickjs::{Function, Object};
use std::{cell::RefCell, rc::Rc};

fn evaluate(
    modules: &typescript::Modules,
    entry: &str,
    package: &Path,
    graph: bool,
    cross: Option<&Cross>,
) -> Result<String> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(64 * 1024 * 1024);
    let start = Instant::now();
    rt.set_interrupt_handler(Some(Box::new(move || start.elapsed().as_secs() > 2)));
    let mut resolver = BuiltinResolver::default();
    let mut loader = BuiltinLoader::default();
    for (name, body) in modules {
        resolver.add_module(name.as_str());
        loader.add_module(name.as_str(), body.as_bytes());
    }
    rt.set_loader(resolver, loader);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let source = modules.get(entry).context("missing compiled entry")?;
    Context::full(&rt)?.with(|ctx| -> Result<()> {
        let output = calls.clone();
        let callback = Function::new(ctx.clone(), move |obj: Object<'_>| {
            let json = obj
                .ctx()
                .json_stringify(obj.clone())?
                .ok_or(rquickjs::Error::Unknown)?;
            output.borrow_mut().push(json.to_string()?);
            Ok::<_, rquickjs::Error>(())
        })?;
        if graph {
            let host = Object::new(ctx.clone())?;
            host.set("os", std::env::consts::OS)?;
            host.set("arch", std::env::consts::ARCH)?;
            ctx.globals().set("__host", host)?;
            if let Some(c) = cross {
                ctx.globals().set("__target", c.target.as_str())?;
            } else {
                ctx.globals().set("__target", rquickjs::Undefined)?;
            }
            ctx.globals().set("__emit", callback)?;
            let pkg = package.to_owned();
            let glob = Function::new(
                ctx.clone(),
                move |ctx: rquickjs::Ctx<'_>, inc: Vec<String>, exc: Vec<String>| {
                    files::glob(&pkg, inc, exc).map_err(|e| {
                        rquickjs::Exception::throw_message(&ctx, &format!("glob: {e}"))
                    })
                },
            )?;
            ctx.globals().set("__glob", glob)?;
            ctx.eval::<(), _>(
                modules
                    .get("anvix.js")
                    .context("missing compiled SDK")?
                    .as_bytes(),
            )
            .catch(&ctx)
            .map_err(|e| anyhow::anyhow!("rule SDK: {e}"))?;
        } else {
            ctx.globals().set("build", callback)?;
        }
        Module::evaluate(ctx.clone(), entry.as_bytes(), source.as_bytes())
            .and_then(|promise| promise.finish::<()>())
            .catch(&ctx)
            .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
        if graph {
            // A task can acquire dependencies after its declaration.
            let finish: Function = ctx.globals().get("__finishWorkspaces")?;
            finish
                .call::<_, ()>(())
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
        }
        Ok(())
    })?;
    Ok(format!("[{}]", calls.borrow().join(",")))
}

// Cache checked ESM. Evaluate BUILD.ts on each analysis so adding or removing
// a glob match changes the graph without forcing another tsrs invocation.
fn compile<T: serde::de::DeserializeOwned>(
    package: &Path,
    entry: &str,
    cross: Option<&Cross>,
) -> Result<Vec<T>> {
    let _ts = trace::span("frontend", entry);
    let graph = entry == "BUILD.ts";
    let (sdk_name, sdk) = if graph {
        ("anvix.ts", include_str!("../rules.ts"))
    } else {
        ("anvix.d.ts", include_str!("../sdk.d.ts"))
    };
    let generated = if graph && projects::implicit(package) {
        Some(projects::script(package, cross)?)
    } else {
        None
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
            Some(text) => key(("implicit", text))?,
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
    let mut config: serde_json::Value = serde_json::from_str(include_str!("../template.json"))?;
    config.as_object_mut().unwrap().remove("include");
    let mut sources = vec![PathBuf::from(sdk_name)];
    for file in files.keys() {
        ensure!(
            file.extension().is_some_and(|s| s == "ts"),
            "only .ts files are allowed in build rules: {}",
            file.display()
        );
        sources.push(file.strip_prefix(package)?.to_owned());
    }
    config["files"] = serde_json::to_value(sources)?;
    config["compilerOptions"]["outDir"] = "/js".into();
    config["compilerOptions"]["incremental"] = true.into();
    config["compilerOptions"]["tsBuildInfoFile"] = "/src/anvix.tsbuildinfo".into();
    // A different set of input paths starts cold so deleted modules can
    // never survive a rename or be imported by a different package.
    let series = key((
        "strict-v7",
        &script,
        typescript::fingerprint()?,
        sdk,
        &config,
    ))?;
    let revision = key(&files)?;
    let id = key((&series, &revision))?;
    let js = format!("{}.js", entry.trim_end_matches(".ts"));
    let mut fresh = None;
    let path = action(
        &format!("tsrs {}", script.display()),
        &id,
        "modules.json",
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
                let dest = file
                    .strip_prefix(package)?
                    .to_str()
                    .context("non-UTF8 rule path")?;
                // QuickJS evaluates user scripts as ESM even without imports.
                // Keep local helpers out of the SDK's global declaration scope.
                if !file.to_string_lossy().ends_with(".d.ts") {
                    text.push_str("\nexport {};\n");
                }
                src.insert(dest.to_owned(), text);
            }
            src.insert(sdk_name.into(), sdk.into());
            src.insert("tsconfig.json".into(), serde_json::to_string(&config)?);
            let previous = cache::previous(&series, "modules.json")
                .and_then(|dir| typescript::Snapshot::read(&dir).ok());
            let snapshot = typescript::compile(src, previous, package)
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
        state.file(&dir.with_extension("json"))?;
        state.file(&dir.join("anvix.tsbuildinfo"))?;
        state.file(&path)
    });
    let modules = match fresh {
        Some(modules) => modules,
        None => serde_json::from_slice(&fs::read(path)?)?,
    };
    if modules
        .values()
        .any(|body| body.contains("Date") || body.contains("random"))
    {
        incremental::track(|_| None);
    }
    Ok(serde_json::from_str(&evaluate(
        &modules, &js, package, graph, cross,
    )?)?)
}

pub fn load(package: &Path, cross: Option<&Cross>) -> Result<Vec<Rule>> {
    compile(package, "BUILD.ts", cross)
}
pub fn plan() -> Result<Project> {
    let mut calls = compile(Path::new(""), "build.ts", None)?;
    ensure!(calls.len() == 1, "build.ts must call build() once");
    Ok(calls.remove(0))
}
