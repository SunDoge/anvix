use super::*;
use crate::graph::Rule;
use rquickjs::{Function, Object};
use std::{cell::RefCell, rc::Rc};

fn evaluate(path: &Path, package: &Path, graph: bool, cross: Option<&Cross>) -> Result<String> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(64 * 1024 * 1024);
    let start = Instant::now();
    rt.set_interrupt_handler(Some(Box::new(move || start.elapsed().as_secs() > 2)));
    let mut resolver = BuiltinResolver::default();
    let mut loader = BuiltinLoader::default();
    let dir = path.parent().unwrap();
    for file in tree(dir)?.keys() {
        let name = file.strip_prefix(dir)?.to_string_lossy();
        resolver.add_module(name.as_ref());
        loader.add_module(name.as_ref(), fs::read(file)?);
    }
    rt.set_loader(resolver, loader);
    let calls = Rc::new(RefCell::new(Vec::new()));
    let source = fs::read(path)?;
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
            ctx.eval::<(), _>(fs::read(dir.join("anvix.js"))?)
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("rule SDK: {e}"))?;
        } else {
            ctx.globals().set("build", callback)?;
        }
        Module::evaluate(
            ctx.clone(),
            path.strip_prefix(dir)?.to_string_lossy().as_bytes(),
            source,
        )
        .and_then(|promise| promise.finish::<()>())
        .catch(&ctx)
        .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
    })?;
    Ok(format!("[{}]", calls.borrow().join(",")))
}

// Cache checked ESM. Evaluate BUILD.ts on each analysis so adding or removing
// a glob match changes the graph without forcing another tsrs invocation.
fn compile<T: serde::de::DeserializeOwned>(
    package: &Path,
    entry: &str,
    ts: &Path,
    compiler_hash: &str,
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
    let id = key(("strict-v5", compiler_hash, sdk, &config, &files))?;
    let js = format!("js/{}.js", entry.trim_end_matches(".ts"));
    let path = action(&format!("tsrs {}", script.display()), &id, &js, |dir| {
        let src = dir.join("src");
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
            let dest = src.join(file.strip_prefix(package)?);
            fs::create_dir_all(dest.parent().unwrap())?;
            // QuickJS evaluates user scripts as ESM even without imports.
            // Keep local helpers out of the SDK's global declaration scope.
            if !file.to_string_lossy().ends_with(".d.ts") {
                text.push_str("\nexport {};\n");
            }
            fs::write(dest, text)?;
        }
        fs::write(src.join(sdk_name), sdk)?;
        fs::write(src.join("tsconfig.json"), serde_json::to_vec(&config)?)?;
        run(Command::new(ts)
            .args(["--pretty", "false", "-p"])
            .arg(src)
            .arg("--outDir")
            .arg(dir.join("js")))
    })?;
    Ok(serde_json::from_str(&evaluate(
        &path, package, graph, cross,
    )?)?)
}

pub fn load(
    package: &Path,
    ts: &Path,
    compiler_hash: &str,
    cross: Option<&Cross>,
) -> Result<Vec<Rule>> {
    compile(package, "BUILD.ts", ts, compiler_hash, cross)
}
pub fn plan(ts: &Path) -> Result<Project> {
    let mut calls = compile(
        Path::new(""),
        "build.ts",
        ts,
        &toolchain::fingerprint(ts)?,
        None,
    )?;
    ensure!(calls.len() == 1, "build.ts must call build() once");
    Ok(calls.remove(0))
}
