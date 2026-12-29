//! Keep parsing, help and shell completion on the same usage-rs declaration.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use usage_rs::complete::{Candidate, CompleteCtx};
use usage_rs::{Args, Cli, Subcommands, completion::Completion};

/// Build, test and run local projects with Anvix
#[derive(Cli)]
#[usage(bin="anvix",version=env!("CARGO_PKG_VERSION"),completion,unknown_flags="error",args_override_self=false)]
pub struct Anvix {
    /// Prefer ts or tyle when both scripts exist (alias --fe, overrides ANVIX_FRONTEND)
    #[usage(long, visible_alias = "fe", global, value_enum)]
    pub frontend: Vec<crate::frontend::Language>,
    #[usage(subcommand)]
    pub command: Commands,
}

#[derive(Subcommands)]
pub enum Commands {
    /// Create project build files
    Init(Directory),
    /// Generate TypeScript editor projects for build scripts
    Tsconfig(Directory),
    /// Inspect and reclaim the user-wide build cache
    Cache {
        #[usage(subcommand)]
        command: CacheCommand,
    },
    /// Clear workspace actions and file fingerprints
    Clean(Directory),
    /// Manage independent Git repositories under repos/
    Repo {
        #[usage(subcommand)]
        command: RepoCommand,
    },
    /// Fetch pinned external sources and apply workspace patches
    Fetch { name: Option<String> },
    /// Refresh one or all Git branches and tags in anvix.lock
    Update { name: Option<String> },
    /// List local source overrides, set NAME DIRECTORY or remove with --remove NAME
    Override {
        #[usage(long)]
        remove: bool,
        name: Option<String>,
        directory: Option<PathBuf>,
    },
    /// Export staged changes from a checkout of the pinned Git revision
    Patch {
        name: String,
        directory: PathBuf,
        #[usage(long)]
        output: PathBuf,
        /// Replace an existing patch declared for this source
        #[usage(long)]
        refresh: bool,
    },
    /// Export the standalone CLI and third-party notices
    Bundle {
        /// Package an already-built CLI, including a foreign executable
        #[usage(long)]
        binary: Option<PathBuf>,
        #[usage(value_hint=usage_rs::ValueHint::DirPath)]
        directory: PathBuf,
    },
    /// Check, format and edit Tyle modules with embedded tools
    Tyle {
        #[usage(subcommand)]
        command: TyleCommand,
    },
    /// Invoke the embedded TypeScript compiler with arguments after --
    Tsrs {
        #[usage(double_dash = "required")]
        args: Vec<String>,
    },
    /// Show available toolchains
    Toolchains {
        /// Print JSON
        #[usage(long)]
        json: bool,
    },
    /// Type-check build rules and validate the graph
    Check(Analysis),
    /// List unsafe Bash rules in selected targets and their dependencies
    Audit {
        #[usage(flatten)]
        analysis: Analysis,
        /// Print the findings as a JSON array
        #[usage(long)]
        json: bool,
        /// Exit unsuccessfully if any unsafe rules were found
        #[usage(long)]
        deny_unsafe: bool,
    },
    /// Print the resolved build graph as JSON
    Plan(Analysis),
    /// List targets affected by Git changes, including dependents
    Affected(Analysis),
    /// List labels or evaluate a quoted deps, rdeps, somepath or allpaths expression
    Query {
        #[usage(flatten)]
        analysis: Analysis,
        /// Filter by capability (build, run, test) or rule type (e.g. cargo_binary)
        #[usage(long)]
        kind: Option<String>,
        /// Print target metadata as a JSON array
        #[usage(long, conflicts = "--output")]
        json: bool,
        /// Output format (label, json, graph). Graph emits Graphviz DOT.
        #[usage(long, conflicts = "--json")]
        output: Option<String>,
    },
    /// Explain the latest recorded cache decision for one target
    Explain {
        #[usage(complete=targets)]
        target: String,
        /// Print the explanation as JSON
        #[usage(long)]
        json: bool,
    },
    /// Build targets and print their artifact paths
    Build(Build),
    /// Inspect runtime libraries, ELF sizes or linker retention chains
    Inspect {
        #[usage(flatten)]
        analysis: Analysis,
        #[usage(long)]
        libs: bool,
        /// Report ELF file, section, crate and function sizes
        #[usage(long)]
        size: bool,
        /// Compare --size against a cached Git revision or saved JSON report
        #[usage(long)]
        diff: Option<String>,
        /// Ask the Cargo binary's ELF linker why matching symbols are live
        #[usage(long)]
        why_live: Option<String>,
        #[usage(long)]
        json: bool,
    },
    /// Compare two files or two unpacked release directories
    Delta {
        base: PathBuf,
        target: PathBuf,
        #[usage(long, complete=delta_choices)]
        algorithm: String,
        #[usage(long)]
        output: PathBuf,
    },
    /// Export packages and checksums. --target accepts comma-separated triples.
    Package {
        #[usage(flatten)]
        analysis: Analysis,
        /// Output directory (default dist)
        #[usage(long)]
        out_dir: Option<PathBuf>,
        /// Comma-separated checksum algorithms: sha256 (default), blake3, or both
        #[usage(long, value_name="ALGORITHMS", complete=checksum_choices)]
        checksums: Option<String>,
        /// Previous package file for a single output
        #[usage(long)]
        delta_from: Option<PathBuf>,
        /// Explicit codec for --delta-from (bsdiff or zstd)
        #[usage(long, complete=delta_choices)]
        delta_algorithm: Option<String>,
        #[usage(flatten)]
        update: UpdateOptions,
    },
    /// Deploy selected systemd services to one Linux machine
    Deploy {
        #[usage(flatten)]
        options: Service,
        /// Restore the previous release without building
        #[usage(long)]
        rollback: bool,
    },
    /// Show systemd state for deployed services
    Status(Service),
    /// Read the journal of a deployed service
    Logs {
        #[usage(flatten)]
        options: Service,
        /// Stream new log entries (one target)
        #[usage(short = 'f', long)]
        follow: bool,
        /// Limit the initial entries (default 100)
        #[usage(short = 'n', long)]
        lines: Option<u32>,
    },
    /// Start deployed services
    Start(Service),
    /// Stop deployed services
    Stop(Service),
    /// Restart deployed services
    Restart(Service),
    /// List retained releases and the current and previous pointers
    History(Service),
    /// Restore the previous release without building
    Rollback(Service),
    /// Build and run one target. Forward program arguments after --
    Run {
        #[usage(flatten)]
        local: Local,
        /// Arguments passed verbatim to the program
        #[usage(double_dash = "required")]
        args: Vec<String>,
    },
    /// Build and execute tests
    Test {
        #[usage(flatten)]
        selection: Selection,
        /// Run only rule tests matching this regular expression
        #[usage(short = 't', long)]
        test_name_pattern: Option<String>,
        /// Report function coverage of TypeScript rule modules
        #[usage(long)]
        coverage: bool,
        /// Write JSON snapshots for selected rule tests
        #[usage(short = 'u', long)]
        update_snapshots: bool,
        /// Repeat tests when files change
        #[usage(long)]
        watch: bool,
    },
    /// Rebuild targets when files change
    Watch(Analysis),
    /// Generate compile_commands.json
    Compdb(Analysis),
    /// Inspect recorded build performance
    Trace {
        #[usage(subcommand)]
        command: Option<Trace>,
    },
    /// Inspect or stop the Linux workspace build worker
    Daemon {
        #[usage(subcommand)]
        command: Daemon,
    },
    /// Generate or install shell completions
    Completion(Completion),
    /// Print the CLI version
    Version,
    #[usage(name = "__daemon", hide)]
    Worker { jobs: usize },
}

#[derive(Subcommands)]
pub enum TyleCommand {
    /// Format Tyle files or directories (current directory by default, non-recursive)
    Fmt {
        /// Report unformatted files without writing them
        #[usage(long)]
        check: bool,
        paths: Vec<PathBuf>,
    },
    /// Serve the Tyle language server over stdio with the Anvix SDK
    Lsp,
    /// Print the declarations available in BUILD.tyl
    Sdk {
        /// Emit Tyle LSP initializationOptions for BUILD.tyl
        #[usage(long)]
        lsp: bool,
    },
    /// Compile and verify one .tyl file without executing it
    Check { file: PathBuf },
}

#[derive(Subcommands)]
pub enum RepoCommand {
    /// Create or resume a local checkout and enable its source override
    Edit {
        name: String,
        /// Local branch for a new checkout
        #[usage(long)]
        branch: Option<String>,
    },
    /// Save committed progress from one or all active repository checkouts
    Save { name: Option<String> },
    /// Restore one or all saved repo revisions without rewriting local history
    Restore { name: Option<String> },
    /// Lock one or all active Git branches at their local HEAD without fetching
    Pin {
        name: Option<String>,
        /// Also run Cargo update for this Git package using the local checkout
        #[usage(long)]
        cargo_package: Option<String>,
    },
    /// Publish pinned branches in dependency order, then the workspace
    Publish {
        /// Show the local plan without contacting remotes
        #[usage(long)]
        dry_run: bool,
    },
    /// Show local changes and commits ahead of or behind origin
    Status {
        name: Option<String>,
        /// Refresh remote tracking branches first
        #[usage(long)]
        fetch: bool,
    },
    /// Push the current branch to its configured destination without forcing
    Push {
        name: String,
        /// Contact the push remote and show proposed updates without sending commits
        #[usage(long)]
        dry_run: bool,
    },
    /// Fast-forward a clean checkout and update the source lock
    Update { name: String },
}

#[derive(Subcommands)]
pub enum CacheCommand {
    /// Show logical sizes and unreferenced blobs across all repositories
    Stats {
        #[usage(long)]
        json: bool,
    },
    /// Reclaim unreferenced blobs and evict stale or least recently used entries
    Gc {
        /// Preview the same eviction plan without deleting files
        #[usage(long)]
        dry_run: bool,
        /// Evict entries unused for this duration (e.g. 7d, 12h)
        #[usage(long)]
        max_age: Option<String>,
        /// Reduce the cache to this size (e.g. 10GiB, 500MB)
        #[usage(long)]
        max_size: Option<String>,
        #[usage(long)]
        json: bool,
    },
}

impl CacheCommand {
    pub fn run(self) -> anyhow::Result<()> {
        use anvix_cache::maintenance;
        use bytesize::ByteSize;
        match self {
            Self::Stats { json } => {
                let stats = maintenance::stats()?;
                if json {
                    println!("{}", serde_json::to_string(&stats)?);
                } else {
                    println!("Global cache  {}", stats.root.display());
                    println!(
                        "Actions       {}  {}  ({} invalid)",
                        stats.actions,
                        ByteSize(stats.manifest_bytes),
                        stats.invalid_actions
                    );
                    println!(
                        "CAS blobs     {}  {}",
                        stats.blobs,
                        ByteSize(stats.blob_bytes)
                    );
                    println!(
                        "Unreferenced  {}  {}",
                        stats.orphan_blobs,
                        ByteSize(stats.orphan_bytes)
                    );
                    println!(
                        "Downloads     {}  {}",
                        stats.downloads,
                        ByteSize(stats.download_bytes)
                    );
                    println!(
                        "Total         {}  ({} bytes)",
                        ByteSize(stats.total_bytes),
                        stats.total_bytes
                    );
                }
            }
            Self::Gc {
                dry_run,
                max_age,
                max_size,
                json,
            } => {
                let limit = max_size
                    .map(|s| {
                        s.parse::<ByteSize>()
                            .map(|n| n.0)
                            .map_err(anyhow::Error::msg)
                    })
                    .transpose()?;
                let age = match max_age {
                    Some(s) => Some(humantime::parse_duration(&s)?),
                    None if limit.is_none() => Some(maintenance::DEFAULT_AGE),
                    None => None,
                };
                let report = maintenance::gc(age, limit, dry_run)?;
                if json {
                    println!("{}", serde_json::to_string(&report)?);
                } else {
                    let (before, after) = (&report.before, &report.after);
                    println!("Global cache  {}", before.root.display());
                    println!(
                        "{} {}  ({} bytes) · {} actions · {} blobs · {} downloads",
                        if dry_run {
                            "Would reclaim"
                        } else {
                            "Reclaimed"
                        },
                        ByteSize(report.reclaimed_bytes),
                        report.reclaimed_bytes,
                        before.actions - after.actions,
                        before.blobs - after.blobs,
                        before.downloads - after.downloads
                    );
                    println!(
                        "{} → {}",
                        ByteSize(before.total_bytes),
                        ByteSize(after.total_bytes)
                    );
                }
            }
        }
        Ok(())
    }
}

#[derive(Subcommands)]
pub enum Daemon {
    /// Show whether the worker is running
    Status,
    /// Stop the worker
    Stop,
}

#[derive(Subcommands)]
pub enum Trace {
    /// List recorded builds
    List,
    /// Show timings for a build
    Show(Record),
    /// Export a Chrome trace
    Json(Record),
    /// Compare two builds, defaulting to the last two
    Diff {
        #[usage(complete=ids)]
        before: Option<String>,
        #[usage(complete=ids)]
        after: Option<String>,
    },
}

#[derive(Args)]
pub struct Record {
    /// Build ID, defaulting to the latest
    #[usage(complete=ids)]
    pub id: Option<String>,
}

#[derive(Args)]
pub struct Directory {
    /// Project directory, defaulting to the current directory
    #[usage(value_hint=usage_rs::ValueHint::DirPath)]
    pub directory: Option<PathBuf>,
}

#[derive(Args)]
#[usage(unknown_flags = "error", args_override_self = false)]
pub struct Selection {
    /// JSON object for build scripts, @file or - for standard input
    #[usage(long)]
    pub input: Option<String>,
    /// Show each action and Cargo argument list
    #[usage(short = 'v', long, conflicts = "--quiet")]
    pub verbose: bool,
    /// Suppress build progress and successful build paths
    #[usage(short = 'q', long)]
    pub quiet: bool,
    /// Color progress labels (auto, always, never)
    #[usage(long)]
    pub color: Option<String>,
    /// Maximum concurrent build jobs (default ANVIX_JOBS or available CPUs)
    #[usage(short = 'j', long)]
    pub jobs: Option<usize>,
    /// Select JS workspace packages by name or path glob
    #[usage(long)]
    pub filter: Option<String>,
    /// Select changed targets and dependents relative to HEAD
    #[usage(long)]
    pub affected: bool,
    /// Select changes relative to a Git revision
    #[usage(long)]
    pub since: Option<String>,
    /// Use the development profile
    #[usage(long, overrides = "--release")]
    pub debug: bool,
    /// Use the release profile (default)
    #[usage(long, overrides = "--debug")]
    pub release: bool,
    /// Optional project directory, then target labels such as :app or //lib:core
    #[usage(complete=targets)]
    pub targets: Vec<String>,
}

#[derive(Args)]
#[usage(unknown_flags = "error", args_override_self = false)]
pub struct Local {
    #[usage(flatten)]
    pub selection: Selection,
    /// Use Cargo's mutable output instead of taking a snapshot
    #[usage(long)]
    pub cargo_native: bool,
    /// Reuse the Linux workspace build worker (default on Linux)
    #[usage(long, overrides = "--no-daemon")]
    pub daemon: bool,
    /// Build in the foreground without a workspace worker
    #[usage(long, overrides = "--daemon")]
    pub no_daemon: bool,
}

#[derive(Args)]
#[usage(unknown_flags = "error", args_override_self = false)]
pub struct UpdateOptions {
    /// Sign an update for this application using ANVIX_UPDATE_KEY_FILE
    #[usage(long)]
    pub update_app: Option<String>,
    /// Platform identifier for update-<platform>.json
    #[usage(long)]
    pub update_platform: Option<String>,
    /// New semantic version recorded in the signed manifest
    #[usage(long)]
    pub update_version: Option<String>,
    /// Required previous semantic version for a signed delta
    #[usage(long)]
    pub delta_from_version: Option<String>,
}

#[derive(Args)]
#[usage(unknown_flags = "error", args_override_self = false)]
pub struct Analysis {
    #[usage(flatten)]
    pub selection: Selection,
    #[usage(flatten)]
    pub cross: Platform,
}

#[derive(Args)]
#[usage(unknown_flags = "error", args_override_self = false)]
pub struct Build {
    /// Stream progress, artifacts and final status as newline-delimited JSON
    #[usage(long)]
    pub json: bool,
    #[usage(flatten)]
    pub local: Local,
    #[usage(flatten)]
    pub cross: Platform,
}

#[derive(Args)]
#[usage(unknown_flags = "error", args_override_self = false)]
pub struct Service {
    #[usage(flatten)]
    pub analysis: Analysis,
    /// Apply on this Linux machine
    #[usage(long, conflicts = "--host")]
    pub local: bool,
    /// SSH destination (user@host or SSH config alias)
    #[usage(long)]
    pub host: Option<String>,
    /// Print the plan without building, connecting or installing
    #[usage(long)]
    pub dry_run: bool,
}

#[derive(Args, Default)]
pub struct Platform {
    /// Cross-compile for a Rust target triple
    #[usage(long,value_name="TRIPLE",complete=platforms)]
    pub target: Option<String>,
    /// Use Zig and cargo-zigbuild as cross toolchains
    #[usage(long, requires = "--target")]
    pub zig: bool,
    /// Target Linux glibc MAJOR.MINOR with --target and --zig
    #[usage(long, value_name = "VERSION", requires = "--zig")]
    pub glibc: Option<String>,
}

fn delta_choices<T>(_: &T, _: &CompleteCtx<'_>) -> Vec<Candidate<'static>> {
    ["bsdiff", "zstd"].into_iter().map(Candidate::new).collect()
}

fn checksum_choices<T>(_: &T, _: &CompleteCtx<'_>) -> Vec<Candidate<'static>> {
    ["sha256", "sha256,blake3", "blake3"]
        .into_iter()
        .map(Candidate::new)
        .collect()
}

fn platforms<T>(_: &T, _: &CompleteCtx<'_>) -> Vec<Candidate<'static>> {
    [
        "aarch64-unknown-linux-gnu",
        "aarch64-unknown-linux-musl",
        "x86_64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        "x86_64-pc-windows-gnu",
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "wasm32-wasip1",
        "wasm32-unknown-unknown",
    ]
    .into_iter()
    .map(Candidate::new)
    .collect()
}

fn ids<T>(_: &T, _: &CompleteCtx<'_>) -> Vec<Candidate<'static>> {
    crate::trace::history()
        .unwrap_or_default()
        .into_iter()
        .map(Candidate::new)
        .collect()
}

// Complete from successful graph analyses only. Tab must never evaluate a
// project's scripts, start its toolchain or take the workspace lock.
const INDEX: &str = ".anvix/completions-v3";
bitflags::bitflags! {
    #[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(from = "ActionFields", into = "ActionFields")]
    struct Actions: u8 {
        const BUILD   = 1 << 0;
        const RUN     = 1 << 1;
        const TEST    = 1 << 2;
        const CC      = 1 << 3;
        const PACKAGE = 1 << 4;
        const DEPLOY  = 1 << 5;
    }
}

// Used by both the v3 completion index and query --json.
#[derive(serde::Serialize, serde::Deserialize)]
struct ActionFields {
    build: bool,
    run: bool,
    test: bool,
    cc: bool,
    #[serde(default)]
    package: bool,
    deploy: bool,
}

impl From<ActionFields> for Actions {
    fn from(fields: ActionFields) -> Self {
        let mut actions = Self::empty();
        actions.set(Self::BUILD, fields.build);
        actions.set(Self::RUN, fields.run);
        actions.set(Self::TEST, fields.test);
        actions.set(Self::CC, fields.cc);
        actions.set(Self::PACKAGE, fields.package);
        actions.set(Self::DEPLOY, fields.deploy);
        actions
    }
}

impl From<Actions> for ActionFields {
    fn from(actions: Actions) -> Self {
        Self {
            build: actions.contains(Actions::BUILD),
            run: actions.contains(Actions::RUN),
            test: actions.contains(Actions::TEST),
            cc: actions.contains(Actions::CC),
            package: actions.contains(Actions::PACKAGE),
            deploy: actions.contains(Actions::DEPLOY),
        }
    }
}

type Index = BTreeMap<String, Actions>;
fn index_bytes(dir: &Path) -> Option<Vec<u8>> {
    let path = dir.join(INDEX);
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
    {
        return None;
    }
    fs::read(path).ok()
}

fn decode_labels(bytes: Option<&[u8]>) -> Index {
    let mut index: Index = bytes
        .and_then(|data| anvix_cache::decode(data).ok())
        .unwrap_or_default();
    index.retain(|label, _| label.starts_with("//") && crate::graph::label("", label).is_ok());
    index
}

pub fn index(
    graph: &crate::graph::Graph,
    rules: &crate::graph::Declarations,
    packages: &BTreeSet<String>,
    full: bool,
) -> std::io::Result<()> {
    let old = index_bytes(Path::new("."));
    // Postcard encodes a map as a length and a sequence of key/value pairs.
    // Borrow the sorted declarations and compare bytes before decoding an old index.
    let mut names: Vec<_> = rules
        .iter()
        .map(|(label, rule)| {
            let rule = if matches!(rule.kind, crate::graph::Kind::Alias)
                && graph.nodes.contains_key(label)
            {
                &graph.nodes[graph.actual(label)]
            } else {
                rule
            };
            (label.as_str(), actions(rule))
        })
        .collect();
    let mut bytes = postcard::to_stdvec(&names).map_err(std::io::Error::other)?;
    if old.as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    if !full && old.is_some() {
        let previous = decode_labels(old.as_deref());
        let count = names.len();
        names.extend(
            previous
                .iter()
                .filter(|(label, _)| {
                    !packages.contains(crate::graph::package(label)) && !rules.contains_key(*label)
                })
                .map(|(label, flags)| (label.as_str(), *flags)),
        );
        if names.len() != count {
            names.sort_unstable_by_key(|&(label, _)| label);
            bytes = postcard::to_stdvec(&names).map_err(std::io::Error::other)?;
            if old.as_deref() == Some(bytes.as_slice()) {
                return Ok(());
            }
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(".anvix")?;
    file.write_all(&bytes)?;
    file.persist(INDEX)?;
    Ok(())
}

fn targets<T>(_: &T, ctx: &CompleteCtx<'_>) -> Vec<Candidate<'static>> {
    if ctx.command_words.iter().any(|s| s == "--") {
        return vec![];
    }
    let mut words = ctx.command_words.iter();
    let first = loop {
        match words.next() {
            Some(s)
                if matches!(
                    s.as_str(),
                    "--target"
                        | "--frontend"
                        | "--fe"
                        | "--lines"
                        | "-n"
                        | "--host"
                        | "--checksums"
                        | "--input"
                        | "--delta-from"
                        | "--delta-algorithm"
                        | "--update-app"
                        | "--update-platform"
                        | "--update-version"
                        | "--delta-from-version"
                        | "--out-dir"
                        | "--color"
                        | "--output"
                        | "--kind"
                        | "--filter"
                        | "--since"
                        | "--jobs"
                        | "-j"
                ) =>
            {
                words.next();
            }
            Some(s) if s.starts_with('-') => continue,
            s => break s,
        }
    };
    let dir = first
        .filter(|s| !s.starts_with("//") && !s.starts_with(':'))
        .map(Path::new)
        .filter(|p| p.is_dir())
        .unwrap_or(Path::new("."));
    let op = ctx
        .command_path
        .last()
        .map(|(cmd, _)| cmd.name)
        .unwrap_or_default();
    let mut names = BTreeSet::new();
    if op != "run" {
        names.extend([":all".to_owned(), "//...".to_owned()]);
    }
    let required = match op {
        "build" | "watch" => Actions::BUILD,
        "test" => Actions::TEST,
        "package" => Actions::PACKAGE,
        "deploy" | "status" | "logs" | "start" | "stop" | "restart" | "history" | "rollback" => {
            Actions::DEPLOY
        }
        "run" => Actions::RUN,
        "compdb" => Actions::CC,
        _ => Actions::empty(),
    };
    for (label, actions) in decode_labels(index_bytes(dir).as_deref()) {
        if !actions.contains(required) {
            continue;
        }
        if let Some(local) = label.strip_prefix("//:") {
            names.insert(if ctx.prefix.starts_with(':') || ctx.prefix.is_empty() {
                format!(":{local}")
            } else {
                local.to_owned()
            });
        } else if op != "run" {
            let pkg = crate::graph::package(&label);
            names.insert(format!("//{pkg}:all"));
            for dir in Path::new(pkg)
                .ancestors()
                .filter(|p| !p.as_os_str().is_empty())
            {
                names.insert(format!("//{}/...", dir.display()));
            }
        }
        names.insert(label);
    }
    names.into_iter().map(Candidate::new).collect()
}

impl From<Analysis> for Build {
    fn from(a: Analysis) -> Self {
        Self {
            json: false,
            local: Local {
                selection: a.selection,
                cargo_native: false,
                daemon: false,
                no_daemon: true,
            },
            cross: a.cross,
        }
    }
}

fn actions(rule: &crate::graph::Rule) -> Actions {
    use crate::graph::Kind;
    let kind = &rule.kind;
    let test = kind.is_test() || matches!(kind, Kind::JsTask(_) if rule.name=="test");
    ActionFields {
        build: !kind.service()
            && !test
            && !matches!(
                kind,
                Kind::CommandRun { .. } | Kind::UvRun(_) | Kind::ConfigSetting { .. }
            ),
        run: kind.runnable(),
        test,
        cc: kind.cc().is_some(),
        package: kind.is_package(),
        deploy: kind.is_deployment(),
    }
    .into()
}

#[derive(Default)]
pub struct ReportOptions {
    pub deny_unsafe: bool,
    pub filter: Option<String>,
    pub dot: bool,
}

pub fn audit(graph: &crate::graph::Graph, json: bool, deny: bool) -> anyhow::Result<()> {
    use crate::graph::Kind;
    #[derive(serde::Serialize)]
    struct Finding<'a> {
        label: &'a str,
        rule: &'static str,
        file: Option<&'a str>,
    }
    let mut findings = Vec::new();
    for (label, node) in &graph.nodes {
        let Some(source) = &node.unsafe_bash else {
            continue;
        };
        let rule = match node.kind {
            Kind::CommandRun { .. } => "bash.run",
            Kind::CommandTest { .. } => "bash.test",
            Kind::ToolBuild { .. } => "bash.build",
            Kind::Genrule { .. } => "bash.generate",
            _ => anyhow::bail!("invalid unsafe Bash metadata on {label}"),
        };
        findings.push(Finding {
            label,
            rule,
            file: source.file.as_deref(),
        });
    }
    findings.sort_unstable_by_key(|row| row.label);
    if json {
        println!("{}", serde_json::to_string_pretty(&findings)?);
    } else {
        for row in &findings {
            println!(
                "{}  {}  {}",
                row.label,
                row.rule,
                row.file.unwrap_or("<inline>")
            );
        }
        println!("Unsafe Bash targets: {}", findings.len());
    }
    anyhow::ensure!(
        !deny || findings.is_empty(),
        "unsafe Bash targets found: {}",
        findings.len()
    );
    Ok(())
}

pub fn query(
    graph: &crate::graph::Graph,
    expression: Option<&crate::query::Expr>,
    options: ReportOptions,
    json: bool,
) -> anyhow::Result<()> {
    let filter = options.filter.as_deref();
    let mut rows = Vec::new();
    let mut selected = BTreeSet::new();
    let labels = match expression {
        Some(expr) => expr.evaluate(graph),
        None => graph.nodes.keys().map(String::as_str).collect(),
    };
    for label in labels {
        let rule = &graph.nodes[label];
        if filter.is_none() && !json && !options.dot {
            println!("{label}");
            continue;
        }
        let actions = actions(&graph.nodes[graph.actual(label)]);
        let kind = rule.kind.tag();
        let matches = match filter {
            None => true,
            Some("build") => actions.contains(Actions::BUILD),
            Some("run") => actions.contains(Actions::RUN),
            Some("test") => actions.contains(Actions::TEST),
            Some(other) => other == kind,
        };
        if !matches {
            continue;
        }
        if options.dot {
            selected.insert(label);
        } else if json {
            rows.push(
                serde_json::json!({"label":label,"kind":kind,"actions":actions,"deps":rule.deps}),
            );
        } else {
            println!("{label}");
        }
    }
    if options.dot {
        println!("digraph dependencies {{");
        for label in &selected {
            println!("  {label:?};");
            for dep in &graph.nodes[*label].deps {
                if selected.contains(dep.as_str()) {
                    println!("  {label:?} -> {dep:?};");
                }
            }
        }
        println!("}}");
    } else if json {
        println!("{}", serde_json::to_string(&rows)?);
    }
    Ok(())
}

impl Selection {
    pub fn configure(&self, json: bool) -> anyhow::Result<crate::input::Scope> {
        anvix_trace::progress::configure(self.verbose, self.quiet, self.color.as_deref(), json)?;
        crate::input::load(self.input.as_deref())
    }
}
