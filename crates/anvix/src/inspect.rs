//! Explicit ELF diagnostics. Never run code from another revision to fill a cache miss.
use super::*;
use anvix_package::size::{self, Report, Sizes};
use graph::{Graph, Kind};
use std::sync::Arc;
use tempfile::TempDir;

pub struct Inspection {
    label: String,
    temp: Option<TempDir>,
    why: Option<String>,
    baseline: Option<(String, Report)>,
    series: String,
    head: Option<String>,
}

fn short_symbol(raw: &str) -> &str {
    let Some((_, name)) = raw.rsplit_once(":(") else {
        return raw;
    };
    name.split_once(") (").map_or_else(
        || name.strip_suffix(')').unwrap_or(name),
        |(symbol, _)| symbol,
    )
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
fn revision(name: &str) -> Option<String> {
    git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{name}^{{commit}}"),
    ])
}
fn clean_head() -> Option<String> {
    if !git(&[
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--",
        ".",
        ":(exclude).anvix",
    ])?
    .is_empty()
    {
        return None;
    }
    revision("HEAD")
}
fn pointer(series: &str, commit: &str) -> PathBuf {
    Path::new(".anvix/inspect").join(series).join(commit)
}
const FILE: &str = "size.json";
fn baseline(name: &str, series: &str) -> Result<Report> {
    let path = if Path::new(name).is_file() {
        PathBuf::from(name)
    } else {
        let rev =
            revision(name).with_context(|| format!("unknown revision or JSON file: {name}"))?;
        fs::read_to_string(pointer(series,&rev)).ok()
            .filter(|id|id.len()==64 && id.bytes().all(|c|c.is_ascii_hexdigit()))
            .and_then(|id|cache::reuse("inspect",&id,FILE))
            .with_context(||format!("no size baseline for {name} ({rev}); run inspect --size on that clean revision with the same target and profile first, or pass a saved --size --json report to --diff"))?
    };
    serde_json::from_slice(&fs::read(path)?).context("invalid --size baseline")
}

impl Inspection {
    pub fn prepare(
        graph: &mut Graph,
        release: bool,
        cross: Option<&Cross>,
        diff: Option<String>,
        why: Option<String>,
    ) -> Result<Self> {
        if let Some(q) = &why {
            ensure!(
                !q.is_empty()
                    && q.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c)),
                "--why-live expects a literal crate or symbol fragment"
            );
        }
        ensure!(graph.roots.len() == 1, "inspect expects one target");
        let mut label = graph.actual(&graph.roots[0]).to_owned();
        let rule = &graph.nodes[&label];
        if rule.kind.is_app() {
            label = graph
                .actual(rule.deps.first().context("missing app executable")?)
                .to_owned();
            graph.roots[0] = label.clone();
        }
        let series = key(
            "inspect-size-v1",
            (&label, release, cross, env::consts::ARCH, env::consts::OS),
        )?;
        let baseline = diff
            .map(|name| Ok::<_, anyhow::Error>((name.clone(), baseline(&name, &series)?)))
            .transpose()?;
        let head = if why.is_none() { clean_head() } else { None };
        let rule = Arc::make_mut(graph.nodes.get_mut(&label).unwrap());
        let temp = if let Kind::CargoBinary(opts) = &mut rule.kind {
            let dir = tempfile::tempdir()?;
            opts.diagnostics = Some(cargo::LinkDiagnostics {
                dir: platform::canonicalize(dir.path())?,
                why_live: why.clone(),
            });
            Some(dir)
        } else {
            ensure!(
                why.is_none(),
                "--why-live requires a Cargo binary with an ELF LLD linker"
            );
            None
        };
        Ok(Self {
            label,
            temp,
            why,
            series,
            baseline,
            head,
        })
    }

    pub fn report(self, path: &Path, json: bool) -> Result<()> {
        if let Some(query) = self.why {
            let text = fs::read_to_string(
                self.temp
                    .context("missing link diagnostics")?
                    .path()
                    .join("references"),
            )?;
            let chains = size::chains(&text);
            ensure!(
                !chains.is_empty(),
                "no LLD retention chains for {query}; check the symbol spelling, inlining and linker diagnostics"
            );
            if json {
                println!(
                    "{}",
                    serde_json::json!({"target":self.label,"query":query,"chains":chains})
                );
            } else {
                for chain in chains {
                    let mut path: Vec<_> =
                        chain.references.iter().map(|s| short_symbol(s)).collect();
                    path.push(short_symbol(&chain.symbol));
                    println!("{}", path.join(" → "));
                }
            }
            return Ok(());
        }
        let map = self
            .temp
            .map(|d| fs::read_to_string(d.path().join("link.map")))
            .transpose()
            .context("reading ELF link map")?;
        let report = size::analyze(path, map.as_deref())?;
        if let Some(commit) = self.head
            && clean_head().as_ref() == Some(&commit)
        {
            let id = key("elf-size-report-v1", &report)?;
            cache::action("inspect", &id, FILE, |dir| {
                fs::write(dir.join(FILE), serde_json::to_vec(&report)?)?;
                Ok(())
            })?;
            let index = pointer(&self.series, &commit);
            fs::create_dir_all(index.parent().unwrap())?;
            fs::write(index, id)?;
        }
        let diff = if let Some((name, base)) = &self.baseline {
            ensure!(
                base.attribution == report.attribution,
                "incompatible size attribution: {} vs {}",
                base.attribution,
                report.attribution
            );
            Some(Diff {
                base: name,
                bytes: i128::from(report.bytes) - i128::from(base.bytes),
                crates: delta(&report.crates, &base.crates),
                sections: delta(&report.sections, &base.sections),
                functions: delta(&report.functions, &base.functions),
            })
        } else {
            None
        };
        if json {
            #[derive(Serialize)]
            struct Output<'a> {
                target: &'a str,
                #[serde(flatten)]
                report: &'a Report,
                #[serde(skip_serializing_if = "Option::is_none")]
                diff: Option<Diff<'a>>,
            }
            serde_json::to_writer(
                std::io::stdout().lock(),
                &Output {
                    target: &self.label,
                    report: &report,
                    diff,
                },
            )?;
            println!();
        } else {
            println!(
                "{}  {} bytes  ({})",
                self.label, report.bytes, report.attribution
            );
            if let Some(d) = diff {
                println!("vs {}  {:+} bytes", d.base, d.bytes);
                show("crates", &d.crates, true);
                show("sections", &d.sections, true);
                show("functions", &d.functions, true);
            } else {
                show("crates", &report.crates, false);
                show("sections", &report.sections, false);
                show("functions", &report.functions, false);
            }
        }
        Ok(())
    }
}

type Changes<'a> = BTreeMap<&'a str, i128>;
#[derive(Serialize)]
struct Diff<'a> {
    base: &'a str,
    bytes: i128,
    crates: Changes<'a>,
    sections: Changes<'a>,
    functions: Changes<'a>,
}

fn show<K: std::fmt::Display, V: Copy + Into<i128>>(
    title: &str,
    items: &BTreeMap<K, V>,
    signed: bool,
) {
    println!("\n{title} (bytes)");
    let mut sorted: Vec<_> = items
        .iter()
        .map(|(name, &bytes)| (name, bytes.into()))
        .collect();
    sorted.sort_by_key(|(_, n)| std::cmp::Reverse(n.abs()));
    for (name, n) in sorted.into_iter().take(30) {
        if signed {
            println!("{n:+12}  {name}");
        } else {
            println!("{n:12}  {name}");
        }
    }
}

fn delta<'a>(items: &'a Sizes, old: &'a Sizes) -> Changes<'a> {
    let mut result: Changes = items
        .iter()
        .map(|(name, &n)| (name.as_str(), i128::from(n)))
        .collect();
    for (name, &n) in old {
        *result.entry(name).or_default() -= i128::from(n);
    }
    result.retain(|_, n| *n != 0);
    result
}
