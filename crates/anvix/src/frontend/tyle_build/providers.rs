//! Typed SDK adapters. The graph owns discovery, dependency validation and execution.
use super::*;

#[derive(Default)]
pub(super) struct Attributes {
    pub(super) unsafe_bash: Option<Box<graph::BashSource>>,
    pub(super) after: Vec<String>,
    pub(super) visibility: Option<Vec<String>>,
    pub(super) native: Option<Box<native::Spec>>,
}

#[derive(Tyle)]
struct Sysroot<'a> {
    sdk: Artifact<'a>,
    #[tyle(default = None)]
    directory: Option<String>,
    #[tyle(default = [])]
    include_dirs: Vec<String>,
    #[tyle(default = [])]
    library_dirs: Vec<String>,
    #[tyle(default = None)]
    pkg_config_dirs: Option<Vec<String>>,
}

#[derive(Tyle)]
struct NativeLibrary<'a> {
    sdk: Artifact<'a>,
    linkage: native::Linkage,
    #[tyle(default = [])]
    files: Vec<String>,
    #[tyle(default = [])]
    link_flags: Vec<String>,
    #[tyle(default = [])]
    includes: Vec<String>,
    #[tyle(default = [])]
    library_dirs: Vec<String>,
    #[tyle(default = [])]
    pkg_config_dirs: Vec<String>,
}

#[derive(Tyle)]
pub(super) struct NativeInputs<'a> {
    #[tyle(default = None)]
    sysroot: Option<Sysroot<'a>>,
    #[tyle(default = [])]
    libraries: Vec<NativeLibrary<'a>>,
}

impl NativeInputs<'_> {
    pub(super) fn lower(self) -> Box<native::Spec> {
        Box::new(native::Spec {
            sysroot: self.sysroot.map(|s| native::Sysroot {
                kind: native::RootKind::Sysroot,
                sdk: s.sdk.label().into_owned(),
                directory: s.directory,
                include_dirs: s.include_dirs,
                library_dirs: s.library_dirs,
                pkg_config_dirs: s.pkg_config_dirs,
            }),
            libraries: self
                .libraries
                .into_iter()
                .map(|l| native::Library {
                    sdk: l.sdk.label().into_owned(),
                    linkage: l.linkage,
                    files: l.files,
                    includes: l.includes,
                    library_dirs: l.library_dirs,
                    pkg_config_dirs: l.pkg_config_dirs,
                    link_flags: l.link_flags,
                    deps: vec![],
                })
                .collect(),
        })
    }
}

#[derive(Tyle)]
pub(super) enum CcKind {
    Binary,
    Library,
    Shared,
    Test,
}

#[derive(Tyle)]
enum CcCompiler<'a> {
    Clang,
    Zig(ZigLinuxToolchain<'a>),
}

#[derive(Tyle)]
pub(super) struct CcOptions<'a> {
    #[tyle(default = None)]
    compiler: Option<CcCompiler<'a>>,
    #[tyle(default = [])]
    hdrs: Vec<String>,
    #[tyle(default = [])]
    includes: Vec<String>,
    #[tyle(default = [])]
    public_includes: Vec<String>,
    #[tyle(default = [])]
    flags: Vec<String>,
    #[tyle(default = [])]
    link_flags: Vec<String>,
    #[tyle(default = None)]
    standard: Option<String>,
    #[tyle(default = [])]
    deps: Vec<Artifact<'a>>,
    #[tyle(default = None)]
    native: Option<NativeInputs<'a>>,
    #[tyle(default = None)]
    visibility: Option<Vec<String>>,
}

impl CcOptions<'_> {
    pub(super) fn lower(self, kind: CcKind, attrs: &mut Attributes) -> Result<(Vec<String>, Kind)> {
        attrs.native = self.native.map(NativeInputs::lower);
        attrs.visibility = self.visibility;
        let clang = matches!(self.compiler, Some(CcCompiler::Clang));
        let zig = if let Some(CcCompiler::Zig(z)) = self.compiler {
            z.validate()?;
            Some(graph::ZigCc {
                target: z.target.into(),
                glibc: z.glibc.into(),
            })
        } else {
            None
        };
        let cc = graph::Cc {
            zig,
            clang,
            hdrs: self.hdrs,
            includes: self.includes,
            public_includes: self.public_includes,
            flags: self.flags,
            link_flags: self.link_flags,
            standard: self.standard,
            tools: Default::default(),
        };
        Ok((
            self.deps
                .into_iter()
                .map(|d| d.label().into_owned())
                .collect(),
            match kind {
                CcKind::Binary => Kind::CcBinary(cc),
                CcKind::Shared => Kind::CcShared(cc),
                CcKind::Library => Kind::CcLibrary(cc),
                CcKind::Test => Kind::CcTest(cc),
            },
        ))
    }
}

#[derive(Tyle)]
pub(super) struct JsTask {
    name: String,
    options: js::Task,
}

#[derive(Tyle)]
pub(super) enum JsProject {
    Bun(Vec<JsTask>),
    Workspace {
        manager: Option<js::Manager>,
        packages: Option<Vec<String>>,
        global_inputs: Vec<String>,
        tasks: Vec<JsTask>,
    },
}

impl JsProject {
    pub(super) fn lower(self) -> Result<Kind> {
        let (project, manager, packages, global_inputs, items) = match self {
            Self::Bun(items) => (true, Some(js::Manager::Bun), None, vec![], items),
            Self::Workspace {
                manager,
                packages,
                global_inputs,
                tasks,
            } => (false, manager, packages, global_inputs, tasks),
        };
        let mut tasks = BTreeMap::new();
        for item in items {
            ensure!(
                !tasks.contains_key(&item.name),
                "duplicate workspace task {}",
                item.name
            );
            tasks.insert(item.name, item.options);
        }
        Ok(Kind::JsWorkspace(js::Workspace {
            project,
            manager,
            packages,
            global_inputs,
            tasks,
        }))
    }
}

#[derive(Tyle)]
pub(super) enum UvAction {
    Workspace,
    Sync,
    Wheel,
    Test(Vec<String>),
    Run(Vec<String>),
}

#[derive(Tyle)]
pub(super) struct UvOptions<'a> {
    #[tyle(default = None)]
    project: Option<String>,
    #[tyle(default = None)]
    package: Option<String>,
    #[tyle(default = false)]
    locked: bool,
    #[tyle(default = [])]
    groups: Vec<String>,
    #[tyle(default = [])]
    extras: Vec<String>,
    #[tyle(default = [])]
    deps: Vec<Artifact<'a>>,
    #[tyle(default = [])]
    sources: Vec<String>,
    #[tyle(default = None)]
    visibility: Option<Vec<String>>,
}

impl UvOptions<'_> {
    pub(super) fn lower<'a>(
        self,
        name: &'a str,
        action: UvAction,
        attrs: &mut Attributes,
    ) -> Result<RuleParts<'a>> {
        attrs.visibility = self.visibility;
        let mut options = uv::Options {
            project: self.project,
            package: self.package,
            locked: self.locked,
            groups: self.groups,
            extras: self.extras,
            ..Default::default()
        };
        let kind = match action {
            UvAction::Workspace => {
                ensure!(
                    name == "__uv"
                        && options.package.is_none()
                        && self.deps.is_empty()
                        && self.sources.is_empty(),
                    "invalid uv workspace options"
                );
                Kind::UvWorkspace(options)
            }
            UvAction::Sync => Kind::UvSync(options),
            UvAction::Wheel => {
                ensure!(
                    !options.locked && options.groups.is_empty() && options.extras.is_empty(),
                    "uv wheel does not accept environment options"
                );
                Kind::UvWheel(options)
            }
            UvAction::Test(args) => {
                options.args = args;
                Kind::UvTest(options)
            }
            UvAction::Run(args) => {
                ensure!(!args.is_empty(), "uv run requires a command");
                options.args = args;
                Kind::UvRun(options)
            }
        };
        Ok((
            name,
            self.sources,
            self.deps
                .into_iter()
                .map(|d| d.label().into_owned())
                .collect(),
            kind,
        ))
    }
}

#[derive(Tyle)]
pub(super) struct ToolOutput<'a> {
    pub(super) out: &'a str,
    #[tyle(default = false)]
    pub(super) executable: bool,
    #[tyle(default = false)]
    pub(super) package: bool,
    #[tyle(default = [])]
    pub(super) launcher: Vec<String>,
}

#[derive(Tyle)]
pub(super) enum CargoAction<'a> {
    Library,
    Test(Option<&'a str>),
    Workspace,
}

pub(super) fn sdk() -> String {
    declarations!(
        ConfigValues,
        native::Linkage,
        Sysroot,
        NativeLibrary,
        NativeInputs,
        CcKind,
        CcCompiler,
        CcOptions,
        js::Manager,
        js::Task,
        JsTask,
        JsProject,
        UvAction,
        UvOptions,
        ToolOutput,
        CargoAction
    )
}

// Tyle stores enum payloads inline. Keep large provider settings behind a
// single-element vector so ordinary rules retain their compact VM layout.
#[derive(Tyle)]
pub(super) enum ProviderRule<'a> {
    Docker {
        name: &'a str,
        options: docker::DockerOptions<'a>,
        inputs: Inputs<'a>,
        format: Option<docker::DockerFormat>,
        out: Option<&'a str>,
    },
    App {
        name: &'a str,
        binary: Artifact<'a>,
        executable: &'a str,
        platform: AppPlatform<'a>,
        libraries: AppLibraries<'a>,
    },
    Service {
        name: &'a str,
        target: services::ServiceTarget<'a>,
        options: services::ServiceOptions<'a>,
    },
    Tool {
        name: &'a str,
        tool: tools::Tool,
        flags: Vec<String>,
        inputs: Inputs<'a>,
    },
    Distribution(distribution::Distribution<'a>),
    Setting {
        name: &'a str,
        values: ConfigValues,
        visibility: Option<Vec<String>>,
    },
    Cc {
        name: &'a str,
        kind: CcKind,
        sources: Vec<String>,
        options: CcOptions<'a>,
    },
    Js(JsProject),
    Uv {
        name: &'a str,
        action: UvAction,
        options: UvOptions<'a>,
    },
    Cargo {
        name: &'a str,
        package: Option<&'a str>,
        action: CargoAction<'a>,
        options: CargoOptions<'a>,
    },
    ToolBuild {
        name: &'a str,
        tool: &'a str,
        args: Vec<Arg<'a>>,
        inputs: Inputs<'a>,
        output: Option<ToolOutput<'a>>,
    },
    TestAction {
        name: &'a str,
        tool: &'a str,
        args: Vec<Arg<'a>>,
        inputs: Inputs<'a>,
        manual: bool,
    },
    HttpFile {
        name: &'a str,
        out: &'a str,
        download: config::Download,
    },
    CargoBuild {
        name: &'a str,
        package: &'a str,
        bin: &'a str,
        options: CargoOptions<'a>,
    },
}

impl<'a> ProviderRule<'a> {
    pub(super) fn lower(
        self,
        ctx: &BuildContext,
        texts: &mut CommandTexts<'a>,
        attrs: &mut Attributes,
    ) -> Result<RuleParts<'a>> {
        Ok(match self {
            Self::Tool {
                name,
                tool,
                flags,
                inputs,
            } => tool.lower(ctx, name, flags, inputs, attrs)?,
            Self::Service {
                name,
                target,
                options,
            } => options.lower(name, target, attrs)?,
            Self::App {
                name,
                binary,
                executable,
                platform,
                libraries,
            } => libraries.lower(
                name,
                binary.label().into_owned(),
                executable,
                platform,
                &ctx.target_os,
            )?,
            Self::Docker {
                name,
                options,
                inputs,
                format,
                out,
            } => {
                ensure!(
                    format.is_some() == out.is_some(),
                    "expected Docker archive format and output together"
                );
                options.lower(name, format.zip(out), inputs, attrs)?
            }
            Self::Distribution(request) => request.lower(ctx)?,
            Self::Setting {
                name,
                values,
                visibility,
            } => {
                attrs.visibility = visibility;
                (name, vec![], vec![], values.lower(ctx)?)
            }
            Self::CargoBuild {
                name,
                package,
                bin,
                options,
            } => {
                let (srcs, deps, cargo) = options.lower(name, Some(package), Some(bin), attrs)?;
                (name, srcs, deps, Kind::CargoBinary(cargo))
            }
            Self::Cargo {
                name,
                package,
                action,
                options,
            } => {
                ensure!(
                    options.freshness.is_none(),
                    "freshness requires a Cargo binary"
                );
                if !matches!(action, CargoAction::Library) {
                    ensure!(
                        matches!(options.builder, CargoBuilder::Cargo),
                        "Cargo tests and workspace discovery require Cargo"
                    );
                }
                let (srcs, deps, mut cargo) = options.lower(name, package, None, attrs)?;
                let kind = match action {
                    CargoAction::Library => Kind::CargoLibrary(cargo),
                    CargoAction::Test(test) => {
                        cargo.test = test.map(str::to_owned);
                        Kind::CargoTest(cargo)
                    }
                    CargoAction::Workspace => {
                        ensure!(
                            name == "__cargo"
                                && package.is_none()
                                && deps.is_empty()
                                && srcs.is_empty(),
                            "invalid Cargo workspace options"
                        );
                        Kind::CargoWorkspace(cargo)
                    }
                };
                (name, srcs, deps, kind)
            }
            Self::Cc {
                name,
                kind,
                sources,
                options,
            } => {
                let (deps, kind) = options.lower(kind, attrs)?;
                (name, sources, deps, kind)
            }
            Self::Js(project) => ("__js", vec![], vec![], project.lower()?),
            Self::Uv {
                name,
                action,
                options,
            } => options.lower(name, action, attrs)?,
            Self::ToolBuild {
                name,
                tool,
                args,
                inputs,
                output,
            } => {
                let inputs = inputs.lower(name, args, output.is_some(), attrs)?;
                (
                    name,
                    inputs.sources,
                    inputs.deps,
                    Kind::ToolBuild {
                        tool: texts.tool(tool),
                        args: Arc::new(inputs.args),
                        env: inputs.env,
                        out: output.as_ref().map(|o| o.out.into()),
                        executable: output.as_ref().is_some_and(|o| o.executable),
                        package: output.as_ref().is_some_and(|o| o.package),
                        launcher: output.map(|o| o.launcher).unwrap_or_default(),
                    },
                )
            }
            Self::TestAction {
                name,
                tool,
                args,
                inputs,
                manual,
            } => {
                let inputs = inputs.lower(name, args, false, attrs)?;
                (
                    name,
                    inputs.sources,
                    inputs.deps,
                    Kind::CommandTest {
                        manual,
                        tool: texts.tool(tool),
                        args: Arc::new(inputs.args),
                        env: inputs.env,
                    },
                )
            }
            Self::HttpFile {
                name,
                out,
                download,
            } => {
                let spec = download.spec(Some("binary".into()));
                (
                    name,
                    vec![],
                    vec![],
                    Kind::Genrule {
                        tool: "anvix:download".into(),
                        args: vec![spec.to_string()].into(),
                        out: out.into(),
                        env: Default::default(),
                        publish: vec![],
                        package: false,
                    },
                )
            }
        })
    }
}

#[derive(Tyle)]
pub(super) struct ConfigValues {
    #[tyle(default = None)]
    os: Option<String>,
    #[tyle(default = None)]
    arch: Option<String>,
    #[tyle(default = None)]
    abi: Option<String>,
    #[tyle(default = None)]
    target: Option<String>,
    #[tyle(default = None)]
    profile: Option<String>,
    #[tyle(default = None)]
    cross: Option<bool>,
    #[tyle(default = None)]
    zig: Option<bool>,
}

impl ConfigValues {
    fn lower(self, ctx: &BuildContext) -> Result<Kind> {
        let mut matches = true;
        let mut values = BTreeMap::new();
        for (name, value, actual) in [
            ("os", self.os, Some(ctx.target_os.as_str())),
            ("arch", self.arch, Some(ctx.target_arch.as_str())),
            ("abi", self.abi, Some(ctx.target_abi.as_str())),
            (
                "target",
                self.target,
                ctx.cross.then_some(ctx.target.as_str()),
            ),
            (
                "profile",
                self.profile,
                Some(if ctx.release { "release" } else { "debug" }),
            ),
        ] {
            if let Some(value) = value {
                matches &= actual == Some(value.as_str());
                values.insert(name.into(), graph::Setting::Text(value));
            }
        }
        for (name, value, actual) in [("cross", self.cross, ctx.cross), ("zig", self.zig, ctx.zig)]
        {
            if let Some(value) = value {
                matches &= value == actual;
                values.insert(name.into(), graph::Setting::Flag(value));
            }
        }
        ensure!(!values.is_empty(), "empty config setting");
        Ok(Kind::ConfigSetting { values, matches })
    }
}
