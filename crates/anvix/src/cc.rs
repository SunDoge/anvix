use super::*;
use graph::{Graph, Kind, Rule, package};
use rayon::prelude::*;
use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
};

// Add transitive libraries in linker order (consumers before providers).
pub fn resolve(rule: &mut Rule, graph: &Graph) -> Result<Vec<PathBuf>> {
    fn visit<'a>(
        label: &'a str,
        g: &'a Graph,
        seen: &mut BTreeSet<&'a str>,
        ordered: &mut Vec<String>,
    ) {
        if !seen.insert(label) {
            return;
        }
        let node = &g.nodes[label];
        if matches!(node.kind, Kind::CcLibrary(_) | Kind::CcShared(_)) {
            for dep in node.deps.iter().rev() {
                let dep = g.actual(dep);
                if matches!(g.nodes[dep].kind, Kind::CcLibrary(_) | Kind::CcShared(_)) {
                    visit(dep, g, seen, ordered);
                }
            }
        }
        ordered.push(label.into());
    }
    let archive = matches!(&rule.kind, Kind::CcLibrary(_));
    if let Kind::CcLibrary(cfg) | Kind::CcBinary(cfg) | Kind::CcShared(cfg) | Kind::CcTest(cfg) =
        &mut rule.kind
    {
        let mut names = if rule.cross.as_ref().is_some_and(|c| c.zig) {
            vec!["zig"]
        } else if rule.cross.is_some() || cfg.clang {
            vec!["clang", "clang++"]
        } else {
            vec!["gcc", "g++"]
        };
        if archive && !names.contains(&"zig") {
            names.push("ar");
        }
        for name in names {
            if let Some(path) = graph.workspace.resolve(name)? {
                cfg.tools.insert(name.to_owned(), path);
            }
        }
    }
    let mut ordered = vec![];
    let mut seen = BTreeSet::new();
    for dep in rule.deps.iter().rev() {
        visit(dep, graph, &mut seen, &mut ordered);
    }
    ordered.reverse();
    if rule.kind.cc().is_some() {
        rule.deps = ordered;
    } else {
        // Preserve positional Cargo env placeholders and ANVIX_DEP_n.
        for label in ordered {
            if !rule.deps.contains(&label) {
                rule.deps.push(label);
            }
        }
    }
    native::resolve(rule, graph)?;
    let mut includes = vec![];
    for dep in &rule.deps {
        if let Some(cc) = graph.nodes[dep].kind.cc() {
            for inc in &cc.public_includes {
                includes.push(env::current_dir()?.join(package(dep)).join(inc));
            }
        }
    }
    Ok(includes)
}

#[derive(Serialize)]
struct Unit {
    directory: PathBuf,
    file: PathBuf,
    arguments: Vec<String>,
}

fn source(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|s| s.to_str()),
        Some("c" | "cc" | "C" | "cpp" | "cxx")
    )
}

fn executable(rule: &Rule, name: &str) -> Result<PathBuf> {
    match rule.kind.cc().unwrap().tools.get(name) {
        Some(path) => Ok(path.clone()),
        None => find(name),
    }
}

// Keep preprocessing, compilation, linking and compile_commands.json on
// the same driver and target. Zig is a multi-call compiler.
fn driver(rule: &Rule, c: bool) -> Result<(PathBuf, Vec<String>)> {
    if let Some(cross) = &rule.cross {
        if cross.zig {
            return Ok((
                executable(rule, "zig")?,
                vec![
                    if c { "cc" } else { "c++" }.into(),
                    "-target".into(),
                    cross.zig_target(),
                ],
            ));
        }
        return Ok((
            executable(rule, if c { "clang" } else { "clang++" })?,
            vec![format!("--target={}", cross.target)],
        ));
    }
    let tool = match (rule.kind.cc().unwrap().clang, c) {
        (true, true) => "clang",
        (true, false) => "clang++",
        (false, true) => "gcc",
        (false, false) => "g++",
    };
    Ok((executable(rule, tool)?, vec![]))
}

fn units(
    name: &str,
    rule: &Rule,
    includes: &[PathBuf],
    deps: &[PathBuf],
    native: &native::Bound,
    release: bool,
) -> Result<Vec<Unit>> {
    let cfg = rule.kind.cc().unwrap();
    let pkg = env::current_dir()?.join(package(name));
    let mut flags: Vec<String> = if release {
        vec!["-O2".into(), "-DNDEBUG".into()]
    } else {
        vec!["-g".into(), "-O0".into()]
    };
    if matches!(rule.kind, Kind::CcLibrary(_) | Kind::CcShared(_)) {
        flags.push("-fPIC".into());
    }
    if let Some(std) = &cfg.standard {
        flags.push(format!("-std={std}"));
    }
    for inc in cfg.includes.iter().chain(&cfg.public_includes) {
        flags.push(format!("-I{inc}"));
    }
    for inc in includes {
        flags.push(format!("-I{}", inc.display()));
    }
    for path in deps {
        if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("h" | "hpp" | "hh" | "hxx")
        ) {
            flags.push(format!("-I{}", path.parent().unwrap().display()));
        }
    }
    flags.extend_from_slice(&native.compile);
    flags.extend(cfg.flags.clone());
    let mut units = vec![];
    for file in rule
        .srcs
        .iter()
        .map(PathBuf::from)
        .chain(deps.iter().filter(|p| source(p)).cloned())
    {
        ensure!(
            source(&file),
            "{name}: unsupported source {}",
            file.display()
        );
        let (compiler, prefix) = driver(rule, file.extension().is_some_and(|v| v == "c"))?;
        let mut arguments = vec![compiler.display().to_string()];
        arguments.extend(prefix);
        arguments.extend(flags.clone());
        arguments.extend(["-c".into(), file.display().to_string()]);
        units.push(Unit {
            directory: pkg.clone(),
            file,
            arguments,
        });
    }
    ensure!(!units.is_empty(), "{name} needs at least one C/C++ source");
    Ok(units)
}

struct Object {
    structure: u64,
    inputs: incremental::Snapshot,
    id: String,
}

// Zig forwards .i/.ii files to Clang. The Zig target x86_64-linux-gnu.2.35
// is invalid in Clang's driver, which spells the ABI suffix gnu2.35.
// Keep Zig's versioned sysroot for preprocessing and final linking.
fn preprocessed_target(flags: &[String]) -> Option<String> {
    let [driver, option, target, ..] = flags else {
        return None;
    };
    if !matches!(driver.as_str(), "cc" | "c++") || option != "-target" {
        return None;
    }
    let (arch, version) = target.split_once("-linux-gnu.")?;
    Some(format!("{arch}-linux-gnu{version}"))
}

impl Unit {
    // Unknown driver options can add implicit inputs (plugins, response
    // files, PCHs, extra search paths). Leave those to the preprocessor.
    fn trackable(&self, flags: &[String]) -> bool {
        let Ok(root) = env::current_dir() else {
            return false;
        };
        [
            "CPATH",
            "C_INCLUDE_PATH",
            "CPLUS_INCLUDE_PATH",
            "GCC_EXEC_PREFIX",
            "DEPENDENCIES_OUTPUT",
            "SUNPRO_DEPENDENCIES",
        ]
        .iter()
        .all(|k| env::var_os(k).is_none())
            && flags.iter().all(|f| {
                f == "-g"
                    || f == "-fPIC"
                    || f == "-pthread"
                    || ["-O", "-std=", "-Wall", "-Wextra", "-Werror", "-D", "-U"]
                        .iter()
                        .any(|p| f.starts_with(p))
                    || f.strip_prefix("-I").is_some_and(|inc| {
                        let path = self.directory.join(inc);
                        !inc.is_empty()
                            && path.starts_with(&root)
                            && platform::canonicalize(&path).is_ok_and(|real| real == path)
                    })
            })
    }

    fn dependencies(&self, depfile: &Path, flags: &[String]) -> Option<incremental::Snapshot> {
        let mut state = incremental::Snapshot::default();
        let mut dirs = BTreeSet::new();
        for inc in flags.iter().filter_map(|f| f.strip_prefix("-I")) {
            dirs.insert(self.directory.join(inc));
        }
        for file in incremental::dependencies(depfile, "anvix")? {
            let path = self.directory.join(file);
            state.file(&path)?;
            dirs.insert(path.parent()?.to_owned());
            // Time macros and probes of absent headers are not in depfiles.
            let content = fs::read(&path).ok()?;
            let text = String::from_utf8_lossy(&content);
            if text.contains("__TIME__")
                || text.contains("__DATE__")
                || text.contains("__TIMESTAMP__")
                || (!path.starts_with("/usr/include")
                    && !path.starts_with("/usr/lib")
                    && (text.contains("__has_include") || text.contains("#embed")))
            {
                return None;
            }
        }
        for dir in dirs {
            state.add(&dir)?;
        }
        Some(state)
    }

    fn compile(&self, name: &str) -> Result<PathBuf> {
        let exe = &self.arguments[0];
        let flags = &self.arguments[1..self.arguments.len() - 2];
        static OBJECTS: LazyLock<quick_cache::sync::Cache<String, Arc<Object>>> =
            LazyLock::new(|| quick_cache::sync::Cache::new(2048));
        let compiler = hash(Path::new(exe))?;
        let salt = env::var("ANVIX_CACHE_SALT").ok();
        let label = format!("{name} compile {}", self.file.display());
        let recipe = key("cc-recipe", (name, self, &compiler, &salt))?;
        let generation = incremental::structure().filter(|_| self.trackable(flags));
        if let Some(generation) = generation
            && let Some(hit) = OBJECTS.get(&recipe)
            && hit.structure == generation
            && hit.inputs.valid()
            && let Some(path) = cache::reuse(&label, &hit.id, "unit.o")
        {
            trace::span("cc", "depfile").record("outcome", "hit");
            return Ok(path);
        }
        let preprocess = trace::span("cc", "preprocess");
        let mut cmd = Command::new(exe);
        cmd.current_dir(&self.directory).args(flags).arg("-E");
        let deps =
            generation.and_then(|n| Some((n, tempfile::NamedTempFile::new_in(".anvix").ok()?)));
        if let Some((_, file)) = &deps {
            cmd.args(["-MD", "-MT", "anvix", "-MF"])
                .arg(platform::canonicalize(file.path())?);
        }
        let slot = scheduler::command(&mut cmd)?;
        let pp = cmd
            .arg(&self.file)
            .stderr(std::process::Stdio::inherit())
            .output()?;
        ensure!(
            pp.status.success(),
            "preprocess failed for {}",
            self.file.display()
        );
        drop(slot);
        drop(preprocess);
        let clang_target = preprocessed_target(flags);
        let id = key(
            if clang_target.is_some() {
                "object-zig-glibc-v1"
            } else {
                "object-v2"
            },
            (
                name,
                &self.file,
                &self.arguments,
                compiler,
                blake3::hash(&pp.stdout).to_string(),
                salt,
            ),
        )?;
        if let Some((structure, file)) = deps
            && let Some(inputs) = self.dependencies(file.path(), flags)
        {
            OBJECTS.insert(
                recipe,
                Arc::new(Object {
                    structure,
                    inputs,
                    id: id.clone(),
                }),
            );
        }
        action(&label, &id, "unit.o", |dir| {
            let _compile = trace::span("cc", "compile");
            let dir = platform::canonicalize(dir)?;
            let src = dir.join(if self.file.extension().is_some_and(|e| e == "c") {
                "unit.i"
            } else {
                "unit.ii"
            });
            fs::write(&src, pp.stdout)?;
            let mut cmd = Command::new(exe);
            if let Some(target) = clang_target {
                cmd.args(["clang", "-target", &target]).args(&flags[3..]);
            } else {
                cmd.args(flags);
            }
            run(cmd
                .current_dir(&self.directory)
                .arg("-c")
                .arg(&src)
                .arg("-o")
                .arg(dir.join("unit.o")))?;
            fs::remove_file(src)?;
            Ok(())
        })
    }
}

pub fn build(
    name: &str,
    rule: &Rule,
    includes: &[PathBuf],
    deps: &[PathBuf],
    release: bool,
) -> Result<PathBuf> {
    let cfg = rule.kind.cc().unwrap();
    let native = native::Bound::bind(rule, &rule.deps, deps)?;
    let units = units(name, rule, includes, deps, &native, release)?;
    let objects = units
        .par_iter()
        .map(|unit| unit.compile(name))
        .collect::<Result<Vec<_>>>()?;
    let (exe, prefix, out) = if matches!(rule.kind, Kind::CcLibrary(_)) {
        let (exe, args) = if rule.cross.as_ref().is_some_and(|c| c.zig) {
            (executable(rule, "zig")?, vec!["ar".into()])
        } else {
            (executable(rule, "ar")?, vec![])
        };
        (exe, args, format!("lib{}.a", rule.name))
    } else {
        let c = rule.cross.is_some()
            && units
                .iter()
                .all(|u| u.file.extension().is_some_and(|v| v == "c"));
        let (exe, mut args) = driver(rule, c)?;
        if rule.cross.as_ref().is_some_and(|c| !c.zig) {
            args.push("-fuse-ld=lld".into());
        }
        args.extend_from_slice(&native.link);
        let out = if matches!(rule.kind, Kind::CcShared(_)) {
            let soname = format!("lib{}.so", rule.name);
            // Consumers link by absolute CAS path. Keep that path out of DT_NEEDED.
            if rule
                .cross
                .as_ref()
                .is_some_and(|c| c.zig && c.target.contains("-linux-"))
                && !cfg
                    .link_flags
                    .iter()
                    .any(|flag| flag.contains("soname") || flag.starts_with("-Wl,-h,"))
            {
                args.push(format!("-Wl,-soname,{soname}"));
            }
            soname
        } else {
            rule.name.clone()
        };
        (exe, args, out)
    };
    let libraries = native.link_inputs(deps).files;
    let root = env::current_dir()?;
    let inputs = objects
        .iter()
        .chain(libraries.iter().copied())
        .chain(&native.markers)
        .map(|p| cache::dependency(&root, p))
        .collect::<Result<Vec<_>>>()?;
    let id = key(
        "link-v4",
        (
            &rule.cross,
            &prefix,
            name,
            &out,
            objects.len(),
            inputs,
            &native.trailing,
            &cfg.link_flags,
            hash(&exe)?,
        ),
    )?;
    action(name, &id, &out, |dir| {
        let _link = trace::span("cc", "link or archive");
        let dest = platform::canonicalize(dir)?.join(&out);
        let mut cmd = Command::new(exe);
        cmd.args(&prefix)
            .current_dir(Path::new(".").join(package(name)));
        if matches!(rule.kind, Kind::CcLibrary(_)) {
            cmd.arg("rcs").arg(dest).args(objects);
        } else {
            if matches!(rule.kind, Kind::CcShared(_)) {
                cmd.arg("-shared");
            }
            cmd.args(objects)
                .args(libraries)
                .args(&native.trailing)
                .args(&cfg.link_flags)
                .arg("-o")
                .arg(dest);
        }
        run(&mut cmd)
    })
}

// Only build generators for the compilation database. No native build needed.
pub async fn database(graph: &Graph, tx: &dice::DiceTransaction, release: bool) -> Result<()> {
    let mut commands = vec![];
    for (name, rule) in &graph.nodes {
        if rule.kind.cc().is_none() {
            continue;
        }
        let mut rule = graph.action_rule(name);
        let includes = resolve(Arc::make_mut(&mut rule), graph)?;
        let generated = rule
            .deps
            .iter()
            .filter(|n| matches!(graph.nodes[*n].kind, Kind::Genrule { .. }))
            .cloned()
            .collect::<Vec<_>>();
        let deps = engine::build_many(&mut tx.ctx(), &generated)
            .await?
            .into_iter()
            .map(|p| p.path)
            .collect::<Vec<_>>();
        let native = native::Bound::bind(&rule, &generated, &deps)?;
        commands.extend(units(name, &rule, &includes, &deps, &native, release)?);
    }
    ensure!(!commands.is_empty(), "no C/C++ targets");
    let mut temp = tempfile::NamedTempFile::new_in(".")?;
    serde_json::to_writer_pretty(&mut temp, &commands)?;
    temp.persist("compile_commands.json")?;
    println!(
        "Wrote compile_commands.json ({} translation units)",
        commands.len()
    );
    Ok(())
}
