//! Conventional project layouts lower to the same checked TypeScript as init.
// Only fixed rule names are emitted. Manifest data is JSON-encoded as values.
use super::*;
use serde_json::{Value, json};
use std::fmt::Write;

const MARKERS: &[&str] = &[
    "go.mod",
    "build.zig",
    "main.zig",
    "src/main.zig",
    "pubspec.yaml",
    "main.dart",
    "deno.json",
    "package.json",
    "Main.java",
    "src/Main.java",
    "main.ts",
    "main.py",
    "main.pl",
    "main.tcl",
    "main.sh",
    "buf.yaml",
];

fn dotnet(dir: &Path) -> Vec<String> {
    let mut files = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.is_file()
                && matches!(path.extension()?.to_str()?, "csproj" | "fsproj" | "vbproj")
            {
                e.file_name().into_string().ok()
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

pub fn implicit(dir: &Path) -> bool {
    let dir = Path::new(".").join(dir);
    !["BUILD.ts", "build.ts", "Cargo.toml", "pyproject.toml"]
        .iter()
        .any(|m| dir.join(m).exists())
        && (MARKERS.iter().any(|m| dir.join(m).is_file()) || !dotnet(&dir).is_empty())
}

fn read(dir: &Path, file: &str) -> Result<Value> {
    serde_json::from_slice(&fs::read(dir.join(file))?).with_context(|| format!("parsing {file}"))
}

fn go(dir: &Path, cross: Option<&Cross>, config: &workspace::Config) -> Result<String> {
    // Ask Go for main packages instead of guessing from filenames. Discovery
    // uses the selected toolchain without downloading modules or letting
    // go.mod silently switch to a different compiler.
    let mut go = Command::new(config.resolve("go")?.unwrap_or_else(|| "go".into()));
    if let Some(c) = cross {
        go.envs(c.go_env()?);
    }
    let output = go
        .current_dir(dir)
        .env("GOPROXY", "off")
        .env("GOTOOLCHAIN", "local")
        .args([
            "list",
            "-mod=readonly",
            "-e",
            "-f",
            r#"{{if eq .Name "main"}}{{.Dir}}{{end}}"#,
            "./...",
        ])
        .output()
        .context("go list requires Go on PATH")?;
    ensure!(
        output.status.success(),
        "go list: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let root = dir.canonicalize()?;
    let mut s = String::new();
    for line in std::str::from_utf8(&output.stdout)?
        .lines()
        .filter(|l| !l.is_empty())
    {
        let rel = Path::new(line)
            .strip_prefix(&root)?
            .to_str()
            .context("invalid Go package path")?;
        let (name, pkg) = if rel.is_empty() {
            ("app".to_owned(), ".".to_owned())
        } else {
            (rel.replace('/', "."), format!("./{rel}"))
        };
        writeln!(s, "go_binary({});", json!({"name":name,"pkg":pkg}))?;
    }
    if s.is_empty() {
        s.push_str("tool_build({name:'build', tool:'go', args:['build','./...']});\n");
    }
    s.push_str("go_test({name:'test'});\n");
    Ok(s)
}

fn javascript(dir: &Path) -> Result<String> {
    let deno = dir.join("deno.json").exists();
    let data = read(dir, if deno { "deno.json" } else { "package.json" })?;
    let manager = if deno {
        "deno"
    } else if let Some(m) = data["packageManager"].as_str() {
        let m = m.split('@').next().unwrap();
        ensure!(
            matches!(m, "npm" | "pnpm" | "bun"),
            "unsupported package manager {m}"
        );
        m
    } else if dir.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if dir.join("bun.lock").exists() || dir.join("bun.lockb").exists() {
        "bun"
    } else {
        "npm"
    };
    let tasks = &data[if deno { "tasks" } else { "scripts" }];
    let mut s = String::new();
    for (script, mode) in [("build", "build"), ("start", "run"), ("test", "test")] {
        if !tasks[script].is_null() {
            writeln!(
                s,
                "package_script({});",
                json!({"name":script,"mode":mode,"manager":manager,"script":script})
            )?;
        }
    }
    if tasks["start"].is_null()
        && let Some(entry) = ["main.ts", "index.ts", "main.js", "index.js"]
            .iter()
            .find(|e| dir.join(e).is_file())
    {
        let runtime = if matches!(manager, "bun" | "deno") {
            manager
        } else {
            "node"
        };
        writeln!(
            s,
            "script_run({});",
            json!({"name":"app","runtime":runtime,"entry":entry})
        )?;
    }
    if deno && tasks["test"].is_null() {
        s.push_str("command_test({name:'test',tool:'deno',args:['test']});\n");
    }
    ensure!(
        !s.is_empty(),
        "no build/start/test scripts or entry point, declare targets in BUILD.ts"
    );
    Ok(s)
}

pub fn script(dir: &Path, cross: Option<&Cross>, config: &workspace::Config) -> Result<String> {
    let dir = &Path::new(".").join(dir);
    let has = |file: &str| dir.join(file).is_file();
    if has("go.mod") {
        return go(dir, cross, config);
    }
    if has("build.zig") {
        return Ok("tool_build({name:'build',tool:'zig',args:['build']});\ncommand_run({name:'app',tool:'zig',args:['build','run','--']});\ncommand_test({name:'test',tool:'zig',args:['build','test']});\n".into());
    }
    if has("main.zig") || has("src/main.zig") {
        let entry = if has("main.zig") {
            "main.zig"
        } else {
            "src/main.zig"
        };
        return Ok(format!(
            "zig_binary({{name:'app',entry:'{entry}'}});\nzig_test({{name:'test',entry:'{entry}'}});\n"
        ));
    }
    if has("pubspec.yaml") || has("main.dart") {
        let mut s = String::from(
            "for (const entry of glob(['bin/*.dart','main.dart'])) {\n  dart_binary({name:entry.replace(/^bin\\//,'').replace(/\\.dart$/,''),entry});\n}\n",
        );
        if dir.join("test").is_dir() {
            s.push_str("dart_test({name:'dart.test'});\n");
        }
        if !has("main.dart") && !dir.join("bin").is_dir() {
            s.push_str("tool_build({name:'analyze',tool:'dart',args:['analyze']});\n");
        }
        return Ok(s);
    }
    let projects = dotnet(dir);
    if !projects.is_empty() {
        let mut s = String::new();
        for project in projects {
            let name = project.rsplit_once('.').unwrap().0;
            writeln!(
                s,
                "tool_build({});",
                json!({"name":format!("{name}.build"),"tool":"dotnet","args":["build",project,"-c","{configuration}"]})
            )?;
            writeln!(
                s,
                "command_run({});",
                json!({"name":name,"tool":"dotnet","args":["run","--project",project,"-c","{configuration}","--"]})
            )?;
            writeln!(
                s,
                "dotnet_test({});",
                json!({"name":format!("{name}.test"),"project":project})
            )?;
        }
        return Ok(s);
    }
    if has("Main.java") || has("src/Main.java") {
        return Ok("java_binary({name:'app',mainClass:'Main',srcs:glob(['**/*.java'])});\n".into());
    }
    if has("deno.json") || has("package.json") {
        return javascript(dir);
    }
    if has("buf.yaml") {
        return Ok("tool_build({name:'proto',tool:'buf',args:['build','-o','{out}'],out:'image.bin'});\ncommand_test({name:'lint',tool:'buf',args:['lint']});\n".into());
    }
    for (entry, runtime) in [
        ("main.ts", "node"),
        ("main.py", "python3"),
        ("main.pl", "perl"),
        ("main.tcl", "tclsh"),
        ("main.sh", "bash"),
    ] {
        if has(entry) {
            return Ok(format!(
                "script_run({});\n",
                json!({"name":"app","entry":entry,"runtime":runtime})
            ));
        }
    }
    bail!("no supported project in {}", dir.display())
}
