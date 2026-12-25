//! Read target imports as data. Only declared SDKs can supply runtime libraries.
mod binary;

use crate::Run;
use anvix_platform as platform;
use anvix_platform::files::safe;
use anyhow::{Context as _, Result, bail, ensure};
use binary::{Abi, glibc_limit, read};
use platform::patterns::Patterns;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const TOOL: &str = "anvix:app";

#[derive(Deserialize)]
struct Group {
    id: String,
    directory: String,
    patterns: Vec<String>,
    required: bool,
    #[serde(default)]
    plugins: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    licenses: Vec<String>,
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
    #[serde(rename = "maxGlibc")]
    max_glibc: Option<String>,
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
    ensure!(out == "app/.ready", "invalid app output");
    validated(args, count).map(|_| ())
}

fn validated(args: &[String], count: usize) -> Result<Policy> {
    let p = parse(args)?;
    if let Some(version) = &p.max_glibc {
        ensure!(p.os == "linux", "maxGlibc requires Linux");
        glibc_limit(version)?;
    }
    ensure!(
        count == 1 + p.groups.len() + usize::from(p.pinned),
        "invalid app output or dependencies"
    );
    ensure!(
        matches!(p.os.as_str(), "linux" | "macos" | "windows"),
        "unsupported app platform"
    );
    filename(&p.executable)?;
    let mut ids = BTreeSet::new();
    for g in &p.groups {
        filename(&g.id)?;
        ensure!(ids.insert(&g.id), "duplicate runtime group {}", g.id);
        for (dir, patterns) in &g.plugins {
            safe(dir)?;
            ensure!(
                !dir.contains(['\\', ':']) && !patterns.is_empty(),
                "invalid plugin directory"
            );
            for pattern in patterns {
                filename(pattern)?;
                platform::patterns::validate(pattern)?;
            }
        }
        for path in &g.licenses {
            safe(path)?;
            ensure!(!path.contains(['\\', ':']), "invalid license path");
        }
        ensure!(
            !g.patterns.is_empty() || !g.plugins.is_empty() || !g.licenses.is_empty(),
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
        platform::patterns::validate(pattern)?;
    }
    Ok(p)
}

pub fn required_tool(args: &[String]) -> Result<Option<&'static str>> {
    let p = parse(args)?;
    Ok(if p.pinned || p.groups.is_empty() || p.os == "windows" {
        None
    } else if p.os == "linux" {
        Some("patchelf")
    } else {
        Some("install_name_tool")
    })
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub required_by: BTreeSet<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Report {
    pub binary: String,
    pub libraries: Vec<Library>,
}

struct Classifier {
    system: Patterns,
    exclude: Patterns,
    groups: Vec<Patterns>,
    strict: bool,
}

impl Classifier {
    fn new(p: &Policy) -> Result<Self> {
        let compile = |patterns: &[String]| Patterns::names(patterns, p.os != "windows");
        Ok(Self {
            system: compile(&p.system)?,
            exclude: compile(&p.exclude)?,
            groups: p
                .groups
                .iter()
                .map(|g| compile(&g.patterns))
                .collect::<Result<_>>()?,
            strict: p.strict,
        })
    }
    fn classify(&self, name: &str) -> Result<(&'static str, Option<usize>)> {
        let path = Path::new(name);
        let mut choices = Vec::new();
        if self.system.matches(path) {
            choices.push(("system", None));
        }
        if self.exclude.matches(path) {
            choices.push(("excluded", None));
        }
        for (i, g) in self.groups.iter().enumerate() {
            if g.matches(path) {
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
}
impl Policy {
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
// Scoped to one staging operation. A case-sensitive host may contain two
// spellings of a DLL even when one spelling exactly matches the PE import.
#[derive(Default)]
struct DllIndex(BTreeMap<PathBuf, BTreeMap<String, Option<PathBuf>>>);

impl DllIndex {
    fn resolve(&mut self, directory: &Path, name: &str) -> Result<PathBuf> {
        let entries = match self.0.entry(directory.to_owned()) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let mut files = BTreeMap::new();
                for entry in fs::read_dir(directory)? {
                    let path = entry?.path();
                    if let Some(file) = path.file_name().and_then(|n| n.to_str()) {
                        files
                            .entry(file.to_ascii_lowercase())
                            .and_modify(|p| *p = None)
                            .or_insert(Some(path));
                    }
                }
                e.insert(files)
            }
        };
        entries
            .get(&name.to_ascii_lowercase())
            .with_context(|| format!("missing DLL {name}"))?
            .clone()
            .with_context(|| format!("ambiguous DLL {name}"))
    }
}

fn sdk_file(marker: &Path, dir: &str, name: &str, dlls: Option<&mut DllIndex>) -> Result<PathBuf> {
    let root = marker
        .parent()
        .context("missing SDK root")?
        .canonicalize()?;
    let directory = root.join(dir).canonicalize()?;
    ensure!(directory.starts_with(&root), "SDK directory escapes root");
    let file = match dlls {
        Some(index) => index.resolve(&directory, name)?,
        None => directory.join(name),
    };
    let file = file.canonicalize()?;
    ensure!(
        file.starts_with(root) && file.is_file(),
        "invalid SDK library {name}"
    );
    Ok(file)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Executable,
    Plugin,
    Library,
}

impl Role {
    fn rpath(self) -> &'static str {
        match self {
            Self::Executable => "$ORIGIN/../lib",
            Self::Plugin => "$ORIGIN:$ORIGIN/..",
            Self::Library => "$ORIGIN",
        }
    }

    fn framework_prefix(self) -> &'static str {
        match self {
            Self::Executable => "@executable_path/../Frameworks",
            Self::Plugin => "@loader_path/../../Frameworks",
            Self::Library => "@loader_path",
        }
    }
}

fn extras(
    p: &Policy,
    deps: &[PathBuf],
    root: &Path,
    queue: &mut VecDeque<(String, Role)>,
) -> Result<()> {
    for (g, marker) in p.groups.iter().zip(&deps[1..]) {
        let base = marker
            .parent()
            .context("missing SDK root")?
            .canonicalize()?;
        for license in &g.licenses {
            let src = base.join(license).canonicalize()?;
            ensure!(
                src.starts_with(&base) && src.is_file(),
                "invalid SDK license {license}"
            );
            let dir = if p.os == "macos" {
                "Resources/licenses"
            } else {
                "licenses"
            };
            let dest = root.join(dir).join(&g.id).join(license);
            fs::create_dir_all(dest.parent().unwrap())?;
            ensure!(!dest.exists(), "duplicate license {license}");
            fs::copy(src, dest)?;
        }
        for (dir, patterns) in &g.plugins {
            let folder = base.join(dir).canonicalize()?;
            ensure!(folder.starts_with(&base), "plugin dir escapes SDK");
            let prefix = match p.os.as_str() {
                "macos" => "PlugIns/",
                "linux" => "lib/",
                _ => "",
            };
            let leaf = dir.rsplit('/').next().unwrap();
            filename(leaf)?;
            let names = fs::read_dir(folder)?
                .map(|e| {
                    e?.file_name()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("non-UTF-8 plugin"))
                })
                .collect::<Result<BTreeSet<_>>>()?;
            let mut selected = BTreeSet::new();
            for pattern in patterns {
                let matcher = Patterns::names(std::slice::from_ref(pattern), p.os != "windows")?;
                let mut matches = names
                    .iter()
                    .filter(|name| matcher.matches(Path::new(name)))
                    .peekable();
                ensure!(
                    matches.peek().is_some(),
                    "{}: missing plugin {dir}/{pattern}",
                    g.id
                );
                selected.extend(matches);
            }
            for name in selected {
                filename(name)?;
                let path = format!("{prefix}{leaf}/{name}");
                copy(&sdk_file(marker, dir, name, None)?, &root.join(&path))?;
                queue.push_back((path, Role::Plugin));
            }
        }
    }
    Ok(())
}

// The CAS stores regular files only. Reconstruct same-directory SONAME links
// at export time, after relocation, without following links on the host.
pub(crate) const LINK_MAGIC: &[u8] = b"anvix-links-v1\n";
fn record_links(
    p: &Policy,
    deps: &[PathBuf],
    root: &Path,
    libs: &BTreeMap<String, Library>,
    dest: &Path,
) -> Result<()> {
    let mut links = BTreeMap::new();
    for (group, marker) in p.groups.iter().zip(&deps[1..]) {
        if p.os == "windows" || marker.file_name().is_none_or(|n| n != ".anvix-sdk") {
            continue;
        }
        let paths: BTreeMap<String, String> = serde_json::from_slice(&fs::read(marker)?)?;
        for item in libs.values().filter(|l| l.sdk.as_ref() == Some(&group.id)) {
            let Some(source) = item.source.as_deref() else {
                continue;
            };
            let Some(target) = paths.get(source) else {
                continue;
            };
            if Path::new(source).parent() != Path::new(target).parent() {
                continue;
            }
            let leaf = target.rsplit('/').next().unwrap();
            filename(leaf)?;
            let dir = if p.os == "linux" { "lib" } else { "Frameworks" };
            let name = format!("{dir}/{}", item.name);
            let real = root.join(dir).join(leaf);
            let staged = root.join(&name);
            if real.exists() {
                ensure!(
                    fs::read(&real)? == fs::read(&staged)?,
                    "conflicting runtime alias {leaf}"
                );
            } else {
                copy(&staged, &real)?;
            }
            links.insert(name, leaf.to_owned());
        }
    }
    let mut body = Vec::new();
    if !links.is_empty() {
        body.extend_from_slice(LINK_MAGIC);
        serde_json::to_writer(&mut body, &links)?;
    }
    fs::write(dest, body)?;
    Ok(())
}

pub fn build(run: Run, args: &[String], deps: &[PathBuf], tool: &Path, dest: &Path) -> Result<()> {
    let p = validated(args, deps.len())?;
    let limit = p.max_glibc.as_deref().map(glibc_limit).transpose()?;
    let classifier = Classifier::new(&p)?;
    let root = dest.parent().context("missing app output directory")?;
    let windows = p.os == "windows";
    let mut dlls = windows.then(DllIndex::default);
    let mac = p.os == "macos";
    let (binary, lib) = match p.os.as_str() {
        "linux" => (format!("bin/{}", p.executable), "lib"),
        "macos" => (format!("MacOS/{}", p.executable), "Frameworks"),
        _ if p.executable.to_ascii_lowercase().ends_with(".exe") => (p.executable.clone(), ""),
        _ => (format!("{}.exe", p.executable), ""),
    };
    let patch = if p.pinned { deps.last().unwrap() } else { tool };
    copy(&deps[0], &root.join(&binary))?;
    let mut queue = VecDeque::from([(binary.clone(), Role::Executable)]);
    let mut libs = BTreeMap::<String, Library>::new();
    extras(&p, deps, root, &mut queue)?;
    let mut abi: Option<Abi> = None;
    while let Some((relative, role)) = queue.pop_front() {
        let path = root.join(&relative);
        let object = read(&path, limit)?;
        ensure!(
            object.abi.matches(&p.os, abi.as_ref()),
            "incompatible binary {relative}"
        );
        if role == Role::Executable {
            abi = Some(object.abi);
        }
        let mut changes = Vec::new();
        for import in &object.imports {
            let name = if mac {
                import.rsplit('/').next().unwrap()
            } else {
                import
            };
            filename(name)?;
            let key = p.normalize(name);
            let item = match libs.entry(key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let (kind, index) = classifier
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
                        let src = sdk_file(&deps[i + 1], &g.directory, name, dlls.as_mut())
                            .with_context(|| {
                                format!(
                                    "{}: missing or invalid {name} required by {relative}",
                                    g.id
                                )
                            })?;
                        let target = if windows {
                            name.into()
                        } else {
                            format!("{lib}/{name}")
                        };
                        copy(&src, &root.join(&target))?;
                        queue.push_back((target, Role::Library));
                        item.sdk = Some(g.id.clone());
                        item.source = Some(format!("{}/{name}", g.directory));
                    }
                    entry.insert(item)
                }
            };
            item.required_by.insert(relative.clone());
            if mac && item.sdk.is_some() {
                let prefix = role.framework_prefix();
                changes.push((import, format!("{prefix}/{name}")));
            }
        }
        if mac && (role == Role::Library || !changes.is_empty()) {
            let mut cmd = Command::new(patch);
            if role == Role::Library {
                cmd.arg("-id").arg(format!(
                    "@rpath/{}",
                    relative.strip_prefix("Frameworks/").unwrap()
                ));
            }
            for (from, to) in &changes {
                cmd.arg("-change").arg(from).arg(to);
            }
            run(cmd.arg(&path))?;
            let staged = read(&path, limit)?;
            ensure!(
                changes.iter().all(|(_, to)| staged.imports.contains(to)),
                "invalid install names in {relative}"
            );
        } else if p.os == "linux" && (!p.groups.is_empty() || p.pinned) {
            let rpath = role.rpath();
            run(Command::new(patch).args(["--set-rpath", rpath]).arg(&path))?;
            let staged = read(&path, limit)?;
            ensure!(
                staged.paths == [rpath] && staged.imports == object.imports,
                "invalid relocated ELF {relative}"
            );
        }
    }
    for group in p.groups.iter().filter(|g| g.required) {
        for pattern in &group.patterns {
            let matcher = Patterns::names(&[p.normalize(pattern)], true)?;
            ensure!(
                libs.iter()
                    .any(|(name, item)| item.sdk.as_ref() == Some(&group.id)
                        && matcher.matches(Path::new(name))),
                "{}: missing required import {pattern}",
                group.id
            );
        }
    }
    record_links(&p, deps, root, &libs, dest)?;
    let report = Report {
        binary,
        libraries: libs.into_values().collect(),
    };
    fs::write(
        root.join("libraries.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;

    Ok(())
}

/// Read the staged report or inspect direct imports in a standalone binary.
pub fn inspect(path: &Path, staged: bool) -> Result<Report> {
    let report = if staged {
        serde_json::from_slice(&fs::read(path.with_file_name("libraries.json"))?)?
    } else {
        let binary = path.file_name().unwrap().to_string_lossy().into_owned();
        let libraries = read(path, None)?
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
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_imports_share_a_case_insensitive_directory_index() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(root.join("First.DLL"), "a")?;
        fs::write(root.join("Second.dll"), "b")?;
        let mut index = DllIndex::default();
        assert_eq!(index.resolve(root, "FIRST.dll")?, root.join("First.DLL"));
        assert_eq!(index.resolve(root, "second.DLL")?, root.join("Second.dll"));
        assert_eq!(index.0.len(), 1);
        if !root.join("first.dll").exists() {
            fs::write(root.join("first.dll"), "c")?;
            let err = DllIndex::default().resolve(root, "First.DLL").unwrap_err();
            assert!(err.to_string().contains("ambiguous DLL"));
        }
        Ok(())
    }

    #[test]
    fn resolve_relocation_tools_without_executing_target_code() {
        for (os, pinned, expected) in [
            ("linux", false, Some("patchelf")),
            ("linux", true, None),
            ("macos", false, Some("install_name_tool")),
            ("windows", false, None),
        ] {
            let args = [serde_json::json!({
                "os":os, "executable":"demo","pinned":pinned,
                "groups":[{"id":"media","directory":"lib","patterns":["codec.*"],"required":true}],
                "system":[],"exclude":[],"strict":true
            })
            .to_string()];
            validate(&args, "app/.ready", 2 + usize::from(pinned)).unwrap();
            assert_eq!(required_tool(&args).unwrap(), expected);
            assert!(validate(&args, "app/.ready", 1).is_err());
        }
    }
}
