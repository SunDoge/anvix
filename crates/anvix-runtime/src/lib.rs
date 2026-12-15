//! Execute compiled Anvix rules in a fresh QuickJS context.
pub use anvix_platform::files;
pub mod sdk;
use anyhow::{Context as _, Result};
use rquickjs::{
    CatchResultExt, Context, Module, Runtime,
    loader::{BuiltinLoader, BuiltinResolver},
};
use rquickjs::{Function, Object};
use std::{cell::RefCell, rc::Rc};
use std::{collections::BTreeMap, path::Path, time::Instant};

pub struct Configuration<'a> {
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
            ctx.globals().set("__release", config.release)?;
            ctx.globals().set("__zig", config.zig)?;
            if let Some(triple) = config.target {
                ctx.globals().set("__target", triple)?;
            } else {
                ctx.globals().set("__target", rquickjs::Undefined)?;
            }
            ctx.globals().set("__emit", callback)?;
            ctx.globals().set(
                "__package",
                package
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_build_rejects_modules_outside_the_input_set() {
        let entry = "build.js";
        let modules = BTreeMap::from([(entry.into(), "import './outside.js';".into())]);
        assert!(
            evaluate(
                &modules,
                entry,
                Path::new("."),
                false,
                Configuration {
                    target: None,
                    release: true,
                    zig: false
                },
                |_| unreachable!(),
                |_| unreachable!()
            )
            .is_err()
        );
    }
}
