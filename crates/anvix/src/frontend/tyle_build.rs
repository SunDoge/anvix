//! Typed, declarative BUILD.tyl frontend. The VM returns data and has no host imports.
use super::*;
mod commands;
mod modules;
mod packaging;
use crate::{cli::TyleCommand, graph::Kind};
use commands::{Arg, Artifact, CargoOptions, GenOptions, Inputs, PathEnv};
use packaging::{AppGroup, AppPolicy, LibraryBundle, Metadata, Package};
use std::{cell::RefCell, collections::HashMap, sync::Arc};
use tyle::{
    Module, Runtime, Tyle, Vm,
    vm::{Frame, Limits, Slot},
};

#[derive(Tyle)]
struct BuildContext {
    package: String,
    host: String,
    target: String,
    host_os: String,
    target_os: String,
    target_arch: String,
    target_abi: String,
    target_env_key: String,
    cross: bool,
    release: bool,
    zig: bool,
}

#[derive(Tyle)]
enum ArchiveFormat {
    TarGz,
    TarXz,
    Zip,
}

#[derive(Tyle)]
struct ArchiveFile<'a> {
    path: &'a str,
    source: &'a str,
}

#[derive(Tyle)]
enum CargoBuilder<'a> {
    Cargo,
    Zigbuild { glibc: Option<&'a str> },
    ZigToolchain { toolchain: ZigLinuxToolchain<'a> },
}

#[derive(Tyle)]
struct ZigLinuxToolchain<'a> {
    target: &'a str,
    glibc: &'a str,
}

#[derive(Tyle)]
enum CargoFreshness {
    Cargo,
    DepInfo,
}

#[derive(Tyle)]
struct EnvVar<'a> {
    key: &'a str,
    value: &'a str,
}

#[derive(Tyle)]
enum Rule<'a> {
    #[expect(clippy::enum_variant_names, reason = "Match the ruleTest SDK name")]
    RuleTest {
        name: &'a str,
    },
    ManualTest {
        name: &'a str,
        tool: &'a str,
        args: Vec<&'a str>,
        srcs: Vec<String>,
        deps: Vec<String>,
    },
    RustBinary {
        name: &'a str,
        package: &'a str,
        bin: &'a str,
        locked: bool,
        builder: CargoBuilder<'a>,
        env: Vec<EnvVar<'a>>,
        deps: Vec<String>,
        freshness: Option<CargoFreshness>,
    },
    Archive {
        name: &'a str,
        out: &'a str,
        format: ArchiveFormat,
        files: Vec<ArchiveFile<'a>>,
        tree: Option<&'a str>,
        tree_prefix: Option<&'a str>,
        prefix: Option<&'a str>,
    },
    Deb {
        name: &'a str,
        out: &'a str,
        files: Vec<ArchiveFile<'a>>,
        tree: Option<&'a str>,
        tree_prefix: Option<&'a str>,
        package: &'a str,
        version: &'a str,
        maintainer: &'a str,
        description: &'a str,
        depends: Vec<&'a str>,
    },
    LinuxApp {
        name: &'a str,
        binary: &'a str,
        executable: &'a str,
        bundle: Vec<LibraryBundle<'a>>,
        system: Vec<&'a str>,
        exclude: Vec<&'a str>,
        strict: bool,
        patchelf: Option<&'a str>,
        max_glibc: Option<&'a str>,
    },
    WriteFile {
        name: &'a str,
        out: &'a str,
        content: &'a str,
    },
    FileGroup {
        name: &'a str,
        srcs: Vec<String>,
    },
    Alias {
        name: &'a str,
        actual: &'a str,
    },
    #[expect(clippy::enum_variant_names, reason = "Match the genRule SDK name")]
    GenRule {
        name: &'a str,
        tool: &'a str,
        args: Vec<&'a str>,
        srcs: Vec<String>,
        deps: Vec<String>,
        out: &'a str,
        package: bool,
        env: Vec<EnvVar<'a>>,
        publish: Vec<String>,
    },
    CommandTest {
        name: &'a str,
        tool: &'a str,
        args: Vec<&'a str>,
        srcs: Vec<String>,
        deps: Vec<String>,
    },
    CommandRun {
        name: &'a str,
        tool: &'a str,
        args: Vec<&'a str>,
        srcs: Vec<String>,
        deps: Vec<String>,
        env: Vec<EnvVar<'a>>,
    },
    CargoTest {
        name: &'a str,
        package: &'a str,
        locked: bool,
        deps: Vec<String>,
        env: Vec<EnvVar<'a>>,
    },
    GenAction {
        name: &'a str,
        tool: &'a str,
        args: Vec<Arg<'a>>,
        out: &'a str,
        options: GenOptions<'a>,
    },
    RunAction {
        name: &'a str,
        tool: &'a str,
        args: Vec<Arg<'a>>,
        inputs: Inputs<'a>,
    },
    CargoBuild {
        name: &'a str,
        package: &'a str,
        bin: &'a str,
        options: CargoOptions<'a>,
    },
    CargoCheck {
        name: &'a str,
        package: &'a str,
        inputs: Inputs<'a>,
        locked: bool,
    },
    CargoWorkspace {
        locked: bool,
    },
    CargoBinary {
        name: &'a str,
        package: &'a str,
        bin: &'a str,
        locked: bool,
    },
}

// Keep templates reused by one build file. Keys borrow the VM while it is
// live. Only owned values reach the graph, which may outlive this evaluation.
#[derive(Default)]
struct CommandTexts<'a> {
    args: HashMap<Vec<&'a str>, Arc<Vec<String>>>,
    tools: HashMap<&'a str, Arc<str>>,
}

impl<'a> CommandTexts<'a> {
    const MAX_ENTRIES: usize = 128;

    fn args(&mut self, text: Vec<&'a str>) -> Arc<Vec<String>> {
        if let Some(args) = self.args.get(text.as_slice()) {
            return args.clone();
        }
        let args = Arc::new(text.iter().map(|value| (*value).to_owned()).collect());
        if self.args.len() < Self::MAX_ENTRIES {
            self.args.insert(text, Arc::clone(&args));
        }
        args
    }

    fn tool(&mut self, text: &'a str) -> Arc<str> {
        if let Some(tool) = self.tools.get(text) {
            return tool.clone();
        }
        let tool = Arc::from(text);
        if self.tools.len() < Self::MAX_ENTRIES {
            self.tools.insert(text, Arc::clone(&tool));
        }
        tool
    }
}

type RuleParts<'a> = (&'a str, Vec<String>, Vec<String>, Kind);

fn insert_env(
    name: &str,
    env: &mut BTreeMap<String, String>,
    key: &str,
    value: String,
) -> Result<()> {
    ensure!(
        !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0'),
        "invalid environment variable for {name}"
    );
    ensure!(
        env.insert(key.to_owned(), value).is_none(),
        "duplicate environment key for {name}"
    );
    Ok(())
}

fn environment(name: &str, vars: Vec<EnvVar<'_>>) -> Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for var in vars {
        insert_env(name, &mut env, var.key, var.value.to_owned())?;
    }
    Ok(env)
}

fn cargo_binary_options(
    package: &str,
    bin: &str,
    locked: bool,
    builder: CargoBuilder<'_>,
    freshness: Option<CargoFreshness>,
    env: BTreeMap<String, String>,
) -> Result<cargo::Options> {
    let mut options = cargo::Options::default();
    options.builder = match builder {
        CargoBuilder::Cargo => None,
        CargoBuilder::Zigbuild { glibc } => Some(cargo::Builder::Zigbuild {
            glibc: glibc.map(str::to_owned),
        }),
        CargoBuilder::ZigToolchain { toolchain } => {
            ensure!(
                matches!(
                    toolchain.target,
                    "x86_64-unknown-linux-gnu"
                        | "aarch64-unknown-linux-gnu"
                        | "i686-unknown-linux-gnu"
                        | "riscv64gc-unknown-linux-gnu"
                ),
                "unsupported Zig Linux target {}",
                toolchain.target
            );
            Cross::new(toolchain.target, true, Some(toolchain.glibc))?;
            options.target = Some(toolchain.target.to_owned());
            Some(cargo::Builder::Zigbuild {
                glibc: Some(toolchain.glibc.to_owned()),
            })
        }
    };
    options.env = env;
    options.freshness = freshness.map(|value| match value {
        CargoFreshness::Cargo => cargo::Freshness::Cargo,
        CargoFreshness::DepInfo => cargo::Freshness::DepInfo,
    });
    options.locked = locked;
    options.package = Some(package.to_owned());
    options.bin = Some(bin.to_owned());
    Ok(options)
}

impl<'a> Rule<'a> {
    fn lower(self, os: &str, arch: &str, texts: &mut CommandTexts<'a>) -> Result<graph::Rule> {
        let manual = matches!(self, Self::ManualTest { .. });
        let (name, srcs, deps, kind) = match self {
            Self::RuleTest { name } => (
                name,
                vec!["BUILD.tyl".into()],
                vec![],
                Kind::RuleTest { manual: false },
            ),
            Self::Archive {
                name,
                out,
                format,
                files,
                tree,
                tree_prefix,
                prefix,
            } => {
                let format = match format {
                    ArchiveFormat::TarGz => "tar.gz",
                    ArchiveFormat::TarXz => "tar.xz",
                    ArchiveFormat::Zip => "zip",
                };
                Package {
                    name,
                    out,
                    format,
                    files,
                    tree,
                    tree_prefix,
                    metadata: Metadata::Archive { prefix },
                }
                .lower(arch)?
            }
            Self::Deb {
                name,
                out,
                files,
                tree,
                tree_prefix,
                package,
                version,
                maintainer,
                description,
                depends,
            } => Package {
                name,
                out,
                format: "deb",
                files,
                tree,
                tree_prefix,
                metadata: Metadata::Deb {
                    package,
                    version,
                    maintainer,
                    description,
                    depends,
                },
            }
            .lower(arch)?,
            Self::LinuxApp {
                name,
                binary,
                executable,
                mut bundle,
                system,
                exclude,
                strict,
                patchelf,
                max_glibc,
            } => {
                ensure!(os == "linux", "LinuxApp requires a Linux target");
                bundle.sort_by_key(|group| group.id);
                ensure!(
                    !bundle.windows(2).any(|w| w[0].id == w[1].id),
                    "duplicate library bundle in {name}"
                );
                let mut deps = vec![binary.to_owned()];
                let groups = bundle
                    .into_iter()
                    .map(|group| {
                        deps.push(group.sdk.to_owned());
                        AppGroup {
                            id: group.id,
                            directory: group.directory.unwrap_or("lib"),
                            patterns: group.patterns,
                            required: group.required,
                        }
                    })
                    .collect();
                deps.extend(patchelf.map(str::to_owned));
                let spec = serde_json::to_string(&AppPolicy {
                    os: "linux",
                    executable,
                    groups,
                    system,
                    exclude,
                    strict,
                    pinned: patchelf.is_some(),
                    max_glibc,
                })?;
                (
                    name,
                    vec![],
                    deps,
                    Kind::Genrule {
                        tool: runtime_libs::TOOL.into(),
                        args: vec![spec].into(),
                        out: "app/.ready".into(),
                        env: Default::default(),
                        publish: vec![],
                        package: false,
                    },
                )
            }
            Self::WriteFile { name, out, content } => (
                name,
                vec![],
                vec![],
                Kind::Genrule {
                    tool: "anvix:write-file".into(),
                    args: vec![content.to_owned()].into(),
                    out: out.into(),
                    env: Default::default(),
                    publish: vec![],
                    package: false,
                },
            ),
            Self::FileGroup { name, srcs } => (name, srcs, vec![], Kind::Filegroup),
            Self::Alias { name, actual } => (name, vec![], vec![actual.to_owned()], Kind::Alias),
            Self::GenRule {
                name,
                tool,
                args,
                srcs,
                deps,
                out,
                package,
                env,
                publish,
            } => {
                ensure!(
                    !tool.is_empty() && !tool.starts_with("anvix:"),
                    "invalid GenRule tool {tool}"
                );
                (
                    name,
                    srcs,
                    deps,
                    Kind::Genrule {
                        tool: texts.tool(tool),
                        args: graph::Arguments::Plain(texts.args(args)),
                        out: out.into(),
                        env: environment(name, env)?,
                        publish,
                        package,
                    },
                )
            }
            Self::ManualTest {
                name,
                tool,
                args,
                srcs,
                deps,
            }
            | Self::CommandTest {
                name,
                tool,
                args,
                srcs,
                deps,
            } => (
                name,
                srcs,
                deps,
                Kind::CommandTest {
                    tool: texts.tool(tool),
                    args: texts.args(args),
                    env: Default::default(),
                    manual,
                },
            ),
            Self::CommandRun {
                name,
                tool,
                args,
                srcs,
                deps,
                env,
            } => (
                name,
                srcs,
                deps,
                Kind::CommandRun {
                    tool: texts.tool(tool),
                    args: texts.args(args),
                    env: environment(name, env)?,
                },
            ),
            Self::CargoTest {
                name,
                package,
                locked,
                deps,
                env,
            } => {
                let mut options = cargo::Options::default();
                options.package = Some(package.to_owned());
                options.locked = locked;
                options.env = environment(name, env)?;
                (name, vec![], deps, Kind::CargoTest(options))
            }
            Self::GenAction {
                name,
                tool,
                args,
                out,
                options,
            } => {
                ensure!(
                    !tool.is_empty() && !tool.starts_with("anvix:"),
                    "invalid GenRule tool {tool}"
                );
                let inputs = options.inputs.lower(name, args, true)?;
                (
                    name,
                    inputs.sources,
                    inputs.deps,
                    Kind::Genrule {
                        tool: texts.tool(tool),
                        args: inputs.args.into(),
                        out: out.into(),
                        env: inputs.env,
                        publish: options.publish,
                        package: options.package,
                    },
                )
            }
            Self::RunAction {
                name,
                tool,
                args,
                inputs,
            } => {
                let inputs = inputs.lower(name, args, false)?;
                (
                    name,
                    inputs.sources,
                    inputs.deps,
                    Kind::CommandRun {
                        tool: texts.tool(tool),
                        args: Arc::new(inputs.args),
                        env: inputs.env,
                    },
                )
            }
            Self::CargoBuild {
                name,
                package,
                bin,
                options,
            } => {
                let inputs = options.inputs.lower(name, vec![], false)?;
                let cargo = cargo_binary_options(
                    package,
                    bin,
                    options.locked,
                    options.builder,
                    options.freshness,
                    inputs.env,
                )?;
                (name, inputs.sources, inputs.deps, Kind::CargoBinary(cargo))
            }
            Self::CargoCheck {
                name,
                package,
                inputs,
                locked,
            } => {
                let inputs = inputs.lower(name, vec![], false)?;
                let mut options = cargo::Options::default();
                options.package = Some(package.to_owned());
                options.locked = locked;
                options.env = inputs.env;
                (name, inputs.sources, inputs.deps, Kind::CargoTest(options))
            }
            Self::CargoWorkspace { locked } => {
                let mut options = cargo::Options::default();
                options.locked = locked;
                ("__cargo", vec![], vec![], Kind::CargoWorkspace(options))
            }
            Self::CargoBinary {
                name,
                package,
                bin,
                locked,
            } => {
                return Self::RustBinary {
                    name,
                    package,
                    bin,
                    locked,
                    builder: CargoBuilder::Cargo,
                    env: vec![],
                    deps: vec![],
                    freshness: None,
                }
                .lower(os, arch, texts);
            }
            Self::RustBinary {
                name,
                package,
                bin,
                locked,
                builder,
                env,
                deps,
                freshness,
            } => {
                let options = cargo_binary_options(
                    package,
                    bin,
                    locked,
                    builder,
                    freshness,
                    environment(name, env)?,
                )?;
                (name, vec![], deps, Kind::CargoBinary(options))
            }
        };
        Ok(graph::Rule {
            name: name.to_owned(),
            srcs,
            deps,
            kind,
            after: vec![],
            cross: None,
            visibility: None,
            native: None,
            unsafe_bash: None,
        })
    }
}

fn sdk() -> String {
    sdk_source(false)
}

fn sdk_source(public: bool) -> String {
    fn declaration<T: Tyle>(public: bool) -> String {
        if public {
            T::public_declaration()
        } else {
            T::declaration()
        }
    }
    [
        declaration::<BuildContext>(public),
        declaration::<ArchiveFormat>(public),
        declaration::<ArchiveFile>(public),
        declaration::<LibraryBundle>(public),
        declaration::<ZigLinuxToolchain>(public),
        declaration::<CargoFreshness>(public),
        declaration::<CargoBuilder>(public),
        declaration::<EnvVar>(public),
        declaration::<Rule>(public),
        declaration::<Artifact>(public),
        declaration::<Arg>(public),
        declaration::<PathEnv>(public),
        declaration::<Inputs>(public),
        declaration::<GenOptions>(public),
        declaration::<CargoOptions>(public),
        if public {
            include_str!("tyle_build/sdk.tyl").to_owned()
        } else {
            // A standalone SDK dump uses the ordinary parser's visibility grammar.
            include_str!("tyle_build/sdk.tyl").replace("pub ", "")
        },
        String::new(),
    ]
    .join("\n")
}

pub(crate) fn compile(path: &Path) -> Result<(Module, Vec<String>)> {
    thread_local! {
        static PROJECT: RefCell<tyle::Project> = RefCell::new(tyle::Project::with_syntax_cache());
    }
    PROJECT.with_borrow_mut(|project| compile_project(project, path))
}

fn compile_project(project: &mut tyle::Project, path: &Path) -> Result<(Module, Vec<String>)> {
    let verified = project
        .compile_with_prelude(
            modules::ENTRY,
            &mut modules::Modules::new(path),
            false,
            modules::SDK,
        )
        .map_err(|e| {
            let display = path.display().to_string();
            let (file, line, column) =
                project
                    .locate(e.span)
                    .map_or((display.as_str(), 1, 1), |(file, bytes, local)| {
                        let before = String::from_utf8_lossy(&bytes[..local.start]);
                        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
                        let column = before
                            .rsplit('\n')
                            .next()
                            .unwrap_or_default()
                            .chars()
                            .count()
                            + 1;
                        (file, line, column)
                    });
            anyhow::anyhow!("{file}:{line}:{column}: {} {}", e.code, e.message)
        })?;
    let tests = project
        .tests()
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    if project.syntax_cache_hits() != 0 {
        let span = trace::span("tyle", "reuse imported syntax");
        span.record("outcome", "hit");
    }
    Ok((Module::from_verified(verified), tests))
}

fn entry<'a>(module: &Module) -> Result<tyle::Callback<(BuildContext,), Vec<Rule<'a>>>> {
    module
        .function("build")
        .context("expected pub fn build(ctx: BuildContext) -> Array<Rule>")
}

pub fn command(command: TyleCommand) -> Result<()> {
    match command {
        TyleCommand::Sdk { lsp: false } => print!("{}", sdk()),
        TyleCommand::Sdk { lsp: true } => println!(
            "{}",
            serde_json::json!({"preludes":{"BUILD.tyl":sdk().trim_end()},"projectPrelude":{"entry":"BUILD.tyl","specifier":"anvix","source":sdk_source(true)}})
        ),
        TyleCommand::Check { file } if file.file_name().is_some_and(|f| f == "BUILD.tyl") => {
            entry(&compile(&file)?.0)?;
        }
        TyleCommand::Check { file } => {
            let bytes = fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            Module::compile(bytes).with_context(|| format!("checking {}", file.display()))?;
        }
    }
    Ok(())
}

pub(super) fn load(
    package: &Path,
    cross: Option<&Cross>,
    release: bool,
) -> Result<Vec<graph::Rule>> {
    let path = package.join("BUILD.tyl");
    let (module, _) = {
        let _compile = trace::span("tyle", "compile BUILD.tyl");
        compile(&path)?
    };
    let build = entry(&module)?;
    let mut frames = [Frame::default(); 64];
    let count = module
        .slots_for_depth(frames.len())
        .context("Tyle frame size overflow")?;
    let mut slots = vec![Slot::default(); count.min(1 << 20)];
    // A build VM lives for one package. Reserve headroom for generated rules
    // while keeping both memory and bytecode execution bounded.
    let limits = Limits {
        bytes: 64 << 20,
        objects: 1 << 19,
        ..Limits::default()
    };
    let mut vm = Vm::with_runtime(&module, &mut slots, &mut frames, Runtime::new(limits));
    vm.runtime.link(&module)?;
    let host = anvix_runtime::host_triple();
    let target = cross.map_or_else(|| host.clone(), |c| c.target.clone());
    let (os, arch, abi) = anvix_runtime::target_parts(&target);
    let ctx = BuildContext {
        package: package.to_str().context("invalid package path")?.to_owned(),
        host_os: anvix_runtime::target_parts(&host).0.into(),
        target_os: os.into(),
        target_arch: arch.into(),
        target_abi: abi,
        target_env_key: target.to_ascii_uppercase().replace('-', "_"),
        cross: cross.is_some(),
        target: target.clone(),
        host,
        release,
        zig: cross.is_some_and(|c| c.zig),
    };
    let profile = trace::tyle_profile_span(|| {
        if package.as_os_str().is_empty() || package == Path::new(".") {
            "//:BUILD.tyl".into()
        } else {
            format!("//{}:BUILD.tyl", package.display())
        }
    });
    vm.set_profiling(profile.is_some());
    let start = profile.as_ref().map(|_| std::time::Instant::now());
    let mut texts = CommandTexts::default();
    let result = build.map_array_with_budget(&mut vm, (ctx,), 16_000_000, 32 << 20, move |rule| {
        rule.lower(os, arch, &mut texts)
    });
    if let (Some(span), Some(start), Some(stats)) = (profile, start, vm.profile()) {
        let binding_time = start.elapsed().saturating_sub(stats.execution_time);
        let ns = |d: std::time::Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        span.record("vm_execution_ns", ns(stats.execution_time));
        span.record("rule_binding_ns", ns(binding_time));
        span.record("heap_growths", stats.heap_growths);
        span.record("heap_growth_bytes", stats.heap_growth_bytes);
        span.record("heap_growth_ns", ns(stats.heap_growth_time));
        span.record("collections", stats.collections);
        span.record("collection_ns", ns(stats.collection_time));
    }
    result
}
