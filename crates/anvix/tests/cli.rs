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
