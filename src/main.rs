use anyhow::{Context as _, Result, bail, ensure};
use rquickjs::{
    CatchResultExt, Context, Module, Runtime,
    loader::{FileResolver, ScriptLoader},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Component, Path, PathBuf},
    process::Command,
    time::Instant,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    bin: String,
    cpp: Vec<Cpp>,
    #[serde(default)]
    assets: BTreeMap<String, Asset>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cpp {
    src: String,
    #[serde(default)]
    flags: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Asset {
    File {
        file: String,
    },
    Gen {
        tool: String,
        inputs: Vec<String>,
        args: Vec<String>,
        output: String,
    },
}

fn key(x: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&x)?)))
}
fn hash(p: &Path) -> Result<String> {
    let mut f = fs::File::open(p).with_context(|| p.display().to_string())?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn tree(p: &Path) -> Result<BTreeMap<PathBuf, String>> {
    let mut map = BTreeMap::new();
    for ent in fs::read_dir(p)? {
        let path = ent?.path();
        if path.is_dir() {
            map.extend(tree(&path)?)
        } else {
            map.insert(path.clone(), hash(&path)?);
        }
    }
    Ok(map)
}
fn safe(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && Path::new(s)
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "expected project-relative path: {s}"
    );
    Ok(())
}
fn find(tool: &str) -> Result<PathBuf> {
    for p in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        let exe = p.join(tool);
        if exe.is_file() {
            return Ok(exe.canonicalize()?);
        }
    }
    bail!("missing tool {tool} on PATH")
}
fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd.status().with_context(|| format!("starting {cmd:?}"))?;
    ensure!(status.success(), "{cmd:?} exited with {status}");
    Ok(())
}
// Cache a complete action directory so DLL sidecars are validated too.
fn action(
    label: &str,
    id: &str,
    name: &str,
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let dir = Path::new(".anvix/cache").join(id);
    let stamp = dir.with_extension("json");
    let output = dir.join(name);
    if output.is_file() && stamp.is_file() && fs::read(&stamp)? == serde_json::to_vec(&tree(&dir)?)?
    {
        eprintln!(" HIT  {label}");
        return Ok(output.canonicalize()?);
    }
    eprintln!(" RUN  {label}");
    if dir.exists() {
        fs::remove_dir_all(&dir)?
    }
    if stamp.exists() {
        fs::remove_file(&stamp)?
    }
    fs::create_dir_all(&dir)?;
    build(&dir)?;
    ensure!(output.is_file(), "missing output {}", output.display());
    fs::write(stamp, serde_json::to_vec(&tree(&dir)?)?)?;
    Ok(output.canonicalize()?)
}
fn plan(ts: &Path) -> Result<Project> {
    let mut deps = vec![];
    for f in ["build.ts", "anvix.d.ts", "tsconfig.json"] {
        deps.push(hash(Path::new(f))?)
    }
    let rules = Path::new("rules");
    let id = key((
        "sdk-v1",
        deps,
        if rules.exists() {
            tree(rules)?
        } else {
            BTreeMap::new()
        },
        hash(ts)?,
    ))?;
    let path = action("tsrs + QuickJS", &id, "plan.json", |dir| {
        run(Command::new(ts)
            .args(["--pretty", "false", "--outDir"])
            .arg(dir))?;
        let rt = Runtime::new()?;
        rt.set_memory_limit(64 * 1024 * 1024);
        let start = Instant::now();
        rt.set_interrupt_handler(Some(Box::new(move || start.elapsed().as_secs() > 2)));
        rt.set_loader(FileResolver::default(), ScriptLoader::default());
        let json=Context::full(&rt)?.with(|ctx|->Result<String>{
 ctx.eval::<(),_>("globalThis.build = p => { if(globalThis.__plan) throw Error('duplicate build'); globalThis.__plan=JSON.stringify(p) }")?;
 let eval=||->rquickjs::Result<String>{
 Module::evaluate(ctx.clone(),dir.join("entry.js").to_string_lossy().as_bytes(), "import './build.js'")?.finish::<()>()?;
 ctx.globals().get("__plan")
 };
 eval().catch(&ctx).map_err(|e|anyhow::anyhow!("build.ts must call build() once: {e}"))
 })?;
        let project: Project = serde_json::from_str(&json)?;
        fs::write(dir.join("plan.json"), serde_json::to_vec_pretty(&project)?)?;
        Ok(())
    })?;
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn cpp(c: &Cpp) -> Result<PathBuf> {
    safe(&c.src)?;
    let exe = find("g++")?;
    // Preprocess on each build to include transitive headers, including new shadowing files.
    let pp = Command::new(&exe)
        .args(&c.flags)
        .arg("-E")
        .arg(&c.src)
        .stderr(std::process::Stdio::inherit())
        .output()?;
    ensure!(pp.status.success(), "preprocess failed for {}", c.src);
    let id = key((
        "cpp-v1",
        c,
        hash(&exe)?,
        format!("{:x}", Sha256::digest(&pp.stdout)),
    ))?;
    action(&c.src, &id, "native.o", |dir| {
        let src = dir.join("unit.ii");
        fs::write(&src, pp.stdout)?;
        run(Command::new(exe)
            .args(&c.flags)
            .arg("-c")
            .arg(&src)
            .arg("-o")
            .arg(dir.join("native.o")))?;
        fs::remove_file(src)?;
        Ok(())
    })
}
fn asset(a: &Asset) -> Result<PathBuf> {
    match a {
        Asset::File { file } => {
            safe(file)?;
            let p = Path::new(file);
            let id = key(("file", file, hash(p)?))?;
            action(file, &id, "asset", |dir| {
                fs::copy(p, dir.join("asset"))?;
                Ok(())
            })
        }
        Asset::Gen {
            tool,
            inputs,
            args,
            output,
        } => {
            safe(output)?;
            let exe = find(tool)?;
            let hashes = inputs
                .iter()
                .map(|s| {
                    safe(s)?;
                    hash(Path::new(s))
                })
                .collect::<Result<Vec<_>>>()?;
            let id = key((
                "tool-v1",
                a,
                hashes,
                hash(&exe)?,
                env::var("ANVIX_CACHE_SALT").ok(),
            ))?;
            action(tool, &id, output, |dir| {
                let dir = dir.canonicalize()?;
                let dest = dir.join(output);
                run(Command::new(exe).args(args.iter().map(|s| {
                    s.replace("{out}", &dest.to_string_lossy())
                        .replace("{dir}", &dir.to_string_lossy())
                })))
            })
        }
    }
}
fn init() -> Result<()> {
    let manifest = Path::new("Cargo.toml")
        .canonicalize()
        .context("init requires an existing Cargo binary package")?;
    let result = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let package = data["packages"]
        .as_array()
        .context("no packages")?
        .iter()
        .find(|p| p["manifest_path"].as_str() == manifest.to_str())
        .context("select a package directory, not the workspace root")?;
    let bins: Vec<_> = package["targets"]
        .as_array()
        .context("no targets")?
        .iter()
        .filter(|t| t["kind"][0] == "bin")
        .collect();
    ensure!(bins.len() == 1, "init requires exactly one binary");
    let script = format!(
        "build({{\n  bin: {},\n  cpp: [],\n  assets: {{}}\n}});\n",
        bins[0]["name"]
    );
    let files = [
        ("build.ts", script.as_str()),
        ("anvix.d.ts", include_str!("../sdk.d.ts")),
        ("tsconfig.json", include_str!("../template.json")),
    ];
    for (path, _) in files {
        ensure!(!Path::new(path).exists(), "refusing to overwrite {path}");
    }
    for (path, body) in files {
        use std::io::Write;
        fs::File::create_new(path)?.write_all(body.as_bytes())?;
    }
    println!("Created build.ts, anvix.d.ts and tsconfig.json. Add .anvix/ to .gitignore.");
    Ok(())
}
fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let op = args.next().unwrap_or_default();
    if op == "init" {
        env::set_current_dir(args.next().unwrap_or_else(|| ".".into()))?;
        return init();
    }
    ensure!(
        matches!(op.as_str(), "plan" | "build" | "run"),
        "usage: anvix init|plan|build|run [project-directory] [program arguments...]"
    );
    let ts = env::var_os("TSRS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("node_modules/@tsrs/linux-x64-gnu/tsrs")
        })
        .canonicalize()
        .context("run npm ci at repository root or set TSRS")?;
    env::set_current_dir(args.next().unwrap_or_else(|| ".".into()))?;
    fs::create_dir_all(".anvix")?;
    let lock = fs::File::create(".anvix/lock")?;
    lock.lock()?;
    let project = plan(&ts)?;
    if op == "plan" {
        println!("{}", serde_json::to_string_pretty(&project)?);
        return Ok(());
    }
    let mut cargo = Command::new("cargo");
    cargo.args([
        "rustc",
        "--bin",
        &project.bin,
        "--message-format=json-render-diagnostics",
        "--",
    ]);
    for c in &project.cpp {
        cargo
            .arg("-C")
            .arg(format!("link-arg={}", cpp(c)?.display()));
    }
    if !project.cpp.is_empty() {
        cargo.arg("-C").arg("link-arg=-lstdc++");
    }
    for (name, a) in &project.assets {
        ensure!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'),
            "bad asset key {name}"
        );
        cargo.env(name, asset(a)?);
    }
    eprintln!(" CARGO  {}", project.bin);
    let out = cargo.stderr(std::process::Stdio::inherit()).output()?;
    ensure!(out.status.success(), "Cargo build failed");
    let mut exe = None;
    for line in out.stdout.split(|&b| b == 10).filter(|l| !l.is_empty()) {
        let x: serde_json::Value = serde_json::from_slice(line)?;
        if x["target"]["name"] == project.bin
            && let Some(p) = x["executable"].as_str()
        {
            eprintln!(" {}  {p}", if x["fresh"] == true { "HIT" } else { "BUILT" });
            exe = Some(p.to_owned());
        }
    }
    let exe = exe.context("Cargo did not report the binary")?;
    drop(lock);
    if op == "run" {
        run(Command::new(exe).args(args))?
    }
    Ok(())
}
