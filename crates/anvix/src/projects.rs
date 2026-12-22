//! Conventional project layouts lower to the same checked TypeScript as init.
// Only fixed rule names are emitted. Manifest data is JSON-encoded as values.
use super::*;
use serde_json::{Value, json};
use std::fmt::Write;

const MARKERS: &[&str] = &[
    "lisette.toml",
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
    ![
        "BUILD.ts",
        "BUILD.tyl",
        "build.ts",
        "Cargo.toml",
        "pyproject.toml",
    ]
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
    let pinned = config.resolve("go")?;
    let mut go = Command::new(pinned.as_deref().unwrap_or(Path::new("go")));
    if pinned.is_some() {
        go.env_remove("GOROOT");
    }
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
    let root = platform::canonicalize(dir)?;
    let mut s = String::new();
    for line in std::str::from_utf8(&output.stdout)?
        .lines()
        .filter(|l| !l.is_empty())
    {
        let rel = Path::new(line)
            .strip_prefix(&root)?
            .to_str()
            .context("invalid Go package path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let (name, pkg) = if rel.is_empty() {
            ("app".to_owned(), ".".to_owned())
        } else {
            (rel.replace('/', "."), format!("./{rel}"))
        };
        writeln!(s, "goBinary({});", json!({"name":name,"pkg":pkg}))?;
    }
    if s.is_empty() {
        s.push_str("toolBuild({name:'build', tool:'go', args:['build','./...']});\n");
    }
    s.insert_str(0,"import { binary as goBinary, test as goTest } from 'anvix/go';\nimport { toolBuild } from 'anvix/core';\n");
    s.push_str("goTest({name:'test'});\n");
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
                "packageScript({});",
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
            "scriptRun({});",
            json!({"name":"app","runtime":runtime,"entry":entry})
        )?;
    }
    if deno && tasks["test"].is_null() {
        s.push_str("commandTest({name:'test',tool:'deno',args:['test']});\n");
    }
    ensure!(
        !s.is_empty(),
        "no build/start/test scripts or entry point, declare targets in BUILD.ts"
    );
    s.insert_str(0,"import { packageScript } from 'anvix/workspace';\nimport { scriptRun } from 'anvix/scripts';\nimport { commandTest } from 'anvix/core';\n");
    Ok(s)
}

pub fn script(dir: &Path, cross: Option<&Cross>, config: &workspace::Config) -> Result<String> {
    let dir = &Path::new(".").join(dir);
    let has = |file: &str| dir.join(file).is_file();
    if has("lisette.toml") {
        let build = if has("src/main.lis") {
            "lisetteBinary({name:'app'});"
        } else {
            "lisetteLibrary({name:'build'});"
        };
        return Ok(format!(
            "import {{ binary as lisetteBinary, library as lisetteLibrary, check as lisetteCheck, test as lisetteTest }} from 'anvix/lisette';\n{build}\nlisetteCheck({{name:'check'}});\nlisetteTest({{name:'test'}});\n"
        ));
    }
    if has("go.mod") {
        return go(dir, cross, config);
    }
    if has("build.zig") {
        return Ok("import { toolBuild, commandRun, commandTest } from 'anvix/core';\ntoolBuild({name:'build',tool:'zig',args:['build']});\ncommandRun({name:'app',tool:'zig',args:['build','run','--']});\ncommandTest({name:'test',tool:'zig',args:['build','test']});\n".into());
    }
    if has("main.zig") || has("src/main.zig") {
        let entry = if has("main.zig") {
            "main.zig"
        } else {
            "src/main.zig"
        };
        return Ok(format!(
            "import {{ binary as zigBinary, test as zigTest }} from 'anvix/zig';\nzigBinary({{name:'app',entry:'{entry}'}});\nzigTest({{name:'test',entry:'{entry}'}});\n"
        ));
    }
    if has("pubspec.yaml") || has("main.dart") {
        let mut s = String::from(
            "import { glob, toolBuild } from 'anvix/core';\nimport { binary as dartBinary, test as dartTest } from 'anvix/dart';\nfor (const entry of glob(['bin/*.dart','main.dart'])) {\n  dartBinary({name:entry.replace(/^bin\\//,'').replace(/\\.dart$/,''),entry});\n}\n",
        );
        if dir.join("test").is_dir() {
            s.push_str("dartTest({name:'dart.test'});\n");
        }
        if !has("main.dart") && !dir.join("bin").is_dir() {
            s.push_str("toolBuild({name:'analyze',tool:'dart',args:['analyze']});\n");
        }
        return Ok(s);
    }
    let projects = dotnet(dir);
    if !projects.is_empty() {
        let mut s = String::from(
            "import { toolBuild, commandRun } from 'anvix/core';\nimport { test as dotnetTest } from 'anvix/dotnet';\n",
        );
        for project in projects {
            let name = project.rsplit_once('.').unwrap().0;
            writeln!(
                s,
                "toolBuild({});",
                json!({"name":format!("{name}.build"),"tool":"dotnet","args":["build",project,"-c","{configuration}"]})
            )?;
            writeln!(
                s,
                "commandRun({});",
                json!({"name":name,"tool":"dotnet","args":["run","--project",project,"-c","{configuration}","--"]})
            )?;
            writeln!(
                s,
                "dotnetTest({});",
                json!({"name":format!("{name}.test"),"project":project})
            )?;
        }
        return Ok(s);
    }
    if has("Main.java") || has("src/Main.java") {
        return Ok("import { glob } from 'anvix/core';\nimport { binary as javaBinary } from 'anvix/java';\njavaBinary({name:'app',mainClass:'Main',srcs:glob(['**/*.java'])});\n".into());
    }
    if has("deno.json") || has("package.json") {
        return javascript(dir);
    }
    if has("buf.yaml") {
        return Ok("import { toolBuild, commandTest } from 'anvix/core';\ntoolBuild({name:'proto',tool:'buf',args:['build','-o','{out}'],out:'image.bin'});\ncommandTest({name:'lint',tool:'buf',args:['lint']});\n".into());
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
                "import {{ scriptRun }} from 'anvix/scripts';\nscriptRun({});\n",
                json!({"name":"app","entry":entry,"runtime":runtime})
            ));
        }
    }
    bail!("no supported project in {}", dir.display())
}
