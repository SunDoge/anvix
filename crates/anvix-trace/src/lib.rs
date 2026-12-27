//! One Chrome trace per build. Only one build runs at a time in a process,
//! including daemon requests. DICE and Rayon workers append completed slices.
pub mod fingerprints;
pub mod progress;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use tracing::{
    Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{
    Layer,
    filter::{FilterExt, filter_fn},
    layer::Context,
    prelude::*,
    registry::LookupSpan,
};

#[derive(Serialize, Deserialize)]
struct Cross {
    target: String,
    zig: bool,
}

const DIR: &str = ".anvix/traces";
const KEEP: usize = 100;
const MAX_EVENTS: usize = 100_000;
const TARGET: &str = "anvix::build";
static RECORD: Mutex<Option<(Instant, Report)>> = Mutex::new(None);
static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);
thread_local! { static THREAD: u64 = NEXT_THREAD.fetch_add(1,Relaxed); }

#[derive(Serialize, Deserialize)]
struct Report {
    #[serde(rename = "traceEvents")]
    events: Vec<Event>,
    anvix: Summary,
}

#[derive(Serialize, Deserialize, Default)]
struct Summary {
    id: String,
    #[serde(default)]
    started_us: u64,
    command: String,
    targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cross: Option<Cross>,
    release: bool,
    native: bool,
    daemon: bool,
    #[serde(default)]
    jobs: usize,
    success: bool,
    duration_us: u64,
    hashed: u64,
    reused: u64,
    #[serde(default)]
    fingerprint_hits: Option<fingerprints::Hits>,
    hashed_bytes: u64,
    dropped: usize,
}

#[derive(Serialize, Deserialize)]
struct Event {
    ph: char,
    pid: u32,
    tid: u64,
    cat: String,
    name: String,
    ts: u64,
    dur: u64,
    args: Args,
}

#[derive(Default, Serialize, Deserialize)]
struct Args {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compressed_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<Box<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<Box<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tyle_profile: Option<TyleProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tyle_compile: Option<Box<TyleCompile>>,
}

#[derive(Default, Serialize, Deserialize)]
struct TyleCompile {
    checked_functions: u64,
    reused_functions: u64,
    syntax_hits: u64,
}

pub fn tyle_compile_span(name: &'static str, path: &Path) -> tracing::Span {
    tracing::trace_span!(
        target: TARGET, parent: None, "build", cat = "tyle", name, key = path.to_string_lossy().as_ref(),
        checked_functions = tracing::field::Empty, reused_functions = tracing::field::Empty,
        syntax_hits = tracing::field::Empty
    )
}

#[derive(Default, Serialize, Deserialize)]
struct TyleProfile {
    vm_execution_ns: u64,
    rule_binding_ns: u64,
    heap_growths: u64,
    heap_growth_bytes: u64,
    heap_growth_ns: u64,
    collections: u64,
    collection_ns: u64,
}

/// The native Tyle profiler is enabled independently of ordinary build tracing.
pub fn tyle_profile_span(name: impl FnOnce() -> String) -> Option<tracing::Span> {
    if env::var_os("ANVIX_TYLE_PROFILE").is_none_or(|v| v != "1") || !enabled() {
        return None;
    }
    let span = tracing::trace_span!(
        target: TARGET, parent: None, "build", cat = "tyle-profile", name = name(),
        vm_execution_ns = tracing::field::Empty, rule_binding_ns = tracing::field::Empty,
        heap_growths = tracing::field::Empty, heap_growth_bytes = tracing::field::Empty,
        heap_growth_ns = tracing::field::Empty, collections = tracing::field::Empty,
        collection_ns = tracing::field::Empty
    );
    (!span.is_disabled()).then_some(span)
}

fn enabled() -> bool {
    env::var_os("ANVIX_TRACE").is_none_or(|s| s != "0")
}

pub fn init() {
    let logs = tracing_subscriber::EnvFilter::try_from_default_env()
        .ok()
        .map(|filter| {
            tracing_subscriber::fmt::layer()
                .without_time()
                .with_writer(io::stderr)
                .with_filter(
                    filter_fn(|m| !matches!(m.target(), TARGET | progress::TARGET)).and(filter),
                )
        });
    let builds = enabled().then(|| {
        BuildTrace.with_filter(filter_fn(|m| {
            m.target() == TARGET && (m.is_span() || m.name() == "cache_reuse")
        }))
    });
    let progress = progress::Progress.with_filter(filter_fn(|m| m.target() == progress::TARGET));
    tracing_subscriber::registry()
        .with(builds)
        .with(logs)
        .with(progress)
        .init();
}

// Measure the span lifetime. Queue spans may close on a different thread,
// and no entered guard should be held across an await.
pub fn span(cat: &'static str, name: &str) -> tracing::Span {
    tracing::trace_span!(target: TARGET, parent: None, "build", cat, name,
        outcome = tracing::field::Empty, bytes = tracing::field::Empty, compressed_bytes=tracing::field::Empty, key = tracing::field::Empty, reason = tracing::field::Empty)
}

struct BuildTrace;
struct Slice {
    begin: Instant,
    cat: String,
    name: String,
    args: Args,
}

impl Visit for Slice {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "cat" => value.clone_into(&mut self.cat),
            "name" => value.clone_into(&mut self.name),
            "key" => self.args.key = Some(value.into()),
            "reason" => self.args.reason = Some(value.into()),
            "outcome" => value.clone_into(&mut self.args.outcome),
            _ => {}
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        let compile = &mut self.args.tyle_compile;
        let profile = &mut self.args.tyle_profile;
        match field.name() {
            "bytes" => self.args.bytes = Some(value),
            "compressed_bytes" => self.args.compressed_bytes = Some(value),
            "checked_functions" => compile.get_or_insert_default().checked_functions = value,
            "reused_functions" => compile.get_or_insert_default().reused_functions = value,
            "syntax_hits" => compile.get_or_insert_default().syntax_hits = value,
            "vm_execution_ns" => profile.get_or_insert_default().vm_execution_ns = value,
            "rule_binding_ns" => profile.get_or_insert_default().rule_binding_ns = value,
            "heap_growths" => profile.get_or_insert_default().heap_growths = value,
            "heap_growth_bytes" => profile.get_or_insert_default().heap_growth_bytes = value,
            "heap_growth_ns" => profile.get_or_insert_default().heap_growth_ns = value,
            "collections" => profile.get_or_insert_default().collections = value,
            "collection_ns" => profile.get_or_insert_default().collection_ns = value,
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

// The verification span already measures the work. A later DICE reuse is a
// decision with no additional duration, so it needs no registry span or updates.
pub fn cache_reuse(name: &str, key: &str, restored: bool) {
    let outcome = if restored { "restore" } else { "hit" };
    tracing::trace!(name: "cache_reuse", target: TARGET, parent: None, cat = "cache", name, key, outcome);
}

fn record_slice(slice: Slice, dur: u64) {
    let pid = std::process::id();
    let tid = THREAD.with(|tid| *tid);
    let mut guard = RECORD.lock().unwrap();
    let Some((start, report)) = guard.as_mut() else {
        return;
    };
    let Some(offset) = slice.begin.checked_duration_since(*start) else {
        return;
    };
    if report.events.len() >= MAX_EVENTS {
        report.anvix.dropped += 1;
        return;
    }
    report.events.push(Event {
        ph: 'X',
        pid,
        tid,
        ts: offset.as_micros() as u64,
        dur,
        cat: slice.cat,
        name: slice.name,
        args: slice.args,
    });
}

impl Slice {
    fn new() -> Self {
        Self {
            begin: Instant::now(),
            cat: String::new(),
            name: String::new(),
            args: Args::default(),
        }
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for BuildTrace {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut slice = Slice::new();
        event.record(&mut slice);
        record_slice(slice, 0);
    }

    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let mut slice = Slice::new();
            attrs.record(&mut slice);
            span.extensions_mut().insert(slice);
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id)
            && let Some(slice) = span.extensions_mut().get_mut::<Slice>()
        {
            values.record(slice);
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else { return };
        let Some(slice) = span.extensions_mut().remove::<Slice>() else {
            return;
        };
        let dur = slice.begin.elapsed().as_micros() as u64;
        record_slice(slice, dur);
    }
}

// A failing build unwinds through Drop, including early returns via '?'.
// Recording errors must never turn a successful build into a failed build.
pub struct Session {
    enabled: bool,
    success: bool,
}

impl Session {
    pub fn start(
        command: &str,
        targets: &[String],
        release: bool,
        native: bool,
        daemon: bool,
        jobs: usize,
    ) -> Self {
        let enabled = enabled();
        if enabled {
            let summary = Summary {
                started_us: now_us(),
                command: command.into(),
                targets: targets.to_vec(),
                release,
                native,
                daemon,
                jobs,
                ..Default::default()
            };
            fingerprints::reset_stats();
            *RECORD.lock().unwrap() = Some((
                Instant::now(),
                Report {
                    events: vec![],
                    anvix: summary,
                },
            ));
        }
        Self {
            enabled,
            success: false,
        }
    }

    pub fn finish(mut self) {
        self.success = true;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.enabled {
            return;
        }
        let Some((start, mut report)) = RECORD.lock().unwrap().take() else {
            return;
        };
        let s = &mut report.anvix;
        s.id = format!("{:020}-{}", now_us(), std::process::id());
        s.success = self.success;
        s.duration_us = start.elapsed().as_micros() as u64;
        let hits;
        (s.hashed, s.hashed_bytes, hits) = fingerprints::stats();
        s.reused = hits.total();
        s.fingerprint_hits = Some(hits);
        if let Err(e) = save(report) {
            eprintln!("warning: could not save Anvix trace: {e:#}");
        }
    }
}

pub fn platform(target: &str, zig: bool) {
    if let Some((_, report)) = RECORD.lock().unwrap().as_mut() {
        report.anvix.cross = Some(Cross {
            target: target.to_owned(),
            zig,
        });
    }
}

pub fn roots(labels: &[String]) {
    if let Some((_, report)) = RECORD.lock().unwrap().as_mut() {
        report.anvix.targets = labels.to_vec();
    }
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

pub fn history() -> Result<Vec<String>> {
    let mut ids = vec![];
    ensure!(
        !Path::new(DIR).is_symlink(),
        "refusing symlinked trace directory"
    );
    if !Path::new(DIR).exists() {
        return Ok(ids);
    }
    for file in fs::read_dir(DIR)? {
        let file = file?;
        let name = file.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix("build-"))
            .and_then(|s| s.strip_suffix(".json"))
        else {
            continue;
        };
        if let Some((t, pid)) = id.split_once('-')
            && t.len() == 20
            && t.bytes().all(|c| c.is_ascii_digit())
            && pid.parse::<u32>().is_ok()
            && file.file_type()?.is_file()
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
}

fn path(id: &str) -> PathBuf {
    Path::new(DIR).join(format!("build-{id}.json"))
}

fn save(mut report: Report) -> Result<()> {
    fs::create_dir_all(DIR)?;
    ensure!(
        !Path::new(DIR).is_symlink(),
        "refusing symlinked trace directory"
    );
    report
        .events
        .sort_by_key(|e| (e.ts, std::cmp::Reverse(e.dur)));
    let mut f = tempfile::NamedTempFile::new_in(DIR)?;
    {
        let mut writer = io::BufWriter::with_capacity(64 * 1024, &mut f);
        serde_json::to_writer(&mut writer, &report)?;
        writer.flush()?;
    }
    f.persist_noclobber(path(&report.anvix.id))?;
    for id in history()?.iter().skip(KEEP) {
        let _ = fs::remove_file(path(id));
    }
    Ok(())
}

fn ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

impl Report {
    fn summary(&self, out: &mut impl Write) -> io::Result<()> {
        let s = &self.anvix;
        writeln!(
            out,
            "{}  {:>10.2} ms  {:<6} {} {}{}{} {}{}",
            s.id,
            ms(s.duration_us),
            if s.success { "ok" } else { "failed" },
            s.command,
            if s.release { "release" } else { "debug" },
            if s.native { " native" } else { "" },
            if s.daemon { " daemon" } else { "" },
            s.cross
                .as_ref()
                .map(|c| format!("{}{} ", c.target, if c.zig { " zig" } else { "" }))
                .unwrap_or_default(),
            s.targets.join(" ")
        )?;
        Ok(())
    }

    fn show(&self, out: &mut impl Write) -> io::Result<()> {
        self.summary(out)?;
        let s = &self.anvix;
        if s.jobs > 0 {
            writeln!(out, "Build jobs  {}", s.jobs)?;
        }
        let count = |status: &str| {
            self.events
                .iter()
                .filter(|e| e.cat == "cache" && e.args.outcome == status)
                .count()
        };
        writeln!(
            out,
            "cache  {} hit  {} restored  {} executed  {} failed",
            count("hit"),
            count("restore"),
            count("run"),
            count("failed")
        )?;
        let remote = count("remote");
        if remote > 0 {
            writeln!(out, "shared cache  {remote} hits")?;
        }
        let mut checked = 0;
        let mut reused = 0;
        for event in self.events.iter().filter(|e| e.cat == "ts-check") {
            if event.args.outcome == "reused" {
                reused += 1;
            } else {
                checked += 1;
            }
        }
        if checked + reused > 0 {
            writeln!(
                out,
                "TypeScript  {checked} checked files  {reused} reused files"
            )?;
        }
        let verified = self.events.iter().filter(|e| e.cat == "verify").count();
        if verified > 0 {
            let restored = self
                .events
                .iter()
                .filter(|e| e.cat == "verify" && e.args.outcome == "restore")
                .count();
            writeln!(
                out,
                "incremental checks  {verified} manifests  {restored} restored"
            )?;
        }
        for event in &self.events {
            if let Some(c) = &event.args.tyle_compile {
                writeln!(
                    out,
                    "Tyle {}  compile {:.2} ms  functions {} checked, {} reused  syntax hits {}",
                    event.args.key.as_deref().unwrap_or(&event.name),
                    event.dur as f64 / 1e3,
                    c.checked_functions,
                    c.reused_functions,
                    c.syntax_hits
                )?;
            }
            if let Some(p) = &event.args.tyle_profile {
                writeln!(
                    out,
                    "Tyle {}  VM {:.2} ms  bindings {:.2} ms  heap grew {} times in {:.2} ms ({} bytes)  GC {} collections in {:.2} ms",
                    event.name,
                    p.vm_execution_ns as f64 / 1e6,
                    p.rule_binding_ns as f64 / 1e6,
                    p.heap_growths,
                    p.heap_growth_ns as f64 / 1e6,
                    p.heap_growth_bytes,
                    p.collections,
                    p.collection_ns as f64 / 1e6,
                )?;
            }
        }
        writeln!(
            out,
            "BLAKE3  {} hashed ({} bytes)  {} reused",
            s.hashed, s.hashed_bytes, s.reused
        )?;
        if let Some(hits) = &s.fingerprint_hits {
            writeln!(
                out,
                "fingerprints  {} memory hits  {} SQLite hits",
                hits.memory, hits.sqlite
            )?;
        }
        if s.dropped > 0 {
            writeln!(out, "{} events omitted", s.dropped)?;
        }
        let mut events = self.events.iter().collect::<Vec<_>>();
        events.sort_by_key(|e| std::cmp::Reverse(e.dur));
        writeln!(out, "Slowest spans (inclusive, may overlap)")?;
        for e in events.into_iter().take(15) {
            writeln!(
                out,
                "{:>10.2} ms  {:<10} {} {}",
                ms(e.dur),
                e.cat,
                e.name,
                e.args.outcome
            )?;
        }
        writeln!(out, "{}", path(&s.id).display())?;
        Ok(())
    }
}

fn diff(before: Report, after: Report, out: &mut impl Write) -> io::Result<()> {
    before.summary(out)?;
    after.summary(out)?;
    writeln!(
        out,
        "wall {:+.2} ms",
        ms(after.anvix.duration_us) - ms(before.anvix.duration_us)
    )?;
    let mut totals = BTreeMap::new();
    for (index, r) in [&before, &after].into_iter().enumerate() {
        for e in &r.events {
            let times = totals.entry((&e.cat, &e.name)).or_insert([0u64; 2]);
            times[index] += e.dur;
        }
    }
    let mut rows = totals.into_iter().collect::<Vec<_>>();
    rows.sort_by_key(|(_, [a, b])| std::cmp::Reverse(a.abs_diff(*b)));
    writeln!(
        out,
        "  before ms    after ms    delta ms  cumulative spans (may overlap)"
    )?;
    for ((cat, name), [a, b]) in rows.into_iter().take(15) {
        writeln!(
            out,
            "{:>11.2} {:>11.2} {:+11.2}  {cat} {name}",
            ms(a),
            ms(b),
            ms(b) - ms(a)
        )?;
    }
    Ok(())
}

/// Inspect completed builds only. A query or check must not hide the last decision.
pub fn explain(label: String, json: bool) -> Result<()> {
    let mut latest = None;
    let mut previous = None;
    for id in history()? {
        let Ok(report) =
            fs::read(path(&id)).and_then(|bytes| Ok(serde_json::from_slice::<Report>(&bytes)?))
        else {
            continue;
        };
        if !matches!(
            report.anvix.command.as_str(),
            "build" | "run" | "watch" | "test"
        ) {
            continue;
        }
        if !report.events.iter().any(|e| {
            e.name == label && matches!(e.cat.as_str(), "target" | "cache" | "cargo-target")
        }) {
            continue;
        }
        if latest.is_none() {
            latest = Some(report);
        } else {
            previous = Some(report);
            break;
        }
    }
    let report = latest.context(format!(
        "no recorded build for {label}; build it with ANVIX_TRACE=1"
    ))?;
    let prior = |cat: &str, name: &str| {
        previous
            .as_ref()?
            .events
            .iter()
            .find(|e| e.cat == cat && e.name == name)
    };
    let fingerprint = report
        .events
        .iter()
        .find(|e| e.cat == "target" && e.name == label)
        .and_then(|e| e.args.key.as_deref());
    #[derive(Serialize)]
    struct Decision<'a> {
        action: &'a str,
        category: &'a str,
        outcome: &'a str,
        reason: &'a str,
    }
    let mut decisions = Vec::new();
    for e in &report.events {
        if !matches!(e.cat.as_str(), "cache" | "cargo-target")
            || !(e.name == label
                || e.name
                    .strip_prefix(&label)
                    .is_some_and(|s| s.starts_with(' ')))
        {
            continue;
        }
        let reason = match e.args.outcome.as_str() {
            "hit" => "verified local cache hit",
            "restore" => e
                .args
                .reason
                .as_deref()
                .unwrap_or("missing output restored from the local content store"),
            "remote" => "fetched from the shared cache",
            "failed" => "action failed before a result was stored",
            "fresh" => "Cargo reused the compiled artifact",
            "built" => "Cargo built the artifact",
            "dep-info" => "unchanged Cargo dependencies verified by the daemon",
            "run" if e.args.reason.is_some() => e.args.reason.as_deref().unwrap(),
            "run" => {
                let old = prior(&e.cat, &e.name).and_then(|v| v.args.key.as_deref());
                match (old, e.args.key.as_deref()) {
                    (Some(a), Some(b)) if a == b => "same cache key, local manifest missing",
                    (Some(_), Some(_)) => {
                        let before = prior("target", &label).and_then(|t| t.args.key.as_deref());
                        if before.is_some() && fingerprint.is_some() && before != fingerprint {
                            "cache key changed: input files, tool or cache salt changed"
                        } else {
                            "cache key changed: check rule, dependencies, inputs or build configuration"
                        }
                    }
                    _ => "no reusable local entry; no previous key available for comparison",
                }
            }
            _ => "no detailed reason recorded",
        };
        decisions.push(Decision {
            action: &e.name,
            category: &e.cat,
            outcome: &e.args.outcome,
            reason,
        });
    }
    if decisions.is_empty() {
        decisions.push(Decision {
            action: &label,
            category: "target",
            outcome: "unknown",
            reason: "target evaluated without a recorded cache decision",
        });
    }
    if json {
        println!(
            "{}",
            serde_json::json!({"label":label,"trace":report.anvix.id,"success":report.anvix.success,"dropped":report.anvix.dropped,"decisions":decisions})
        );
    } else {
        println!("{label}  build {}", report.anvix.id);
        for d in decisions {
            println!("  {}  {}  {}", d.outcome, d.action, d.reason);
        }
        if report.anvix.dropped > 0 {
            println!(
                "  incomplete trace: {} events omitted",
                report.anvix.dropped
            );
        }
    }
    Ok(())
}
pub enum View {
    List,
    Show(Option<String>),
    Json(Option<String>),
    Diff {
        before: Option<String>,
        after: Option<String>,
    },
}

pub fn display(args: View) -> Result<()> {
    match render(args, &mut io::stdout().lock()) {
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
        {
            Ok(())
        }
        result => result,
    }
}
fn render(args: View, out: &mut impl Write) -> Result<()> {
    let ids = history()?;
    let read = |id: &str| -> Result<Report> { Ok(serde_json::from_slice(&fs::read(path(id))?)?) };
    use View::*;
    let get = |id: Option<String>| -> Result<&str> {
        match id {
            Some(id) => ids
                .iter()
                .find(|v| **v == id)
                .map(String::as_str)
                .context("unknown trace id"),
            None => ids
                .first()
                .map(String::as_str)
                .context("no recorded builds in this workspace"),
        }
    };
    match args {
        List => {
            for id in &ids {
                match read(id) {
                    Ok(r) => r.summary(out)?,
                    Err(e) => eprintln!("warning: skipping {id}: {e}"),
                }
            }
        }
        Diff { before, after } => {
            let (a, b) = match (before, after) {
                (None, None) => (
                    ids.get(1).context("need two recorded builds")?.as_str(),
                    ids[0].as_str(),
                ),
                (Some(a), Some(b)) => (get(Some(a))?, get(Some(b))?),
                _ => bail!("expected two known trace ids or no arguments"),
            };
            diff(read(a)?, read(b)?, out)?;
        }
        Json(id) => {
            io::copy(&mut fs::File::open(path(get(id)?))?, out)?;
        }
        Show(id) => read(get(id)?)?.show(out)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_previous_reports_and_render_cross_builds() {
        let report: Report = serde_json::from_str(
            r#"{
            "traceEvents":[],
            "anvix":{"id":"old","command":"build","targets":["//:player"],
              "cross":{"target":"aarch64-unknown-linux-gnu","zig":true},
              "release":true,"native":false,"daemon":true,"success":true,
              "duration_us":1000,"hashed":0,"reused":0,"hashed_bytes":0,"dropped":0}
        }"#,
        )
        .unwrap();
        let mut output = Vec::new();
        report.show(&mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("aarch64-unknown-linux-gnu zig //:player"));
        assert!(text.contains("1.00 ms"));
    }
}
