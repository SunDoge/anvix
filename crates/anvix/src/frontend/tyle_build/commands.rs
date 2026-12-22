use super::*;

#[derive(Tyle)]
pub(super) enum Artifact<'a> {
    Local(&'a str),
    Label(&'a str),
}

impl<'a> Artifact<'a> {
    pub(super) fn label(&self) -> std::borrow::Cow<'a, str> {
        match *self {
            Self::Local(name) => format!(":{name}").into(),
            Self::Label(label) => label.into(),
        }
    }

    fn matches(&self, label: &str) -> bool {
        match *self {
            Self::Local(name) => label.strip_prefix(':') == Some(name),
            Self::Label(expected) => label == expected,
        }
    }
}

#[derive(Tyle)]
pub(super) enum Arg<'a> {
    Literal(&'a str),
    Input(Artifact<'a>),
    InputSuffix {
        artifact: Artifact<'a>,
        suffix: &'a str,
    },
    Output,
    OutputWithPrefix(&'a str),
    OutputDir,
}

#[derive(Tyle)]
pub(super) struct PathEnv<'a> {
    pub(super) key: &'a str,
    pub(super) artifacts: Vec<Artifact<'a>>,
    pub(super) suffix: &'a str,
    pub(super) separator: &'a str,
}

#[derive(Tyle)]
pub(super) struct Inputs<'a> {
    #[tyle(default = [])]
    pub(super) sources: Vec<String>,
    #[tyle(default = [])]
    pub(super) deps: Vec<Artifact<'a>>,
    #[tyle(default = [])]
    pub(super) env: Vec<EnvVar<'a>>,
    #[tyle(default = [])]
    pub(super) paths: Vec<PathEnv<'a>>,
    #[tyle(default = [])]
    pub(super) after: Vec<String>,
    #[tyle(default = None)]
    pub(super) visibility: Option<Vec<String>>,
}

#[derive(Tyle)]
pub(super) struct GenOptions<'a> {
    pub(super) inputs: Inputs<'a>,
    #[tyle(default = [])]
    pub(super) publish: Vec<String>,
    #[tyle(default = false)]
    pub(super) package: bool,
}

#[derive(Tyle)]
pub(super) struct CargoOptions<'a> {
    pub(super) inputs: Inputs<'a>,
    #[tyle(default = false)]
    pub(super) locked: bool,
    pub(super) builder: CargoBuilder<'a>,
    #[tyle(default = None)]
    pub(super) native: Option<providers::NativeInputs<'a>>,
    #[tyle(default = None)]
    pub(super) freshness: Option<CargoFreshness>,
    #[tyle(default = None)]
    pub(super) manifest: Option<String>,
    #[tyle(default = [])]
    pub(super) external_sources: Vec<String>,
    #[tyle(default = [])]
    pub(super) features: Vec<String>,
    #[tyle(default = false)]
    pub(super) all_features: bool,
    #[tyle(default = false)]
    pub(super) no_default_features: bool,
    #[tyle(default = None)]
    pub(super) target: Option<String>,
    #[tyle(default = None)]
    pub(super) profile: Option<String>,
}

pub(super) struct LoweredInputs {
    pub(super) sources: Vec<String>,
    pub(super) deps: Vec<String>,
    pub(super) args: Vec<String>,
    pub(super) env: BTreeMap<String, String>,
}

impl Inputs<'_> {
    pub(super) fn lower(
        self,
        name: &str,
        args: Vec<Arg<'_>>,
        output: bool,
        attrs: &mut providers::Attributes,
    ) -> Result<LoweredInputs> {
        attrs.after = self.after;
        attrs.visibility = self.visibility;
        let mut deps: Vec<_> = self
            .deps
            .into_iter()
            .map(|artifact| artifact.label().into_owned())
            .collect();
        fn reference(deps: &mut Vec<String>, artifact: Artifact<'_>) -> String {
            let index = deps.len();
            deps.push(artifact.label().into_owned());
            format!("{{dep:{index}}}")
        }
        let args = args
            .into_iter()
            .map(|arg| match arg {
                Arg::Literal(text) | Arg::OutputWithPrefix(text) => {
                    ensure!(
                        !["{dep:", "{depdir:", "{out}", "{dir}"]
                            .iter()
                            .any(|pattern| text.contains(pattern)),
                        "use typed arguments for output and artifact references in {name}"
                    );
                    if matches!(arg, Arg::OutputWithPrefix(_)) {
                        ensure!(output, "{name} does not declare an output");
                        Ok(format!("{text}{{out}}"))
                    } else {
                        Ok(text.to_owned())
                    }
                }
                Arg::Input(artifact) => Ok(reference(&mut deps, artifact)),
                Arg::InputSuffix { artifact, suffix } => {
                    let existing = deps.iter().position(|label| artifact.matches(label));
                    let reference = existing.map_or_else(
                        || reference(&mut deps, artifact),
                        |i| format!("{{dep:{i}}}"),
                    );
                    Ok(reference + suffix)
                }
                Arg::Output if output => Ok("{out}".to_owned()),
                Arg::OutputDir if output => Ok("{dir}".to_owned()),
                Arg::Output | Arg::OutputDir => bail!("{name} does not declare an output"),
            })
            .collect::<Result<_>>()?;
        let mut env = environment(name, self.env)?;
        for paths in self.paths {
            let parts = paths
                .artifacts
                .into_iter()
                .map(|artifact| {
                    let index = deps
                        .iter()
                        .position(|label| artifact.matches(label))
                        .with_context(|| {
                            format!(
                                "{} references undeclared artifact {} in {name}",
                                paths.key,
                                artifact.label()
                            )
                        })?;
                    Ok(format!("{{depdir:{index}}}{}", paths.suffix))
                })
                .collect::<Result<Vec<_>>>()?;
            insert_env(name, &mut env, paths.key, parts.join(paths.separator))?;
        }
        Ok(LoweredInputs {
            sources: self.sources,
            deps,
            args,
            env,
        })
    }
}

impl CargoOptions<'_> {
    pub(super) fn lower(
        self,
        name: &str,
        package: Option<&str>,
        bin: Option<&str>,
        attrs: &mut providers::Attributes,
    ) -> Result<(Vec<String>, Vec<String>, cargo::Options)> {
        let inputs = self.inputs.lower(name, vec![], false, attrs)?;
        attrs.native = self.native.map(providers::NativeInputs::lower);
        let mut options = cargo_options(
            package,
            bin,
            self.locked,
            self.builder,
            self.freshness,
            inputs.env,
        )?;
        ensure!(
            self.target.is_none() || options.target.is_none(),
            "conflicting Cargo target and Zig toolchain"
        );
        options.target = options.target.or(self.target);
        options.features = self.features;
        options.all_features = self.all_features;
        options.no_default_features = self.no_default_features;
        options.profile = self.profile;
        options.manifest = self.manifest;
        options.external_sources = self.external_sources;
        Ok((inputs.sources, inputs.deps, options))
    }
}
