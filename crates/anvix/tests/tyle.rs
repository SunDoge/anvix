use std::{fs, process::Command};

#[test]
fn tyle_check_compiles_without_running_and_rejects_invalid_types() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("demo.tyl");
    let check = |src: &str| {
        fs::write(&file, src).unwrap();
        Command::new(env!("CARGO_BIN_EXE_anvix"))
            .args(["tyle", "check"])
            .arg(&file)
            .output()
            .unwrap()
    };
    let valid = check("pub fn answer() -> i64 { return 42; }");
    assert!(valid.status.success(), "{valid:?}");
    assert!(check("fn main() -> i64 { return 1 / 0; }").status.success());
    let invalid = check("fn main() -> i64 { return true; }");
    assert!(!invalid.status.success());
    let error = String::from_utf8_lossy(&invalid.stderr);
    assert!(
        error.contains("demo.tyl") && error.contains("E2"),
        "{error}"
    );
}

fn cli(dir: &std::path::Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(dir)
        .args(args)
        .env_remove("ANVIX_CACHE_URL")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{args:?}: {err}");
    if success {
        String::from_utf8(output.stdout).unwrap()
    } else {
        err.into_owned()
    }
}

#[test]
fn build_entry_is_checked_before_evaluation_and_errors_use_original_positions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = dir.join("BUILD.tyl");
    let sdk = cli(dir, &["tyle", "sdk", "--lsp"], true);
    let opts: serde_json::Value = serde_json::from_str(&sdk).unwrap();
    assert!(
        opts["preludes"]["BUILD.tyl"]
            .as_str()
            .unwrap()
            .contains("enum Rule")
    );
    fs::write(&script, "pub fn build() -> i64 { 0 }").unwrap();
    assert!(cli(dir, &["check"], false).contains("expected pub fn build"));
    fs::write(
        &script,
        "pub fn build(ctx: BuildContext) -> Array<Rule> {\n return true;\n}",
    )
    .unwrap();
    assert!(cli(dir, &["check"], false).contains("BUILD.tyl:2:"));
    fs::write(
        &script,
        "pub fn build(ctx: BuildContext) -> Array<Rule> { let x=1/0; return Array<Rule>(); }",
    )
    .unwrap();
    cli(dir, &["tyle", "check", "BUILD.tyl"], true);
    cli(dir, &["check"], false);
    fs::write(dir.join("BUILD.ts"), "").unwrap();
    assert!(cli(dir, &["check"], false).contains("both BUILD.ts and BUILD.tyl"));
}

#[cfg(unix)]
#[test]
fn tyle_package_reuses_artifacts_runs_tests_and_exports_checksums() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let script = dir.join("BUILD.tyl");
    let src = include_str!("../../../examples/tyle/BUILD.tyl");
    fs::write(&script, src).unwrap();
    cli(dir, &["test", ":same"], true);
    let build = || cli(dir, &["build", ":portable"], true);
    let first = build();
    assert_eq!(first, build());
    let get = |s: &str| fs::read_to_string(s.trim().split_once(' ').unwrap().1).unwrap();
    assert!(get(&first).ends_with(" release\n"));
    fs::write(&script, src.replace("release\";", "changed\";")).unwrap();
    assert!(get(&build()).ends_with(" changed\n"));
    cli(dir, &["package", "--out-dir", "out", ":portable"], true);
    assert!(dir.join("out/portable.txt.sha256").is_file());
    assert!(
        fs::read_to_string(dir.join("out/portable.txt"))
            .unwrap()
            .ends_with(" changed\n")
    );
}

#[cfg(unix)]
#[test]
fn typescript_and_tyle_share_packages_and_dependencies() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("pkg")).unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import {alias,genRule} from "anvix/core";
genRule({name:"input",tool:"cp",srcs:["data"],args:["{src:0}","{out}"],out:"input"});
alias({name:"result",actual:"//pkg:copy"});"#,
    )
    .unwrap();
    fs::write(dir.join("data"), "mixed").unwrap();
    fs::write(dir.join("pkg/BUILD.tyl"),r#"pub fn build(ctx: BuildContext) -> Array<Rule> {
        let alias = Rule::Alias { name:"in", actual:"//:input" };
        let copy = Rule::GenRule {name:"copy",tool:"cp",args:Array<str>("{dep:0}","{out}"),srcs:Array<str>(),deps:Array<str>(":in"),out:"out",package:false};
        return Array<Rule>(alias,copy);
    }"#).unwrap();
    assert!(cli(dir, &["query", "//..."], true).contains("//pkg:copy"));
    let result = cli(dir, &["build", ":result"], true);
    assert_eq!(
        fs::read_to_string(result.trim().split_once(' ').unwrap().1).unwrap(),
        "mixed"
    );
}

#[test]
fn explicit_tyle_build_takes_precedence_over_cargo_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("Cargo.toml"), "invalid manifest").unwrap();
    fs::write(
        dir.join("BUILD.tyl"),
        r#"pub fn build(ctx: BuildContext) -> Array<Rule> {
        return Array<Rule>(Rule::WriteFile {name:"platform",out:"target.txt",content:ctx.target});
    }"#,
    )
    .unwrap();
    assert!(cli(dir, &["query"], true).contains("//:platform"));
}

#[test]
fn tyle_archive_packages_generated_files_and_checks_the_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("BUILD.tyl");
    let src = r#"pub fn build(ctx: BuildContext) -> Array<Rule> {
        let info = Rule::WriteFile {name:"info", out:"info.txt", content:ctx.target_arch};
        let file = ArchiveFile {path:"docs/info.txt", source:":info"};
        let pkg = Rule::Archive {name:"pkg", out:"sdk.zip", format:ArchiveFormat::Zip,
            files:Array<ArchiveFile>(file), tree:Option<str>::None};
        return Array<Rule>(info, pkg);
    }"#;
    fs::write(&path, src).unwrap();
    cli(dir, &["package", "--out-dir", "out", ":pkg"], true);
    assert!(dir.join("out/sdk.zip.sha256").is_file());
    let mut zip = zip::ZipArchive::new(fs::File::open(dir.join("out/sdk.zip")).unwrap()).unwrap();
    let file = zip.by_name("docs/info.txt").unwrap();
    assert_eq!(
        std::io::read_to_string(file).unwrap(),
        anvix_runtime::host_triple().split('-').next().unwrap()
    );
    fs::write(&path, src.replace("(file)", "(file, file)")).unwrap();
    assert!(cli(dir, &["check"], false).contains("duplicate archive path"));
    fs::write(&path, src.replace("sdk.zip", "sdk.tar.gz")).unwrap();
    assert!(cli(dir, &["check"], false).contains("expected a .zip"));
    fs::write(&path, src.replace("ArchiveFormat::Zip", "true")).unwrap();
    assert!(cli(dir, &["tyle", "check", "BUILD.tyl"], false).contains("BUILD.tyl:"));
}

#[test]
#[cfg(target_os = "linux")]
fn tyle_release_selects_the_target_executable_from_a_typescript_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("release")).unwrap();
    fs::write(
        dir.join("release/BUILD.tyl"),
        include_str!("../../../release/BUILD.tyl"),
    )
    .unwrap();
    fs::write(
        dir.join("BUILD.ts"),
        r#"import {genRule} from "anvix/core";
genRule({name:"dist", tool:"cp", args:["a","{out}"], out:"dist/anvix"});"#,
    )
    .unwrap();
    for (target, binary) in [
        ("x86_64-pc-windows-gnu", "anvix.exe"),
        ("aarch64-apple-darwin", "anvix"),
    ] {
        let plan: serde_json::Value = serde_json::from_str(&cli(
            dir,
            &["plan", "--target", target, "//release:archive"],
            true,
        ))
        .unwrap();
        let node = &plan["nodes"]["//release:archive"];
        assert_eq!(node["out"], format!("anvix-{target}.tar.gz"));
        assert_eq!(node["srcs"], serde_json::json!(["//:dist", "//:dist"]));
        let layout: serde_json::Value =
            serde_json::from_str(node["args"][0].as_str().unwrap()).unwrap();
        assert_eq!(layout["paths"][0], binary);
    }
}
