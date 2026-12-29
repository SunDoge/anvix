use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn invoke(dir: &Path, args: &[&str], ok: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn help_spec_and_completions_are_self_contained() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let help = invoke(d, &["help", "build"], true);
    assert!(help.contains("--cargo-native") && help.contains("--target"));
    assert!(help.contains("--frontend"));
    invoke(d, &["build", "--frontend", "unknown"], false);
    invoke(d, &["--frontend", "ts", "build", "--fe", "tyle"], false);
    assert!(!invoke(d, &["--help"], true).contains("__daemon"));
    assert!(invoke(d, &["--version"], true).contains(env!("CARGO_PKG_VERSION")));
    assert!(invoke(d, &["__usage_spec__"], true).contains("cmd build"));
    assert!(invoke(d, &["repo", "--help"], true).contains("anvix repo"));
    invoke(d, &["vendor", "status"], false);
    for shell in ["fish", "bash", "zsh", "nu", "powershell", "elvish"] {
        assert!(invoke(d, &["completion", shell], true).contains("__complete_word__"));
    }
    invoke(d, &["build", "--unknown"], false);
    invoke(d, &["build", "--target=x-y", "--target=z-u"], false);
    invoke(d, &["build", "--zig"], false);
    assert!(!d.join(".anvix").exists());
}

#[test]
fn completion_uses_the_index_without_running_the_project() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let complete = |line: &str| {
        invoke(
            d,
            &["__complete_word__", "--shell", "fish", "--line", line],
            true,
        )
    };
    assert!(complete("anvix bu").contains("build"));
    assert!(complete("anvix build --ca").contains("--cargo-native"));
    assert!(complete("anvix build --target aar").contains("aarch64-unknown-linux-gnu"));
    for flag in ["--frontend", "--fe"] {
        let frontends = complete(&format!("anvix build {flag} t"));
        assert!(
            frontends.contains("ts") && frontends.contains("tyle"),
            "{flag}: {frontends}"
        );
    }
    assert!(complete("anvix trace d").contains("diff"));
    assert!(complete("anvix repo st").contains("status"));
    assert!(!complete("anvix run :app -- --").contains("--debug"));
    fs::write(
        d.join("BUILD.ts"),
        r#"import { commandTest } from "anvix/core";
import { binary as ccBinary } from "anvix/cc";

       ccBinary({name:"app",srcs:["main.c"]});
       commandTest({name:"unit",tool:"true",args:[]});
    "#,
    )
    .unwrap();
    invoke(d, &["check"], true);
    fs::write(d.join("BUILD.ts"), "throw Error('not evaluated on tab');").unwrap();
    assert!(complete("anvix build :ap").contains(":app"));
    assert!(complete("anvix run //:ap").contains("//:app"));
    assert!(complete("anvix test :u").contains(":unit"));
    assert!(!complete("anvix build :u").contains(":unit"));
    assert!(!complete("anvix test :ap").contains(":app"));
    assert_eq!(invoke(d, &["trace", "list"], true).lines().count(), 1);
}

#[test]
fn forwarded_flags_belong_to_the_program() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(
        d.join("BUILD.ts"),
        r#"import { commandRun } from "anvix/core";
commandRun({name:"echo",tool:"printf",args:["<%s>\n"]});"#,
    )
    .unwrap();
    let log = invoke(
        d,
        &[
            "run",
            ":echo",
            "--debug",
            "--",
            "--help",
            "--debug",
            "--",
            "two words",
            "",
        ],
        true,
    );
    assert!(invoke(d, &["daemon", "status"], true).starts_with("running "));
    invoke(d, &["daemon", "stop"], true);
    assert_eq!(
        invoke(d, &["run", "--no-daemon", ":echo", "--", "ok"], true),
        "<ok>\n"
    );
    assert_eq!(invoke(d, &["daemon", "status"], true).trim(), "stopped");
    assert_eq!(log, "<--help>\n<--debug>\n<-->\n<two words>\n<>\n");
}

#[test]
fn diagnostics_are_filtered_and_do_not_pollute_stdout_or_require_traces() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import { genRule } from "anvix/core";
genRule({name:"hello",tool:"touch",args:["{out}"],out:"hello"});"#,
    )
    .unwrap();
    let build = |filter: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(dir)
            .args(["build", "--no-daemon", ":hello"])
            .env("RUST_LOG", filter)
            .env("ANVIX_TRACE", "0")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert_eq!(stdout.lines().count(), 1);
        assert!(stdout.starts_with("//:hello "));
        String::from_utf8(result.stderr).unwrap()
    };
    let log = build("anvix::cache=trace");
    assert!(
        log.contains("checking action cache") && !log.contains("starting build workers"),
        "{log}"
    );
    let log = build("anvix::scheduler=debug");
    assert!(
        !log.contains("checking action cache") && log.contains("starting build workers"),
        "{log}"
    );
    for filter in ["off", "anvix=trace"] {
        let log = build(filter);
        assert_eq!(
            log.lines().filter(|line| *line == " HIT  //:hello").count(),
            1,
            "{log}"
        );
        assert!(
            !log.contains('\x1b') && !log.contains("anvix::progress"),
            "{log}"
        );
    }
    assert!(!dir.join(".anvix/traces").exists());
}

#[test]
fn structured_output_and_cache_explanations() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("input"), "one").unwrap();
    fs::write(d.join("BUILD.ts"), r#"import { commandTest, genRule } from "anvix/core";

        genRule({name:"copy",srcs:["input"],tool:"sh",args:["-c","echo tool-output; cp {src:0} {out}"],out:"result"});
        commandTest({name:"check",tool:"true",args:[]});
        genRule({name:"bad",tool:"sh",args:["-c","echo failed-tool; exit 7"],out:"missing"});
    "#).unwrap();
    let exec = |args: &[&str], success: bool| {
        let r = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .args(args)
            .current_dir(d)
            .env("ANVIX_TRACE", "1")
            .env_remove("RUST_LOG")
            .output()
            .unwrap();
        assert_eq!(r.status.success(), success, "{r:?}");
        (
            String::from_utf8(r.stdout).unwrap(),
            String::from_utf8(r.stderr).unwrap(),
        )
    };
    let events = |out: &str| {
        out.lines()
            .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap())
            .collect::<Vec<_>>()
    };
    let (out, _) = exec(&["query", "--kind", "test", "--json"], true);
    let rows: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["kind"], "command_test");
    assert_eq!(rows[0]["actions"]["test"], true);
    assert_eq!(
        exec(&["query", "--kind", "genrule"], true).0,
        "//:bad\n//:copy\n"
    );
    let (out, err) = exec(&["build", "--json", ":copy"], true);
    assert!(err.contains("tool-output"), "{err}");
    let lines = events(&out);
    assert!(
        lines.iter().any(|row| row["type"] == "action"
            && row["name"] == "//:copy"
            && row["status"] == "RUN")
    );
    let summary = lines.last().unwrap();
    assert_eq!(summary["type"], "summary");
    assert_eq!(summary["success"], true);
    assert_eq!(summary["targets"], 1);
    assert_eq!(summary["cache"]["run"], 1);
    let path = lines.iter().find(|l| l["type"] == "artifact").unwrap()["path"]
        .as_str()
        .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "one");
    let (out, err) = exec(&["build", "--color", "always", ":copy"], true);
    assert!(!out.contains('\x1b') && err.contains("\x1b[1;32mHIT"));
    assert!(
        exec(&["explain", ":copy"], true)
            .0
            .contains("verified local cache hit")
    );
    fs::remove_file(path).unwrap();
    let (out, err) = exec(&["build", "--color", "never", "-v", ":copy"], true);
    assert!(out.contains("//:copy ") && err.contains("RESTORE") && !err.contains('\x1b'));
    assert!(
        exec(&["explain", "--json", ":copy"], true)
            .0
            .contains("restored from")
    );
    fs::write(d.join("input"), "second").unwrap();
    assert_eq!(
        exec(&["build", "-q", ":copy"], true),
        (String::new(), String::new())
    );
    assert!(
        exec(&["explain", ":copy"], true)
            .0
            .contains("cache key changed")
    );
    let (out, err) = exec(&["build", "--no-daemon", "--json", ":bad"], false);
    assert!(err.contains("failed-tool"));
    let lines = events(&out);
    assert!(lines.iter().any(|row| row["type"] == "error"));
    assert_eq!(lines.last().unwrap()["success"], false);
    assert!(
        exec(&["build", "-q", ":bad"], false)
            .1
            .contains("failed-tool")
    );
    exec(&["build", "-v", "-q"], false);
    exec(&["build", "--color", "bad"], false);
    #[cfg(target_os = "linux")]
    exec(&["daemon", "stop"], true);
}

#[test]
fn query_expressions_follow_edges_and_respect_the_universe() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::create_dir_all(d.join("lib/shared")).unwrap();
    fs::write(d.join("BUILD.ts"), r#"import { commandTest, genRule } from "anvix/core";

genRule({name:"app", deps:["//lib:left", "//lib:right",":other"], tool:"touch",args:["ran","{out}"],out:"app"});
genRule({name:"other", tool:"touch",args:["ran","{out}"],out:"other"});
commandTest({name:"unit",deps:["//lib:left"],tool:"true",args:[]});
"#).unwrap();
    fs::write(
        d.join("lib/BUILD.ts"),
        r#"import { genRule } from "anvix/core";

for (const name of ["left","right"]) {
  genRule({name, deps:["//lib/shared:base"],tool:"touch",args:["{out}"],out:name});
}
"#,
    )
    .unwrap();
    fs::write(
        d.join("lib/shared/BUILD.ts"),
        r#"import { genRule } from "anvix/core";

genRule({name:"base",tool:"touch",args:["{out}"],out:"base"});
"#,
    )
    .unwrap();
    let query = |expr: &str| invoke(d, &["query", expr], true);
    assert_eq!(query("deps(:app, 0)"), "//:app\n");
    assert_eq!(
        query("deps(//:app, 1)"),
        "//:app\n//lib:left\n//lib:right\n//:other\n"
    );
    assert_eq!(
        query("rdeps(//lib/..., //lib/shared:base)"),
        "//lib/shared:base\n//lib:left\n//lib:right\n"
    );
    assert_eq!(
        query("rdeps(//..., //lib/shared:base, 1)"),
        "//lib/shared:base\n//lib:left\n//lib:right\n"
    );
    assert_eq!(query("rdeps(//lib/..., :other)"), "");
    assert_eq!(
        query("somepath(:app, //lib/shared:base)"),
        "//:app\n//lib:left\n//lib/shared:base\n"
    );
    assert_eq!(query("somepath(:other, //lib:left)"), "");
    assert_eq!(query("somepath(:app, :app)"), "//:app\n");
    assert_eq!(
        query("allpaths(:app, //lib/shared:base)"),
        "//lib/shared:base\n//lib:left\n//lib:right\n//:app\n"
    );
    assert_eq!(
        query("(deps(:app) intersect deps(:unit)) except //lib:all"),
        "//lib/shared:base\n"
    );
    assert_eq!(query("deps(:app, 0) union :other"), "//:app\n//:other\n");
    let json = invoke(
        d,
        &[
            "query",
            "--json",
            "--kind",
            "test",
            "rdeps(//..., //lib/shared:base)",
        ],
        true,
    );
    let rows: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["label"], "//:unit");
    assert_eq!(rows[0]["deps"], serde_json::json!(["//lib:left"]));
    assert_eq!(
        invoke(d, &["query", "--json", "somepath(:other, :unit)"], true).trim(),
        "[]"
    );
    for expr in [
        "deps()",
        "deps(:app, -1)",
        "rdeps(:app)",
        "other(:app)",
        "deps(:app",
        "deps(:app) extra",
        "deps(:missing)",
    ] {
        invoke(d, &["query", expr], false);
    }
    invoke(d, &["query", "deps(:app)", ":unit"], false);
    let dot = invoke(d, &["query", "--output", "graph", "deps(:app, 1)"], true);
    assert!(dot.starts_with("digraph dependencies {"));
    assert!(dot.contains(r#""//:app" -> "//lib:left";"#));
    assert!(!dot.contains("shared"));
    invoke(d, &["query", "--output", "bad"], false);
    invoke(d, &["query", "--json", "--output", "graph"], false);
    assert!(!d.join("ran").exists());
}

#[test]
fn recursive_selection_skips_siblings_and_nested_workspaces() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    for dir in [
        "pkg/inner",
        "pkg/vendor",
        "pkg/target",
        "pkg/.hidden",
        "pkg2",
    ] {
        fs::create_dir_all(d.join(dir)).unwrap();
        fs::write(
            d.join(dir).join("BUILD.ts"),
            "throw Error('outside selected tree');",
        )
        .unwrap();
    }
    fs::write(d.join("pkg/vendor/.anvixroot"), "").unwrap();
    fs::write(
        d.join("pkg/inner/BUILD.ts"),
        r#"import { commandTest, genRule } from "anvix/core";

genRule({name:"ok",tool:"touch",args:["{out}"],out:"ok"});
commandTest({name:"unit",tool:"true",args:[]});
"#,
    )
    .unwrap();
    assert_eq!(
        invoke(d, &["query", "//pkg/..."], true),
        "//pkg/inner:ok\n//pkg/inner:unit\n"
    );
    invoke(d, &["check", "//pkg/..."], true);
    #[cfg(unix)]
    {
        invoke(d, &["build", "--no-daemon", "//pkg/..."], true);
        invoke(d, &["test", "//pkg/..."], true);
        std::os::unix::fs::symlink(d.join("pkg/inner"), d.join("alias")).unwrap();
        invoke(d, &["query", "//alias/..."], false);
    }
    for pattern in [
        "//pkg/vendor/...",
        "//pkg/../pkg/...",
        "//pkg/target/...",
        "//missing/...",
    ] {
        invoke(d, &["query", pattern], false);
    }
}

#[test]
fn partial_analysis_replaces_only_selected_package_completions() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let write = |pkg: &str, name: &str| {
        let path = dir.join(pkg);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("BUILD.tyl"),
            format!(
                r#"import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {{
    [core::write_file("{name}", "out", "ok").rule]
}}"#
            ),
        )
        .unwrap();
    };
    let complete = |line: &str| {
        invoke(
            dir,
            &["__complete_word__", "--shell", "fish", "--line", line],
            true,
        )
    };
    for pkg in ["lib", "lib/util", "lib-extra", "lib2"] {
        write(pkg, "initial");
    }
    invoke(dir, &["plan", "//..."], true);
    write("lib", "replacement");
    let plan = invoke(dir, &["plan", "//lib:all"], true);
    let json: serde_json::Value = serde_json::from_str(&plan).unwrap();
    assert_eq!(json["roots"], serde_json::json!(["//lib:replacement"]));
    assert!(complete("anvix build //lib:").contains("//lib:replacement"));
    assert!(!complete("anvix build //lib:").contains("//lib:initial"));
    for pkg in ["lib/util", "lib-extra", "lib2"] {
        assert!(complete(&format!("anvix build //{pkg}:")).contains(&format!("//{pkg}:initial")));
    }
    fs::remove_dir_all(dir.join("lib2")).unwrap();
    invoke(dir, &["plan", "//..."], true);
    assert!(!complete("anvix build //lib2:").contains("//lib2:initial"));
}
