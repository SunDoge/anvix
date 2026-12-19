#![cfg(unix)]
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn git(d: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(d)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn cli(d: &Path, args: &[&str], success: bool) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anvix"));
    cmd.current_dir(d)
        .env("ANVIX_GIT_CACHE", d.parent().unwrap().join("mirror"))
        .env_remove("ANVIX_CACHE_URL");
    for arg in args {
        match *arg {
            "offline" => cmd.env("ANVIX_OFFLINE", "1"),
            "locked" => cmd.env("ANVIX_LOCKED", "1"),
            _ => cmd.arg(arg),
        };
    }
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.success(), success, "{args:?}: {err}");
    if success {
        String::from_utf8(out.stdout).unwrap()
    } else {
        err.into_owned()
    }
}
fn fixture(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let repo = root.join("upstream");
    let d = root.join("app");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("other")).unwrap();
    fs::create_dir(&d).unwrap();
    fs::write(repo.join("src/value"), "first\n").unwrap();
    fs::write(repo.join("other/value"), "unused").unwrap();
    fs::write(
        repo.join("BUILD.ts"),
        r#"import { fileGroup } from "anvix/core";
fileGroup({name:"data",srcs:["src/value"]});"#,
    )
    .unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);
    git(&repo, &["tag", "-a", "v1", "-m", "tag"]);
    fs::write(d.join("BUILD.ts"),r#"import { genRule } from "anvix/core";

import {external} from "anvix/external";
const dep=external("dep");
genRule({name:"copy",srcs:[dep.path("src/value")],tool:"cp",args:["{src:0}","{out}"],out:"copy"});
genRule({name:"external",srcs:[dep.target(":data")],tool:"cp",args:["{src:0}","{out}"],out:"external"});
"#).unwrap();
    (repo, d)
}
fn declare(d: &Path, repo: &Path, options: &str) {
    fs::write(
        d.join("WORKSPACE.ts"),
        format!(
            r#"import {{ workspace }} from "anvix/workspace";

import {{git}} from "anvix/git";
workspace({{name:"demo"}});
git.repository({{name:"dep",url:"file://{}",{options}}});
git.repository({{name:"stable",url:"file://{}",tag:"v1"}});
"#,
            repo.display(),
            repo.display()
        ),
    )
    .unwrap();
}
fn build(d: &Path, target: &str) -> String {
    let output = cli(d, &["build", target], true);
    fs::read_to_string(output.trim().split_once(' ').unwrap().1).unwrap()
}
#[test]
fn pins_update_atomically_and_shared_objects_work_offline() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    declare(&d, &repo, r#"branch:"main""#);
    let old = git(&repo, &["rev-parse", "HEAD"]);
    assert!(cli(&d, &["locked", "fetch"], false).contains("anvix.lock"));
    cli(&d, &["fetch"], true);
    let lock = d.join("anvix.lock");
    let pins = || {
        serde_json::from_slice::<serde_json::Value>(&fs::read(&lock).unwrap()).unwrap()["sources"]
            .clone()
    };
    assert_eq!(pins()["stable"]["commit"], old);
    assert_eq!(pins()["dep"]["commit"], old);
    fs::write(repo.join("src/value"), "second\n").unwrap();
    git(&repo, &["commit", "-qam", "two"]);
    let new = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["tag", "-f", "v1"]);
    assert_eq!(build(&d, ":copy"), "first\n");
    cli(&d, &["locked", "update", "dep"], false);
    cli(&d, &["offline", "update", "dep"], false);
    declare(&d, &repo, r#"branch:"main",patches:["bad.patch"]"#);
    fs::write(d.join("bad.patch"), "bad").unwrap();
    cli(&d, &["update"], false);
    assert_eq!(pins()["dep"]["commit"], old);
    declare(&d, &repo, r#"branch:"main""#);
    cli(&d, &["update", "dep"], true);
    assert_eq!(pins()["dep"]["commit"], new);
    assert_eq!(pins()["stable"]["commit"], old);
    assert_eq!(build(&d, ":copy"), "second\n");
    let other = tmp.path().join("second");
    fs::create_dir(&other).unwrap();
    fs::copy(&lock, other.join("anvix.lock")).unwrap();
    fs::copy(d.join("WORKSPACE.ts"), other.join("WORKSPACE.ts")).unwrap();
    fs::remove_dir_all(repo).unwrap();
    cli(&other, &["locked", "offline", "fetch"], true);
    assert_eq!(
        fs::read_to_string(other.join(".anvix/external/by-name/dep/src/value")).unwrap(),
        "second\n"
    );
}

#[test]
fn overrides_follow_edits_and_external_targets_require_consent() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    declare(&d, &repo, r#"branch:"main""#);
    assert!(cli(&d, &["check", ":external"], false).contains("buildFile"));
    declare(&d, &repo, r#"branch:"main",buildFile:true"#);
    assert_eq!(build(&d, ":external"), "first\n");
    let before = fs::read(d.join("anvix.lock")).unwrap();
    cli(&d, &["override", "dep", "../upstream"], true);
    assert!(cli(&d, &["override"], true).contains("upstream"));
    cli(&d, &["locked", "fetch", "dep"], false);
    fs::write(repo.join("src/value"), "dev").unwrap();
    assert_eq!(build(&d, ":external"), "dev");
    fs::write(repo.join("src/value"), "changed").unwrap();
    assert_eq!(build(&d, ":external"), "changed");
    assert_eq!(build(&d, ":copy"), "changed");
    cli(&d, &["override", "--remove", "dep"], true);
    assert_eq!(build(&d, ":external"), "first\n");
    assert_eq!(fs::read(d.join("anvix.lock")).unwrap(), before);
}

#[test]
fn staged_patch_roundtrip_and_refresh() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    declare(&d, &repo, r#"tag:"v1""#);
    cli(&d, &["fetch", "dep"], true);
    let stage = |value: &str| {
        fs::write(repo.join("src/value"), value).unwrap();
        git(&repo, &["add", "src/value"]);
    };
    stage("patched");
    let args = [
        "patch",
        "dep",
        "../upstream",
        "--output",
        "patches/new.patch",
    ];
    cli(&d, &args, true);
    cli(&d, &args, false);
    declare(&d, &repo, r#"tag:"v1",patches:["patches/new.patch"]"#);
    assert_eq!(build(&d, ":copy"), "patched");
    stage("again");
    cli(&d, &[args.as_slice(), &["--refresh"]].concat(), true);
    assert_eq!(build(&d, ":copy"), "again");
    stage("combined");
    let second = [
        "patch",
        "dep",
        "../upstream",
        "--output",
        "patches/second.patch",
    ];
    cli(&d, &second, true);
    declare(
        &d,
        &repo,
        r#"tag:"v1",patches:["patches/new.patch","patches/second.patch"]"#,
    );
    assert_eq!(build(&d, ":copy"), "combined");
    stage("refreshed");
    let before = git(&repo, &["write-tree"]);
    cli(&d, &[second.as_slice(), &["--refresh"]].concat(), true);
    assert_eq!(git(&repo, &["write-tree"]), before);
    assert_eq!(build(&d, ":copy"), "refreshed");
}

#[test]
fn sparse_export_and_confined_symlink_copy() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    git(&repo, &["config", "uploadpack.allowFilter", "true"]);
    std::os::unix::fs::symlink("value", repo.join("src/link")).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "link"]);
    declare(&d, &repo, r#"branch:"main",sparse:["src"],symlinks:"copy""#);
    cli(&d, &["fetch", "dep"], true);
    let tree = d.join(".anvix/external/by-name/dep");
    assert!(!tree.join("other/value").exists());
    assert_eq!(
        fs::read_to_string(tree.join("src/link")).unwrap(),
        "first\n"
    );
    assert!(!tree.join("src/link").is_symlink());
    std::os::unix::fs::symlink("../../outside", repo.join("src/escape")).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "escape"]);
    cli(&d, &["update", "dep"], false);
    declare(&d, &repo, r#"branch:"main",tag:"v1""#);
    assert!(cli(&d, &["fetch"], false).contains("TS"));
}

#[test]
fn sparse_objects_are_shared_across_workspaces_and_selections() {
    let tmp = tempdir().unwrap();
    let (repo, first) = fixture(tmp.path());
    git(&repo, &["config", "uploadpack.allowFilter", "true"]);
    let commit = git(&repo, &["rev-parse", "HEAD"]);
    let options = |dirs: &str| format!(r#"commit:"{commit}",sparse:[{dirs}]"#);
    declare(&first, &repo, &options(r#""src""#));
    cli(&first, &["fetch", "dep"], true);

    let second = tmp.path().join("second");
    fs::create_dir(&second).unwrap();
    declare(&second, &repo, &options(r#""src""#));
    cli(&second, &["offline", "fetch", "dep"], true);
    let tree = second.join(".anvix/external/by-name/dep");
    assert_eq!(
        fs::read_to_string(tree.join("src/value")).unwrap(),
        "first\n"
    );
    assert!(!tree.join("other/value").exists());

    declare(&second, &repo, &options(r#""src","other""#));
    cli(&second, &["offline", "fetch", "dep"], false);
    cli(&second, &["fetch", "dep"], true);
    assert_eq!(
        fs::read_to_string(tree.join("other/value")).unwrap(),
        "unused"
    );
    let third = tmp.path().join("third");
    fs::create_dir(&third).unwrap();
    declare(&third, &repo, &options(r#""other""#));
    fs::remove_dir_all(&repo).unwrap();
    cli(&third, &["offline", "fetch", "dep"], true);
    assert_eq!(
        fs::read_to_string(third.join(".anvix/external/by-name/dep/other/value")).unwrap(),
        "unused"
    );
}

#[test]
fn imported_build_labels_use_their_own_repository_root() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    fs::write(
        repo.join("BUILD.ts"),
        r#"import { alias } from "anvix/core";
alias({name:"data",actual:"//src:data"});"#,
    )
    .unwrap();
    fs::write(repo.join("src/BUILD.ts"),r#"import { fileGroup } from "anvix/core";
import { select } from "anvix/config";
fileGroup({ name:"data", visibility:["//:__pkg__"], srcs:select({"//other:release":["value"],"//conditions:default":[]}) });"#).unwrap();
    fs::write(
        repo.join("other/BUILD.ts"),
        r#"import { configSetting } from "anvix/config";
configSetting({name:"release",values:{profile:"release"}});"#,
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "nested packages"]);
    declare(&d, &repo, r#"branch:"main",buildFile:true"#);
    assert_eq!(build(&d, ":external"), "first\n");
    fs::write(d.join("BUILD.ts"),r#"import { alias } from "anvix/core";
import {external} from "anvix/external";alias({name:"private",actual:external("dep").target("//src:data")});"#).unwrap();
    assert!(cli(&d, &["check", ":private"], false).contains("not visible"));
}

#[test]
fn repo_uses_locked_revision_and_separate_push_destination() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    let push = tmp.path().join("push.git");
    git(tmp.path(), &["init", "--bare", "push.git"]);
    declare(
        &d,
        &repo,
        &format!(r#"branch:"main",pushUrl:"file://{}""#, push.display()),
    );
    cli(&d, &["fetch", "dep"], true);
    let old = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join("src/value"), "upstream\n").unwrap();
    git(&repo, &["commit", "-qam", "upstream"]);
    let upstream = git(&repo, &["rev-parse", "HEAD"]);
    let edit = d.join("repos/dep");
    cli(&d, &["repo", "edit", "dep", "--branch", "work"], true);
    assert_eq!(git(&edit, &["rev-parse", "HEAD"]), old);
    assert_eq!(
        git(&edit, &["remote", "get-url", "origin"]),
        format!("file://{}", repo.display())
    );
    assert_eq!(
        git(&edit, &["remote", "get-url", "--push", "origin"]),
        format!("file://{}", push.display())
    );
    fs::write(edit.join("src/value"), "edited\n").unwrap();
    assert!(cli(&d, &["repo", "status"], true).contains("M src/value"));
    assert!(cli(&d, &["repo", "push", "dep"], false).contains("commit or stash"));
    assert_eq!(build(&d, ":copy"), "edited\n");
    git(&edit, &["commit", "-qam", "local"]);
    cli(&d, &["offline", "repo", "push", "dep"], false);
    cli(&d, &["locked", "repo", "push", "dep"], false);
    cli(&d, &["repo", "push", "dep", "--dry-run"], true);
    assert!(git(&push, &["branch", "--list"]).is_empty());
    cli(&d, &["repo", "push", "dep"], true);
    assert_eq!(
        git(&push, &["rev-parse", "refs/heads/work"]),
        git(&edit, &["rev-parse", "HEAD"])
    );
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), upstream);
    cli(&d, &["repo", "update", "dep"], false);
    cli(&d, &["override", "--remove", "dep"], true);
    assert_eq!(build(&d, ":copy"), "first\n");
    cli(&d, &["offline", "repo", "edit", "dep"], true);
    assert_eq!(build(&d, ":copy"), "edited\n");
    git(
        &edit,
        &["remote", "set-url", "--push", "origin", "file:///other"],
    );
    assert!(cli(&d, &["repo", "push", "dep"], false).contains("unexpected remote.origin.pushurl"));
}

#[test]
fn repo_updates_only_clean_fast_forwards_and_keeps_local_commits() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    declare(&d, &repo, r#"branch:"main""#);
    let edit = d.join("repos/dep");
    cli(&d, &["repo", "edit", "dep"], true);
    let lock = d.join("anvix.lock");
    let old = fs::read(&lock).unwrap();
    fs::write(repo.join("src/value"), "new\n").unwrap();
    git(&repo, &["commit", "-qam", "next"]);
    fs::write(edit.join("extra"), "x").unwrap();
    assert!(cli(&d, &["repo", "update", "dep"], false).contains("commit or stash"));
    assert_eq!(old, fs::read(&lock).unwrap());
    fs::remove_file(edit.join("extra")).unwrap();
    cli(&d, &["repo", "update", "dep"], true);
    assert_eq!(build(&d, ":copy"), "new\n");
    let pin = fs::read_to_string(&lock).unwrap();
    assert!(pin.contains(&git(&repo, &["rev-parse", "HEAD"])));
    fs::write(edit.join("src/value"), "local\n").unwrap();
    git(&edit, &["commit", "-qam", "mine"]);
    assert!(cli(&d, &["repo", "update", "dep"], false).contains("local commits"));
    assert_eq!(pin, fs::read_to_string(&lock).unwrap());
    assert_eq!(
        fs::read_to_string(edit.join("src/value")).unwrap(),
        "local\n"
    );
}

#[test]
fn repo_rejects_unmanaged_paths_and_invalid_push_urls() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    declare(
        &d,
        &repo,
        r#"branch:"main",pushUrl:"https://secret@example.org/repo""#,
    );
    assert!(cli(&d, &["repo", "edit", "dep"], false).contains("credentials"));
    declare(&d, &repo, r#"branch:"main""#);
    fs::create_dir(d.join("repos")).unwrap();
    std::os::unix::fs::symlink(&repo, d.join("repos/dep")).unwrap();
    cli(&d, &["repo", "edit", "dep"], false);
    fs::remove_file(d.join("repos/dep")).unwrap();
    fs::create_dir(d.join("repos/dep")).unwrap();
    cli(&d, &["repo", "edit", "dep"], false);
    assert!(!d.join("repos/dep/.git").exists());
    assert!(!d.join(".anvix/overrides.json").exists());
}

#[test]
fn cargo_sees_uncommitted_repo_edits_and_returns_to_the_pin() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname='dep'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(repo.join("src/lib.rs"), "pub const VALUE:u8=1;").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "library"]);
    let id = git(&repo, &["rev-parse", "HEAD"]);
    declare(&d, &repo, &format!(r#"commit:"{id}""#));
    fs::write(d.join("Cargo.toml"), "[package]\nname='demo'\nversion='0.1.0'\nedition='2021'\n[dependencies]\ndep={path='.anvix/external/by-name/dep'}\n").unwrap();
    fs::create_dir(d.join("src")).unwrap();
    fs::write(
        d.join("src/main.rs"),
        r#"fn main(){println!("value={}",dep::VALUE);}"#,
    )
    .unwrap();
    fs::write(
        d.join("BUILD.ts"),
        r#"import {workspace} from "anvix/cargo";
workspace({externalSources:["dep"]});"#,
    )
    .unwrap();
    let run = || cli(&d, &["run", "--debug", ":demo"], true);
    cli(&d, &["repo", "edit", "dep"], true);
    assert!(run().contains("value=1"));
    fs::write(d.join("repos/dep/src/lib.rs"), "pub const VALUE:u8=2;").unwrap();
    assert!(run().contains("value=2"));
    cli(&d, &["override", "--remove", "dep"], true);
    assert!(run().contains("value=1"));
    assert!(d.join("repos/dep/.git").is_dir());
}

#[test]
fn repo_progress_roundtrips_multiple_repositories_and_preserves_commit_identity() {
    let tmp = tempdir().unwrap();
    let (repo, d) = fixture(tmp.path());
    declare(&d, &repo, r#"branch:"main""#);
    cli(&d, &["repo", "edit", "dep"], true);
    cli(&d, &["repo", "edit", "stable", "--branch", "topic"], true);
    let dir = d.join("repos/dep");
    let stable = d.join("repos/stable");
    fs::write(dir.join("src/value"), "saved\n").unwrap();
    git(&dir, &["commit", "-qam", "unpublished"]);
    let head = git(&dir, &["rev-parse", "HEAD"]);
    fs::write(stable.join("untracked"), "unfinished").unwrap();
    assert!(cli(&d, &["repo", "save"], false).contains("commit or stash"));
    assert!(!d.join("repo-lock/manifest.json").exists());
    fs::remove_file(stable.join("untracked")).unwrap();
    cli(&d, &["offline", "repo", "save"], true);
    let other = tmp.path().join("other");
    fs::create_dir(&other).unwrap();
    for f in ["WORKSPACE.ts", "BUILD.ts", "anvix.lock"] {
        fs::copy(d.join(f), other.join(f)).unwrap();
    }
    fs::rename(d.join("repo-lock"), other.join("repo-lock")).unwrap();
    assert!(cli(&other, &["repo", "status"], true).contains(&head));
    cli(&other, &["locked", "repo", "restore"], false);
    cli(&other, &["repo", "restore"], true);
    assert_eq!(git(&other.join("repos/dep"), &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git(&other.join("repos/stable"), &["branch", "--show-current"]),
        "topic"
    );
    assert_eq!(build(&other, ":copy"), "saved\n");
    cli(&other, &["offline", "repo", "restore", "dep"], true);
    let local = other.join("repos/dep");
    fs::write(local.join("src/value"), "newer").unwrap();
    assert!(cli(&other, &["repo", "restore", "dep"], false).contains("commit or stash"));
    git(&local, &["commit", "-qam", "local"]);
    assert!(cli(&other, &["repo", "restore", "dep"], false).contains("overwrite local"));
    let bundle = fs::read_dir(other.join("repo-lock"))
        .unwrap()
        .flatten()
        .find(|e| e.path().extension().unwrap() == "bundle")
        .unwrap()
        .path();
    fs::write(bundle, b"bad").unwrap();
    assert!(cli(&other, &["repo", "restore", "dep"], false).contains("damaged repo bundle"));
    assert_eq!(
        fs::read_to_string(local.join("src/value")).unwrap(),
        "newer"
    );
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-qm", message]);
    git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn repo_pins_local_history_and_publishes_dependencies_before_parent() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let (seed, d) = fixture(root);
    for name in ["lib", "service"] {
        git(root, &["clone", "--bare", seed.to_str().unwrap(), name]);
    }
    git(root, &["init", "--bare", "app.git"]);
    git(&d, &["init", "-b", "main"]);
    git(
        &d,
        &[
            "remote",
            "add",
            "origin",
            root.join("app.git").to_str().unwrap(),
        ],
    );
    fs::write(d.join(".gitignore"), "/repos/\n/.anvix/\n").unwrap();
    fs::write(
        d.join("WORKSPACE.ts"),
        format!(
            r#"import {{git}} from "anvix/git";
import {{workspace}} from "anvix/workspace"; workspace({{name:"app"}});
git.repository({{name:"lib",url:"file://{0}/lib",branch:"main"}});
git.repository({{name:"service",url:"file://{0}/service",branch:"main"}});"#,
            root.display()
        ),
    )
    .unwrap();
    for name in ["lib", "service"] {
        cli(&d, &["repo", "edit", name], true);
    }
    let lib = d.join("repos/lib");
    let service = d.join("repos/service");
    let old = git(&lib, &["rev-parse", "HEAD"]);
    cli(&d, &["repo", "status", "lib", "--fetch"], true);
    for version in ["one", "two"] {
        fs::write(lib.join("src/value"), version).unwrap();
        assert!(cli(&d, &["repo", "pin"], false).contains("commit or stash"));
        let sha = commit_all(&lib, version);
        cli(&d, &["locked", "repo", "pin"], false);
        assert!(cli(&d, &["offline", "repo", "pin", "lib"], true).contains(&sha));
        let mut pins: serde_json::Value =
            serde_json::from_slice(&fs::read(d.join("anvix.lock")).unwrap()).unwrap();
        pins["sources"].as_object_mut().unwrap().remove("service");
        fs::write(service.join("anvix.lock"), pins.to_string()).unwrap();
        commit_all(&service, version);
        cli(&d, &["repo", "pin"], true);
        commit_all(&d, version);
    }
    assert!(cli(&d, &["offline", "repo", "status"], true).contains("ahead=2 behind=0"));
    assert!(!d.join("repo-lock").exists());
    let plan = cli(&d, &["offline", "repo", "publish", "--dry-run"], true);
    assert!(plan.find("plan lib ").unwrap() < plan.find("plan service ").unwrap());
    assert!(plan.find("plan service ").unwrap() < plan.find("plan . ").unwrap());
    assert_eq!(git(&root.join("lib"), &["rev-parse", "HEAD"]), old);
    cli(&d, &["offline", "repo", "publish"], false);
    cli(&d, &["repo", "publish"], true);
    for (local, remote) in [(&lib, "lib"), (&service, "service"), (&d, "app.git")] {
        assert_eq!(
            git(local, &["rev-parse", "HEAD"]),
            git(&root.join(remote), &["rev-parse", "refs/heads/main"])
        );
    }
    fs::write(lib.join("src/value"), "three").unwrap();
    commit_all(&lib, "three");
    assert!(cli(&d, &["repo", "publish", "--dry-run"], false).contains("repo pin lib"));
    let mut pins: serde_json::Value =
        serde_json::from_slice(&fs::read(d.join("anvix.lock")).unwrap()).unwrap();
    pins["sources"].as_object_mut().unwrap().remove("lib");
    fs::write(lib.join("anvix.lock"), pins.to_string()).unwrap();
    commit_all(&lib, "depend on service");
    cli(&d, &["repo", "pin"], true);
    commit_all(&d, "cycle");
    assert!(cli(&d, &["repo", "publish", "--dry-run"], false).contains("dependency cycle"));
}

#[test]
fn repo_pin_cargo_reads_an_unpublished_git_revision_locally() {
    let tmp = tempdir().unwrap();
    let (seed, d) = fixture(tmp.path());
    for (dir, name) in [(&seed, "dep"), (&d, "app")] {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n"),
        )
        .unwrap();
    }
    commit_all(&seed, "crate");
    let url = format!("file://{}", seed.display());
    fs::write(d.join("Cargo.toml"),format!("[package]\nname='app'\nversion='0.1.0'\nedition='2024'\n[dependencies]\ndep={{git='{url}',branch='main'}}\n")).unwrap();
    declare(&d, &seed, r#"branch:"main""#);
    cli(&d, &["repo", "edit", "dep"], true);
    assert!(
        Command::new("cargo")
            .current_dir(&d)
            .arg("generate-lockfile")
            .status()
            .unwrap()
            .success()
    );
    let dir = d.join("repos/dep");
    fs::write(dir.join("src/lib.rs"), "pub fn new() {}").unwrap();
    let sha = commit_all(&dir, "unpublished");
    let before = fs::read(d.join("anvix.lock")).unwrap();
    cli(&d, &["repo", "pin", "dep", "--cargo-package", "app"], false);
    assert_eq!(before, fs::read(d.join("anvix.lock")).unwrap());
    cli(&d, &["repo", "pin", "dep", "--cargo-package", "dep"], true);
    assert!(
        fs::read_to_string(d.join("Cargo.lock"))
            .unwrap()
            .contains(&format!("{url}?branch=main#{sha}"))
    );
    assert!(
        fs::read_to_string(d.join("anvix.lock"))
            .unwrap()
            .contains(&sha)
    );
    assert_ne!(git(&seed, &["rev-parse", "HEAD"]), sha);
}

#[test]
fn repo_publish_checks_intermediate_parent_pins_before_pushing() {
    let tmp = tempdir().unwrap();
    let (seed, d) = fixture(tmp.path());
    declare(&d, &seed, r#"branch:"main""#);
    git(&d, &["init", "-b", "main"]);
    git(&d, &["remote", "add", "origin", "file:///unused"]);
    fs::write(d.join(".gitignore"), "/repos/\n/.anvix/\n").unwrap();
    cli(&d, &["repo", "edit", "dep"], true);
    let lock = d.join("anvix.lock");
    let good = fs::read_to_string(&lock).unwrap();
    let old = git(&seed, &["rev-parse", "HEAD"]);
    fs::write(&lock, good.replace(&old, &"a".repeat(40))).unwrap();
    commit_all(&d, "bad pin");
    fs::write(&lock, good).unwrap();
    commit_all(&d, "good pin");
    assert!(
        cli(&d, &["offline", "repo", "publish", "--dry-run"], false).contains("unreachable pin")
    );
}
