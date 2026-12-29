//! Execute only the test modules selected by the graph. Each entry gets its
//! own VM; the checked ESM and the npm package contents are shared read-only.
use super::*;
use graph::{Graph, Kind};
use rayon::prelude::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Options {
    pub pattern: Option<String>,
    pub watch: bool,
    pub coverage: bool,
    pub update_snapshots: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Pass,
    Fail,
    Skip,
    Todo,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    status: Status,
    error: Option<String>,
}

#[derive(Default)]
pub struct Selection {
    targets: Vec<String>,
    totals: BTreeMap<PathBuf, usize>,
}

type Snapshots = BTreeMap<String, serde_json::Value>;
#[derive(Deserialize)]
struct Report {
    results: Vec<Case>,
    snapshots: Snapshots,
    hits: BTreeMap<String, BTreeSet<usize>>,
}

pub fn select(graph: &mut Graph, options: &Options) -> Result<Selection> {
    let mut selected = Vec::new();
    graph.roots.retain(|name| {
        if matches!(graph.nodes[name].kind, Kind::RuleTest { .. }) {
            selected.push(name.clone());
            false
        } else {
            options.pattern.is_none()
        }
    });
    let mut totals = BTreeMap::new();
    if options.coverage {
        let packages = selected
            .iter()
            .map(|label| Path::new(graph::package(label)))
            .collect::<BTreeSet<_>>();
        for pkg in packages {
            ensure!(
                frontend::build_file(pkg)? != "BUILD.tyl",
                "coverage is only available for TypeScript rule tests"
            );
            let entries = graph
                .nodes
                .iter()
                .filter(|(name, rule)| {
                    Path::new(graph::package(name)) == pkg
                        && matches!(rule.kind, Kind::RuleTest { .. })
                })
                .flat_map(|(_, rule)| &rule.srcs)
                .collect::<BTreeSet<_>>();
            for (path, body) in graph
                .checked
                .get_mut(pkg)
                .context("missing checked modules")?
            {
                if !path.starts_with("rules/")
                    || path.ends_with(".test.js")
                    || path.ends_with(".spec.js")
                {
                    continue;
                }
                let src = Path::new(path).with_extension("ts");
                if entries.iter().any(|s| Path::new(s) == src) {
                    continue;
                }
                let total = typescript::coverage::instrument(path, body)?;
                if total > 0 {
                    totals.insert(pkg.join(src), total);
                }
            }
        }
    }
    Ok(Selection {
        targets: selected,
        totals,
    })
}

fn tyle_tests(path: &Path, options: &Options) -> Result<Report> {
    use tyle::{
        Value, Vm,
        vm::{Frame, Slot},
    };
    let (module, tests) = frontend::tyle_build::compile(path)?;
    ensure!(
        !tests.is_empty(),
        "no #[test] functions in {}",
        path.display()
    );
    let pattern = options
        .pattern
        .as_deref()
        .map(regex::Regex::new)
        .transpose()?;
    let mut results = Vec::new();
    let mut frames = [Frame::default(); 64];
    let count = module
        .slots_for_depth(frames.len())
        .context("Tyle frame size overflow")?;
    let mut slots = vec![Slot::default(); count.min(1 << 20)];
    for name in tests {
        if pattern.as_ref().is_some_and(|p| !p.is_match(&name)) {
            continue;
        }
        let mut vm = Vm::new(&module, &mut slots, &mut frames);
        let host = frontend::tyle_build::host::link(&module, &mut vm, path)?;
        let error = match vm.call(&name, &[], 1_000_000) {
            Ok(Value::Bool(true)) => None,
            Ok(_) => Some("test returned false".into()),
            Err(e) => Some(e.to_string()),
        };
        host.check()?;
        let status = if error.is_some() {
            Status::Fail
        } else {
            Status::Pass
        };
        results.push(Case {
            name,
            status,
            error,
        });
    }
    Ok(Report {
        results,
        snapshots: Default::default(),
        hits: Default::default(),
    })
}

fn file(graph: &Graph, label: &str, src: &str, release: bool, options: &Options) -> Result<Report> {
    let dir = Path::new(graph::package(label));
    if src == "BUILD.tyl" {
        return tyle_tests(&dir.join(src), options);
    }
    let modules = graph
        .checked
        .get(dir)
        .context("missing checked test modules")?;
    let entry = format!(
        "{}.js",
        src.strip_suffix(".ts").context("expected .ts file")?
    );
    let npm = &graph.workspace.npm;
    let _span = trace::span("test", &format!("{label} {src}"));
    let snapshot = dir.join("__snapshots__").join(format!("{src}.snap"));
    ensure!(
        !snapshot.ancestors().any(Path::is_symlink),
        "refusing symlinked snapshot path"
    );
    let mut stored: Snapshots = if snapshot.try_exists()? {
        serde_json::from_slice(&fs::read(&snapshot)?)
            .with_context(|| format!("reading {}", snapshot.display()))?
    } else {
        Snapshots::new()
    };
    let settings = serde_json::to_string(&serde_json::json!({
        "pattern":options.pattern.as_deref().unwrap_or(""),
        "update":options.update_snapshots,
        "snapshots":stored
    }))?;
    let result = anvix_runtime::evaluate(
        modules,
        &entry,
        dir,
        true,
        anvix_runtime::Configuration {
            test_options: Some(&settings),
            input_json: crate::input::json,
            track_read: |_| {},
            npm: Some((&npm.entries, &npm.modules)),
            target: None,
            release,
            zig: false,
        },
        |_| bail!("external glob is unavailable during a rule test"),
        |_| bail!("use a local configSetting inside analyze()"),
    )?;
    let report: Report = serde_json::from_str(&result.json)?;
    if options.update_snapshots
        && !report.snapshots.is_empty()
        && !report
            .results
            .iter()
            .any(|c| matches!(c.status, Status::Fail))
    {
        let before = stored.clone();
        stored.extend(report.snapshots.clone());
        if before != stored {
            let parent = snapshot.parent().context("invalid snapshot path")?;
            fs::create_dir_all(parent)?;
            let temp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer_pretty(temp.as_file(), &stored)?;
            temp.persist(&snapshot)?;
        }
    }
    Ok(report)
}

pub fn run(
    graph: &Graph,
    selected: &Selection,
    paths: &[engine::Product],
    release: bool,
    options: &Options,
) -> Result<()> {
    let files = selected
        .targets
        .iter()
        .flat_map(|label| graph.nodes[label].srcs.iter().map(move |src| (label, src)))
        .collect::<Vec<_>>();
    if options.update_snapshots {
        let mut seen = BTreeSet::new();
        for (label, src) in &files {
            ensure!(
                seen.insert((graph::package(label), src)),
                "select a single target to update duplicate snapshots for {src}"
            );
        }
    }
    let mut hits = BTreeMap::<PathBuf, BTreeSet<usize>>::new();
    let results = files
        .par_iter()
        .map(|(label, src)| file(graph, label, src, release, options))
        .collect::<Vec<_>>();
    let (mut passed, mut failed, mut skipped, mut todo) = (0, 0, 0, 0);
    for ((label, src), result) in files.iter().zip(results) {
        println!("{label} {src}");
        match result {
            Err(error) => {
                failed += 1;
                eprintln!("FAIL {label} {src}: {error:#}");
            }
            Ok(report) => {
                for (path, ids) in report.hits {
                    hits.entry(
                        Path::new(graph::package(label))
                            .join(path)
                            .with_extension("ts"),
                    )
                    .or_default()
                    .extend(ids);
                }
                for case in report.results {
                    match case.status {
                        Status::Pass => {
                            passed += 1;
                            println!("  PASS {}", case.name);
                        }
                        Status::Skip => {
                            skipped += 1;
                            println!("  SKIP {}", case.name);
                        }
                        Status::Todo => {
                            todo += 1;
                            println!("  TODO {}", case.name);
                        }
                        Status::Fail => {
                            failed += 1;
                            eprintln!(
                                "FAIL {label} {src} > {}\n{}",
                                case.name,
                                case.error.unwrap_or_default()
                            );
                        }
                    }
                }
            }
        }
    }
    if options.coverage {
        println!("Rule function coverage");
        for (path, total) in &selected.totals {
            let count = hits
                .get(path)
                .map_or(0, |ids| ids.iter().filter(|id| *id < total).count());
            println!(
                "  {}: {count}/{total} ({:.1}%)",
                path.display(),
                count as f64 * 100.0 / *total as f64
            );
        }
    }
    if !files.is_empty() {
        println!("Rule tests: {passed} passed, {failed} failed, {skipped} skipped, {todo} todo");
    }
    ensure!(
        options.pattern.is_none() || passed + failed + skipped + todo > 0,
        "no matching rule tests"
    );
    for (name, path) in graph.roots.iter().zip(paths) {
        let _test = trace::span("test", name);
        if !matches!(graph.nodes[name].kind, Kind::JsTask(_)) {
            path.test(name)?;
        }
        println!("PASS {name}");
    }
    ensure!(failed == 0, "{failed} rule test failures");
    Ok(())
}
