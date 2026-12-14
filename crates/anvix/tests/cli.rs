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
    assert!(!invoke(d, &["--help"], true).contains("__daemon"));
    assert!(invoke(d, &["--version"], true).contains(env!("CARGO_PKG_VERSION")));
    assert!(invoke(d, &["__usage_spec__"], true).contains("cmd build"));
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
    assert!(complete("anvix trace d").contains("diff"));
    assert!(!complete("anvix run :app -- --").contains("--debug"));
    fs::write(
        d.join("BUILD.ts"),
        r#"
       cc_binary({name:"app",srcs:["main.c"]});
       command_test({name:"unit",tool:"true",args:[]});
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
        r#"command_run({name:"echo",tool:"printf",args:["<%s>\n"]});"#,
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
        r#"genrule({name:"hello",tool:"touch",args:["{out}"],out:"hello"});"#,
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
    fs::write(d.join("BUILD.ts"), r#"
        genrule({name:"copy",srcs:["input"],tool:"sh",args:["-c","echo tool-output; cp {src:0} {out}"],out:"result"});
        command_test({name:"check",tool:"true",args:[]});
        genrule({name:"bad",tool:"sh",args:["-c","echo failed-tool; exit 7"],out:"missing"});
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
