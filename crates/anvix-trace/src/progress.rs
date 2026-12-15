//! Build output is scoped to the current client. The daemon serves one request at a time.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{env, path::Path, time::Instant};
use std::{
    fmt,
    io::{self, IsTerminal, Write},
    sync::Mutex,
};
use tracing::{
    Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

pub const TARGET: &str = "anvix::progress";

#[macro_export]
macro_rules! progress {
    ($label:literal, $($arg:tt)+) => {
        tracing::info!(name: $label, target: $crate::progress::TARGET, $($arg)+)
    };
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Mode {
    pub verbose: bool,
    pub quiet: bool,
    pub json: bool,
    compact: bool,
    color: bool,
    pub cargo_color: Option<bool>,
}

#[derive(Default, Copy, Clone, Serialize, Deserialize)]
pub struct Counts {
    pub hit: usize,
    pub run: usize,
    pub restore: usize,
    pub remote: usize,
    #[serde(skip)]
    roots: usize,
}

static STATE: Mutex<Option<(Mode, Counts)>> = Mutex::new(None);

pub fn configure(verbose: bool, quiet: bool, color: Option<&str>, json: bool) -> Result<()> {
    let tty = io::stderr().is_terminal();
    let use_color = match color.unwrap_or("auto") {
        "always" => true,
        "never" => false,
        "auto" => {
            tty && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && env::var_os("TERM").is_none_or(|v| v != "dumb")
        }
        _ => bail!("--color expects auto, always or never"),
    };
    let mode = Mode {
        verbose,
        quiet,
        json,
        color: use_color,
        cargo_color: match color {
            Some("always" | "never") => Some(use_color),
            _ => None,
        },
        compact: tty && !verbose,
    };
    reset(mode, Counts::default());
    Ok(())
}

pub fn reset(mode: Mode, counts: Counts) {
    *STATE.lock().unwrap() = Some((mode, counts));
}
pub fn mode() -> Mode {
    STATE.lock().unwrap().unwrap_or_default().0
}
pub fn counts() -> Counts {
    STATE.lock().unwrap().unwrap_or_default().1
}

pub enum Action {
    Hit,
    Run,
    Restore,
    Remote,
}

pub fn action(status: Action, label: &str) {
    let mut state = STATE.lock().unwrap();
    let Some((mode, counts)) = state.as_mut() else {
        return;
    };
    match status {
        Action::Hit => counts.hit += 1,
        Action::Run => counts.run += 1,
        Action::Restore => counts.restore += 1,
        Action::Remote => counts.remote += 1,
    }
    let n = counts.hit + counts.run + counts.restore + counts.remote;
    let update = mode.compact && !mode.quiet && !mode.json && n.is_multiple_of(250);
    let detail = !mode.quiet && (!mode.compact || mode.json || n <= 5);
    drop(state);
    if update {
        progress!("BUILD", "{n} cache decisions · {label}");
    }
    if !detail {
        return;
    }
    match status {
        Action::Hit => tracing::info!(name: "HIT", target: TARGET, action = label),
        Action::Run => tracing::info!(name: "RUN", target: TARGET, action = label),
        Action::Restore => tracing::info!(name: "RESTORE", target: TARGET, action = label),
        Action::Remote => tracing::info!(name: "REMOTE", target: TARGET, action = label),
    }
}

pub fn artifact(label: &str, path: &Path) {
    let mode = mode();
    if let Some((_, counts)) = STATE.lock().unwrap().as_mut() {
        counts.roots += 1;
    }
    if mode.json {
        println!(
            "{}",
            json!({"type":"artifact","label":label,"path":path.to_string_lossy()})
        );
    } else if !mode.quiet {
        println!("{label} {}", path.display());
    }
}

pub fn finish(start: Instant, result: &Result<()>) {
    let mode = mode();
    let counts = counts();
    let elapsed = start.elapsed().as_secs_f64();
    let reused = counts.hit + counts.restore + counts.remote;
    let total = reused + counts.run;
    let rate = (total > 0).then(|| reused as f64 * 100.0 / total as f64);
    if mode.json {
        if let Err(err) = result {
            println!("{}", json!({"type":"error","message":format!("{err:#}")}));
        }
        println!(
            "{}",
            json!({"type":"summary","success":result.is_ok(),"duration_ms":elapsed*1000.0,"targets":counts.roots,"cache":counts,"reuse_percent":rate})
        );
    } else if !mode.quiet && result.is_ok() {
        let duration = if elapsed < 1.0 {
            format!("{:.2}ms", elapsed * 1000.0)
        } else {
            format!("{elapsed:.2}s")
        };
        let targets = counts.roots;
        let suffix = if targets == 1 { "" } else { "s" };
        let details = rate.map(|r| {
            format!(
                " · {reused}/{total} actions reused ({r:.1}%) · {} executed · {} restored · {} remote",
                counts.run, counts.restore, counts.remote
            )
        }).unwrap_or_default();
        progress!("FINISHED", "{duration} · {targets} target{suffix}{details}");
    }
}

pub struct Progress;

impl<S: Subscriber> Layer<S> for Progress {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mode = mode();
        if !mode.quiet {
            event.record(&mut Line {
                mode,
                label: event.metadata().name(),
            });
        }
    }
}

struct Line {
    mode: Mode,
    label: &'static str,
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "action" && self.mode.json {
            let _ = writeln!(
                io::stdout().lock(),
                "{}",
                json!({"type":"action","status":self.label,"name":value})
            );
        } else {
            self.print(value);
        }
    }
    fn record_debug(&mut self, _: &Field, value: &dyn fmt::Debug) {
        self.print(format_args!("{value:?}"));
    }
}
impl Line {
    fn print(&self, value: impl fmt::Display) {
        let label = self.label;
        if self.mode.json {
            let _ = writeln!(
                io::stdout().lock(),
                "{}",
                json!({"type":"progress","status":label,"message":value.to_string()})
            );
        } else if self.mode.color {
            let color = match label {
                "HIT" | "BUILT" | "FINISHED" => 32,
                "MISS" => 33,
                "RESTORE" | "REMOTE" => 35,
                "RUN" | "CARGO" => 36,
                _ => 34,
            };
            let _ = writeln!(
                io::stderr().lock(),
                " \x1b[1;{color}m{label}\x1b[0m  {value}"
            );
        } else {
            let _ = writeln!(io::stderr().lock(), " {label}  {value}");
        }
    }
}
