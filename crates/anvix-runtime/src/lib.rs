//! Execute compiled Anvix rules in a fresh QuickJS context.
pub use anvix_platform::files;
mod commands;
pub use commands::{Command, CommandKind};
mod native;
pub use native::{compare, path, read as read_configuration, satisfies};
mod platform;
pub use platform::target_parts;

pub fn host_triple() -> String {
    target_lexicon::HOST.to_string()
}

pub mod sdk;
mod utf8;
use anyhow::{Context as _, Result};
use lasso::{Key as _, Rodeo, RodeoReader};
use relative_path::RelativePath;
use rquickjs::{
    CatchResultExt, Context, Module, Runtime,
    loader::{ImportAttributes, Loader, Resolver},
    module::Declared,
};
use rquickjs::{Function, Object};
use std::{cell::RefCell, rc::Rc};
use std::{collections::BTreeMap, path::Path, time::Instant};

type Modules = BTreeMap<String, String>;

struct Imports {
    names: Rc<RodeoReader>,
    entries: Modules,
}

// Freeze the declared names before evaluation. Never intern specifiers
// supplied by executing code. Both SDK spellings resolve to the same module.
struct Sources {
    names: Rc<RodeoReader>,
    bodies: Vec<Option<Vec<u8>>>,
}

impl Loader for Sources {
    fn load<'js>(
        &mut self,
        ctx: &rquickjs::Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        let body = self
            .names
            .get(name)
            .and_then(|id| self.bodies[id.into_usize()].take())
            .ok_or_else(|| rquickjs::Error::new_loading(name))?;
        Module::declare(ctx.clone(), name, body)
    }
}

impl Resolver for Imports {
    fn resolve<'js>(
        &mut self,
        _: &rquickjs::Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        let error = || rquickjs::Error::new_resolving(base, name);
        let mut path = if name.starts_with('.') {
            RelativePath::new(base)
                .parent()
                .unwrap_or_else(|| RelativePath::new(""))
                .join_normalized(name)
                .to_string()
        } else {
            name.to_owned()
        };
        if base.starts_with("npm/") {
            // Standalone packages may only import their own relative modules.
            let same_package = self.entries.keys().any(|pkg| {
                let inside = |s: &str| {
                    s.strip_prefix("npm/")
                        .and_then(|s| s.strip_prefix(pkg))
                        .is_some_and(|s| s.starts_with('/'))
                };
                inside(base) && inside(&path)
            });
            if !name.starts_with('.') || !same_package {
                return Err(error());
            }
        } else if let Some(entry) = self.entries.get(name) {
            path.clone_from(entry);
        } else if path.starts_with("npm/") {
            return Err(error());
        } else if path.starts_with("anvix/") && !path.ends_with(".js") {
            path.push_str(".js");
        }
        if self.names.contains(&path) {
            Ok(path)
        } else {
            Err(error())
        }
    }
}

pub struct Configuration<'a> {
    pub test_options: Option<&'a str>,
    pub input_json: fn() -> String,
    pub track_read: fn(Option<&Path>),
    pub npm: Option<(&'a Modules, &'a Modules)>,
    pub target: Option<&'a str>,
    pub release: bool,
    pub zig: bool,
}

#[derive(Debug, Default)]
pub struct Output {
    pub json: String,
    ordinary: usize,
    commands: Vec<(usize, Command)>,
    pool: Option<commands::Pool>,
}

impl Output {
    fn batch(&mut self, bytes: &[u8], used: usize, strings: &utf8::Strings<'_>) -> Result<()> {
        let words: &[u32] = bytemuck::try_cast_slice(bytes)
            .map_err(|_| anyhow::anyhow!("invalid command alignment"))?;
        commands::append(
            &mut self.commands,
            self.ordinary,
            words.get(..used).context("command batch exceeds buffer")?,
            strings,
            self.pool.get_or_insert_with(Default::default),
        )
    }

    pub fn into_commands(self) -> Option<(Vec<(usize, Command)>, lasso::RodeoResolver)> {
        Some((self.commands, self.pool?.args.into_resolver()))
    }
}

// TypedArray::new transfers the Vec allocation to a QuickJS ArrayBuffer.
// The VM owns its lifetime. Rust only reads the used prefix synchronously.
fn command_buffer(ctx: rquickjs::Ctx<'_>) -> rquickjs::Result<rquickjs::TypedArray<'_, u32>> {
    rquickjs::TypedArray::new(ctx, vec![0u32; 8192])
}

// Install before any SDK, npm or user code runs. Every package gets a fresh
// context, so even computed property names cannot recover the original APIs.
fn restrict_analysis(ctx: &rquickjs::Ctx<'_>) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    for name in ["Date", "performance"] {
        globals.prop(
            name,
            rquickjs::object::Accessor::from(
                move |ctx: rquickjs::Ctx<'_>| -> rquickjs::Result<()> {
                    Err(rquickjs::Exception::throw_type(
                        &ctx,
                        &format!(
                            "{name} is unavailable during build analysis. Use an explicit input."
                        ),
                    ))
                },
            ),
        )?;
    }
    for name in [
        "WeakRef",
        "FinalizationRegistry",
        "Atomics",
        "SharedArrayBuffer",
    ] {
        globals.remove(name)?;
    }
    let math: Object = globals.get("Math")?;
    math.set(
        "random",
        Function::new(
            ctx.clone(),
            |ctx: rquickjs::Ctx<'_>| -> rquickjs::Result<()> {
                Err(rquickjs::Exception::throw_type(
                    &ctx,
                    "Math.random() is unavailable during build analysis. Use an explicit input.",
                ))
            },
        )?,
    )
}

pub fn evaluate(
    modules: &BTreeMap<String, String>,
    entry: &str,
    package: &Path,
    graph: bool,
    config: Configuration<'_>,
    source_root: impl Fn(&str) -> Result<String> + 'static,
    read_setting: impl Fn(&str) -> Result<String> + 'static,
) -> Result<Output> {
    let rt = Runtime::new()?;
    rt.set_memory_limit(64 * 1024 * 1024);
    let start = Instant::now();
    let io = Rc::new(std::cell::Cell::new(std::time::Duration::ZERO));
    let paused = io.clone();
    rt.set_interrupt_handler(Some(Box::new(move || {
        start.elapsed().saturating_sub(paused.get()).as_secs() > 2
    })));
    let bootstrap = if graph {
        "anvix/internal.js"
    } else {
        "anvix/legacy.js"
    };
    let mut names = Rodeo::default();
    let mut bodies = Vec::new();
    let npm = config.npm.into_iter().flat_map(|(_, files)| files);
    for (name, body) in modules.iter().chain(npm) {
        let id = names.get_or_intern(name);
        anyhow::ensure!(id.into_usize() == bodies.len(), "duplicate module {name}");
        // These two are evaluated directly, before any imports can request
        // them. Keep their names for cyclic imports without copying the body.
        bodies.push((name != entry && name != bootstrap).then(|| body.as_bytes().to_vec()));
    }
    let names = Rc::new(names.into_reader());
    let entries = config
        .npm
        .map(|(roots, _)| roots.clone())
        .unwrap_or_default();
    rt.set_loader(
        Imports {
            names: names.clone(),
            entries,
        },
        Sources { names, bodies },
    );
    let calls = Rc::new(RefCell::new(Output {
        json: String::from("["),
        ..Default::default()
    }));
    let batched = graph
        && entry == "BUILD.js"
        && config.test_options.is_none()
        && modules.contains_key("anvix/internal.js");
    let source = modules.get(entry).context("missing compiled entry")?;
    let test_options = config.test_options;
    let tests = Context::full(&rt)?.with(|ctx| -> Result<Option<String>> {
        if test_options.is_none() {
            restrict_analysis(&ctx)?;
        }
        let output = calls.clone();
        let callback = Function::new(ctx.clone(), move |obj: Object<'_>| {
            let json = obj
                .ctx()
                .json_stringify(obj.clone())?
                .ok_or(rquickjs::Error::Unknown)?;
            let mut output = output.borrow_mut();
            let buffer = &mut output.json;
            let start = buffer.len();
            if buffer.len() > 1 {
                buffer.push(',');
            }
            if let Err(error) = utf8::append(buffer, json) {
                buffer.truncate(start);
                return Err(error);
            }
            output.ordinary += 1;
            Ok::<_, rquickjs::Error>(())
        })?;
        ctx.globals().set("__emit", callback)?;
        if batched {
            ctx.globals().set(
                "__commandBuffer",
                Function::new(ctx.clone(), command_buffer)?,
            )?;
            let output = calls.clone();
            let callback = Function::new(
                ctx.clone(),
                move |words: rquickjs::TypedArray<'_, u32>,
                      used: u32,
                      strings: rquickjs::Array<'_>,
                      ascii: bool| {
                    // Reading the dictionary may invoke array getters. Finish it before borrowing words.
                    let strings = utf8::Strings::read(strings, ascii)?;
                    // SAFETY: arguments have already been converted. decode uses
                    // only Rust data, runs no JS and returns fully owned commands.
                    unsafe { words.as_bytes() }
                        .context("detached command batch")
                        .and_then(|bytes| output.borrow_mut().batch(bytes, used as usize, &strings))
                        .map_err(|e| {
                            rquickjs::Exception::throw_message(words.ctx(), &e.to_string())
                        })?;
                    Ok::<_, rquickjs::Error>(())
                },
            )?;
            ctx.globals().set("__emitCommands", callback)?;
        }
        let preload = || -> Result<()> {
            let source = modules
                .get(bootstrap)
                .with_context(|| format!("missing SDK module {bootstrap}"))?;
            Module::evaluate(ctx.clone(), bootstrap, source.as_bytes())
                .and_then(|promise| promise.finish::<()>())
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{bootstrap}: {e}"))
        };
        if graph {
            ctx.globals().set(
                "__anvixNative",
                native::bindings(&ctx, package, config.track_read, config.input_json)?,
            )?;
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
            if modules.contains_key(bootstrap) {
                preload()?;
            }
            for name in [
                "__anvixContext",
                "__anvixNative",
                "__emitCommands",
                "__commandBuffer",
                "__describeTarget",
                "__readSetting",
                "__glob",
                "__externalGlob",
            ] {
                ctx.globals().remove(name)?;
            }
        } else {
            preload()?;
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
        if graph && modules.contains_key("anvix/workspace.js") {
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
        if batched {
            let internal: Object = Module::import(&ctx, "anvix/internal")?
                .finish()
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
            let flush: Function = internal.get("flushCommands")?;
            flush
                .call::<_, ()>(())
                .catch(&ctx)
                .map_err(|e| anyhow::anyhow!("{entry}: {e}"))?;
        }
        Ok(None)
    })?;
    let mut output = calls.take();
    if let Some(report) = tests {
        output.json = report;
    } else {
        output.json.push(']');
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_command_buffer_reuses_storage_and_only_reads_valid_words() {
        let rt = Runtime::new().unwrap();
        Context::full(&rt).unwrap().with(|ctx| {
            let words = command_buffer(ctx.clone()).unwrap();
            let address = words.as_raw().unwrap().as_ptr();
            let strings =
                utf8::Strings::Converted(utf8::Dictionary::from_strings(&["a", "b", "cp"]));
            let mut output = Output::default();
            for (id, name) in ["a", "b"].into_iter().enumerate() {
                // Leave a corrupt tail in the same allocation for the next submission.
                words.as_object().set("0", id as u32).unwrap();
                for (i, word) in [2, 1, 0, 0, 0, u32::MAX].into_iter().enumerate() {
                    words.as_object().set((i + 1).to_string(), word).unwrap();
                }
                assert_eq!(words.as_raw().unwrap().as_ptr(), address);
                // SAFETY: no JS runs until the end of this iteration.
                let bytes = unsafe { words.as_bytes() }.unwrap();
                assert!(output.batch(bytes, 8193, &strings).is_err());
                assert!(output.batch(bytes, 7, &strings).is_err());
                output.batch(bytes, 6, &strings).unwrap();
                assert_eq!(output.commands.len(), id + 1);
                assert_eq!(output.commands[id].1.name, name);
            }
        });
    }

    #[test]
    fn sdk_aliases_share_a_module_and_npm_remains_package_local() {
        let mut names = Rodeo::default();
        for name in [
            "anvix/core.js",
            "npm/a/index.js",
            "npm/a/util.js",
            "npm/ab/util.js",
        ] {
            names.get_or_intern(name);
        }
        let mut imports = Imports {
            names: Rc::new(names.into_reader()),
            entries: Modules::from([
                ("a".into(), "npm/a/index.js".into()),
                ("ab".into(), "npm/ab/util.js".into()),
            ]),
        };
        let runtime = Runtime::new().unwrap();
        Context::full(&runtime).unwrap().with(|ctx| {
            let mut resolve = |base, name| imports.resolve(&ctx, base, name, None);
            for name in ["anvix/core", "anvix/core.js"] {
                assert_eq!(resolve("BUILD.js", name).unwrap(), "anvix/core.js");
            }
            assert_eq!(resolve("BUILD.js", "a").unwrap(), "npm/a/index.js");
            assert_eq!(
                resolve("npm/a/index.js", "./util.js").unwrap(),
                "npm/a/util.js"
            );
            assert!(resolve("npm/a/index.js", "../ab/util.js").is_err());
            assert!(resolve("npm/a/index.js", "anvix/core").is_err());
            assert!(resolve("BUILD.js", "./npm/a/index.js").is_err());
            assert!(resolve("BUILD.js", "anvix/unknown").is_err());
        });
    }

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
                input_json: || "{}".to_string(),
                track_read: |_| {},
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
