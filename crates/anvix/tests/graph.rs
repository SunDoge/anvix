use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn cli(dir: &Path, args: &[&str], success: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.success(), success, "{args:?}\n{text}");
    text
}

#[test]
fn offline_libraries_follow_the_requested_environment() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let check = |libs: &str, script: &str, success: bool| {
        fs::write(d.join("input.ts"), script).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env_remove("TSRS_LIB_PATH")
            .env("PATH", "")
            .args([
                "tsrs",
                "--",
                "--ignoreConfig",
                "--noEmit",
                "--strict",
                "--lib",
                libs,
                "input.ts",
            ])
            .output()
            .unwrap();
        let diagnostics = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), success, "{diagnostics}");
        diagnostics
    };
    let dom = "const title: string = document.title;";
    assert!(check("ES2022", dom, false).contains("document"));
    check("ES2022,DOM", dom, true);
    check("ES2022,WebWorker", "self.postMessage([1,2].at(-1));", true);
    assert!(check("ES2022", "const n: number = [1].at(0);", false).contains("TS2322"));
}

#[test]
fn strict_types_before_execution() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("rules")).unwrap();
    fs::create_dir(dir.join("sub")).unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"noCheck":true,"strict":false},"include":[]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        import {name} from "./rules/name.ts";
        genRule({name,tool:"touch",args:["ran","{out}"],out:"marker"});
    "#,
    )
    .unwrap();
    let module = dir.join("rules/name.ts");
    fs::write(&module, "export const name = 'ok';").unwrap();
    let other = dir.join("rules/not_imported.ts");
    for (code, msg) in [
        ("function f(x) {return x;}", "TS7006"),
        ("const s:string=null;", "TS2322"),
        ("const x: number[] = []; const n:number=x[0];", "TS2322"),
        (
            "import { binary as ccBinary } from 'anvix/cc';\nccBinary({name:'x',srcs:[42]});",
            "TS2322",
        ),
        ("// @ts-nocheck\nconst bad:string=1;", "forbidden"),
        ("// @ts-ignore\nconst bad:string=1;", "forbidden"),
        ("const value = ;", "TS"),
    ] {
        fs::write(&other, code).unwrap();
        let log = cli(dir, &["build"], false);
        assert!(log.contains(msg), "{log}");
        assert!(!dir.join("ran").exists());
    }
    fs::remove_file(other).unwrap();
    fs::write(
        dir.join("sub/BUILD.ts"),
        "import { test as ccTest } from 'anvix/cc';\nccTest({name:3,srcs:['t.cpp']});",
    )
    .unwrap();
    assert!(cli(dir, &["check"], false).contains("TS2322"));
    assert!(cli(dir, &["build", "//..."], false).contains("TS2322"));
    assert!(!dir.join("ran").exists());
    cli(dir, &["build", ":ok"], true);
    assert!(dir.join("ran").exists());
    fs::write(module, "export const name = 5;").unwrap();
    assert!(cli(dir, &["build", ":ok"], false).contains("TS2322"));
}

#[test]
fn incremental_types_recheck_consumers_and_preserve_unaffected_outputs() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("rules")).unwrap();
    let module = d.join("rules/name.ts");
    let other = d.join("rules/other.ts");
    fs::write(&other, "export const suffix = 'end';").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        import {name} from "./rules/name.ts";
        import {suffix} from "./rules/other.ts";
        const checked: string = name;
        genRule({name: checked + suffix, tool:"touch",args:["{out}"],out:"a"});
    "#,
    )
    .unwrap();
    let edit = |value: &str| {
        fs::write(&module, format!("export const name: string = '{value}';")).unwrap()
    };
    let status = |file: &str| {
        let report: serde_json::Value =
            serde_json::from_str(&cli(d, &["trace", "json"], true)).unwrap();
        report["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["cat"] == "ts-check" && e["name"] == file)
            .map(|e| e["args"]["outcome"].as_str().unwrap().to_owned())
    };
    edit("one");
    assert!(cli(d, &["query"], true).contains("//:oneend"));
    assert_eq!(status("rules/other.ts").as_deref(), Some("checked"));
    assert_eq!(status("anvix/core.ts").as_deref(), Some("checked"));
    assert_eq!(status("anvix/internal.ts").as_deref(), Some("checked"));
    assert_eq!(status("anvix/cargo.ts"), None);
    edit("two");
    assert!(cli(d, &["build"], true).contains("//:twoend"));
    assert_eq!(status("rules/name.ts").as_deref(), Some("checked"));
    assert_eq!(status("rules/other.ts").as_deref(), Some("reused"));
    edit("three");
    assert!(cli(d, &["build"], true).contains("//:threeend"));
    assert_eq!(status("BUILD.ts").as_deref(), Some("reused"));
    fs::write(&module, "export const name = 123;").unwrap();
    let failure = cli(d, &["build"], false);
    assert!(
        failure.contains("BUILD.ts(") && failure.contains("TS2322"),
        "{failure}"
    );
    assert_eq!(status("BUILD.ts").as_deref(), Some("checked"));
    assert_eq!(status("rules/other.ts").as_deref(), Some("reused"));
    edit("four");
    assert!(cli(d, &["query"], true).contains("//:fourend"));
    assert_eq!(status("rules/other.ts").as_deref(), Some("reused"));
    // An exact package hit can skip the compiler altogether.
    assert!(cli(d, &["query"], true).contains("HIT  tsrs"));
    assert_eq!(status("BUILD.ts"), None);
    fs::write(&module, "\u{feff}export const name: string = 'four';").unwrap();
    assert!(cli(d, &["query"], true).contains("//:fourend"));
    assert_eq!(status("rules/name.ts").as_deref(), Some("reused"));
    fs::remove_file(&other).unwrap();
    assert!(cli(d, &["check"], false).contains("TS2307"));
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn incremental_types_fall_back_after_corruption_and_check_global_declarations() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("rules")).unwrap();
    let globals = d.join("rules/globals.d.ts");
    fs::write(&globals, "type Count = number;").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";
const n: Count = 1; genRule({name:"a",tool:"touch",args:["{out}"],out:"a"});"#,
    )
    .unwrap();
    cli(d, &["check"], true);
    fs::write(&globals, "type Count = string;").unwrap();
    assert!(cli(d, &["check"], false).contains("TS2322"));
    let cache = d.join(".anvix/cache/blake3-v1");
    let info = fs::read_dir(cache)
        .unwrap()
        .find_map(|e| {
            let path = e.unwrap().path().join("anvix.tsbuildinfo");
            path.is_file().then_some(path)
        })
        .unwrap();
    fs::write(info, "broken").unwrap();
    fs::write(&globals, "type Count = 1;").unwrap();
    cli(d, &["check"], true);
    let log = cli(d, &["trace", "show"], true);
    assert!(log.contains("0 reused files"), "{log}");
}

#[test]
fn cross_package_diamond_and_cache() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("lib")).unwrap();
    fs::write(
        dir.join("lib/BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        genRule({name:"copy",tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"data"});
    "#,
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        for(const name of ["a","b"]) {
            genRule({name,tool:"cp",deps:["//lib:copy"],args:["{dep:0}","{out}"],out:name});
        }
        genRule({name:"other",tool:"touch",args:["{out}"],out:"other"});
    "#,
    )
    .unwrap();
    let data = dir.join("lib/data");
    fs::write(&data, "first").unwrap();
    let plan = cli(dir, &["plan", ":a"], true);
    assert!(plan.contains("//lib:copy") && !plan.contains("//:other"));
    assert!(!plan.contains("RUN  //"));
    let log = cli(dir, &["build"], true);
    assert_eq!(log.matches("RUN  //lib:copy").count(), 1, "{log}");
    assert!(!cli(dir, &["build"], true).contains("RUN  "));
    fs::write(data, "second").unwrap();
    let log = cli(dir, &["build"], true);
    assert!(
        log.contains("HIT  //:other") && log.contains("RUN  //:a") && log.contains("RUN  //:b"),
        "{log}"
    );
    let file = log.lines().find_map(|s| s.strip_prefix("//:a ")).unwrap();
    assert_eq!(fs::read_to_string(file).unwrap(), "second");
    fs::write(file, "broken").unwrap();
    assert!(cli(dir, &["build", ":a"], true).contains("RUN  //:a"));
    assert_eq!(fs::read_to_string(file).unwrap(), "second");
}

#[test]
fn analysis_errors() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    for (decls, msg) in [
        ("rule('a',':b');rule('b',':a');", "dependency cycle"),
        ("rule('a',':b');", "unknown target"),
        ("rule('a',':b');rule('a',':c');", "duplicate target"),
        ("rule('a','//../s:b');", "invalid label"),
        ("throw Error('from QuickJS');", "from QuickJS"),
    ] {
        fs::write(
            dir.join("BUILD.ts"),
            format!(
                r#"import {{ genRule, type Label }} from "anvix/core";

            function rule(name:string,dep:Label) {{
                genRule({{name,deps:[dep],tool:"touch",args:["{{out}}"],out:"x"}});
            }}
            {decls}
        "#
            ),
        )
        .unwrap();
        let log = cli(dir, &["build"], false);
        assert!(log.contains(msg), "{log}");
    }
}

#[test]
fn cargo_script_cannot_disable_checks() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"noCheck":true}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("anvix.d.ts"),
        "declare function build(x:any):void;",
    )
    .unwrap();
    fs::write(
        dir.join("build.ts"),
        "import { build } from 'anvix/legacy';\nbuild({bin:4,cpp:[]});",
    )
    .unwrap();
    assert!(cli(dir, &["check"], false).contains("TS2322"));
}

#[test]
fn watch_only_recomputes_changed_branch() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        genRule({name:"source",tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"copy"});
        genRule({name:"consumer",tool:"cp",deps:[":source"],args:["{dep:0}","{out}"],out:"result"});
        genRule({name:"other",tool:"touch",args:["{out}"],out:"other"});
    "#,
    )
    .unwrap();
    fs::write(dir.join("data"), "1").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .env("ANVIX_TRACE", "1")
        .args(["watch", ":consumer", ":other"])
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut log = String::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            log.push_str(&line);
            if line.contains("WATCH") && tx.send(std::mem::take(&mut log)).is_err() {
                break;
            }
        }
    });
    let first = rx.recv_timeout(Duration::from_secs(10));
    fs::write(dir.join("data"), "22").unwrap();
    let second = rx.recv_timeout(Duration::from_secs(10));
    let _ = child.kill();
    child.wait().unwrap();
    let first = first.unwrap();
    assert!(first.contains("RUN  //:other"), "{first}");
    let second = second.unwrap();
    let history = cli(dir, &["trace", "list"], true);
    assert_eq!(
        history
            .lines()
            .filter(|line| line.contains(" watch "))
            .count(),
        2,
        "{history}"
    );
    assert!(
        second.contains("RUN  //:source")
            && second.contains("RUN  //:consumer")
            && !second.contains("//:other"),
        "{second}"
    );
}

fn output_path<'a>(log: &'a str, label: &str) -> &'a Path {
    Path::new(
        log.lines()
            .find_map(|line| line.strip_prefix(&format!("{label} ")))
            .unwrap(),
    )
}

#[test]
fn cas_restores_sidecars_and_permissions_and_rejects_bad_blobs() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("BUILD.ts"),r#"import { genRule } from "anvix/core";

        for(const name of ["a","b"]){
            genRule({name, tool:"sh", args:["-c","cp data {out} && chmod 755 {out} && cp data {dir}/sidecar"],
                srcs:["data"],out:"nested/program"});
        }
    "#).unwrap();
    let content = b"shared payload";
    fs::write(dir.join("data"), content).unwrap();
    let log = cli(dir, &["build"], true);
    let a = output_path(&log, "//:a");
    let b = output_path(&log, "//:b");
    let sidecar = a.parent().unwrap().parent().unwrap().join("sidecar");
    let digest = blake3::hash(content).to_string();
    let blob = dir
        .join(".anvix/cas/blake3")
        .join(&digest[..2])
        .join(&digest);
    assert_eq!(fs::read(&blob).unwrap(), content);
    assert_ne!(blob.metadata().unwrap().ino(), a.metadata().unwrap().ino());
    fs::remove_file(a).unwrap();
    fs::remove_file(&sidecar).unwrap();
    let restored = cli(dir, &["build", ":a"], true);
    assert!(
        restored.contains("RESTORE  //:a") && !restored.contains("RUN  "),
        "{restored}"
    );
    assert_eq!(fs::read(a).unwrap(), content);
    assert_eq!(fs::read(&sidecar).unwrap(), content);
    assert_eq!(a.metadata().unwrap().permissions().mode() & 0o777, 0o755);
    fs::remove_file(&blob).unwrap();
    fs::write(&blob, b"wrong contents").unwrap();
    fs::remove_file(a).unwrap();
    let rebuilt = cli(dir, &["build", ":a"], true);
    assert!(rebuilt.contains("RUN  //:a"), "{rebuilt}");
    for p in [a, b, &blob] {
        assert_eq!(fs::read(p).unwrap(), content);
    }
    fs::write(
        a.parent()
            .unwrap()
            .parent()
            .unwrap()
            .with_extension("postcard"),
        "bad",
    )
    .unwrap();
    assert!(cli(dir, &["build", ":a"], true).contains("RUN  //:a"));
}

#[test]
fn fingerprints_survive_processes_and_detect_same_size_edits() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let input = dir.join("input");
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        genRule({name:"copy",tool:"cp",srcs:["input"],args:["{src:0}","{out}"],out:"result"});
    "#,
    )
    .unwrap();
    fs::write(&input, b"abcd").unwrap();
    let modified = input.metadata().unwrap().modified().unwrap();
    cli(dir, &["build"], true);
    std::thread::sleep(std::time::Duration::from_millis(25));
    cli(dir, &["build"], true);
    let stats = |rehash: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_anvix"));
        cmd.current_dir(dir)
            .arg("build")
            .env("ANVIX_STATS", "1")
            .env_remove("ANVIX_REHASH");
        if rehash {
            cmd.env("ANVIX_REHASH", "1");
        }
        let out = cmd.output().unwrap();
        let log = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{log}");
        log
    };
    // Start a fresh worker even when ANVIX_STATS is already set.
    cli(dir, &["daemon", "stop"], true);
    let hit = stats(false);
    assert!(hit.contains("hashed=0") && !hit.contains("RUN  "), "{hit}");
    assert!(
        hit.contains("memory=0") && !hit.contains("sqlite=0"),
        "{hit}"
    );
    let warm = stats(false);
    assert!(
        !warm.contains("memory=0") && warm.contains("sqlite=0"),
        "{warm}"
    );
    let verify = stats(true);
    assert!(
        verify.contains("reused=0") && !verify.contains("hashed=0"),
        "{verify}"
    );
    fs::write(&input, b"dcba").unwrap();
    fs::File::options()
        .write(true)
        .open(&input)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let changed = cli(dir, &["build"], true);
    assert!(changed.contains("RUN  //:copy"), "{changed}");
    assert_eq!(fs::read(output_path(&changed, "//:copy")).unwrap(), b"dcba");
}

#[test]
fn bundle_checks_types_without_path_or_node() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    cli(dir, &["bundle", "tools"], true);
    for name in ["LICENSE", "notices/tsrs-LICENSE", "notices/tsrs-NOTICE"] {
        let original = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name);
        let bundled = dir.join("tools").join(original.file_name().unwrap());
        assert_eq!(fs::read(bundled).unwrap(), fs::read(original).unwrap());
    }
    cli(dir, &["bundle", "tools"], false);
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { test as ccTest } from "anvix/cc";
ccTest({name:"ok",srcs:["test.cpp"]});"#,
    )
    .unwrap();
    fs::rename(dir.join("tools/anvix"), dir.join("standalone")).unwrap();
    let check = || {
        Command::new(dir.join("standalone"))
            .env_clear()
            .env("TSRS", "/missing")
            .env("TSRS_LIB_PATH", "/missing")
            .current_dir(dir)
            .env("PATH", "/missing")
            .arg("check")
            .output()
            .unwrap()
    };
    let good = check();
    assert!(good.status.success(), "{good:?}");
    assert!(!dir.join("tools/libexec").exists());
    fs::create_dir(dir.join("rules")).unwrap();
    fs::write(
        dir.join("rules/bad.d.ts"),
        "declare const bad: UndefinedLibraryType;",
    )
    .unwrap();
    let bad = check();
    assert!(
        !bad.status.success()
            && String::from_utf8_lossy(&bad.stderr).contains("UndefinedLibraryType"),
        "{bad:?}"
    );
}

#[test]
fn embedded_compiler_isolated_inputs_and_explicit_tool_action() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("outside.ts"), "export const name = 'bad';").unwrap();
    fs::write(d.join("BUILD.ts"), r#"import {name} from "./outside.ts";"#).unwrap();
    assert!(cli(d, &["check"], false).contains("TS2307"));
    fs::write(d.join("BUILD.ts"), r#"import { genRule } from "anvix/core";

        genRule({name:"script", tool:"tsrs", srcs:["script.ts"], out:"script.js",
            args:["--ignoreConfig","--strict","--noEmitOnError","--target","ES2022","--lib","ES2022","--outDir","{dir}","{src:0}"]});
    "#).unwrap();
    fs::write(d.join("script.ts"), "const n: number = 1;").unwrap();
    let log = cli(d, &["build"], true);
    assert!(
        fs::read_to_string(output_path(&log, "//:script"))
            .unwrap()
            .contains("const n = 1")
    );
    fs::write(d.join("script.ts"), "const n: number = 'oops';").unwrap();
    assert!(cli(d, &["build"], false).contains("TS2322"));
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn native_targets_globs_headers_profiles_and_compdb() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir_all(d.join("lib/include")).unwrap();
    fs::write(
        d.join("lib/BUILD.ts"),
        r#"import { glob } from "anvix/core";
import { library as ccLibrary } from "anvix/cc";

        ccLibrary({name:"math",srcs:glob(["**/*.c"],["ignore.c"]),publicIncludes:["include"]});
    "#,
    )
    .unwrap();
    fs::write(d.join("lib/ignore.c"), "syntax error").unwrap();
    fs::write(d.join("lib/include/api.h"), "int base(void);").unwrap();
    fs::write(d.join("lib/internal.h"), "#define N 7\n").unwrap();
    fs::write(
        d.join("lib/base.c"),
        "#include \"internal.h\"\nint base(void){return N;}\n",
    )
    .unwrap();
    fs::write(d.join("lib/other.c"), "int extra(void){return 5;}").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { binary as ccBinary, shared as ccShared } from "anvix/cc";

        const api=ccShared({name:"api",srcs:["api.cpp"],deps:["//lib:math"]});
        ccBinary({name:"hello",srcs:["main.cpp"],standard:"c++20",deps:[api]});
    "#,
    )
    .unwrap();
    fs::write(
        d.join("api.cpp"),
        "extern \"C\" {\n#include <api.h>\n}\nint value(){return base();}",
    )
    .unwrap();
    fs::write(
        d.join("main.cpp"),
        "#include <cstdio>\nint value(); int main(){std::printf(\"value=%d\\n\",value());}",
    )
    .unwrap();
    let db = cli(d, &["compdb", "hello", "--debug"], true);
    assert!(!db.contains("RUN  //"), "{db}");
    let db: serde_json::Value =
        serde_json::from_slice(&fs::read(d.join("compile_commands.json")).unwrap()).unwrap();
    assert_eq!(db.as_array().unwrap().len(), 4);
    assert!(db.to_string().contains("-std=c++20"));
    assert!(db.to_string().contains("-O0"));
    let first = cli(d, &["run", "hello"], true);
    assert!(first.contains("value=7"), "{first}");
    assert!(!cli(d, &["build", ":hello"], true).contains("RUN  "));
    fs::write(d.join("lib/internal.h"), "#define N 13\n").unwrap();
    let changed = cli(d, &["run", "//:hello"], true);
    for want in [
        "value=13",
        "RUN  //lib:math compile base.c",
        "HIT  //lib:math compile other.c",
        "HIT  //:hello compile main.cpp",
        "RUN  //:hello\n",
    ] {
        assert!(changed.contains(want), "missing {want}: {changed}");
    }
    fs::write(d.join("lib/new.c"), "int new_function(void){return 4;}").unwrap();
    let added = cli(d, &["build"], true);
    assert!(
        added.contains("RUN  //lib:math compile new.c") && added.contains("HIT  tsrs"),
        "{added}"
    );
    fs::remove_file(d.join("lib/new.c")).unwrap();
    assert!(!cli(d, &["plan"], true).contains("new.c"));
    assert!(cli(d, &["build", "--debug"], true).contains("RUN  //:hello compile main.cpp"));
    assert!(cli(d, &["build", "--release"], true).contains("HIT  //:hello compile main.cpp"));
}

#[test]
fn sdk_providers_actions_and_uncached_tests() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("input"), "hello").unwrap();
    let script = r#"import { commandTest, rule, type Artifact } from "anvix/core";

        const copy=rule<{name:string;source:string},{file:Artifact}>({
          implementation(ctx,opts){
            const out=ctx.declareFile("text");
            const file=ctx.actions.run({tool:"cp",srcs:[opts.source],args:["{src:0}",out],out});
            return {file};
          }
        });
        const item=copy({name:"copy",source:"input"});
        commandTest({name:"verify",tool:"grep",args:["^hello$",item.file]});
    "#;
    fs::write(d.join("BUILD.ts"), script).unwrap();
    for _ in 0..2 {
        let log = cli(d, &["test"], true);
        assert!(
            log.contains("hello\n") && log.contains("PASS //:verify"),
            "{log}"
        );
    }
    fs::write(d.join("input"), "changed").unwrap();
    assert!(!cli(d, &["test"], false).contains("PASS //:verify"));
    fs::write(d.join("BUILD.ts"), script.replace("item.file", "item.typo")).unwrap();
    assert!(cli(d, &["check"], false).contains("TS2339"));
}

#[test]
fn init_and_clean_preserve_sources() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("main.c"), "int main(void){return 0;}").unwrap();
    cli(d, &["init"], true);
    let script = fs::read(d.join("BUILD.ts")).unwrap();
    cli(d, &["init"], false);
    cli(d, &["run"], true);
    fs::write(d.join(".anvix/keep"), "user").unwrap();
    cli(d, &["clean"], true);
    assert_eq!(script, fs::read(d.join("BUILD.ts")).unwrap());
    assert!(d.join(".anvix/keep").exists());
    assert!(!d.join(".anvix/cache/blake3-v1").exists());
    assert!(cli(d, &["run"], true).contains("RUN  tsrs"));
}

#[test]
fn cargo_product_is_reusable_as_a_tool() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='writer'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { glob, genRule } from "anvix/core";
import { binary as cargoBinary } from "anvix/cargo";

        const writer=cargoBinary({name:"generate",bin:"writer",srcs:glob(["src/**/*.rs"])});
        genRule({name:"result",tool:writer,args:["{out}"],out:"data"});
    "#,
    )
    .unwrap();
    let source = d.join("src/main.rs");
    for word in ["before", "after"] {
        fs::write(&source,format!(r#"fn main() {{std::fs::write(std::env::args().nth(1).unwrap(),"{word}").unwrap();}}"#)).unwrap();
        let log = cli(d, &["build", "result", "--debug"], true);
        assert_eq!(
            fs::read_to_string(output_path(&log, "//:result")).unwrap(),
            word
        );
        let again = cli(d, &["build", "result", "--debug"], true);
        assert!(again.contains("HIT  //:result"), "{again}");
    }
    fs::write(source, "fn main(){ broken }").unwrap();
    assert!(cli(d, &["build", "result", "--debug"], false).contains("Cargo build failed"));
}

#[test]
fn empty_init_is_runnable() {
    let tmp = tempdir().unwrap();
    cli(tmp.path(), &["init"], true);
    let out = cli(tmp.path(), &["run"], true);
    assert!(out.contains("Hello from Anvix"), "{out}");
}

#[test]
fn cargo_workspace_without_scripts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("Cargo.toml"),
        r#"[workspace]
members=["app","other","math"]
default-members=["app"]
resolver="2"
"#,
    )
    .unwrap();
    for name in ["app", "other", "math"] {
        fs::create_dir_all(d.join(name).join("src")).unwrap();
        let bin = if name == "math" {
            ""
        } else {
            "[[bin]]\nname='tool'\npath='src/main.rs'\n"
        };
        let dep = if name == "app" {
            "[dependencies]\ncalc={package='math', path='../math'}"
        } else {
            ""
        };
        fs::write(
            d.join(name).join("Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n{bin}{dep}"),
        )
        .unwrap();
    }
    fs::write(
        d.join("app/src/main.rs"),
        r#"fn main(){println!("result={}",calc::value());}"#,
    )
    .unwrap();
    fs::write(
        d.join("other/src/main.rs"),
        r#"fn main(){println!("other tool");}"#,
    )
    .unwrap();
    let lib = d.join("math/src/lib.rs");
    fs::write(&lib, "pub fn value()->u8{7}").unwrap();
    let plan = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .env("TSRS", "/missing")
        .arg("plan")
        .output()
        .unwrap();
    assert!(plan.status.success(), "{:?}", plan);
    let graph: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
    let nodes = &graph["nodes"];
    let app = &nodes["//:app.tool"]["packageId"];
    let edge = &graph["cargoPackages"][app.as_str().unwrap()]["localDependencies"][0];
    assert_eq!(edge["name"], "calc");
    assert_eq!(edge["id"], nodes["//:math.lib"]["packageId"]);
    assert_eq!(nodes["//:other.tool"]["bin"], "tool");
    assert!(cli(d, &["run", "--debug"], true).contains("result=7"));
    assert!(cli(d, &["run", "--debug", ":other.tool"], true).contains("other tool"));
    fs::write(d.join(".gitignore"), ".anvix/\ntarget/\n").unwrap();
    git_baseline(d);
    fs::write(lib, "pub fn value()->u8{42}").unwrap();
    let affected = cli(d, &["affected"], true);
    assert!(
        affected.contains("//:math.lib")
            && affected.contains("//:app.tool")
            && !affected.contains("//:other.tool"),
        "{affected}"
    );
    assert!(cli(d, &["run", "--debug"], true).contains("result=42"));
    assert!(cli(d, &["build", "--debug", ":math.lib"], true).contains(".rlib"));
    let tests = cli(d, &["test", "--debug"], true);
    assert!(tests.contains("PASS //:app.test") && !tests.contains("PASS //:other.test"));
    cli(d, &["init"], true);
    assert!(cli(d, &["query"], true).contains("//:math.lib"));
}

#[test]
fn cargo_rules_select_features_tests_and_native_dependencies() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::create_dir(d.join("tests")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\nedition='2021'\n[features]\nextra=[]\n",
    )
    .unwrap();
    fs::write(
        d.join("src/main.rs"),
        r#"
    #[cfg(feature="extra")] extern "C" {fn answer()->i32;}
    fn main(){ #[cfg(feature="extra")] println!("ffi={}",unsafe{answer()}); }
    "#,
    )
    .unwrap();
    fs::write(
        d.join("native.cpp"),
        r#"extern "C" int answer(){return 42;}"#,
    )
    .unwrap();
    fs::write(d.join("tests/example.rs"), "#[test] fn works(){}").unwrap();
    let script = d.join("BUILD.ts");
    fs::write(
        &script,
        r#"import { library as ccLibrary } from "anvix/cc";
import { binary as cargoBinary, test as cargoTest } from "anvix/cargo";

    const native=ccLibrary({name:"native",srcs:["native.cpp"]});
    cargoBinary({name:"tool",package:"demo",features:["extra"],profile:"dev",deps:[native]});
    cargoTest({name:"suite",test:"example"});
    "#,
    )
    .unwrap();
    assert!(cli(d, &["run", ":tool"], true).contains("ffi=42"));
    assert!(cli(d, &["test", ":suite", "--debug"], true).contains("test works ... ok"));
    fs::write(
        &script,
        r#"import { binary as cargoBinary } from "anvix/cargo";
cargoBinary({name:"bad",bin:"missing"});"#,
    )
    .unwrap();
    assert!(cli(d, &["check"], false).contains("unknown binary"));
    fs::write(
        script,
        r#"import { binary as cargoBinary } from "anvix/cargo";
cargoBinary({name:"bad",features:[42]});"#,
    )
    .unwrap();
    cli(d, &["check"], false);
}

#[test]
fn uv_workspace_offline() {
    if Command::new("uv").arg("--version").output().is_err() {
        eprintln!("skipping uv integration: uv not installed");
        return;
    }
    let temp = tempdir().unwrap();
    let d = temp.path();
    let invoke = |args: &[&str], ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env("UV_OFFLINE", "1")
            .env("UV_PYTHON_DOWNLOADS", "never")
            .args(args)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), ok, "{args:?}\n{text}");
        text
    };
    fs::create_dir_all(d.join("app/tests")).unwrap();
    fs::create_dir_all(d.join("lib/src/libdemo")).unwrap();
    fs::write(
        d.join("pyproject.toml"),
        "[tool.uv.workspace]\nmembers=['app','lib']\n",
    )
    .unwrap();
    fs::write(d.join("app/pyproject.toml"),"[project]\nname='app'\nversion='0.1.0'\nrequires-python='>=3.10'\n[dependency-groups]\ndev=[]\n").unwrap();
    fs::write(
        d.join("app/main.py"),
        "import sys\nprint('got:',sys.argv[1])\n",
    )
    .unwrap();
    fs::write(d.join("app/tests/test_app.py"),"import unittest\nclass Suite(unittest.TestCase):\n def test_it(self): self.assertTrue(True)\n").unwrap();
    let version = Command::new("uv").arg("--version").output().unwrap();
    let version = std::str::from_utf8(&version.stdout)
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    fs::write(
        d.join("lib/pyproject.toml"),
        format!(
            r#"[project]
name="libdemo"
version="0.1.0"
requires-python=">=3.10"
[project.scripts]
greet="libdemo:main"
[build-system]
requires=["uv_build=={version}"]
build-backend="uv_build"
"#
        ),
    )
    .unwrap();
    fs::write(
        d.join("lib/src/libdemo/__init__.py"),
        "def main(): print('from libdemo')\n",
    )
    .unwrap();
    let labels = invoke(&["query"], true);
    for name in ["app.test", "app.run", "app.sync", "libdemo.wheel", "greet"] {
        assert!(labels.contains(name), "{labels}");
    }
    assert!(!labels.contains("libdemo.test"));
    assert!(invoke(&["plan"], true).contains("uvPackages"));
    assert!(!d.join("uv.lock").exists() && !d.join(".venv").exists());
    assert!(invoke(&["run", ":app.run", "--", "hello world"], true).contains("got: hello world"));
    assert!(invoke(&["test"], true).contains("Ran 1 test"));
    assert!(invoke(&["build"], true).contains(".whl"));
    assert!(invoke(&["run", ":greet"], true).contains("from libdemo"));
    invoke(&["init"], true);
    invoke(&["check"], true);
    fs::write(d.join("BUILD.ts"),r#"import { test as uvTest, run as uvRun, wheel as uvWheel } from "anvix/uv";

    uvRun({name:"go",package:"app",args:["python","main.py"],locked:true,groups:["dev"]});
    uvTest({name:"fail",package:"app",args:["python","-c","raise SystemExit(1)"]});
    const wheel=uvWheel({name:"dist",package:"libdemo"});
    uvTest({name:"artifact",package:"app",deps:[wheel],args:["python","-c","import os,zipfile; assert zipfile.is_zipfile(os.environ['ANVIX_DEP_0'])"]});
    "#).unwrap();
    assert!(invoke(&["run", ":go", "--", "typed"], true).contains("got: typed"));
    invoke(&["test", ":fail"], false);
    invoke(&["test", ":artifact"], true);
    fs::write(
        d.join("BUILD.ts"),
        r#"import { run as uvRun } from "anvix/uv";
uvRun({name:"bad",args:[false]});"#,
    )
    .unwrap();
    invoke(&["check"], false);
}

#[test]
fn published_sdk_tracks_only_the_declared_interface() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let script = d.join("BUILD.ts");
    fs::write(&script,r#"import { genRule } from "anvix/core";

        const sdk=genRule({name:"sdk",tool:"sh",srcs:["header","note"],out:"sdk/ready",
            args:["-c","mkdir {dir}/sdk/include && cp header {dir}/sdk/include/api.h && cp note {dir}/sdk/log && touch {out}"],
            publish:["include"]});
        genRule({name:"consumer",deps:[sdk],tool:"cp",args:["{depdir:0}/include/api.h","{out}"],out:"copied"});
    "#).unwrap();
    fs::write(d.join("header"), "v1").unwrap();
    fs::write(d.join("note"), "first").unwrap();
    let first = cli(d, &["build"], true);
    let sdk = output_path(&first, "//:sdk");
    let hdr = sdk.parent().unwrap().join("include/api.h");
    assert!(!sdk.parent().unwrap().join("log").exists());
    fs::write(d.join("note"), "second").unwrap();
    let again = cli(d, &["build"], true);
    assert_eq!(sdk, output_path(&again, "//:sdk"));
    assert!(
        again.contains("RUN  //:sdk") && again.contains("HIT  //:consumer"),
        "{again}"
    );
    fs::remove_file(&hdr).unwrap();
    assert!(cli(d, &["build"], true).contains("RESTORE  //:sdk publish"));
    fs::write(d.join("header"), "v2").unwrap();
    let changed = cli(d, &["build"], true);
    assert_ne!(sdk, output_path(&changed, "//:sdk"));
    assert_eq!(fs::read_to_string(&hdr).unwrap(), "v1");
    assert_eq!(
        fs::read_to_string(output_path(&changed, "//:consumer")).unwrap(),
        "v2"
    );
    let original = fs::read_to_string(&script).unwrap();
    fs::write(&script, original.replace("[\"include\"]", "[\"missing\"]")).unwrap();
    assert!(cli(d, &["build"], false).contains("missing published path"));
    fs::write(
        &script,
        original.replace("[\"include\"]", "[\"../outside\"]"),
    )
    .unwrap();
    assert!(cli(d, &["check"], false).contains("project-relative"));
}

#[test]
fn cargo_snapshot_is_independent_of_the_original() {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='hello'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(d.join("src/main.rs"), "fn main(){println!(\"before\");}").unwrap();
    let log = cli(d, &["build", "--debug"], true);
    let snapshot = output_path(&log, "//:hello");
    let original = d.join("target/debug/hello");
    assert_ne!(
        snapshot.metadata().unwrap().ino(),
        original.metadata().unwrap().ino()
    );
    fs::write(&original, "corrupt").unwrap();
    assert_eq!(Command::new(snapshot).output().unwrap().stdout, b"before\n");
}

#[test]
fn daemon_rechecks_inputs_outputs_and_types() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let script = d.join("BUILD.ts");
    let rules = r#"import { genRule } from "anvix/core";
genRule({name:"sdk",tool:"sh",srcs:["header"],out:"sdk/ready",
        args:["-c","mkdir {dir}/sdk/include && cp header {dir}/sdk/include/api.h && touch {out}"],
        publish:["include"]});"#;
    fs::write(&script, rules).unwrap();
    fs::write(d.join("header"), "one").unwrap();
    let build = ["build", ":sdk"];
    let status = ["daemon", "status"];
    cli(d, &["build", "--no-daemon", ":sdk"], true);
    assert_eq!(cli(d, &status, true).trim(), "stopped");
    let first = cli(d, &build, true);
    let pid = cli(d, &status, true);
    assert!(pid.starts_with("running "));
    let header = output_path(&first, "//:sdk")
        .parent()
        .unwrap()
        .join("include/api.h");
    assert!(!cli(d, &build, true).contains("RUN  //:sdk"));
    fs::write(&header, "bad").unwrap();
    cli(d, &build, true);
    assert_eq!(fs::read_to_string(&header).unwrap(), "one");
    fs::write(d.join("header"), "two").unwrap();
    let next = cli(d, &build, true);
    let updated = output_path(&next, "//:sdk")
        .parent()
        .unwrap()
        .join("include/api.h");
    assert_ne!(header, updated);
    assert_eq!(fs::read_to_string(&updated).unwrap(), "two");
    fs::write(&script, format!("{rules}\nconst nope:number='bad';")).unwrap();
    assert!(cli(d, &build, false).contains("TS2322"));
    fs::write(&script, rules).unwrap();
    cli(d, &["clean"], true);
    cli(d, &build, true);
    assert_eq!(fs::read_to_string(&updated).unwrap(), "two");
    assert_eq!(cli(d, &status, true), pid);
    let changed = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .env("ANVIX_CACHE_SALT", "changed-daemon-input")
        .args(build)
        .output()
        .unwrap();
    assert!(changed.status.success());
    assert_ne!(cli(d, &status, true), pid);
    cli(d, &["daemon", "stop"], true);
    assert_eq!(cli(d, &status, true).trim(), "stopped");
}

#[test]
fn native_cargo_root_is_mutable_and_dependencies_stay_snapshotted() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='hello'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    let src = d.join("src/main.rs");
    fs::write(&src, r#"fn main(){println!("one");}"#).unwrap();
    let native = ["build", "--debug", "--cargo-native", "--daemon", ":hello"];
    let first = cli(d, &native, true);
    let path = output_path(&first, "//:hello");
    assert_eq!(path, d.join("target/debug/hello"));
    let immutable = cli(d, &["build", "--debug", "--daemon", ":hello"], true);
    let snapshot = output_path(&immutable, "//:hello");
    assert_ne!(snapshot, path);
    fs::write(
        &src,
        r#"fn main(){println!("two {}",std::env::args().nth(1).unwrap());}"#,
    )
    .unwrap();
    assert!(
        cli(
            d,
            &[
                "run",
                "--debug",
                "--daemon",
                "--cargo-native",
                ":hello",
                "--",
                "arg"
            ],
            true
        )
        .contains("two arg")
    );
    assert_eq!(Command::new(snapshot).output().unwrap().stdout, b"one\n");
    fs::write(&src, "fn main() { invalid }").unwrap();
    cli(d, &native, false);
    fs::write(&src, "fn main() {}").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { binary as cargoBinary } from "anvix/cargo";

        cargoBinary({name:"tool",bin:"hello"});
        cargoBinary({name:"hello",bin:"hello",deps:[":tool"]});
    "#,
    )
    .unwrap();
    let log = cli(d, &native, true);
    assert!(log.contains("RUN  //:tool"), "{log}");
    cli(
        d,
        &["build", "--debug", "--cargo-native", ":hello", ":tool"],
        false,
    );
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn build_traces_capture_cache_failures_and_daemon_requests() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let invoke = |args: &[&str], success: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env("ANVIX_TRACE", "1")
            .env("RUST_LOG", "off")
            .env("PRIVATE_ENV", "sensitive-env")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            success,
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    let read = || {
        let text = invoke(&["trace", "json"], true);
        assert!(!text.contains("sensitive"));
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        genRule({name:"hello",tool:"sh",args:["-c","echo sensitive-args > {out}"],out:"hi"});
    "#,
    )
    .unwrap();
    let log = invoke(&["build", ":hello"], true);
    let path = output_path(&log, "//:hello");
    let first = read();
    assert_eq!(first["anvix"]["dropped"], 0);
    assert_eq!(first["anvix"]["targets"][0], "//:hello");
    assert_eq!(first["anvix"]["success"], true);
    let id = first["anvix"]["id"].as_str().unwrap();
    let events = first["traceEvents"].as_array().unwrap();
    assert!(
        events
            .iter()
            .all(|e| e["ph"] == "X" && e["dur"].is_u64() && e["ts"].is_u64() && e["tid"].is_u64())
    );
    let cached = |r: &serde_json::Value, status: &str| {
        r["traceEvents"].as_array().unwrap().iter().any(|e| {
            e["cat"] == "cache" && e["name"] == "//:hello" && e["args"]["outcome"] == status
        })
    };
    assert!(cached(&first, "run"));
    assert!(
        events
            .iter()
            .any(|e| e["cat"] == "scheduler" && e["name"] == "ready queue")
    );
    assert!(
        events
            .iter()
            .any(|e| e["cat"] == "hash" && e["args"]["bytes"].is_u64())
    );
    invoke(&["build", ":hello"], true);
    assert!(cached(&read(), "hit"));
    fs::remove_file(path).unwrap();
    invoke(&["build", "--daemon", ":hello"], true);
    let restored = read();
    assert!(cached(&restored, "restore"));
    assert_eq!(restored["anvix"]["daemon"], true);
    let hits = &restored["anvix"]["fingerprint_hits"];
    assert!(hits["memory"].as_u64().unwrap() > 0);
    assert_eq!(
        restored["anvix"]["reused"],
        hits["memory"].as_u64().unwrap() + hits["sqlite"].as_u64().unwrap()
    );
    fs::write(d.join("BUILD.ts"), "const x:number='bad';").unwrap();
    invoke(&["build", "--daemon", ":hello"], false);
    let failure = read();
    assert_eq!(failure["anvix"]["success"], false);
    assert!(
        !failure["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["cat"] == "target")
    );
    invoke(&["daemon", "stop"], true);
    assert_eq!(invoke(&["trace", "list"], true).lines().count(), 4);
    assert!(invoke(&["trace", "show", id], true).contains("BLAKE3"));
    assert!(invoke(&["trace", "diff"], true).contains("graph analysis"));
    invoke(&["trace", "json", "../bad"], false);
}

#[test]
fn trace_storage_is_optional_bounded_and_best_effort() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        "import { genRule } from 'anvix/core';\ngenRule({name:'ok',tool:'touch',args:['{out}'],out:'done'});",
    )
    .unwrap();
    let build = |enabled: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env("ANVIX_TRACE", enabled)
            .arg("build")
            .output()
            .unwrap();
        assert!(result.status.success());
        String::from_utf8(result.stderr).unwrap()
    };
    let dir = d.join(".anvix/traces");
    build("0");
    assert!(!dir.exists());
    fs::write(&dir, "user data").unwrap();
    assert!(build("1").contains("could not save Anvix trace"));
    assert_eq!(fs::read_to_string(&dir).unwrap(), "user data");
    fs::remove_file(&dir).unwrap();
    fs::create_dir(&dir).unwrap();
    for i in 0..100 {
        fs::write(dir.join(format!("build-{i:020}-123.json")), "{}").unwrap();
    }
    fs::write(dir.join("notes.json"), "notes").unwrap();
    build("1");
    assert!(!dir.join("build-00000000000000000000-123.json").exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 101);
}

#[test]
fn cross_plan_configures_backends_and_rejects_conflicts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(d.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\n",
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { toolBuild } from "anvix/core";
import { binary as cargoBinary } from "anvix/cargo";
import { binary as goBinary } from "anvix/go";
import { binary as zigBinary } from "anvix/zig";

        cargoBinary({name:"rust",bin:"demo"});
        cargoBinary({name:"pinned",bin:"demo",target:"wasm32-wasip1"});
        goBinary({name:"go"});
        zigBinary({name:"zig",entry:"main.zig"});
        toolBuild({name:"unsupported",tool:"touch",args:["{out}"],out:"example"});
    "#,
    )
    .unwrap();
    let triple = "aarch64-unknown-linux-gnu";
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .args(["plan", "--target", triple, "--zig", ":rust", ":go", ":zig"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let nodes = &plan["nodes"];
    assert_eq!(nodes["//:rust"]["target"], triple);
    assert_eq!(nodes["//:rust"]["cross"]["zig"], true);
    assert_eq!(nodes["//:go"]["env"]["GOARCH"], "arm64");
    assert_eq!(nodes["//:go"]["env"]["GOOS"], "linux");
    assert_eq!(nodes["//:go"]["env"]["CGO_ENABLED"], "0");
    assert_eq!(
        nodes["//:zig"]["args"].as_array().unwrap().last().unwrap(),
        "aarch64-linux-gnu"
    );
    let versioned = "aarch64-unknown-linux-gnu.2.35";
    for flags in [vec![triple, "--glibc", "2.35"], vec![versioned]] {
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .args(["plan", "--zig", "--target"])
            .args(flags)
            .args([":rust", ":go", ":zig"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let nodes = &plan["nodes"];
        assert_eq!(nodes["//:rust"]["target"], versioned);
        assert_eq!(nodes["//:rust"]["cross"]["target"], triple);
        assert_eq!(nodes["//:go"]["env"]["GOOS"], "linux");
        assert_eq!(
            nodes["//:zig"]["args"].as_array().unwrap().last().unwrap(),
            "aarch64-linux-gnu.2.35"
        );
    }
    for (target, version) in [
        (triple, "2.35.1"),
        (triple, "abc"),
        ("aarch64-unknown-linux-musl", "2.35"),
        ("x86_64-pc-windows-gnu", "2.35"),
        (versioned, "2.35"),
    ] {
        assert!(
            cli(
                d,
                &[
                    "plan", "--target", target, "--zig", "--glibc", version, ":rust"
                ],
                false
            )
            .contains("glibc")
        );
    }
    cli(
        d,
        &["plan", "--target", triple, "--glibc", "2.35", ":rust"],
        false,
    );
    assert!(cli(d, &["build", "--target", triple, ":pinned"], false).contains("conflicts"));
    assert!(cli(d, &["build", "--target", triple, ":unsupported"], false).contains("{target}"));
    cli(d, &["build", "--target", "../bad", ":rust"], false);
    cli(d, &["build", "--zig", ":rust"], false);
    cli(d, &["run", "--target", triple, ":rust"], false);
    cli(d, &["test", "--target", triple], false);
}

#[test]
fn explicit_zigbuild_owns_the_glibc_setting() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(d.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\n",
    )
    .unwrap();
    let script = d.join("BUILD.ts");
    fs::write(
        &script,
        r#"
        import { rust } from "anvix/rust";
        import { zigbuild } from "anvix/cargo";
        rust.binary({ name: "demo", target: "x86_64-unknown-linux-gnu", builder: zigbuild({ glibc: "2.35" }) });
    "#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .args(["plan", ":demo"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let node = &plan["nodes"]["//:demo"];
    assert_eq!(node["cross"]["zig"], true);
    assert_eq!(node["builder"]["glibc"], "2.35");
    assert_eq!(node["target"], "x86_64-unknown-linux-gnu.2.35");
    assert!(
        cli(
            d,
            &[
                "plan",
                "--target",
                "x86_64-unknown-linux-gnu",
                "--zig",
                "--glibc",
                "2.31",
                ":demo"
            ],
            false
        )
        .contains("conflicts")
    );
    fs::write(
        &script,
        r#"import { binary as cargoBinary } from "anvix/cargo";
cargoBinary({ name: "demo", glibc: "2.35" });"#,
    )
    .unwrap();
    cli(d, &["check"], false);
    fs::write(
        &script,
        r#"import { binary as cargoBinary } from "anvix/cargo";
import { zigbuild } from "anvix/cargo";
        cargoBinary({ name: "demo", builder: zigbuild({glibc: "latest"}) });"#,
    )
    .unwrap();
    cli(d, &["check"], false);
}

#[test]
fn cross_host_tools_and_cache_survive_daemon_target_switches() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("BUILD.ts"),r#"import { genRule } from "anvix/core";

      import {config,target} from "anvix/platform";
      const hostTool=genRule({name:"tool",tool:"sh",
          args:["-c", "printf '#!/bin/sh\\necho "+(config.cross ? target.triple : "host")+" > \"$1\"\\n' > {out} && chmod +x {out}"],out:"tool"});
      genRule({name:"generated",tool:hostTool,args:["{out}"],out:"result"});
      genRule({name:"stamp",tool:"sh",args:["-c","echo {target} > {out}"],out:"triple"});
    "#).unwrap();
    let invoke = |t: &str| {
        cli(
            d,
            &[
                "build",
                "--daemon",
                &format!("--target={t}"),
                ":generated",
                ":stamp",
                ":tool",
            ],
            true,
        )
    };
    let a = invoke("aarch64-unknown-linux-gnu");
    let b = invoke("wasm32-wasip1");
    let again = invoke("aarch64-unknown-linux-gnu");
    cli(d, &["daemon", "stop"], true);
    assert_eq!(
        fs::read_to_string(output_path(&a, "//:generated")).unwrap(),
        "host\n"
    );
    assert!(
        fs::read_to_string(output_path(&a, "//:tool"))
            .unwrap()
            .contains("aarch64")
    );
    assert_eq!(
        fs::read_to_string(output_path(&b, "//:stamp")).unwrap(),
        "wasm32-wasip1\n"
    );
    assert_ne!(output_path(&a, "//:stamp"), output_path(&b, "//:stamp"));
    assert_eq!(output_path(&a, "//:stamp"), output_path(&again, "//:stamp"));
    assert!(again.contains("HIT  //:stamp"), "{again}");
}

#[test]
#[ignore = "requires stable Rust with aarch64-unknown-linux-gnu, cargo-zigbuild, Zig, Go and readelf"]
fn cross_arm64_artifacts() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir(d.join("src")).unwrap();
    fs::create_dir(d.join("goapp")).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        d.join("src/main.rs"),
        r#"extern "C" { fn answer()->i32; } fn main(){assert_eq!(unsafe{answer()},42);}"#,
    )
    .unwrap();
    fs::write(d.join("go.mod"), "module example.org/app\ngo 1.21\n").unwrap();
    fs::write(d.join("goapp/main.go"), "package main\nfunc main(){}").unwrap();
    fs::write(d.join("main.zig"), "pub fn main() void {}").unwrap();
    fs::write(
        d.join("generator.c"),
        r#"#include <stdio.h>
        int main(int argc,char**argv) {
          FILE *f=fopen(argv[1],"w");
          fputs("int answer(void){return 42;}",f);
          return fclose(f);
        }"#,
    )
    .unwrap();
    fs::write(d.join("lib.cpp"), "int cpp(){return 42;}").unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";
import { binary as ccBinary, library as ccLibrary } from "anvix/cc";
import { binary as cargoBinary } from "anvix/cargo";
import { binary as goBinary } from "anvix/go";
import { binary as zigBinary } from "anvix/zig";

        const generator=ccBinary({name:"generator",srcs:["generator.c"]});
        const generated=genRule({name:"source",tool:generator,args:["{out}"],out:"answer.c"});
        const lib=ccLibrary({name:"answer",srcs:[],deps:[generated]});
        ccLibrary({name:"cpp",srcs:["lib.cpp"]});
        cargoBinary({name:"rust",bin:"app",deps:[lib]});
        goBinary({name:"go",pkg:"./goapp"});
        zigBinary({name:"zig",entry:"main.zig"});
    "#,
    )
    .unwrap();
    let run = |cmd: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env("RUSTUP_TOOLCHAIN", "stable")
            .args([
                cmd,
                "--debug",
                "--target",
                "aarch64-unknown-linux-gnu",
                "--zig",
                ":rust",
                ":cpp",
                ":answer",
                ":go",
                ":zig",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let log = run("build");
    for label in ["//:rust", "//:cpp", "//:answer", "//:go", "//:zig"] {
        let info = Command::new("readelf")
            .env("LC_ALL", "C")
            .arg("-h")
            .arg(output_path(&log, label))
            .output()
            .unwrap();
        assert!(
            info.status.success() && String::from_utf8_lossy(&info.stdout).contains("AArch64"),
            "{label}"
        );
    }
    run("compdb");
    let commands = fs::read_to_string(d.join("compile_commands.json")).unwrap();
    assert!(commands.contains("aarch64-linux-gnu"));
}

fn events(dir: &Path, category: &str, name: &str) -> usize {
    let report: serde_json::Value =
        serde_json::from_str(&cli(dir, &["trace", "json"], true)).unwrap();
    report["traceEvents"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["cat"] == category && e["name"] == name)
        .count()
}

#[test]
fn daemon_depfiles_track_shadowing_transitive_headers_and_objects() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("inc")).unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { binary as ccBinary } from "anvix/cc";
ccBinary({name:"hello",includes:["inc"],srcs:["main.c","other.c"]});"#,
    )
    .unwrap();
    fs::write(
        dir.join("main.c"),
        "#include \"outer.h\"\nint main(void){return VALUE;}",
    )
    .unwrap();
    fs::write(dir.join("other.c"), "int other(void){return 1;}").unwrap();
    fs::write(dir.join("outer.h"), "#include \"inner.h\"\n").unwrap();
    fs::write(dir.join("inc/inner.h"), "#define VALUE 0\n").unwrap();
    let build = || cli(dir, &["build"], true);
    for _ in 0..3 {
        build();
    }
    assert_eq!(events(dir, "phase", "graph reuse"), 1);
    assert_eq!(events(dir, "cc", "depfile"), 2);
    assert_eq!(events(dir, "cc", "preprocess"), 0);
    fs::write(dir.join("inc/inner.h"), "#define VALUE 1\n").unwrap();
    assert!(build().contains("RUN  //:hello compile main.c"));
    assert_eq!(events(dir, "cc", "preprocess"), 1);
    fs::write(dir.join("inner.h"), "#error shadowed\n").unwrap();
    assert!(cli(dir, &["build"], false).contains("shadowed"));
    fs::remove_file(dir.join("inner.h")).unwrap();
    build();
    build();
    for item in fs::read_dir(dir.join(".anvix/cache/blake3-v1")).unwrap() {
        let object = item.unwrap().path().join("unit.o");
        if object.is_file() {
            fs::write(object, "corrupt").unwrap();
        }
    }
    assert!(build().contains("RUN  //:hello compile main.c"));
    assert_eq!(events(dir, "cc", "preprocess"), 2);
    cli(dir, &["daemon", "stop"], true);
}

#[test]
fn daemon_cargo_dep_info_and_dynamic_fallback() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='tracked'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        r#"fn main(){print!("{}",include_str!("../input"));}"#,
    )
    .unwrap();
    fs::write(dir.join("input"), "before").unwrap();
    // The parent Cargo process may inject its own wrapper. Explicit custom
    // compiler wrappers intentionally inhibit the artifact fast path.
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env_remove("RUSTC")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .args(["run", "--debug", ":tracked"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    for _ in 0..3 {
        assert!(run().contains("before"));
    }
    assert_eq!(events(dir, "cargo", "dep-info"), 1);
    assert_eq!(events(dir, "cargo", "compile"), 0);
    fs::write(dir.join("input"), "after!").unwrap();
    assert!(run().contains("after!"));
    assert_eq!(events(dir, "cargo", "compile"), 1);
    fs::remove_file(dir.join("target/debug/tracked")).unwrap();
    run();
    assert_eq!(events(dir, "cargo", "compile"), 1);
    fs::write(dir.join("build.rs"), "fn main(){}").unwrap();
    run();
    run();
    assert_eq!(events(dir, "cargo", "compile"), 1);
    fs::write(dir.join("Cargo.toml"), "[broken").unwrap();
    cli(dir, &["run", "--debug", ":tracked"], false);
    cli(dir, &["daemon", "stop"], true);
}

#[test]
fn daemon_batches_revalidate_inputs_and_directory_moves() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { glob, genRule } from "anvix/core";
genRule({name:"copy",tool:"cp",srcs:glob(["src/**/*.txt"]),args:["{src:0}","{out}"],out:"data"});"#,
    )
    .unwrap();
    let src = dir.join("src");
    fs::create_dir(&src).unwrap();
    for i in 0..520 {
        fs::write(src.join(format!("{i}.txt")), "original").unwrap();
    }
    let build = || fs::read_to_string(output_path(&cli(dir, &["build"], true), "//:copy")).unwrap();
    for _ in 0..3 {
        assert_eq!(build(), "original");
    }
    assert_eq!(events(dir, "inputs", "batch"), 1);
    fs::write(src.join("0.txt"), "modified").unwrap();
    assert_eq!(build(), "modified");
    fs::create_dir(dir.join("next")).unwrap();
    fs::write(dir.join("next/a.txt"), "moved").unwrap();
    fs::rename(&src, dir.join("previous")).unwrap();
    fs::rename(dir.join("next"), &src).unwrap();
    assert_eq!(build(), "moved");
    fs::write(src.join("0.txt"), "added").unwrap();
    assert_eq!(build(), "added");
    cli(dir, &["daemon", "stop"], true);
}

#[test]
fn scheduler_shares_jobs_with_nested_make_and_respects_job_changes() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { toolBuild } from "anvix/core";

        toolBuild({name:"nested",tool:"make",args:["--no-print-directory","all"]});
        for (let i = 0; i < 4; i++) {
            toolBuild({name:"peer"+i,tool:"sh",args:["work"]});
        }
    "#,
    )
    .unwrap();
    fs::write(
        dir.join("Makefile"),
        ".PHONY: all a b c d\nall: a b c d\na b c d:\n\t@sh work\n",
    )
    .unwrap();
    fs::write(
        dir.join("work"),
        "echo start >> log\nsleep 0.04\necho end >> log\n",
    )
    .unwrap();
    for jobs in [1, 2] {
        fs::write(dir.join("log"), "").unwrap();
        let output = cli(dir, &["build", "-j", &jobs.to_string(), "//:all"], true);
        assert!(!output.contains("jobserver unavailable"), "{output}");
        let mut active = 0;
        let mut peak = 0;
        let log = fs::read_to_string(dir.join("log")).unwrap();
        for line in log.lines() {
            active += match line {
                "start" => 1,
                "end" => -1,
                _ => panic!("{log}"),
            };
            peak = peak.max(active);
        }
        assert_eq!(active, 0);
        assert_eq!(peak, jobs, "{log}");
        assert_eq!(log.lines().count(), 16);
        let trace: serde_json::Value =
            serde_json::from_str(&cli(dir, &["trace", "json"], true)).unwrap();
        assert_eq!(trace["anvix"]["jobs"], jobs);
        assert!(events(dir, "scheduler", "ready queue") >= 5);
    }
    assert!(cli(dir, &["build", "--jobs", "0"], false).contains("jobs must"));
    cli(dir, &["daemon", "stop"], true);
}

#[test]
fn single_job_handles_nested_rayon_and_recovers_after_failure() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { binary as ccBinary } from "anvix/cc";
ccBinary({name:"x",srcs:["a.c","b.c"]});"#,
    )
    .unwrap();
    fs::write(dir.join("a.c"), "int f(void); int main(void){return f();}").unwrap();
    fs::write(dir.join("b.c"), "#error failed").unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env("ANVIX_JOBS", "1")
            .arg("build")
            .output()
            .unwrap()
    };
    assert!(!run().status.success());
    fs::write(dir.join("b.c"), "int f(void){return 0;}").unwrap();
    let out = run();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let trace: serde_json::Value =
        serde_json::from_str(&cli(dir, &["trace", "json"], true)).unwrap();
    assert_eq!(trace["anvix"]["jobs"], 1);
    cli(dir, &["daemon", "stop"], true);
}

#[test]
fn js_workspace_expands_pnpm_filters_and_affected_closure() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { jsWorkspace } from "anvix/workspace";
const ws = jsWorkspace();
        const build = ws.task("build", {topological: true, outputs: ["dist/**"]});
        ws.task("test", {deps: [build]});
    "#,
    )
    .unwrap();
    fs::write(
        d.join("pnpm-workspace.yaml"),
        "packages:\n  - 'pkg/*'\n  - '!pkg/ignored'\n",
    )
    .unwrap();
    for (name, dep) in [
        ("a", ""),
        ("b", "a"),
        ("c", "b"),
        ("d", ""),
        ("ignored", ""),
    ] {
        let dir = d.join("pkg").join(name);
        fs::create_dir_all(&dir).unwrap();
        let deps = if dep.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::json!({format!("@org/{dep}"):"workspace:*"})
        };
        fs::write(dir.join("package.json"),serde_json::json!({"name":format!("@org/{name}"),"dependencies":deps,"scripts":{"build":"true","test":"true"}}).to_string()).unwrap();
    }
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(d)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-q"]);
    git(&["add", "BUILD.ts", "pnpm-workspace.yaml", "pkg"]);
    git(&[
        "-c",
        "user.email=test@example.org",
        "-c",
        "user.name=Test",
        "commit",
        "--no-gpg-sign",
        "-qm",
        "initial",
    ]);
    let plan = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let graph = plan(&["plan", "--filter", "@org/c", "test"]);
    assert_eq!(graph["roots"], serde_json::json!(["//pkg/c:test"]));
    assert_eq!(graph["nodes"]["//pkg/b:build"]["deps"][0], "//pkg/a:build");
    assert_eq!(graph["nodes"]["//pkg/c:build"]["manager"], "pnpm");
    assert_eq!(
        plan(&["plan", "--affected", "build"])["roots"],
        serde_json::json!([])
    );
    fs::write(d.join("pkg/b/input"), "change").unwrap();
    assert_eq!(
        plan(&["plan", "--since", "HEAD", "build"])["roots"],
        serde_json::json!(["//pkg/b:build", "//pkg/c:build"])
    );
    fs::write(d.join("pnpm-lock.yaml"), "changed").unwrap();
    assert_eq!(
        plan(&["plan", "--affected", "build"])["roots"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn js_tasks_validate_types_cycles_and_output_paths() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("package.json"),
        r#"{"scripts":{"build":"true","dev":"true"}}"#,
    )
    .unwrap();
    for (tasks, error) in [
        ("ws.task('build', {outputs:42});", "TS"),
        (
            "ws.task('build', {outputs:['../escape']});",
            "project-relative",
        ),
        ("ws.task('build', {deps:['bad']});", "TS"),
        ("ws.task('build', {deps:[missing]});", "TS"),
        (
            "const a = ws.task('build'); const b = ws.task('dev', {deps:[a]}); a.dependsOn(b);",
            "cycle",
        ),
        ("ws.task('build', {deps:[ws.service('dev')]});", "TS"),
        ("ws.service('dev', {cache:true});", "TS"),
        (
            "ws.task('build'); ws.task('build');",
            "duplicate workspace task",
        ),
        (
            "ws.task('build', {deps:[jsWorkspace().task('dev')]});",
            "another workspace",
        ),
    ] {
        fs::write(
            d.join("BUILD.ts"),
            format!("import {{ jsWorkspace }} from 'anvix/workspace';\nconst ws = jsWorkspace(); {tasks}"),
        )
        .unwrap();
        let result = cli(d, &["check"], false);
        assert!(result.contains(error), "{result}");
    }
}

#[test]
fn workspace_handles_compose_with_native_rules_and_typed_helpers() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir_all(d.join("packages/app")).unwrap();
    fs::create_dir_all(d.join("packages/lib")).unwrap();
    fs::create_dir(d.join("rules")).unwrap();
    fs::write(d.join("package.json"), r#"{"workspaces":["packages/*"]}"#).unwrap();
    fs::write(d.join("packages/app/package.json"), r#"{"name":"app","dependencies":{"lib":"*"},"scripts":{"build":"true","test":"true","dev":"true"}}"#).unwrap();
    fs::write(
        d.join("packages/lib/package.json"),
        r#"{"name":"lib","scripts":{"build":"true"}}"#,
    )
    .unwrap();
    fs::write(
        d.join("rules/web.ts"),
        r#"import { type Artifact } from "anvix/core";
import { type WorkspaceTask, type JsWorkspace } from "anvix/workspace";

        export function web(ws: JsWorkspace, sdk: Artifact): WorkspaceTask {
            const outputs = ["dist/**"] as const;
            return ws.task("build", {outputs}).dependsOn(sdk);
        }
    "#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";
import { jsWorkspace } from "anvix/workspace";

        import {web} from "./rules/web.ts";
        const ws = jsWorkspace();
        const sdk = genRule({name:"sdk", tool:"touch", args:["{out}"], out:"sdk.h"});
        const build = web(ws, sdk);
        const test = ws.task("test", {deps:[build]});
        ws.service("dev").dependsOn(build.upstream());
        build.dependsOn(build.upstream());
    "#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .arg("plan")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let nodes = &plan["nodes"];
    assert_eq!(
        nodes["//packages/app:test"]["deps"],
        serde_json::json!(["//packages/app:build"])
    );
    assert_eq!(
        nodes["//packages/app:dev"]["deps"],
        serde_json::json!(["//packages/lib:build"])
    );
    assert_eq!(
        nodes["//packages/app:build"]["deps"],
        serde_json::json!(["//:sdk", "//packages/lib:build"])
    );
    assert_eq!(
        nodes["//packages/lib:build"]["deps"],
        serde_json::json!(["//:sdk"])
    );
}

#[test]
fn editor_projects_are_isolated_and_preserve_user_files() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for name in ["app", "app/lib", "node_modules/dep", "target/output"] {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("BUILD.ts"), "throw new Error('never execute');").unwrap();
    }
    let app = root.join("app");
    let config = app.join("tsconfig.json");
    let custom = "// app\n{\"include\":[\"src\"]}";
    fs::write(&config, custom).unwrap();
    fs::write(app.join("rules.ts"), "old").unwrap();
    let output = cli(root, &["tsconfig", "."], true);
    assert!(output.contains("Checked 2"));
    assert_eq!(fs::read_to_string(&config).unwrap(), custom);
    assert_eq!(fs::read_to_string(app.join("rules.ts")).unwrap(), "old");
    assert!(!root.join(".anvix/editor/rules.ts").exists());
    for &(file, source) in anvix_runtime::sdk::MODULES {
        assert_eq!(
            fs::read_to_string(root.join(".anvix/editor/modules").join(file)).unwrap(),
            source
        );
    }
    let child = app.join("lib/tsconfig.json");
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&child).unwrap()).unwrap();
    assert_eq!(value["files"], serde_json::json!(["BUILD.ts"]));
    assert_eq!(
        value["compilerOptions"]["paths"]["anvix/*"],
        serde_json::json!(["../../.anvix/editor/modules/*.ts"])
    );
    assert_eq!(value["compilerOptions"]["strict"], true);
    assert!(!cli(root, &["tsconfig"], true).contains("Generated"));
    let sidecar = app.join("tsconfig.anvix.json");
    fs::write(&sidecar, "{}").unwrap();
    assert!(cli(root, &["tsconfig"], false).contains("refusing to overwrite"));
    assert_eq!(fs::read_to_string(sidecar).unwrap(), "{}");
}

#[test]
fn editor_refreshes_starter_but_keeps_local_edits() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("build.ts"), "").unwrap();
    fs::write(dir.join("Cargo.toml"), "").unwrap();
    let path = dir.join("tsconfig.json");
    fs::write(&path, include_str!("../../../template.json")).unwrap();
    cli(dir, &["tsconfig"], true);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("./.anvix/editor/anvix.d.ts"));
    let edited = text.replace("\"strict\": true", "\"strict\": false");
    fs::write(&path, &edited).unwrap();
    cli(dir, &["tsconfig"], true);
    assert_eq!(fs::read_to_string(path).unwrap(), edited);
    assert!(dir.join("tsconfig.anvix.json").exists());
}

#[test]
fn bundle_foreign_executable_without_running_it() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("foreign.exe"), b"foreign binary").unwrap();
    cli(dir, &["bundle", "dist", "--binary", "foreign.exe"], true);
    assert_eq!(
        fs::read(dir.join("dist/anvix.exe")).unwrap(),
        b"foreign binary"
    );
    assert!(dir.join("dist/LICENSE").is_file());
    assert!(!dir.join("dist/anvix").exists());
    cli(dir, &["bundle", "dist", "--binary", "foreign.exe"], false);
}

fn git_baseline(dir: &Path) {
    for args in [
        vec!["init", "-q"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "--no-gpg-sign",
            "-qm",
            "base",
        ],
    ] {
        assert!(
            Command::new("git")
                .current_dir(dir)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
fn affected_selects_transitive_consumers_and_keeps_unchanged_dependencies() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("lib")).unwrap();
    fs::write(
        dir.join("lib/BUILD.ts"),
        r#"import { genRule } from "anvix/core";

        genRule({name:"source",srcs:["in"],tool:"cp",args:["{src:0}","{out}"],out:"result"});
    "#,
    )
    .unwrap();
    fs::write(dir.join("lib/in"), "one").unwrap();
    fs::write(dir.join("other"), "unchanged").unwrap();
    fs::write(dir.join("BUILD.ts"), r#"import { commandTest, genRule } from "anvix/core";

        const other = genRule({ name:"other",srcs:["other"],tool:"cp",args:["{src:0}","{out}"],out:"result"});
        const app = genRule({ name:"app",deps:["//lib:source",other],tool:"cp",args:["{dep:0}","{out}"],out:"result"});
        commandTest({name:"check",deps:[app],tool:"true",args:[]});
    "#).unwrap();
    git_baseline(dir);
    let list = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(list(&["affected"]), "");
    fs::write(dir.join("lib/in"), "two").unwrap();
    let mut names = list(&["affected", "--since", "HEAD"])
        .lines()
        .map(String::from)
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["//:app", "//:check", "//lib:source"]);
    let graph: serde_json::Value =
        serde_json::from_str(&list(&["plan", "--affected", ":app"])).unwrap();
    assert_eq!(graph["nodes"].as_object().unwrap().len(), 3);
    assert!(list(&["test", "--affected"]).contains("PASS //:check"));
    fs::write(dir.join("unknown"), "untracked").unwrap();
    assert_eq!(list(&["affected"]).lines().count(), 4);
    cli(dir, &["affected", "--since", "invalid-revision"], false);
}

#[test]
fn shared_cache_restores_across_worktrees_and_rejects_corruption() {
    let tmp = tempdir().unwrap();
    let store = tmp.path().join("objects");
    let build = |name: &str, write: bool, input: &str| {
        let dir = tmp.path().join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("input"), input).unwrap();
        fs::write(dir.join("BUILD.ts"),r#"import { genRule } from "anvix/core";

            const a = genRule({name:"seed",srcs:["input"],tool:"cp",args:["{src:0}","{out}"],out:"data"});
            genRule({name:"copy",deps:[a],tool:"cp",args:["{dep:0}","{out}"],out:"sub/data"});
        "#).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env("ANVIX_CACHE_URL", format!("file://{}", store.display()))
            .env("ANVIX_CACHE_GENRULES", "1")
            .env("ANVIX_CACHE_WRITE", if write { "1" } else { "0" })
            .args(["build", "--no-daemon", ":copy"])
            .output()
            .unwrap();
        let log = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{log}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            fs::read_to_string(stdout.trim().strip_prefix("//:copy ").unwrap()).unwrap(),
            input
        );
        log
    };
    assert!(build("readonly", false, "a").contains("RUN  //:seed"));
    assert!(!store.exists());
    assert!(build("writer", true, "a").contains("RUN  //:copy"));
    assert_eq!(
        build("reader", false, "a").matches("REMOTE  //:").count(),
        2
    );
    assert_eq!(
        build("changed", false, "b").matches("REMOTE  //:").count(),
        0
    );
    let blob = fs::read_dir(store.join("cas"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&blob, "bad").unwrap();
    assert!(build("repair", false, "a").contains("RUN  //:seed"));
    assert_eq!(fs::read_to_string(blob).unwrap(), "bad");
}

#[test]
#[cfg(unix)]
fn cargo_external_sources_follow_patches_without_a_bootstrap_script() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let repo = d.join("upstream");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname='dep'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(repo.join("src/lib.rs"), "pub const VALUE:u8=1;\n").unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "fixture"]);
    let sha = git(&["rev-parse", "HEAD"]);
    fs::write(
        d.join("WORKSPACE.ts"),
        format!(
            r#"import {{ workspace }} from "anvix/workspace";

import {{git}} from "anvix/git";
workspace({{name:"demo"}});
git.repository({{name:"dep",url:"file://{}",commit:"{sha}",patches:["dep.patch"]}});
"#,
            repo.display()
        ),
    )
    .unwrap();
    fs::write(d.join("Cargo.toml"), "[package]\nname='demo'\nversion='0.1.0'\nedition='2021'\n[dependencies]\ndep={path='.anvix/external/by-name/dep'}\n").unwrap();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("src/main.rs"),
        r#"fn main(){println!("value={}",dep::VALUE);}"#,
    )
    .unwrap();
    let script = d.join("BUILD.ts");
    fs::write(
        &script,
        r#"import { workspace as cargoWorkspace } from "anvix/cargo";
cargoWorkspace({externalSources:["missing"]});"#,
    )
    .unwrap();
    assert!(cli(d, &["check"], false).contains("unknown external source missing"));
    fs::write(
        &script,
        r#"import { workspace as cargoWorkspace } from "anvix/cargo";
cargoWorkspace({externalSources:["dep"]});"#,
    )
    .unwrap();
    let patch = |n| {
        fs::write(d.join("dep.patch"),format!("diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub const VALUE:u8=1;\n+pub const VALUE:u8={n};\n")).unwrap()
    };
    patch(2);
    cli(d, &["check"], true);
    let export = d.join(".anvix/external/by-name/dep");
    assert!(!export.exists());
    let run = || cli(d, &["run", "--debug", ":demo"], true);
    assert!(run().contains("value=2"));
    fs::remove_dir_all(repo).unwrap();
    patch(3);
    assert!(run().contains("value=3"));
    patch(2);
    assert!(run().contains("value=2"));
    fs::write(export.join("generated"), "build output").unwrap();
    cli(d, &["fetch", "dep"], true);
    assert!(export.join("generated").is_file());
    patch(3);
    cli(d, &["fetch", "dep"], true);
    assert!(!export.join("generated").exists());
    fs::remove_dir_all(&export).unwrap();
    fs::create_dir(&export).unwrap();
    assert!(cli(d, &["fetch", "dep"], false).contains("refusing to replace"));
    fs::remove_dir(&export).unwrap();
    cli(d, &["fetch", "dep"], true);
    assert!(export.join("Cargo.toml").is_file());
}

#[test]
fn affected_reindexes_alias_and_file_group_edges_after_pruning() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { alias, fileGroup } from "anvix/core";

fileGroup({ name: "abandoned", srcs: ["unused"] });
const source = fileGroup({ name: "source", srcs: ["input"] });
const published = alias({ name: "published", actual: source });
fileGroup({ name: "output", srcs: [published, published] });
"#,
    )
    .unwrap();
    fs::write(d.join("input"), "before").unwrap();
    git_baseline(d);
    fs::write(d.join("input"), "after").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .args(["query", "--affected", "rdeps(//..., :source)"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "//:source\n//:published\n//:output\n"
    );
}

#[test]
fn explicit_non_cargo_build_defers_metadata_but_still_checks_types() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let rules = r#"import { alias, genRule } from "anvix/core";
import { binary as cargoBinary } from "anvix/cargo";

        genRule({name:"media",tool:"touch",out:"media",args:["{out}"]});
        const player=cargoBinary({name:"player",bin:"player",deps:[":media"]});
        alias({name:"launcher",actual:player});
    "#;
    let script = d.join("BUILD.ts");
    fs::write(&script, rules).unwrap();
    // The SDK can be built before the Cargo workspace is available.
    cli(d, &["build", ":media"], true);
    cli(d, &["build", "--no-daemon", ":media"], true);
    for args in [&["build", ":launcher"][..], &["check"], &["build", ":all"]] {
        assert!(cli(d, args, false).contains("missing Cargo manifest"));
    }
    fs::write(&script, format!("{rules}\nconst bad: number = 'bad';")).unwrap();
    assert!(cli(d, &["build", ":media"], false).contains("TS2322"));
    fs::write(&script, rules).unwrap();
    fs::write(
        d.join("Cargo.toml"),
        "[package]\nname='player'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(d.join("src/main.rs"), "fn main() {}").unwrap();
    cli(d, &["build", "--debug", ":launcher"], true);
    cli(d, &["daemon", "stop"], true);
}

#[cfg(target_os = "linux")]
#[test]
fn cargo_script_dep_info_revalidates_after_restart() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='runner'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        r#"fn main(){print!("{}",env!("MESSAGE"));}"#,
    )
    .unwrap();
    fs::write(
        dir.join("build.rs"),
        r#"
fn main(){
    println!("cargo:rerun-if-env-changed=SDK");
    println!("cargo:rerun-if-changed=message");
    let sdk=std::fs::read_to_string(std::env::var("SDK").unwrap()).unwrap();
    let message=std::fs::read_to_string("message").unwrap();
    println!("cargo:rustc-env=MESSAGE={sdk}-{message}");
}"#,
    )
    .unwrap();
    fs::write(dir.join("message"), "one").unwrap();
    fs::write(dir.join("data"), "sdk").unwrap();
    let rules = r#"import { genRule } from "anvix/core";
import { binary as cargoBinary } from "anvix/cargo";

const sdk=genRule({name:"sdk",tool:"cp",srcs:["data"],args:["data","{out}"],out:"sdk"});
cargoBinary({name:"runner",freshness:"depInfo",deps:[sdk],env:{SDK:"{dep:0}",CARGO_TARGET_DIR:".anvix/cargo"}});
"#;
    fs::write(dir.join("BUILD.ts"), rules).unwrap();
    let run = |expected: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .env_remove("RUSTC")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .args(["run", "--debug", ":runner"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    };
    for _ in 0..4 {
        run("sdk-one");
    }
    assert_eq!(events(dir, "cargo", "dep-info"), 1);
    cli(dir, &["daemon", "stop"], true);
    run("sdk-one");
    assert_eq!(events(dir, "cargo", "SQLite dep-info"), 1);
    assert_eq!(events(dir, "cargo", "compile"), 0);
    cli(dir, &["daemon", "stop"], true);
    fs::write(dir.join("message"), "changed").unwrap();
    run("sdk-changed");
    assert_eq!(events(dir, "cargo", "compile"), 1);
    fs::write(dir.join("data"), "new").unwrap();
    run("new-changed");
    assert_eq!(events(dir, "cargo", "compile"), 1);
    for _ in 0..3 {
        run("new-changed");
    }
    assert_eq!(events(dir, "cargo", "dep-info"), 1);
    cli(dir, &["daemon", "stop"], true);
    let db = rusqlite::Connection::open(dir.join(".anvix/fingerprints-v2.sqlite")).unwrap();
    assert_eq!(
        db.execute("UPDATE cargo_artifacts SET record=x'00'", [])
            .unwrap(),
        1
    );
    drop(db);
    run("new-changed");
    assert_eq!(events(dir, "cargo", "compile"), 1);
    fs::write(dir.join("BUILD.ts"), rules.replace("depInfo", "cargo")).unwrap();
    run("new-changed");
    run("new-changed");
    assert_eq!(events(dir, "cargo", "compile"), 1);
    cli(dir, &["daemon", "stop"], true);
}

#[cfg(target_os = "linux")]
#[test]
fn verified_trees_recheck_directory_entries_modes_and_manifest() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("BUILD.ts"),r#"import { genRule } from "anvix/core";
genRule({name:"tree",tool:"sh",srcs:[],out:"ready",args:["-c","mkdir {dir}/lib && echo abc > {dir}/lib/data && chmod 644 {dir}/lib/data && touch {out}"]});"#).unwrap();
    let build = || cli(d, &["build", ":tree"], true);
    let first = build();
    let output = output_path(&first, "//:tree");
    let dir = output.parent().unwrap();
    let file = dir.join("lib/data");
    let warm = || {
        for _ in 0..3 {
            assert!(build().contains("HIT  //:tree"));
        }
    };
    warm();
    let extra = dir.join("lib/extra");
    fs::write(&extra, "unexpected").unwrap();
    assert!(build().contains("RUN  //:tree"));
    assert!(!extra.exists());
    warm();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(build().contains("RUN  //:tree"));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o644);
    warm();
    fs::remove_file(&file).unwrap();
    assert!(build().contains("RESTORE  //:tree"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "abc\n");
    warm();
    let stamp = dir.with_extension("postcard");
    let mut data = fs::read(&stamp).unwrap();
    data[4] ^= 1;
    fs::write(stamp, data).unwrap();
    assert!(build().contains("RUN  //:tree"));
    cli(d, &["daemon", "stop"], true);
}

#[cfg(target_os = "linux")]
#[test]
fn daemon_reuses_only_unaffected_roots() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {genRule} from 'anvix/core';
const base=genRule({name:"base",srcs:["data"],tool:"cp",args:["{src:0}","{out}"],out:"data"});
genRule({name:"leaf",deps:[base],tool:"cp",args:["{dep:0}","{out}"],out:"result"});
genRule({name:"other",srcs:["other"],tool:"cp",args:["{src:0}","{out}"],out:"result"});"#,
    )
    .unwrap();
    fs::write(d.join("data"), "before").unwrap();
    fs::write(d.join("other"), "stable").unwrap();
    let build = || cli(d, &["build", "--daemon", ":leaf", ":other"], true);
    let reuse = || {
        let trace: serde_json::Value =
            serde_json::from_str(&cli(d, &["trace", "json"], true)).unwrap();
        trace["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["cat"] == "phase" && e["name"] == "execution")
            .unwrap()["args"]["reason"]
            .clone()
    };
    let check_decision = |name: &str, expected: &str| {
        let trace: serde_json::Value =
            serde_json::from_str(&cli(d, &["trace", "json"], true)).unwrap();
        let decisions: Vec<_> = trace["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["cat"] == "cache" && e["name"] == name)
            .collect();
        assert_eq!(decisions.len(), 1, "{decisions:?}");
        assert_eq!(decisions[0]["args"]["outcome"], expected);
        assert!(
            decisions[0]["args"]["key"]
                .as_str()
                .is_some_and(|key| !key.is_empty())
        );
    };
    let old = build();
    build();
    assert_eq!(reuse(), "reused 2 of 2 roots");
    check_decision("//:leaf", "hit");
    fs::write(d.join("data"), "after").unwrap();
    let new = build();
    assert_eq!(reuse(), "reused 1 of 2 roots");
    check_decision("//:leaf", "run");
    check_decision("//:other", "hit");
    assert_eq!(
        fs::read_to_string(output_path(&new, "//:leaf")).unwrap(),
        "after"
    );
    assert_eq!(output_path(&old, "//:other"), output_path(&new, "//:other"));
    fs::remove_file(output_path(&new, "//:other")).unwrap();
    let repaired = build();
    check_decision("//:other", "restore");
    assert_eq!(
        fs::read_to_string(output_path(&repaired, "//:other")).unwrap(),
        "stable"
    );
    cli(d, &["daemon", "stop"], true);
}

#[cfg(target_os = "linux")]
#[test]
fn label_ids_are_local_to_the_engine_and_never_enter_cache_keys() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {genRule} from "anvix/core";
for (const name of ["first","second"]) {
  genRule({name, srcs:[name], tool:"cp",args:["{src:0}","{out}"],out:"result"});
}"#,
    )
    .unwrap();
    for name in ["first", "second"] {
        fs::write(d.join(name), name).unwrap();
    }
    let build = |name: &str| {
        let log = cli(d, &["build", "--daemon", &format!(":{name}")], true);
        let path = output_path(&log, &format!("//:{name}"));
        assert_eq!(fs::read_to_string(path).unwrap(), name);
        path.to_path_buf()
    };
    let first = build("first");
    let second = build("second");
    cli(d, &["daemon", "stop"], true);
    assert_eq!(second, build("second"));
    assert_eq!(first, build("first"));
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn packed_commands_match_generic_rules_across_batch_boundaries() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("input"), "hello").unwrap();
    let script = r#"import {genRule, alias} from "anvix/core";
const args = ["{src:0}","{out}"];
const first = genRule({name:"first",srcs:["input"],tool:"cp",args,out:"file"});
args[0] = "changed";
alias({name:"middle",actual:first});
for(let i=0;i<1200;i++) {
  genRule({name:"copy"+i,tool:"cp",deps:[first],args:["{dep:0}","{out}"],out:"file"});
}
genRule({name:"unicode",tool:"echo",args:["", "中文🦀", "a\u0000b", "e\u0301"],out:"file"});
genRule({name:"exact",tool:"echo",args:Array<string>(8186).fill("界"),out:"file"});
genRule({name:"wide",tool:"echo",args:Array<string>(8200).fill("中"),out:"file"});
genRule({name:"last",tool:"cp",srcs:[first],args:["{src:0}","{out}"],out:"file"});"#;
    let run = |script: &str| {
        fs::write(d.join("BUILD.ts"), script).unwrap();
        let plan = cli(d, &["plan"], true);
        let built = cli(
            d,
            &["build", "--no-daemon", ":middle", ":last", ":copy1199"],
            true,
        );
        let path = output_path(&built, "//:last");
        assert_eq!(fs::read_to_string(path).unwrap(), "hello");
        (plan, path.to_owned())
    };
    // An explicit empty environment uses the general provider path.
    let packed = run(script);
    let plain = run(&script.replace("genRule({", "genRule({env:{},"));
    assert_eq!(packed.1, plain.1);
    assert!(packed.0 == plain.0, "mixed and generic plans differ");
}

#[test]
fn packed_providers_tools_and_nested_declarations_preserve_labels_and_order() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("input"), "hello").unwrap();
    let script = r#"import {genRule, rule, alias, type Artifact} from "anvix/core";
const copy = rule<{name:string},{file:Artifact}>({
  implementation(ctx) {
    const out=ctx.declareFile("o");
    const file=ctx.actions.run({tool:"cp",srcs:["input"],args:["{src:0}",out],out});
    return {file};
  }
});
const first=copy({name:"first"});
if (JSON.stringify(first.file) !== '{"label":":first"}') throw Error("private handle escaped");
const second=genRule({name:"second",tool:"cp",args:[first,"{out}"],out:"o"});
const foreign={...first.file};
const nested={
  get label() {
    const intermediate=genRule({name:"inner",tool:"cp",args:[second,"{out}"],out:"o"});
    return alias({name:"alias",actual:intermediate}).label;
  }
};
genRule({name:"outer",tool:"cp",srcs:[foreign,nested],args:["{src:1}","{out}"],out:"o"});
genRule({name:"uses_tool",tool:first.file,args:[second,"{out}"],deps:[foreign],out:"o"});
"#;
    let run = |source: &str| {
        fs::write(d.join("BUILD.ts"), source).unwrap();
        let plan = cli(d, &["plan"], true);
        let built = cli(d, &["build", "--no-daemon", ":outer"], true);
        let path = output_path(&built, "//:outer");
        assert_eq!(fs::read_to_string(path).unwrap(), "hello");
        (plan, path.to_owned())
    };
    let generic = script
        .replace("genRule({", "genRule({env:{},")
        .replace("actions.run({", "actions.run({env:{},");
    let packed = run(script);
    let plain = run(&generic);
    assert_eq!(packed, plain);
}

#[test]
fn sdk_tags_inline_without_rewriting_user_values() {
    use anvix_runtime::sdk;
    use anvix_typescript::{Modules, compile};
    let mut config: serde_json::Value = serde_json::from_str(sdk::TEMPLATE).unwrap();
    config["files"] = serde_json::json!(["BUILD.ts"]);
    config["compilerOptions"]["paths"] = serde_json::json!({"anvix/*":["./anvix/*.ts"]});
    config["compilerOptions"]["incremental"] = true.into();
    config["compilerOptions"]["tsBuildInfoFile"] = "/src/anvix.tsbuildinfo".into();
    config["compilerOptions"]["outDir"] = "/js".into();
    let mut previous = None;
    for name in ["first", "second"] {
        let script = format!(
            r#"import {{fileGroup,alias}} from "anvix/core";
const TargetTag = {{ Alias: "{name}" }};
alias({{name: TargetTag.Alias, actual: fileGroup({{name:"inputs",srcs:[]}})}});"#
        );
        let files = Modules::from([
            ("BUILD.ts".into(), script),
            ("tsconfig.json".into(), config.to_string()),
        ]);
        let snapshot = compile(files, sdk::MODULES, previous, |_, _| {}).unwrap();
        let core = &snapshot.modules["anvix/core.js"];
        assert!(core.contains("batchTarget(2147483648") && core.contains("batchTarget(2147483649"));
        let user = &snapshot.modules["BUILD.js"];
        assert!(user.contains("TargetTag.Alias") && user.contains(name));
        previous = Some(snapshot);
    }
}

#[test]
fn analysis_blocks_dynamic_clock_and_random_access() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for (expr, diagnostic) in [
        ("new Date()", "Date"),
        ("globalThis[('Da' + 'te') as 'Date'].now()", "Date"),
        ("Math[('ran' + 'dom') as 'random']()", "Math.random"),
        (
            "Reflect.get(globalThis, 'performance').now()",
            "performance",
        ),
    ] {
        fs::write(d.join("BUILD.ts"), format!("void ({expr});")).unwrap();
        let log = cli(d, &["query"], false);
        assert!(
            log.contains(diagnostic) && log.contains("unavailable during build analysis"),
            "{log}"
        );
    }
    fs::write(
        d.join("BUILD.ts"),
        r#"import {fileGroup} from "anvix/core";
const randomDate = "stable";
fileGroup({name:randomDate,srcs:[]});"#,
    )
    .unwrap();
    assert!(cli(d, &["query"], true).contains("//:stable"));
}

#[cfg(unix)]
#[test]
fn chmod_invalidates_scalar_and_batched_genrules() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("BUILD.ts"),r#"import {genRule,glob} from "anvix/core";
for (const name of ["small","large"]) genRule({name,tool:"cp",srcs:name==="small"?["input"]:["input",...glob(["extra/*"])],args:["-p","{src:0}","{out}"],out:"copy"});"#).unwrap();
    fs::create_dir(d.join("extra")).unwrap();
    for i in 0..512 {
        fs::write(d.join(format!("extra/{i}")), "").unwrap();
    }
    let input = d.join("input");
    fs::write(&input, "unchanged").unwrap();
    for mode in [0o644, 0o755, 0o644] {
        fs::set_permissions(&input, fs::Permissions::from_mode(mode)).unwrap();
        for args in [&["build"][..], &["build", "--no-daemon"]] {
            let log = cli(d, args, true);
            for target in ["//:small", "//:large"] {
                let path = output_path(&log, target);
                assert_eq!(
                    path.metadata().unwrap().permissions().mode() & 0o777,
                    mode,
                    "{log}"
                );
            }
        }
    }
    #[cfg(target_os = "linux")]
    cli(d, &["daemon", "stop"], true);
}

#[cfg(unix)]
#[test]
fn changed_inputs_cannot_publish_a_stale_genrule() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {genRule} from "anvix/core";
genRule({name:"copy",tool:"sh",srcs:["input"],out:"copy",
args:["-c","if test -f trigger; then echo stale > input; fi; cp input {out}"]});"#,
    )
    .unwrap();
    fs::write(d.join("input"), "original").unwrap();
    fs::write(d.join("trigger"), "").unwrap();
    let args = ["build", "--no-daemon", ":copy"];
    assert!(cli(d, &args, false).contains("inputs changed during execution"));
    fs::remove_file(d.join("trigger")).unwrap();
    fs::write(d.join("input"), "original").unwrap();
    let built = cli(d, &args, true);
    assert_eq!(
        fs::read_to_string(output_path(&built, "//:copy")).unwrap(),
        "original"
    );
}

#[cfg(unix)]
#[test]
fn native_helpers_track_package_configuration() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let p = d.join("app");
    fs::create_dir(&p).unwrap();
    fs::write(d.join("BUILD.ts"), "export {};").unwrap();
    fs::write(p.join("BUILD.ts"), r#"import {genRule} from "anvix/core";
import {readJson} from "anvix/json";
import {readToml} from "anvix/toml";
import * as path from "anvix/path";
import {compare,satisfies} from "anvix/semver";
import {blake3} from "anvix/hash";
function str(value:unknown) {
    if(typeof value!=="string") throw Error("expected string");
    return value;
}
const version=readToml("Cargo.toml", v=>{
    if(!v || typeof v!=="object" || !("package" in v)) throw Error("missing package");
    const p=v.package;
    if(!p || typeof p!=="object" || !("version" in p)) throw Error("missing version");
    return str(p.version);
});
const file=path.join("data","..","info.json");
if(path.basename(file)!=="info.json" || path.extname(file)!==".json" ||
   path.dirname("app/info.json")!=="app" || path.normalize("a/../b")!=="b" ||
   path.relative("a/b","a/c")!=="../c") throw Error("path");
if(!satisfies(version,"^1.0") || compare("1.0.0+a","1.0.0+b")!==0 ||
   compare("1.0.0-rc.1","1.0.0")!==-1) throw Error("version");
if(blake3("")!=="af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262") throw Error("hash");
let label:string;
try { label=readJson(file,str); } catch {label="fallback";}
genRule({name:"info",tool:"sh",args:["-c",'printf %s "$1" > "$2"',"_",version+label,"{out}"],out:"info"});
"#).unwrap();
    let build = |expected: &str| {
        let log = cli(d, &["build", "//app:info"], true);
        assert_eq!(
            fs::read_to_string(output_path(&log, "//app:info")).unwrap(),
            expected,
            "{log}"
        );
    };
    let manifest =
        |v: &str| fs::write(p.join("Cargo.toml"), format!("[package]\nversion='{v}'")).unwrap();
    manifest("1.0.0");
    build("1.0.0fallback");
    fs::write(p.join("info.json"), r#""a""#).unwrap();
    build("1.0.0a");
    build("1.0.0a");
    manifest("1.0.1");
    build("1.0.1a");
    fs::write(p.join("info.json"), r#""b""#).unwrap();
    build("1.0.1b");
    cli(d, &["daemon", "stop"], true);
}

#[test]
fn configuration_reads_reject_escape_and_report_parse_failures() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let p = d.join("app");
    fs::create_dir(&p).unwrap();
    fs::write(d.join("outside.json"), "1").unwrap();
    fs::write(p.join("invalid.json"), "{").unwrap();
    let check = |file: &str| {
        fs::write(
            p.join("BUILD.ts"),
            format!(r#"import {{readJson}} from "anvix/json"; readJson("{file}");"#),
        )
        .unwrap();
        let log = cli(&p, &["query"], false);
        assert!(log.contains(&format!("readJson({file})")), "{log}");
    };
    check("../outside.json");
    check("/outside.json");
    check("invalid.json");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../outside.json", p.join("link.json")).unwrap();
        check("link.json");
    }
}

#[test]
fn native_hashes_accept_utf8_and_exact_byte_views() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let script = d.join("BUILD.ts");
    fs::write(&script, r#"import {blake3, sha256, sha512} from "anvix/hash";
import {fileGroup} from "anvix/core";
fileGroup({name:"check",srcs:["BUILD.ts"]});
const view = new Uint8Array([1,0,255,128,2]).subarray(1,4);
if (sha256(view) !== "f742b965f156c10374bc23aea96e3a8aff8facd6fc079defeaa30219ad86f211") throw Error("SHA-256");
if (sha512(view) !== "2b60394e2123658df234eb52f83e93b28277add493936ba37e80bb0003a9136a03d471e70b3345e69a365053e9bf459a13c98e169fbbd5d88ab5dad5642c4d20") throw Error("SHA-512");
if (blake3(view) !== "d3a5f7c25d72dc13b0743e12358d240c5179bb8277ccb9b116e025b4ebf7cf19") throw Error("BLAKE3");
for (const hash of [sha256, sha512, blake3]) {
  if (hash("") !== hash(new Uint8Array(0))) throw Error("empty");
  if (hash("中\0🚀") !== hash(new Uint8Array([228,184,173,0,240,159,154,128]))) throw Error("UTF-8");
  let rejected = false;
  try { hash(new Uint16Array(2) as unknown as Uint8Array); } catch { rejected = true; }
  if (!rejected) throw Error("expected runtime validation");
}"#).unwrap();
    cli(d, &["check"], true);
    fs::write(
        &script,
        r#"import {sha256} from "anvix/hash"; sha256([1,2,3]);"#,
    )
    .unwrap();
    assert!(cli(d, &["check"], false).contains("TS2345"));
}

#[test]
fn tyle_bundle_tracks_imports_and_selects_the_host_compiler() {
    let dir = tempdir().unwrap();
    let d = dir.path();
    for file in ["main.tyl", "types.tyl", "tyle.lock", "compiler.rs"] {
        fs::write(d.join(file), "").unwrap();
    }
    fs::write(
        d.join("BUILD.ts"),
        r#"import { bundle } from "anvix/tyle";
import { genRule } from "anvix/core";
const compiler = genRule({ name: "compiler", srcs: ["compiler.rs"], tool: "rustc",
  args: ["{src:0}", "-o", "{out}"], out: "compiler" });
bundle({ name: "app", source: "main.tyl", srcs: ["types.tyl", "tyle.lock"],
  entries: ["view", "update"], treeShake: true });
bundle({ name: "native", compiler, source: "main.tyl", out: "ui.bin" });"#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.tyl"),
        r#"import "anvix/core"; import "anvix/tyle"; pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let compiler = core::gen_rule("compiler", "rustc", "compiler",
        [core::arg("{src:0}"), core::arg("-o"), core::output_arg()], .{ inputs: .{ sources: ["compiler.rs"] } });
    let app = tyle::bundle("app", "main.tyl", ["types.tyl", "tyle.lock"], ["view", "update"], true);
    let native = tyle::compile("native", compiler.artifact, "main.tyl", "ui.bin");
    [compiler.rule, app.rule, native.rule]
}"#,
    )
    .unwrap();
    let plan = |frontend: &str| -> serde_json::Value {
        let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(d)
            .env("ANVIX_FRONTEND", frontend)
            .args(["plan", ":app", ":native"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let graph = plan("ts");
    assert_eq!(graph, plan("tyle"));
    let app = &graph["nodes"]["//:app"];
    assert_eq!(
        app["srcs"],
        serde_json::json!(["main.tyl", "types.tyl", "tyle.lock"])
    );
    assert_eq!(app["tool"], "tyle");
    assert_eq!(app["out"], "app.tylb");
    assert_eq!(
        app["args"],
        serde_json::json!([
            "bundle",
            "--tree-shake",
            "--entry",
            "view",
            "--entry",
            "update",
            "-o",
            "{out}",
            "{src:0}"
        ])
    );
    let native = &graph["nodes"]["//:native"];
    assert_eq!(native["args"], serde_json::json!(["{src:0}", "{out}"]));
    assert_eq!(native["out"], "ui.bin");
    assert_eq!(native["tool"], "{dep:0}");
    assert_eq!(native["deps"], serde_json::json!(["//:compiler"]));
}

#[test]
fn artifact_and_order_only_edges_are_distinct_even_with_multiple_neighbors() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let script = r#"import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let a = core::write_file("a", "a.txt", "A");
    let b = core::write_file("b", "b.txt", "B");
    [a.rule, b.rule, core::build_step("x", "echo", []), core::build_step("y", "echo", []),
     core::command_test("check", "echo", [], .{ deps: [a.artifact, b.artifact], after: [":x", ":y"] })]
}"#;
    let path = dir.join("BUILD.tyl");
    fs::write(&path, script).unwrap();
    cli(dir, &["plan", ":check"], true);
    fs::write(&path, script.replace("\":y\"", "\":b\"")).unwrap();
    assert!(
        cli(dir, &["plan", ":check"], false)
            .contains("cannot be both an artifact and an order-only prerequisite")
    );
}
