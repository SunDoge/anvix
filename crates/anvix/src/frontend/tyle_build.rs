//! Typed, declarative BUILD.tyl frontend. The VM returns data and has no host imports.
use super::*;
use crate::{cli::TyleCommand, graph::Kind};
use std::{collections::HashMap, sync::Arc};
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
    },
    Archive {
        name: &'a str,
        out: &'a str,
        format: ArchiveFormat,
        files: Vec<ArchiveFile<'a>>,
        tree: Option<&'a str>,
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

impl<'a> Rule<'a> {
    fn lower(self, arch: &str, texts: &mut CommandTexts<'a>) -> Result<graph::Rule> {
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
                mut files,
                tree,
            } => {
                let format = match format {
                    ArchiveFormat::TarGz => "tar.gz",
                    ArchiveFormat::TarXz => "tar.xz",
                    ArchiveFormat::Zip => "zip",
                };
                ensure!(
                    !out.contains(['/', '\\', '\r', '\n']) && out.ends_with(&format!(".{format}")),
                    "expected a .{format} package filename"
                );
                ensure!(!files.is_empty() || tree.is_some(), "empty package {name}");
                files.sort_by(|a, b| a.path.cmp(b.path));
                ensure!(
                    !files.windows(2).any(|w| w[0].path == w[1].path),
                    "duplicate archive path in {name}"
                );
                let (paths, mut srcs): (Vec<_>, Vec<_>) = files
                    .into_iter()
                    .map(|f| (f.path, f.source.to_owned()))
                    .unzip();
                srcs.extend(tree.map(str::to_owned));
                // Preserve SDK field order so both frontends produce the same action key.
                #[derive(serde::Serialize)]
                struct Layout<'a> {
                    format: &'a str,
                    arch: &'a str,
                    paths: Vec<&'a str>,
                }
                let layout = serde_json::to_string(&Layout {
                    format,
                    arch,
                    paths,
                })?;
                (
                    name,
                    srcs,
                    vec![],
                    Kind::Genrule {
                        tool: archive::TOOL.into(),
                        args: vec![layout].into(),
                        out: out.into(),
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
                        env: Default::default(),
                        publish: vec![],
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
            } => (
                name,
                srcs,
                deps,
                Kind::CommandRun {
                    tool: texts.tool(tool),
                    args: texts.args(args),
                    env: Default::default(),
                },
            ),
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
                }
                .lower(arch, texts);
            }
            Self::RustBinary {
                name,
                package,
                bin,
                locked,
                builder,
                env,
            } => {
                let mut options = cargo::Options::default();
                options.builder = match builder {
                    CargoBuilder::Cargo => None,
                    CargoBuilder::Zigbuild { glibc } => Some(cargo::Builder::Zigbuild {
                        glibc: glibc.map(str::to_owned),
                    }),
                };
                for var in env {
                    ensure!(
                        !var.key.is_empty()
                            && !var.key.contains(['=', '\0'])
                            && !var.value.contains('\0'),
                        "invalid environment variable for {name}"
                    );
                    ensure!(
                        options
                            .env
                            .insert(var.key.to_owned(), var.value.to_owned())
                            .is_none(),
                        "duplicate environment key for {name}"
                    );
                }
                options.locked = locked;
                options.package = Some(package.to_owned());
                options.bin = Some(bin.to_owned());
                (name, vec![], vec![], Kind::CargoBinary(options))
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
    [
        BuildContext::declaration(),
        ArchiveFormat::declaration(),
        ArchiveFile::declaration(),
        CargoBuilder::declaration(),
        EnvVar::declaration(),
        Rule::declaration(),
        String::new(),
    ]
    .join("\n")
}

pub(crate) fn compile(path: &Path) -> Result<(Module, Vec<String>)> {
    let body = fs::read_to_string(path)?;
    let mut source = sdk();
    let prefix = source.len();
    source.push_str(&body);
    Module::compile_with_tests(source).map_err(|e| {
        let pos = e.span.start.saturating_sub(prefix);
        let before = body.get(..pos).unwrap_or_default();
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        anyhow::anyhow!(
            "{}:{line}:{column}: {} {}",
            path.display(),
            e.code,
            e.message
        )
    })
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
            serde_json::json!({"preludes":{"BUILD.tyl":sdk().trim_end()}})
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
    incremental::track(|state| {
        (!files::ignored(&path))
            .then_some(())
            .and_then(|_| state.file(&path))
    });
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
        rule.lower(arch, &mut texts)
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
