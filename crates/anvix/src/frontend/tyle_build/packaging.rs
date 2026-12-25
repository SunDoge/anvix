use super::*;

#[derive(Tyle)]
pub(super) struct LibraryBundle<'a> {
    pub(super) id: &'a str,
    pub(super) sdk: &'a str,
    #[tyle(default = None)]
    pub(super) directory: Option<&'a str>,
    pub(super) patterns: Vec<&'a str>,
    #[tyle(default = false)]
    pub(super) required: bool,
    #[tyle(default = [])]
    plugins: Vec<PluginGroup<'a>>,
    #[tyle(default = [])]
    licenses: Vec<&'a str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppGroup<'a> {
    pub(super) id: &'a str,
    pub(super) directory: &'a str,
    pub(super) patterns: Vec<&'a str>,
    pub(super) required: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    plugins: BTreeMap<&'a str, Vec<&'a str>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    licenses: Vec<&'a str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppPolicy<'a> {
    pub(super) os: &'static str,
    pub(super) executable: &'a str,
    pub(super) groups: Vec<AppGroup<'a>>,
    pub(super) system: Vec<&'a str>,
    pub(super) exclude: Vec<&'a str>,
    pub(super) strict: bool,
    pub(super) pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) max_glibc: Option<&'a str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Layout<'a> {
    format: &'a str,
    arch: &'a str,
    paths: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tree_prefix: Option<&'a str>,
    #[serde(flatten)]
    metadata: Metadata<'a>,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum Metadata<'a> {
    Msi(distribution::Msi),
    Nsis {
        defines: BTreeMap<String, String>,
    },
    Mac {
        app: distribution::MacApp,
    },
    Bundle {
        product: String,
    },
    Archive {
        #[serde(skip_serializing_if = "Option::is_none")]
        windows: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        prefix: Option<&'a str>,
    },
    Deb {
        package: &'a str,
        version: &'a str,
        maintainer: &'a str,
        description: &'a str,
        depends: Vec<&'a str>,
    },
}

pub(super) struct Package<'a> {
    pub(super) name: &'a str,
    pub(super) out: &'a str,
    pub(super) format: &'a str,
    pub(super) files: Vec<ArchiveFile<'a>>,
    pub(super) tree: Option<&'a str>,
    pub(super) tree_prefix: Option<&'a str>,
    pub(super) metadata: Metadata<'a>,
}

impl<'a> Package<'a> {
    pub(super) fn lower(mut self, arch: &str) -> Result<RuleParts<'a>> {
        let bundle = self.format == "bundle";
        let extension = if self.format == "nsis" {
            "exe"
        } else {
            self.format
        };
        ensure!(
            if bundle {
                self.out == "bundle/.ready"
            } else {
                !self.out.contains(['/', '\\', '\r', '\n'])
                    && self.out.ends_with(&format!(".{extension}"))
            },
            "expected a .{extension} package filename"
        );
        ensure!(
            !self.files.is_empty() || self.tree.is_some(),
            "empty package {}",
            self.name
        );
        ensure!(
            self.tree_prefix.is_none() || self.tree.is_some(),
            "tree_prefix requires a tree"
        );
        self.files.sort_by(|a, b| a.path.cmp(b.path));
        ensure!(
            !self.files.windows(2).any(|w| w[0].path == w[1].path),
            "duplicate archive path in {}",
            self.name
        );
        let (paths, mut srcs): (Vec<_>, Vec<_>) = self
            .files
            .into_iter()
            .map(|file| (file.path, file.source.to_owned()))
            .unzip();
        srcs.extend(self.tree.map(str::to_owned));
        let spec = serde_json::to_string(&Layout {
            format: self.format,
            arch,
            paths,
            tree_prefix: self.tree_prefix,
            metadata: self.metadata,
        })?;
        Ok((
            self.name,
            srcs,
            vec![],
            Kind::Genrule {
                tool: if bundle {
                    archive::BUNDLE
                } else {
                    archive::TOOL
                }
                .into(),
                args: vec![spec].into(),
                out: self.out.into(),
                env: Default::default(),
                publish: vec![],
                package: false,
            },
        ))
    }
}

#[derive(Tyle)]
pub(super) struct PluginGroup<'a> {
    directory: &'a str,
    patterns: Vec<&'a str>,
}

#[derive(Tyle)]
pub(super) enum AppPlatform<'a> {
    Linux {
        patchelf: Option<Artifact<'a>>,
        max_glibc: Option<&'a str>,
    },
    Macos {
        install_name_tool: Option<Artifact<'a>>,
    },
    Windows,
}

#[derive(Tyle)]
pub(super) struct AppLibraries<'a> {
    #[tyle(default = [])]
    pub(super) bundle: Vec<LibraryBundle<'a>>,
    #[tyle(default = [])]
    pub(super) system: Vec<&'a str>,
    #[tyle(default = [])]
    pub(super) exclude: Vec<&'a str>,
    #[tyle(default = true)]
    pub(super) strict: bool,
}

impl<'a> AppLibraries<'a> {
    pub(super) fn lower(
        self,
        name: &'a str,
        binary: String,
        executable: &'a str,
        platform: AppPlatform<'a>,
        target: &str,
    ) -> Result<RuleParts<'a>> {
        let (os, patch, max_glibc) = match platform {
            AppPlatform::Linux {
                patchelf,
                max_glibc,
            } => ("linux", patchelf, max_glibc),
            AppPlatform::Macos { install_name_tool } => ("macos", install_name_tool, None),
            AppPlatform::Windows => ("windows", None, None),
        };
        ensure!(os == target, "{name} requires a {os} target");
        let mut bundle = self.bundle;
        bundle.sort_by_key(|g| g.id);
        ensure!(
            !bundle.windows(2).any(|w| w[0].id == w[1].id),
            "duplicate library bundle in {name}"
        );
        let mut deps = vec![binary];
        let mut groups = vec![];
        for group in bundle {
            deps.push(group.sdk.into());
            let mut plugins = BTreeMap::new();
            for p in group.plugins {
                ensure!(
                    plugins.insert(p.directory, p.patterns).is_none(),
                    "duplicate plugin directory in {name}"
                );
            }
            groups.push(AppGroup {
                id: group.id,
                directory: group
                    .directory
                    .unwrap_or(if os == "windows" { "bin" } else { "lib" }),
                patterns: group.patterns,
                required: group.required,
                plugins,
                licenses: group.licenses,
            });
        }
        let pinned = patch.is_some();
        deps.extend(patch.map(|p| p.label().into_owned()));
        let spec = serde_json::to_string(&AppPolicy {
            os,
            executable,
            groups,
            system: self.system,
            exclude: self.exclude,
            strict: self.strict,
            pinned,
            max_glibc,
        })?;
        Ok((
            name,
            vec![],
            deps,
            distribution::builtin(runtime_libs::TOOL, "app/.ready", vec![spec]),
        ))
    }
}
