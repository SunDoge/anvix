//! Exercise the real Git common directory and cross-process publication locks.
#![cfg(unix)]
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn run(output: Output) -> String {
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{log}");
    log
}
fn git(dir: &Path, args: &[&str]) {
    run(Command::new("git")
        .current_dir(dir)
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
        .unwrap());
}
fn cmd(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_anvix"));
    c.current_dir(dir)
        .env("XDG_CACHE_HOME", dir.parent().unwrap().join("user-cache"))
        .env_remove("ANVIX_CACHE_DIR")
        .env_remove("ANVIX_CACHE_NAMESPACE")
        .env_remove("ANVIX_CACHE_URL")
        .env_remove("ANVIX_CACHE_GENRULES")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}
fn build(dir: &Path, name: &str) -> String {
    run(cmd(dir)
        .args(["build", "--no-daemon", name])
        .output()
        .unwrap())
}
fn artifact(log: &str, name: &str) -> PathBuf {
    PathBuf::from(
        log.lines()
            .find_map(|l| l.strip_prefix(&format!("//:{name} ")))
            .unwrap(),
    )
}
fn setup(root: &Path) -> (PathBuf, PathBuf) {
    let a = root.join("main");
    let b = root.join("agent");
    fs::create_dir(&a).unwrap();
    git(&a, &["init", "-q"]);
    fs::write(a.join("input"), "payload").unwrap();
    fs::write(a.join("main.c"), "int main(void){return 0;}").unwrap();
    fs::write(a.join("BUILD.ts"),r#"import { genRule } from "anvix/core";
import { binary as ccBinary } from "anvix/cc";

        const seed=genRule({name:"seed",tool:"sh",srcs:["input"],args:["-c","sleep 0.1 && cp input {out} && chmod 755 {out} && cp input {dir}/other"],out:"bin/data"});
        genRule({name:"copy",tool:"cp",deps:[seed],args:["{dep:0}","{out}"],out:"out"});
        genRule({name:"where",tool:"sh",args:["-c","pwd > {out}"],out:"cwd"});
        ccBinary({name:"app",srcs:["main.c"]});
    "#).unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "-qm", "fixture"]);
    git(
        &a,
        &[
            "worktree",
            "add",
            "--detach",
            "-q",
            b.to_str().unwrap(),
            "HEAD",
        ],
    );
    (a, b)
}

#[test]
fn worktrees_share_artifacts_but_keep_private_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    let first = build(&a, ":copy");
    assert!(first.contains("RUN  //:copy"), "{first}");
    let second = build(&b, ":copy");
    assert!(
        second.contains("RESTORE  tsrs BUILD.ts")
            && second.contains("RESTORE  //:seed")
            && second.contains("RESTORE  //:copy"),
        "{second}"
    );
    let src = artifact(&first, "copy");
    let dest = artifact(&second, "copy");
    assert!(src.starts_with(&a) && dest.starts_with(&b));
    let seed = artifact(&build(&b, ":seed"), "seed");
    assert_eq!(seed.metadata().unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(
        fs::read(seed.parent().unwrap().parent().unwrap().join("other")).unwrap(),
        b"payload"
    );
    let digest = blake3::hash(b"payload").to_string();
    let blob = tmp
        .path()
        .join("user-cache/anvix/build-v1/cas/blake3")
        .join(&digest[..2])
        .join(&digest);
    assert_eq!(fs::read(&blob).unwrap(), b"payload");
    assert_ne!(
        src.metadata().unwrap().ino(),
        dest.metadata().unwrap().ino()
    );
    assert_ne!(
        blob.metadata().unwrap().ino(),
        dest.metadata().unwrap().ino()
    );
    fs::write(&dest, "modified").unwrap();
    assert_eq!(fs::read(&src).unwrap(), b"payload");
    assert!(build(&b, ":copy").contains("RESTORE  //:copy"));
    assert_eq!(fs::read(&dest).unwrap(), b"payload");
    run(cmd(&a).arg("clean").output().unwrap());
    assert!(!src.exists() && dest.exists() && blob.exists());
    assert!(build(&a, ":copy").contains("RESTORE  //:copy"));
    fs::write(b.join("input"), "changed").unwrap();
    let changed = build(&b, ":copy");
    assert!(changed.contains("RUN  //:seed") && changed.contains("RUN  //:copy"));
    assert_eq!(fs::read(artifact(&changed, "copy")).unwrap(), b"changed");
    run(cmd(&a).arg("clean").output().unwrap());
    fs::remove_file(&blob).unwrap();
    fs::write(&blob, b"damaged").unwrap();
    assert!(build(&a, ":copy").contains("RUN  //:seed"));
    assert_eq!(fs::read(&blob).unwrap(), b"payload");
}

#[test]
fn concurrent_worktrees_execute_a_shared_recipe_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    let start = |dir: &Path| {
        cmd(dir)
            .args(["build", "--no-daemon", ":seed"])
            .spawn()
            .unwrap()
    };
    let x = start(&a);
    let y = start(&b);
    let logs = [x, y]
        .map(|p| run(p.wait_with_output().unwrap()))
        .join("\n");
    assert_eq!(logs.matches("RUN  //:seed").count(), 1, "{logs}");
    assert_eq!(logs.matches("RESTORE  //:seed").count(), 1, "{logs}");
}

#[test]
fn absolute_paths_stay_local_and_distinct_projects_are_isolated() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    for dir in [&a, &b] {
        let log = build(dir, ":where");
        assert!(log.contains("RUN  //:where"), "{log}");
        assert_eq!(
            fs::read_to_string(artifact(&log, "where")).unwrap().trim(),
            dir.to_str().unwrap()
        );
    }
    build(&a, ":seed");
    let isolated = tmp.path().join("other");
    fs::create_dir(&isolated).unwrap();
    git(&isolated, &["init", "-q"]);
    for f in ["input", "BUILD.ts", "main.c"] {
        fs::copy(a.join(f), isolated.join(f)).unwrap();
    }
    assert!(build(&isolated, ":seed").contains("RUN  //:seed"));
    let disabled = run(cmd(&b)
        .env("ANVIX_CACHE_DIR", "off")
        .args(["build", "--no-daemon", ":seed"])
        .output()
        .unwrap());
    assert!(disabled.contains("RUN  //:seed"));
    assert!(b.join(".anvix/cas/blake3").is_dir());
    build(&a, ":app");
    let log = build(&b, ":app");
    assert!(
        log.contains("RESTORE  //:app compile") && log.contains("RESTORE  //:app\n"),
        "{log}"
    );
}

#[test]
fn explicit_namespace_shares_across_standalone_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let run_in = |workspace: &str, namespace: &str| {
        let d = tmp.path().join(workspace);
        fs::create_dir(&d).unwrap();
        fs::write(
            d.join("BUILD.ts"),
            r#"import { genRule } from "anvix/core";
genRule({name:"copy",tool:"cp",srcs:["data"],args:["data","{out}"],out:"out"});"#,
        )
        .unwrap();
        fs::write(d.join("data"), "same").unwrap();
        run(cmd(&d)
            .env("ANVIX_CACHE_DIR", tmp.path().join("shared"))
            .env("ANVIX_CACHE_NAMESPACE", namespace)
            .args(["build", "--no-daemon", ":copy"])
            .output()
            .unwrap())
    };
    assert!(run_in("a", "first").contains("RUN  //:copy"));
    assert!(run_in("b", "first").contains("RESTORE  //:copy"));
    assert!(run_in("c", "second").contains("RUN  //:copy"));
}

fn cache_json(dir: &Path, args: &[&str]) -> serde_json::Value {
    let text = run(cmd(dir)
        .arg("cache")
        .args(args)
        .arg("--json")
        .output()
        .unwrap());
    serde_json::from_str(&text).unwrap()
}

fn age(path: &Path, days: u64) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86400))
        .unwrap();
}

#[test]
fn gc_preserves_shared_blobs_and_previews_lru_eviction() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    let root = tmp.path().join("user-cache/anvix/build-v1");
    let first = build(&a, ":seed");
    let seed = artifact(&first, "seed");
    let seed_id = seed
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    let ns = fs::read_dir(root.join("actions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let seed_stamp = ns
        .join(&seed_id[..2])
        .join(seed_id)
        .with_extension("postcard");
    let copy = artifact(&build(&a, ":copy"), "copy");
    // Both actions refer to payload. The older action even refers to it twice.
    age(&seed_stamp, 4);
    let before = cache_json(&a, &["stats"]);
    assert_eq!(before["actions"], 3);
    assert_eq!(before["orphan_blobs"], 0);
    let limit = (before["total_bytes"].as_u64().unwrap() - 1).to_string();
    let preview = cache_json(&b, &["gc", "--max-size", &limit, "--dry-run"]);
    assert_eq!(preview["before"], before);
    assert_eq!(preview["after"]["actions"], 2);
    assert_eq!(preview["after"]["blobs"], before["blobs"]);
    assert_eq!(cache_json(&a, &["stats"]), before);
    let result = cache_json(&a, &["gc", "--max-size", &limit]);
    assert_eq!(preview["after"], result["after"]);
    assert_eq!(result["after"], cache_json(&a, &["stats"]));
    assert!(!seed_stamp.exists());
    assert!(seed.exists() && copy.exists());
    assert!(build(&b, ":copy").contains("RESTORE  //:copy"));
    let cleared = cache_json(&a, &["gc", "--max-size", "0B"]);
    assert_eq!(cleared["after"]["total_bytes"], 0);
    assert_eq!(fs::read(copy).unwrap(), b"payload");
    assert!(build(&a, ":copy").contains("HIT  //:copy"));
}

#[test]
fn gc_is_confined_and_automatic_collection_obeys_age_and_disable_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    build(&a, ":where");
    let root = tmp.path().join("user-cache/anvix/build-v1");
    assert_eq!(cache_json(&a, &["stats"])["orphan_blobs"], 0);
    let downloads = root.join("downloads");
    fs::create_dir_all(&downloads).unwrap();
    let old = downloads.join("a".repeat(64));
    let recent = downloads.join("b".repeat(64));
    for p in [&old, &recent] {
        fs::write(p, "data").unwrap();
    }
    age(&old, 31);
    let unrelated = downloads.join("notes");
    fs::write(&unrelated, "keep").unwrap();
    let target = tmp.path().join("external");
    fs::create_dir(&target).unwrap();
    let cas = root.join("cas/blake3");
    let shard = (0..256)
        .map(|i| format!("{i:02x}"))
        .find(|s| !cas.join(s).exists())
        .unwrap();
    let outside = target.join(shard.repeat(32));
    fs::write(&outside, "keep").unwrap();
    std::os::unix::fs::symlink(&target, cas.join(shard)).unwrap();
    let lock = root.join("gc.lock");
    age(&lock, 2);
    run(cmd(&a)
        .env("ANVIX_CACHE_AUTO_GC", "0")
        .args(["check"])
        .output()
        .unwrap());
    assert!(old.exists());
    run(cmd(&b)
        .env_remove("ANVIX_CACHE_AUTO_GC")
        .arg("check")
        .output()
        .unwrap());
    assert!(!old.exists() && recent.exists());
    age(&recent, 10);
    let preview = cache_json(&a, &["gc", "--max-age", "7d", "--dry-run"]);
    assert_eq!(preview["reclaimed_bytes"], 4);
    assert!(recent.exists());
    let report = cache_json(&a, &["gc", "--max-age", "7d"]);
    assert_eq!(report["after"]["downloads"], 0);
    assert!(unrelated.exists() && outside.exists());
    assert!(!recent.exists());
}

#[test]
fn gc_rejects_busy_cache_and_bad_limits() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    build(&a, ":seed");
    let root = tmp.path().join("user-cache/anvix/build-v1");
    let lock = fs::File::open(root.join("gc.lock")).unwrap();
    lock.lock_shared().unwrap();
    let busy = cmd(&b)
        .args(["cache", "gc", "--max-size", "0"])
        .output()
        .unwrap();
    assert!(!busy.status.success() && String::from_utf8_lossy(&busy.stderr).contains("busy"));
    drop(lock);
    for args in [["--max-size", "oops"], ["--max-age", "invalid"]] {
        assert!(
            !cmd(&a)
                .args(["cache", "gc"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert_eq!(cache_json(&b, &["stats"])["actions"], 2);
    let dir = root.join("cas/blake3/aa");
    fs::create_dir_all(&dir).unwrap();
    let orphan = dir.join("aa".repeat(32));
    fs::write(&orphan, "extra").unwrap();
    assert_eq!(cache_json(&a, &["stats"])["orphan_bytes"], 5);
    assert_eq!(cache_json(&a, &["gc"])["reclaimed_bytes"], 5);
    assert!(!orphan.exists());
}

#[test]
fn gc_cannot_interrupt_an_active_build() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = setup(tmp.path());
    fs::write(a.join("BUILD.ts"),r#"import { genRule } from "anvix/core";
genRule({name:"wait",tool:"sh",args:["-c","touch started; for i in $(seq 1 200); do test -f finish && break; sleep 0.05; done; touch {out}"],out:"output"});"#).unwrap();
    let child = cmd(&a)
        .args(["build", "--no-daemon", ":wait"])
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if a.join("started").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(a.join("started").exists());
    let gc = cmd(&b)
        .args(["cache", "gc", "--max-size", "0"])
        .output()
        .unwrap();
    fs::write(a.join("finish"), "").unwrap();
    run(child.wait_with_output().unwrap());
    assert!(!gc.status.success() && String::from_utf8_lossy(&gc.stderr).contains("busy"));
    assert_eq!(cache_json(&b, &["stats"])["actions"], 2);
}
