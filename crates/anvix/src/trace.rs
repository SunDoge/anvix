//! One Chrome trace per build. Only one build runs at a time in a process,
//! including daemon requests. DICE and Rayon workers append completed slices.
use super::*;
use std::{
    io::{self, Write},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const DIR: &str = ".anvix/traces";
const KEEP: usize = 100;
const MAX_EVENTS: usize = 100_000;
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
    fingerprint_hits: Option<fingerprint::Hits>,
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
}

pub struct Span<'a> {
    start: Instant,
    cat: &'static str,
    name: &'a str,
    pub outcome: &'static str,
    pub bytes: Option<u64>,
}

pub fn span<'a>(cat: &'static str, name: &'a str) -> Span<'a> {
    Span {
        start: Instant::now(),
        cat,
        name,
        outcome: "",
        bytes: None,
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        let dur = self.start.elapsed().as_micros() as u64;
        let mut guard = RECORD.lock().unwrap();
        let Some((start, report)) = guard.as_mut() else {
            return;
        };
        let Some(offset) = self.start.checked_duration_since(*start) else {
            return;
        };
        if report.events.len() >= MAX_EVENTS {
            report.anvix.dropped += 1;
            return;
        }
        report.events.push(Event {
            ph: 'X',
            pid: std::process::id(),
            tid: THREAD.with(|tid| *tid),
            ts: offset.as_micros() as u64,
            dur,
            cat: self.cat.into(),
            name: self.name.into(),
            args: Args {
                outcome: self.outcome.into(),
                bytes: self.bytes,
            },
        });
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
    ) -> Self {
        let enabled = env::var_os("ANVIX_TRACE").is_none_or(|s| s != "0");
        if enabled {
            let summary = Summary {
                started_us: now_us(),
                command: command.into(),
                targets: targets.to_vec(),
                release,
                native,
                daemon,
                jobs: scheduler::jobs(),
                ..Default::default()
            };
            fingerprint::reset_stats();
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
        (s.hashed, s.hashed_bytes, hits) = fingerprint::stats();
        s.reused = hits.total();
        s.fingerprint_hits = Some(hits);
        if let Err(e) = save(report) {
            eprintln!("warning: could not save Anvix trace: {e:#}");
        }
    }
}

pub fn platform(c: &Cross) {
    if let Some((_, report)) = RECORD.lock().unwrap().as_mut() {
        report.anvix.cross = Some(c.clone());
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

pub(crate) fn history() -> Result<Vec<String>> {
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
    f.write_all(&serde_json::to_vec(&report)?)?;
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

pub fn cli(args: Option<cli::Trace>) -> Result<()> {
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
fn render(args: Option<cli::Trace>, out: &mut impl Write) -> Result<()> {
    let ids = history()?;
    let read = |id: &str| -> Result<Report> { Ok(serde_json::from_slice(&fs::read(path(id))?)?) };
    use cli::Trace::*;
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
        Some(List) => {
            for id in &ids {
                match read(id) {
                    Ok(r) => r.summary(out)?,
                    Err(e) => eprintln!("warning: skipping {id}: {e}"),
                }
            }
        }
        Some(Diff { before, after }) => {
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
        Some(Json(r)) => {
            io::copy(&mut fs::File::open(path(get(r.id)?))?, out)?;
        }
        Some(Show(r)) => read(get(r.id)?)?.show(out)?,
        None => read(get(None)?)?.show(out)?,
    }
    Ok(())
}
