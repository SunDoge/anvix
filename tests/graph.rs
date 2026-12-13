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
        r#"
        import {name} from "./rules/name.ts";
        genrule({name,tool:"touch",args:["ran","{out}"],out:"marker"});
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
        ("cc_binary({name:'x',srcs:[42]});", "TS2322"),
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
        "cc_test({name:3,srcs:['t.cpp']});",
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
fn cross_package_diamond_and_cache() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("lib")).unwrap();
    fs::write(
        dir.join("lib/BUILD.ts"),
        r#"
        genrule({name:"copy",tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"data"});
    "#,
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"
        for(const name of ["a","b"]) {
            genrule({name,tool:"cp",deps:["//lib:copy"],args:["{dep:0}","{out}"],out:name});
        }
        genrule({name:"other",tool:"touch",args:["{out}"],out:"other"});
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
                r#"
            function rule(name:string,dep:Label) {{
                genrule({{name,deps:[dep],tool:"touch",args:["{{out}}"],out:"x"}});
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
    fs::write(dir.join("build.ts"), "build({bin:4,cpp:[]});").unwrap();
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
        r#"
        genrule({name:"source",tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"copy"});
        genrule({name:"consumer",tool:"cp",deps:[":source"],args:["{dep:0}","{out}"],out:"result"});
        genrule({name:"other",tool:"touch",args:["{out}"],out:"other"});
    "#,
    )
    .unwrap();
    fs::write(dir.join("data"), "1").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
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
    fs::write(dir.join("BUILD.ts"),r#"
        for(const name of ["a","b"]){
            genrule({name, tool:"sh", args:["-c","cp data {out} && chmod 755 {out} && cp data {dir}/sidecar"],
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
        a.parent().unwrap().parent().unwrap().with_extension("json"),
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
        r#"
        genrule({name:"copy",tool:"cp",srcs:["input"],args:["{src:0}","{out}"],out:"result"});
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
    let hit = stats(false);
    assert!(hit.contains("hashed=0") && !hit.contains("RUN  "), "{hit}");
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
    cli(dir, &["bundle", "tools"], false);
    fs::write(
        dir.join("BUILD.ts"),
        r#"cc_test({name:"ok",srcs:["test.cpp"]});"#,
    )
    .unwrap();
    let check = || {
        Command::new(dir.join("tools/anvix"))
            .current_dir(dir)
            .env_clear()
            .env("PATH", "/missing")
            .arg("check")
            .output()
            .unwrap()
    };
    let good = check();
    assert!(good.status.success(), "{good:?}");
    let lib = dir.join("tools/libexec/tsrs/lib.es2022.d.ts");
    let mut text = fs::read_to_string(&lib).unwrap();
    text.push_str("\ndeclare const bad: UndefinedLibraryType;\n");
    fs::write(lib, text).unwrap();
    let bad = check();
    assert!(
        !bad.status.success()
            && String::from_utf8_lossy(&bad.stdout).contains("UndefinedLibraryType"),
        "{bad:?}"
    );
}

#[test]
fn native_targets_globs_headers_profiles_and_compdb() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir_all(d.join("lib/include")).unwrap();
    fs::write(
        d.join("lib/BUILD.ts"),
        r#"
        cc_library({name:"math",srcs:glob(["**/*.c"],["ignore.c"]),publicIncludes:["include"]});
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
        r#"
        const api=cc_shared({name:"api",srcs:["api.cpp"],deps:["//lib:math"]});
        cc_binary({name:"hello",srcs:["main.cpp"],standard:"c++20",deps:[api]});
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
    let script = r#"
        const copy=rule<{name:string;source:string},{file:Artifact}>({
          implementation(ctx,opts){
            const out=ctx.declareFile("text");
            const file=ctx.actions.run({tool:"cp",srcs:[opts.source],args:["{src:0}",out],out});
            return {file};
          }
        });
        const item=copy({name:"copy",source:"input"});
        command_test({name:"verify",tool:"grep",args:["^hello$",item.file]});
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
        r#"
        const writer=cargo_binary({name:"generate",bin:"writer",srcs:glob(["src/**/*.rs"])});
        genrule({name:"result",tool:writer,args:["{out}"],out:"data"});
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
