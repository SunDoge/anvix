use super::*;
use allocative::Allocative;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
pub struct Rule {
    pub name: String,
    #[serde(default)]
    pub srcs: Vec<String>,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cc {
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub link_flags: Vec<String>,
    #[serde(default)]
    pub hdrs: Vec<String>,
    #[serde(default)]
    pub includes: Vec<String>,
    #[serde(default)]
    pub public_includes: Vec<String>,
    pub standard: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    Genrule {
        tool: String,
        args: Vec<String>,
        out: String,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    CommandTest {
        #[serde(default)]
        manual: bool,
        tool: String,
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    CargoBinary {
        manifest: Option<String>,
        bin: Option<String>,
        #[serde(default)]
        locked: bool,
    },
    CcBinary(Cc),
    CcTest(Cc),
    CcLibrary(Cc),
    CcShared(Cc),
}

impl Kind {
    pub fn is_test(&self) -> bool {
        matches!(self, Self::CcTest(_) | Self::CommandTest { .. })
    }
    pub fn cc(&self) -> Option<&Cc> {
        match self {
            Self::CcBinary(c) | Self::CcTest(c) | Self::CcLibrary(c) | Self::CcShared(c) => Some(c),
            _ => None,
        }
    }
}

pub fn valid(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
}
pub fn label(package: &str, target: &str) -> Result<String> {
    let (pkg, name) = if let Some(local) = target.strip_prefix(':') {
        (package, local)
    } else {
        target
            .strip_prefix("//")
            .and_then(|s| s.split_once(':'))
            .context("expected //package:name or :name")?
    };
    ensure!(
        (pkg.is_empty() || pkg.split('/').all(valid)) && valid(name),
        "invalid label {target}"
    );
    Ok(format!("//{pkg}:{name}"))
}

pub fn package(label: &str) -> &str {
    label[2..].split_once(':').unwrap().0
}

#[derive(Default, Serialize)]
pub struct Graph {
    #[serde(skip)]
    pub compiler: String,
    pub roots: Vec<String>,
    pub nodes: BTreeMap<String, Rule>,
}

struct Loader<'a> {
    ts: &'a Path,
    compiler: String,
    packages: BTreeSet<String>,
    declarations: BTreeMap<String, Rule>,
    graph: Graph,
    stack: Vec<String>,
}

impl Loader<'_> {
    fn load(&mut self, pkg: &str) -> Result<()> {
        if !self.packages.insert(pkg.to_owned()) {
            return Ok(());
        }
        let rules = frontend::load(Path::new(pkg), self.ts, &self.compiler)
            .with_context(|| format!("loading //{pkg}:BUILD.ts"))?;
        for mut rule in rules {
            ensure!(rule.name != "all", "target name 'all' is reserved");
            let name = label(pkg, &format!(":{}", rule.name))?;
            for dep in &mut rule.deps {
                *dep = label(pkg, dep)?;
            }
            for file in &rule.srcs {
                safe(file)?;
            }
            if let Some(cc) = rule.kind.cc() {
                ensure!(
                    rule.srcs.iter().collect::<BTreeSet<_>>().len() == rule.srcs.len(),
                    "duplicate source in {name}"
                );
                for file in cc
                    .hdrs
                    .iter()
                    .chain(&cc.includes)
                    .chain(&cc.public_includes)
                {
                    if file != "." {
                        safe(file)?;
                    }
                }
                ensure!(
                    !rule.srcs.is_empty() || !rule.deps.is_empty(),
                    "{name} needs sources"
                );
            }
            match &rule.kind {
                Kind::Genrule { out, .. } => safe(out)?,
                Kind::CargoBinary { manifest, bin, .. } => {
                    if let Some(m) = manifest {
                        safe(m)?;
                    }
                    if let Some(b) = bin {
                        ensure!(valid(b), "invalid Cargo binary {b}");
                    }
                }
                _ => (),
            }
            ensure!(
                self.declarations.insert(name.clone(), rule).is_none(),
                "duplicate target {name}"
            );
        }
        Ok(())
    }

    fn visit(&mut self, name: &str) -> Result<()> {
        if self.graph.nodes.contains_key(name) {
            return Ok(());
        }
        ensure!(
            !self.stack.iter().any(|n| n == name),
            "dependency cycle: {} -> {name}",
            self.stack.join(" -> ")
        );
        self.load(package(name))?;
        let rule = self
            .declarations
            .get(name)
            .with_context(|| format!("unknown target {name}"))?
            .clone();
        self.stack.push(name.into());
        for dep in &rule.deps {
            self.visit(dep)?;
            ensure!(
                !matches!(self.graph.nodes[dep].kind, Kind::CommandTest { .. }),
                "test command {dep} does not produce a dependency artifact"
            );
        }
        self.stack.pop();
        self.graph.nodes.insert(name.into(), rule);
        Ok(())
    }
}

fn collect_packages(dir: &Path, requests: &mut Vec<String>) -> Result<()> {
    if dir.join("BUILD.ts").is_file() {
        let path = dir
            .strip_prefix(".")?
            .to_str()
            .context("non-UTF8 package")?;
        requests.push(format!("//{path}:all"));
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type()?.is_dir()
            && !entry.path().join(".anvixroot").exists()
            && !name.starts_with('.')
            && !matches!(name.as_ref(), "node_modules" | "target")
        {
            collect_packages(&entry.path(), requests)?;
        }
    }
    Ok(())
}

impl Graph {
    pub fn load(ts: &Path, requests: &[String], op: &str) -> Result<Self> {
        let tests = op == "test";
        let mut loader = Loader {
            ts,
            compiler: toolchain::fingerprint(ts)?,
            packages: Default::default(),
            declarations: Default::default(),
            graph: Self::default(),
            stack: vec![],
        };
        let mut expanded = vec![];
        for request in requests {
            if request == "//..." {
                collect_packages(Path::new("."), &mut expanded)?;
                expanded.sort();
            } else {
                expanded.push(request.clone());
            }
        }
        for request in &expanded {
            if let Some(pkg) = request.strip_suffix(":all") {
                let pkg = pkg
                    .strip_prefix("//")
                    .or_else(|| pkg.is_empty().then_some(""))
                    .context("expected //package:all")?;
                label(pkg, ":all")?;
                loader.load(pkg)?;
                for (name, rule) in &loader.declarations {
                    let selected = match op {
                        "test" => {
                            rule.kind.is_test()
                                && !matches!(rule.kind, Kind::CommandTest { manual: true, .. })
                        }
                        "build" | "watch" | "compdb" => {
                            !matches!(rule.kind, Kind::CommandTest { .. })
                        }
                        _ => true,
                    };
                    if package(name) == pkg && selected {
                        loader.graph.roots.push(name.clone());
                    }
                }
            } else {
                loader.graph.roots.push(label("", request)?);
            }
        }
        let mut seen = BTreeSet::new();
        loader.graph.roots.retain(|name| seen.insert(name.clone()));
        ensure!(!loader.graph.roots.is_empty(), "no matching targets");
        for name in loader.graph.roots.clone() {
            loader.visit(&name)?;
            ensure!(
                !tests || loader.graph.nodes[&name].kind.is_test(),
                "{name} is not a test"
            );
        }
        loader.graph.compiler = loader.compiler;
        Ok(loader.graph)
    }
}
