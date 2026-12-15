//! Read target imports as data. Only declared SDKs can supply runtime libraries.
use super::*;
use std::collections::{BTreeSet, VecDeque};

pub const TOOL: &str = "anvix:app";

#[derive(Deserialize)]
struct Group {
    id: String,
    directory: String,
    patterns: Vec<String>,
    required: bool,
}
#[derive(Deserialize)]
struct Policy {
    os: String,
    executable: String,
    groups: Vec<Group>,
    system: Vec<String>,
    exclude: Vec<String>,
    strict: bool,
    pinned: bool,
}

fn parse(args: &[String]) -> Result<Policy> {
    let [spec] = args else {
        bail!("expected one app specification")
    };
    Ok(serde_json::from_str(spec)?)
}
fn filename(name: &str) -> Result<()> {
    safe(name)?;
    ensure!(
        !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control),
        "invalid runtime filename {name:?}"
    );
    Ok(())
}
pub fn validate(args: &[String], out: &str, count: usize) -> Result<()> {
    let p = parse(args)?;
    ensure!(
        out == "app/.ready" && count == 1 + p.groups.len() + usize::from(p.pinned),
        "invalid app output or dependencies"
    );
    ensure!(
        matches!(p.os.as_str(), "linux" | "macos" | "windows"),
        "unsupported app platform"
    );
    filename(&p.executable)?;
    for g in &p.groups {
        ensure!(
            !g.patterns.is_empty() && !g.id.is_empty(),
            "empty library group {}",
            g.id
        );
        if g.directory != "." {
            safe(&g.directory)?;
            ensure!(!g.directory.contains(['\\', ':']), "invalid SDK directory");
        }
    }
    for pattern in p
        .groups
        .iter()
        .flat_map(|g| &g.patterns)
        .chain(&p.system)
        .chain(&p.exclude)
    {
        filename(pattern)?;
        glob::Pattern::new(pattern)?;
    }
    Ok(())
}

pub fn backend(args: &[String]) -> Result<(PathBuf, String)> {
    let p = parse(args)?;
    let digest = toolchain::compiler_fingerprint()?;
    if p.pinned || p.groups.is_empty() || p.os == "windows" {
        return Ok((PathBuf::new(), digest));
    }
    let exe = find(if p.os == "linux" {
        "patchelf"
    } else {
        "install_name_tool"
    })?;
    let fingerprint = key((digest, hash(&exe)?))?;
    Ok((exe, fingerprint))
}

#[derive(Debug, PartialEq)]
struct Abi(&'static str, u32, bool, bool);
struct Binary {
    abi: Abi,
    imports: Vec<String>,
    paths: Vec<String>,
}
fn read(path: &Path) -> Result<Binary> {
    use goblin::{Object, mach::Mach};
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let (abi, imports, paths) =
        match Object::parse(&bytes).with_context(|| format!("parse {}", path.display()))? {
            Object::Elf(e) => (
                Abi("linux", e.header.e_machine.into(), e.is_64, e.little_endian),
                e.libraries,
                [e.rpaths, e.runpaths].concat(),
            ),
            Object::PE(p) => (
                Abi(
                    "windows",
                    p.header.coff_header.machine.into(),
                    p.is_64,
                    true,
                ),
                p.libraries,
                vec![],
            ),
            Object::Mach(Mach::Binary(m)) => (
                Abi("macos", m.header.cputype, m.is_64, m.little_endian),
                m.libs.into_iter().skip(1).collect(),
                m.rpaths,
            ),
            _ => bail!(
                "expected an ELF, PE or single-architecture Mach-O binary: {}",
                path.display()
            ),
        };
    Ok(Binary {
        abi,
        imports: imports.into_iter().map(String::from).collect(),
        paths: paths.into_iter().map(String::from).collect(),
    })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Library {
    name: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sdk: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    required_by: BTreeSet<String>,
}
#[derive(Serialize, Deserialize)]
struct Report {
    binary: String,
    libraries: Vec<Library>,
}

impl Policy {
    fn classify(&self, name: &str) -> Result<(&'static str, Option<usize>)> {
        let matches = |pattern: &String| {
            glob::Pattern::new(pattern)
                .expect("validated pattern")
                .matches_with(
                    name,
                    glob::MatchOptions {
                        case_sensitive: self.os != "windows",
                        ..Default::default()
                    },
                )
        };
        let mut choices = Vec::new();
        if self.system.iter().any(matches) {
            choices.push(("system", None));
        }
        if self.exclude.iter().any(matches) {
            choices.push(("excluded", None));
        }
        for (i, g) in self.groups.iter().enumerate() {
            if g.patterns.iter().any(matches) {
                choices.push(("bundled", Some(i)));
            }
        }
        ensure!(
            choices.len() <= 1,
            "conflicting library policies for {name}"
        );
        ensure!(
            !choices.is_empty() || !self.strict,
            "unclassified library {name}"
        );
        Ok(choices.pop().unwrap_or(("unclassified", None)))
    }
    fn normalize(&self, name: &str) -> String {
        if self.os == "windows" {
            name.to_ascii_lowercase()
        } else {
            name.to_owned()
        }
    }
}

fn copy(src: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest.parent().unwrap())?;
    ensure!(
        !dest.exists(),
        "duplicate runtime destination {}",
        dest.display()
    );
    fs::copy(src, dest)?;
    platform::set_mode(&fs::File::open(dest)?, 0o755)?;
    Ok(())
}
fn sdk_file(marker: &Path, dir: &str, name: &str, windows: bool) -> Result<PathBuf> {
    let root = marker
        .parent()
        .context("missing SDK root")?
        .canonicalize()?;
    let directory = root.join(dir).canonicalize()?;
    ensure!(directory.starts_with(&root), "SDK directory escapes root");
    let mut file = directory.join(name);
    if windows && !file.exists() {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
            {
                ensure!(!file.exists(), "ambiguous DLL {name}");
                file = path;
            }
        }
    }
    let file = file.canonicalize()?;
    ensure!(
        file.starts_with(root) && file.is_file(),
        "invalid SDK library {name}"
    );
    Ok(file)
}
pub fn build(args: &[String], deps: &[PathBuf], tool: &Path, dest: &Path) -> Result<()> {
    let p = parse(args)?;
    let root = dest.parent().unwrap();
    let windows = p.os == "windows";
    let mac = p.os == "macos";
    let (binary, lib) = match p.os.as_str() {
        "linux" => (format!("bin/{}", p.executable), "lib"),
        "macos" => (format!("MacOS/{}", p.executable), "Frameworks"),
        _ if p.executable.to_ascii_lowercase().ends_with(".exe") => (p.executable.clone(), ""),
        _ => (format!("{}.exe", p.executable), ""),
    };
    let patch = if p.pinned { deps.last().unwrap() } else { tool };
    copy(&deps[0], &root.join(&binary))?;
    let mut queue = VecDeque::from([binary.clone()]);
    let mut libs = BTreeMap::<String, Library>::new();
    let mut abi = None;
    while let Some(relative) = queue.pop_front() {
        let main = relative == binary;
        let path = root.join(&relative);
        let object = read(&path)?;
        ensure!(
            object.abi.0 == p.os && abi.as_ref().is_none_or(|a| a == &object.abi),
            "incompatible binary {relative}"
        );
        abi = Some(object.abi);
        let mut changes = Vec::new();
        for import in &object.imports {
            let name = if mac {
                import.rsplit('/').next().unwrap()
            } else {
                import
            };
            filename(name)?;
            let key = p.normalize(name);
            if !libs.contains_key(&key) {
                let (kind, index) = p
                    .classify(name)
                    .with_context(|| format!("required by {relative}"))?;
                let mut item = Library {
                    name: name.into(),
                    kind: kind.into(),
                    sdk: None,
                    source: None,
                    required_by: Default::default(),
                };
                if let Some(i) = index {
                    let g = &p.groups[i];
                    let src =
                        sdk_file(&deps[i + 1], &g.directory, name, windows).with_context(|| {
                            format!("{}: missing or invalid {name} required by {relative}", g.id)
                        })?;
                    let target = if windows {
                        name.into()
                    } else {
                        format!("{lib}/{name}")
                    };
                    copy(&src, &root.join(&target))?;
                    queue.push_back(target);
                    item.sdk = Some(g.id.clone());
                    item.source = Some(format!("{}/{name}", g.directory));
                }
                libs.insert(key.clone(), item);
            }
            let item = libs.get_mut(&key).unwrap();
            item.required_by.insert(relative.clone());
            if mac && item.sdk.is_some() {
                let prefix = if main {
                    "@executable_path/../Frameworks"
                } else {
                    "@loader_path"
                };
                changes.push((import, format!("{prefix}/{name}")));
            }
        }
        if mac && (!main || !changes.is_empty()) {
            let mut cmd = Command::new(patch);
            if !main {
                cmd.arg("-id").arg(format!(
                    "@rpath/{}",
                    relative.strip_prefix("Frameworks/").unwrap()
                ));
            }
            for (from, to) in &changes {
                cmd.arg("-change").arg(from).arg(to);
            }
            run(cmd.arg(&path))?;
            let staged = read(&path)?;
            ensure!(
                changes.iter().all(|(_, to)| staged.imports.contains(to)),
                "invalid install names in {relative}"
            );
        } else if p.os == "linux" && (!p.groups.is_empty() || p.pinned) {
            let rpath = if main { "$ORIGIN/../lib" } else { "$ORIGIN" };
            run(Command::new(patch).args(["--set-rpath", rpath]).arg(&path))?;
            let staged = read(&path)?;
            ensure!(
                staged.paths == [rpath] && staged.imports == object.imports,
                "invalid relocated ELF {relative}"
            );
        }
    }
    for group in p.groups.iter().filter(|g| g.required) {
        for pattern in &group.patterns {
            let matcher = glob::Pattern::new(&p.normalize(pattern))?;
            ensure!(
                libs.iter()
                    .any(|(name, item)| item.sdk.as_ref() == Some(&group.id)
                        && matcher.matches(name)),
                "{}: missing required import {pattern}",
                group.id
            );
        }
    }
    let report = Report {
        binary,
        libraries: libs.into_values().collect(),
    };
    fs::write(
        root.join("libraries.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    fs::write(dest, [])?;
    Ok(())
}

pub fn inspect(analysis: cli::Analysis, json: bool) -> Result<()> {
    let cli::Analysis {
        mut selection,
        cross,
    } = analysis;
    if let Some(dir) = selection.targets.first()
        && !dir.starts_with(':')
        && !dir.starts_with("//")
        && Path::new(dir).is_dir()
    {
        env::set_current_dir(selection.targets.remove(0))?;
    }
    scheduler::select(selection.jobs)?;
    ensure!(selection.targets.len() == 1, "inspect expects one target");
    if graph::valid(&selection.targets[0]) {
        selection.targets[0].insert(0, ':');
    }
    let release = selection.release || !selection.debug;
    let scope = affected::Scope {
        filter: selection.filter,
        since: selection
            .since
            .or_else(|| selection.affected.then(|| "HEAD".into())),
    };
    let cross = cross.target.map(|target| Cross {
        target,
        zig: cross.zig,
    });
    fs::create_dir_all(".anvix")?;
    let (_lock, _index) = workspace()?;
    let session = trace::Session::start("inspect", &selection.targets, release, false, false);
    let graph = graph::Graph::selected(
        &selection.targets,
        "inspect",
        cross.as_ref(),
        &scope,
        release,
    )?;
    let node = &graph.nodes[graph.actual(&graph.roots[0])];
    let products = scheduler::runtime()?.block_on(async {
        engine::Engine::new()
            .await
            .build(&graph, release, false)
            .await
    })?;
    let path = &products[0].path;
    let report = if node.kind.is_app() {
        serde_json::from_slice(&fs::read(path.with_file_name("libraries.json"))?)?
    } else {
        let binary = path.file_name().unwrap().to_string_lossy().into_owned();
        let libraries = read(path)?
            .imports
            .into_iter()
            .map(|name| Library {
                name,
                kind: "unclassified".into(),
                sdk: None,
                source: None,
                required_by: BTreeSet::from([binary.clone()]),
            })
            .collect();
        Report { binary, libraries }
    };
    if json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        println!("{}", report.binary);
        for item in report.libraries {
            println!(
                "{:13} {} {} <- {}",
                item.kind,
                item.name,
                item.sdk.unwrap_or_default(),
                item.required_by.into_iter().collect::<Vec<_>>().join(", ")
            );
        }
    }
    session.finish();
    Ok(())
}
