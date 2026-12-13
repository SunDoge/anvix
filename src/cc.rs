use super::*;
use graph::{Graph, Kind, Rule, package};
use rayon::prelude::*;
use std::collections::BTreeSet;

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
                if matches!(g.nodes[dep].kind, Kind::CcLibrary(_) | Kind::CcShared(_)) {
                    visit(dep, g, seen, ordered);
                }
            }
        }
        ordered.push(label.into());
    }
    let mut ordered = vec![];
    let mut seen = BTreeSet::new();
    for dep in rule.deps.iter().rev() {
        visit(dep, graph, &mut seen, &mut ordered);
    }
    ordered.reverse();
    rule.deps = ordered;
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

// Keep preprocessing, compilation, linking and compile_commands.json on
// the same driver and target. Zig is a multi-call compiler.
fn driver(rule: &Rule, c: bool) -> Result<(PathBuf, Vec<String>)> {
    if let Some(cross) = &rule.cross {
        if cross.zig {
            return Ok((
                find("zig")?,
                vec![
                    if c { "cc" } else { "c++" }.into(),
                    "-target".into(),
                    cross.zig_target(),
                ],
            ));
        }
        return Ok((
            find(if c { "clang" } else { "clang++" })?,
            vec![format!("--target={}", cross.target)],
        ));
    }
    let tool = match (rule.kind.cc().unwrap().clang, c) {
        (true, true) => "clang",
        (true, false) => "clang++",
        (false, true) => "gcc",
        (false, false) => "g++",
    };
    Ok((find(tool)?, vec![]))
}

fn units(
    name: &str,
    rule: &Rule,
    includes: &[PathBuf],
    deps: &[PathBuf],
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

impl Unit {
    fn compile(&self, name: &str) -> Result<PathBuf> {
        let exe = &self.arguments[0];
        let flags = &self.arguments[1..self.arguments.len() - 2];
        let preprocess = trace::span("cc", "preprocess");
        let pp = Command::new(exe)
            .current_dir(&self.directory)
            .args(flags)
            .arg("-E")
            .arg(&self.file)
            .stderr(std::process::Stdio::inherit())
            .output()?;
        ensure!(
            pp.status.success(),
            "preprocess failed for {}",
            self.file.display()
        );
        drop(preprocess);
        let id = key((
            "object-v1",
            name,
            self,
            hash(Path::new(exe))?,
            blake3::hash(&pp.stdout).to_string(),
            env::var("ANVIX_CACHE_SALT").ok(),
        ))?;
        action(
            &format!("{name} compile {}", self.file.display()),
            &id,
            "unit.o",
            |dir| {
                let _compile = trace::span("cc", "compile");
                let dir = dir.canonicalize()?;
                let src = dir.join(if self.file.extension().is_some_and(|e| e == "c") {
                    "unit.i"
                } else {
                    "unit.ii"
                });
                fs::write(&src, pp.stdout)?;
                run(Command::new(exe)
                    .current_dir(&self.directory)
                    .args(flags)
                    .arg("-c")
                    .arg(&src)
                    .arg("-o")
                    .arg(dir.join("unit.o")))?;
                fs::remove_file(src)?;
                Ok(())
            },
        )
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
    let units = units(name, rule, includes, deps, release)?;
    let objects = units
        .par_iter()
        .map(|unit| unit.compile(name))
        .collect::<Result<Vec<_>>>()?;
    let (exe, prefix, out) = if matches!(rule.kind, Kind::CcLibrary(_)) {
        let (exe, args) = if rule.cross.as_ref().is_some_and(|c| c.zig) {
            (find("zig")?, vec!["ar".into()])
        } else {
            (find("ar")?, vec![])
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
        let out = if matches!(rule.kind, Kind::CcShared(_)) {
            format!("lib{}.so", rule.name)
        } else {
            rule.name.clone()
        };
        (exe, args, out)
    };
    let libraries = deps
        .iter()
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("a" | "so" | "o")
            )
        })
        .collect::<Vec<_>>();
    let id = key((
        "link-v2",
        &rule.cross,
        &prefix,
        name,
        &out,
        &objects,
        &libraries,
        &cfg.link_flags,
        hash(&exe)?,
    ))?;
    action(name, &id, &out, |dir| {
        let _link = trace::span("cc", "link or archive");
        let dest = dir.canonicalize()?.join(&out);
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
        let mut rule = rule.clone();
        let includes = resolve(&mut rule, graph)?;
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
        commands.extend(units(name, &rule, &includes, &deps, release)?);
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
