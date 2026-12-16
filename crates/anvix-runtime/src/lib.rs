//! Execute compiled Anvix rules in a fresh QuickJS context.
pub use anvix_platform::files;
mod platform;
pub mod sdk;
use anyhow::{Context as _, Result};
use rquickjs::{
    CatchResultExt, Context, Module, Runtime,
    loader::{BuiltinLoader, BuiltinResolver, ImportAttributes, Resolver},
};
use rquickjs::{Function, Object};
use std::{cell::RefCell, rc::Rc};
use std::{collections::BTreeMap, path::Path, time::Instant};

type Modules = BTreeMap<String, String>;

struct Imports {
    builtin: BuiltinResolver,
    entries: Modules,
}

impl Resolver for Imports {
    fn resolve<'js>(
        &mut self,
        ctx: &rquickjs::Ctx<'js>,
        base: &str,
        name: &str,
        attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if base.starts_with("npm/") {
            // Standalone packages may only import their own relative modules.
            let path = self.builtin.resolve(ctx, base, name, attributes)?;
            if name.starts_with('.')
                && self.entries.keys().any(|pkg| {
                    let prefix = format!("npm/{pkg}/");
                    base.starts_with(&prefix) && path.starts_with(&prefix)
                })
            {
                return Ok(path);
            }
            return Err(rquickjs::Error::new_resolving(base, name));
        }
        if let Some(path) = self.entries.get(name) {
            return Ok(path.clone());
        }
        let path = self.builtin.resolve(ctx, base, name, attributes)?;
        if path.starts_with("npm/") {
            return Err(rquickjs::Error::new_resolving(base, name));
        }
        Ok(path)
    }
}

pub struct Configuration<'a> {
    pub test_options: Option<&'a str>,
    pub npm: Option<(&'a Modules, &'a Modules)>,
    pub target: Option<&'a str>,
    pub release: bool,
    pub zig: bool,
}

pub fn evaluate(
    modules: &BTreeMap<String, String>,
    entry: &str,
    package: &Path,
    graph: bool,
    config: Configuration<'_>,
    source_root: impl Fn(&str) -> Result<String> + 'static,
    read_setting: impl Fn(&str) -> Result<String> + 'static,
) -> Result<String> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(64 * 1024 * 1024);
    let start = Instant::now();
    let io = Rc::new(std::cell::Cell::new(std::time::Duration::ZERO));
    let paused = io.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        start.elapsed().saturating_sub(paused.get()).as_secs() > 2
    })));
    let mut resolver = BuiltinResolver::default();
    let mut loader = BuiltinLoader::default();
    for (name, body) in modules {
        if name.starts_with("anvix/")
            && let Some(specifier) = name.strip_suffix(".js")
        {
            resolver.add_module(specifier);
            loader.add_module(specifier, body.as_bytes());
        }
        resolver.add_module(name.as_str());
        loader.add_module(name.as_str(), body.as_bytes());
    }
    let mut entries = Modules::new();
    if let Some((roots, files)) = config.npm {
        entries.clone_from(roots);
        for (name, body) in files {
            resolver.add_module(name.as_str());
            loader.add_module(name.as_str(), body.as_bytes());
        }
    }
    rt.set_loader(
        Imports {
            builtin: resolver,
            entries,
        },
        loader,
    );
    let calls = Rc::new(RefCell::new(Vec::new()));
    let source = modules.get(entry).context("missing compiled entry")?;
    let test_options = config.test_options;
    let tests = Context::full(&rt)?.with(|ctx| -> Result<Option<String>> {
        let output = calls.clone();
        let callback = Function::new(ctx.clone(), move |obj: Object<'_>| {
            let json = obj
                .ctx()
                .json_stringify(obj.clone())?
                .ok_or(rquickjs::Error::Unknown)?;
            output.borrow_mut().push(json.to_string()?);
            Ok::<_, rquickjs::Error>(())
        })?;
        ctx.globals().set("__emit", callback)?;
        let preload = |specifier: &str| -> Result<()> {
            let source = modules
                .get(&format!("{specifier}.js"))
                .with_context(|| format!("missing SDK module {specifier}"))?;
            Module::evaluate(ctx.clone(), specifier, source.as_bytes())
                .and_then(|promise| promise.finish::<()>())
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{specifier}: {e}"))
        };
        if graph {
            let package_name = package
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            ctx.globals().set(
                "__anvixContext",
                platform::context(&ctx, config, &package_name)?,
            )?;
            let waiting = io.clone();
            let condition =
                Function::new(ctx.clone(), move |ctx: rquickjs::Ctx<'_>, label: String| {
                    let start = Instant::now();
                    let result = read_setting(&label);
                    waiting.set(waiting.get() + start.elapsed());
                    result.map_err(|e| rquickjs::Exception::throw_message(&ctx, &format!("{e:#}")))
                })?;
            ctx.globals().set("__readSetting", condition)?;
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
            let external_glob = Function::new(
                ctx.clone(),
                move |ctx: rquickjs::Ctx<'_>, name: String, inc: Vec<String>, exc: Vec<String>| {
                    // Fetching a declared repository may outlast the rule CPU budget.
                    let start = Instant::now();
                    let root = source_root(&name);
                    io.set(io.get() + start.elapsed());
                    root.and_then(|path| files::external_glob(Path::new(&path), inc, exc))
                        .map_err(|e| {
                            rquickjs::Exception::throw_message(
                                &ctx,
                                &format!("external {name}: {e:#}"),
                            )
                        })
                },
            )?;
            ctx.globals().set("__externalGlob", external_glob)?;
            // Capture the native callbacks once, before any user module runs.
            ctx.globals().set(
                "__describeTarget",
                Function::new(ctx.clone(), platform::describe_target)?,
            )?;
            preload("anvix/internal")?;
            preload("anvix/platform")?;
            for name in [
                "__anvixContext",
                "__describeTarget",
                "__readSetting",
                "__glob",
                "__externalGlob",
            ] {
                ctx.globals().remove(name)?;
            }
        } else {
            preload("anvix/legacy")?;
        }
        ctx.globals().remove("__emit")?;
        Module::evaluate(ctx.clone(), entry.as_bytes(), source.as_bytes())
            .and_then(|promise| promise.finish::<()>())
            .catch(&ctx)
            .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
        if let Some(options) = test_options {
            let module: Object = Module::import(&ctx, "anvix/test")?
                .finish()
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("test SDK: {e}"))?;
            let run: Function = module.get("runTests")?;
            let result = run
                .call::<_, rquickjs::Promise>((options,))
                .and_then(|p| p.finish::<String>())
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
            return Ok(Some(result));
        }
        if graph {
            // A task can acquire dependencies after its declaration.
            let workspace: Object = Module::import(&ctx, "anvix/workspace")?
                .finish()
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("workspace SDK: {e}"))?;
            let finish: Function = workspace.get("finishWorkspaces")?;
            finish
                .call::<_, ()>(())
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
        }
        Ok(None)
    })?;
    Ok(tests.unwrap_or_else(|| format!("[{}]", calls.borrow().join(","))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_build_rejects_modules_outside_the_input_set() {
        let entry = "build.js";
        let modules = BTreeMap::from([
            ("anvix/legacy.js".into(), String::new()),
            (entry.into(), "import './outside.js';".into()),
        ]);
        let error = evaluate(
            &modules,
            entry,
            Path::new("."),
            false,
            Configuration {
                test_options: None,
                npm: None,
                target: None,
                release: true,
                zig: false,
            },
            |_| unreachable!(),
            |_| unreachable!(),
        )
        .expect_err("outside import should fail");
        assert!(format!("{error:#}").contains("outside"), "{error:#}");
    }
}
