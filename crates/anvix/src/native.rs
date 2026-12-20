//! Native SDKs are immutable artifact trees. Only their labels and relative
//! paths enter the graph; bind absolute paths after dependencies are built.
use super::*;
use allocative::Allocative;
use graph::{Graph, Kind, Rule};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Spec {
    pub(crate) sysroot: Option<Sysroot>,
    #[serde(default)]
    pub(crate) libraries: Vec<Library>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RootKind {
    Sysroot,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Sysroot {
    pub(crate) kind: RootKind,
    pub(crate) sdk: String,
    pub(crate) directory: Option<String>,
    #[serde(default)]
    pub(crate) include_dirs: Vec<String>,
    #[serde(default)]
    pub(crate) library_dirs: Vec<String>,
    pub(crate) pkg_config_dirs: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Library {
    pub(crate) sdk: String,
    pub(crate) linkage: Linkage,
    #[serde(default)]
    pub(crate) files: Vec<String>,
    #[serde(default)]
    pub(crate) link_flags: Vec<String>,
    #[serde(default)]
    pub(crate) includes: Vec<String>,
    #[serde(default)]
    pub(crate) library_dirs: Vec<String>,
    #[serde(default)]
    pub(crate) pkg_config_dirs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) deps: Vec<Library>,
}

#[derive(tyle::Tyle, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Linkage {
    Sdk,
    Import,
    Headers,
    Static,
    Shared,
}

fn relative(path: &str) -> Result<()> {
    if path != "." {
        safe(path)?;
    }
    ensure!(
        !path.contains(['\\', ':', '\0']),
        "invalid native SDK path {path}"
    );
    Ok(())
}

impl Spec {
    pub fn labels(&mut self) -> impl Iterator<Item = &mut String> {
        self.sysroot
            .iter_mut()
            .map(|s| &mut s.sdk)
            .chain(self.libraries.iter_mut().map(|l| &mut l.sdk))
    }

    pub fn prepare(&mut self, pkg: &str, deps: &mut Vec<String>) -> Result<()> {
        if let Some(root) = &self.sysroot {
            for p in root
                .directory
                .iter()
                .chain(&root.include_dirs)
                .chain(&root.library_dirs)
                .chain(root.pkg_config_dirs.iter().flatten())
            {
                relative(p)?;
            }
        }
        // Preserve repetitions: a static archive may need to be scanned again
        // when two independent consumers share a provider.
        let mut pending = std::mem::take(&mut self.libraries);
        pending.reverse();
        while let Some(mut lib) = pending.pop() {
            pending.extend(lib.deps.drain(..).rev());
            for path in lib
                .includes
                .iter()
                .chain(&lib.library_dirs)
                .chain(&lib.pkg_config_dirs)
                .chain(&lib.files)
            {
                relative(path)?;
            }
            ensure!(
                match lib.linkage {
                    Linkage::Sdk => lib.files.iter().all(|p| p.ends_with(".a")
                        || p.ends_with(".lib")
                        || p.ends_with(".so")
                        || p.ends_with(".dylib")
                        || p.contains(".so.")),
                    Linkage::Import =>
                        !lib.files.is_empty()
                            && lib
                                .files
                                .iter()
                                .all(|p| p.ends_with(".lib") || p.ends_with(".dll.a")),
                    Linkage::Headers => lib.files.is_empty() && !lib.includes.is_empty(),
                    Linkage::Static =>
                        !lib.files.is_empty()
                            && lib
                                .files
                                .iter()
                                .all(|p| p.ends_with(".a") || p.ends_with(".lib")),
                    Linkage::Shared =>
                        !lib.files.is_empty()
                            && lib.files.iter().all(|p| {
                                let base = p.rsplit('/').next().unwrap();
                                base.ends_with(".so")
                                    || base.ends_with(".dylib")
                                    || base
                                        .split_once(".so.")
                                        .is_some_and(|(_, suffix)| !suffix.is_empty())
                            }),
                },
                "invalid {:?} library files for {}",
                lib.linkage,
                lib.sdk
            );
            self.libraries.push(lib);
        }
        for sdk in self.labels() {
            *sdk = graph::label(pkg, sdk)?;
            if !deps.contains(sdk) {
                deps.push(sdk.clone());
            }
        }
        Ok(())
    }
}

// Static archives don't perform a final link. Pass their SDK requirements
// on to the actual linking action, including a Cargo binary.
pub fn resolve(rule: &mut Rule, graph: &Graph) -> Result<()> {
    let mut spec = rule.native.take();
    if rule.kind.cc().is_some() || matches!(rule.kind, Kind::CargoBinary(_) | Kind::CargoLibrary(_))
    {
        for dep in &rule.deps {
            let node = &graph.nodes[dep];
            if let Kind::CcLibrary(_) = node.kind
                && let Some(other) = &node.native
            {
                let inputs = spec.get_or_insert_default();
                inputs.libraries.extend_from_slice(&other.libraries);
            }
        }
    }
    if let Some(inputs) = &mut spec {
        for sdk in inputs.labels() {
            *sdk = graph.actual(sdk).to_owned();
            if !rule.deps.contains(sdk) {
                rule.deps.push(sdk.clone());
            }
        }
    }
    rule.native = spec;
    Ok(())
}

#[derive(Default)]
pub struct Bound {
    pub compile: Vec<String>,
    pub link: Vec<String>,
    files: Vec<PathBuf>,
    pub trailing: Vec<String>,
    pub markers: Vec<PathBuf>,
    pub root: Option<PathBuf>,
    pkg_dirs: Vec<PathBuf>,
    include_dirs: Vec<PathBuf>,
    library_dirs: Vec<PathBuf>,
    windows: bool,
    root_pkg_dirs: Vec<PathBuf>,
}

impl Bound {
    pub fn bind(rule: &Rule, labels: &[String], deps: &[PathBuf]) -> Result<Self> {
        let mut out = Self::default();
        let Some(spec) = &rule.native else {
            return Ok(out);
        };
        let triple = rule
            .cross
            .as_ref()
            .map(|c| c.target.as_str())
            .or_else(|| rule.kind.cargo().and_then(|o| o.target.as_deref()));
        out.windows = triple.map_or(cfg!(windows), |t| t.contains("-windows-"));
        let msvc = triple.map_or(cfg!(target_env = "msvc"), |t| t.ends_with("-msvc"));
        let mut prefix = |sdk: &str| -> Result<PathBuf> {
            let i = labels
                .iter()
                .position(|label| label == sdk)
                .with_context(|| format!("missing native dependency {sdk}"))?;
            let path = deps.get(i).context("missing native SDK artifact")?;
            out.markers.push(path.clone());
            Ok(path
                .parent()
                .context("native artifact has no parent")?
                .to_owned())
        };
        let dir = |base: &Path, p: &str| -> Result<PathBuf> {
            let path = base.join(p);
            ensure!(path.is_dir(), "missing native directory {}", path.display());
            Ok(path)
        };
        if let Some(root) = &spec.sysroot {
            let base = prefix(&root.sdk)?;
            let path = match &root.directory {
                Some(p) => dir(&base, p)?,
                None => base,
            };
            let flag = format!("--sysroot={}", path.display());
            out.compile.push(flag.clone());
            out.link.push(flag);
            for p in &root.include_dirs {
                out.compile
                    .push(format!("-idirafter{}", dir(&path, p)?.display()));
            }
            for p in &root.library_dirs {
                let full = dir(&path, p)?;
                // Zig rebases absolute -L flags under --sysroot. GCC and
                // Clang take ordinary absolute search directories literally.
                if rule.cross.as_ref().is_some_and(|c| c.zig) {
                    out.link.push(format!("-L/{p}"));
                } else {
                    out.link.push(format!("-L{}", full.display()));
                }
            }
            out.root_pkg_dirs = match &root.pkg_config_dirs {
                Some(dirs) => dirs.iter().map(|p| dir(&path, p)).collect::<Result<_>>()?,
                None => ["usr/lib/pkgconfig", "usr/share/pkgconfig"]
                    .map(|p| path.join(p))
                    .into(),
            };
            out.root = Some(path);
        }
        for lib in &spec.libraries {
            let base = prefix(&lib.sdk)?;
            for p in &lib.includes {
                let path = dir(&base, p)?;
                out.compile.push(format!("-I{}", path.display()));
                out.include_dirs.push(path);
            }
            for p in &lib.library_dirs {
                let path = dir(&base, p)?;
                out.link.push(format!(
                    "{}{}",
                    if msvc { "/LIBPATH:" } else { "-L" },
                    path.display()
                ));
                out.library_dirs.push(path);
            }
            for p in &lib.pkg_config_dirs {
                out.pkg_dirs.push(dir(&base, p)?);
            }
            out.trailing.extend_from_slice(&lib.link_flags);
            for p in &lib.files {
                let file = base.join(p);
                ensure!(
                    file.is_file(),
                    "missing {:?} library {} from {}",
                    lib.linkage,
                    p,
                    lib.sdk
                );
                out.files.push(file);
            }
        }
        Ok(out)
    }

    fn library_args(&self) -> impl Iterator<Item = String> + '_ {
        self.files
            .iter()
            .map(|p| p.display().to_string())
            .chain(self.trailing.iter().cloned())
    }

    pub fn expand(&self, arg: &str, out: &mut Vec<String>) -> bool {
        match arg {
            "{native:libs}" => out.extend(self.library_args()),
            "{native:cflags}" => out.extend_from_slice(&self.compile),
            "{native:ldflags}" => out.extend_from_slice(&self.link),
            _ => return false,
        }
        true
    }

    pub fn environment(&self, env: &mut BTreeMap<String, String>, cargo: bool) -> Result<()> {
        if self.markers.is_empty() {
            return Ok(());
        }
        let mut append = |name: &str, values: &[String]| {
            if !values.is_empty() {
                let entry = env.entry(name.to_owned()).or_default();
                for flag in values {
                    if !entry.is_empty() {
                        entry.push(' ');
                    }
                    entry.push_str(flag);
                }
            }
        };
        if cargo {
            append("TARGET_CFLAGS", &self.compile);
            append("TARGET_CXXFLAGS", &self.compile);
        } else {
            append("CFLAGS", &self.compile);
            append("CXXFLAGS", &self.compile);
            append("LDFLAGS", &self.link);
            append("LIBS", &self.library_args().collect::<Vec<_>>());
        }
        for (name, paths) in [
            ("LIBRARY_PATH", &self.library_dirs),
            ("C_INCLUDE_PATH", &self.include_dirs),
            ("CPLUS_INCLUDE_PATH", &self.include_dirs),
            ("INCLUDE", &self.include_dirs),
            ("LIB", &self.library_dirs),
        ] {
            if paths.is_empty() || (!self.windows && matches!(name, "INCLUDE" | "LIB")) {
                continue;
            }
            let prior = env
                .get(name)
                .map(std::ffi::OsString::from)
                .or_else(|| env::var_os(name));
            let joined = env::join_paths(
                paths
                    .iter()
                    .cloned()
                    .chain(prior.iter().flat_map(env::split_paths)),
            )?;
            env.insert(
                name.into(),
                joined
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("non-UTF-8 {name}"))?,
            );
        }
        if let Some(root) = &self.root {
            env.insert("PKG_CONFIG_SYSROOT_DIR".into(), root.display().to_string());
            env.insert(
                "PKG_CONFIG_LIBDIR".into(),
                env::join_paths(&self.root_pkg_dirs)?
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        if self.root.is_some() || !self.pkg_dirs.is_empty() {
            env.insert(
                "PKG_CONFIG_PATH".into(),
                env::join_paths(&self.pkg_dirs)?
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        Ok(())
    }
}

pub struct Links<'a> {
    pub files: Vec<&'a PathBuf>,
    pub flags: &'a [String],
    pub trailing: &'a [String],
    pub legacy: bool,
    pub has_sdk: bool,
}

impl Bound {
    pub fn link_inputs<'a>(&'a self, deps: &'a [PathBuf]) -> Links<'a> {
        let mut files = deps
            .iter()
            .filter(|p| {
                matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("a" | "so" | "o")
                ) && !self.markers.contains(p)
            })
            .collect::<Vec<_>>();
        let legacy = !files.is_empty();
        files.extend(&self.files);
        Links {
            files,
            flags: &self.link,
            trailing: &self.trailing,
            legacy,
            has_sdk: !self.markers.is_empty(),
        }
    }
}
