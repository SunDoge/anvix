#![cfg(unix)]
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn cli(d: &Path, args: &[&str], success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(d)
        .env("ANVIX_OFFLINE", "1")
        .env("ANVIX_CACHE_DIR", d.join("cache"))
        .env_remove("ANVIX_CACHE_URL")
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.status.success(), success, "{args:?}: {text}");
    text
}

fn source(d: &Path, file: &str, bytes: &[u8]) -> String {
    fs::write(d.join(file), bytes).unwrap();
    let url = reqwest::Url::from_file_path(d.join(file)).unwrap();
    format!(
        r#"urls:["{url}"],sha256:"{}""#,
        hex::encode(Sha256::digest(bytes))
    )
}

#[test]
fn file_mirrors_reject_corrupt_bytes_and_preserve_raw_data() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let bytes = d
        .to_str()
        .unwrap()
        .as_bytes()
        .iter()
        .copied()
        .chain([0, 255])
        .collect::<Vec<_>>();
    let input = source(d, "raw", &bytes);
    fs::write(d.join("wrong"), "bad").unwrap();
    let wrong = reqwest::Url::from_file_path(d.join("wrong")).unwrap();
    let script = format!(
        r#"import {{http}} from "anvix/http";
import {{toolBuild}} from "anvix/core";
const data=http.file({{name:"raw",out:"raw.bin",{}}});
toolBuild({{name:"copy",tool:"cp",args:[data,"copy.bin"]}});"#,
        input.replace("urls:[", &format!("urls:[\"{wrong}\","))
    );
    let file = d.join("BUILD.ts");
    fs::write(&file, script.replace("raw\"", "wrong\"")).unwrap();
    assert!(cli(d, &["build", "--no-daemon", ":copy"], false).contains("checksum mismatch"));
    fs::write(&file, &script).unwrap();
    cli(d, &["build", "--no-daemon", ":copy"], true);
    assert_eq!(fs::read(d.join("copy.bin")).unwrap(), bytes);
    fs::remove_file(d.join("raw")).unwrap();
    // Change the action name to exercise the download cache independently of the CAS.
    fs::write(&file, script.replace("raw.bin", "renamed.bin")).unwrap();
    cli(d, &["build", "--no-daemon", ":copy"], true);
    assert_eq!(fs::read(d.join("copy.bin")).unwrap(), bytes);
}

fn tar(path: &str, body: &[u8], link: Option<&str>) -> Vec<u8> {
    let mut archive = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(body.len() as u64);
    archive.append_data(&mut header, path, body).unwrap();
    if let Some(to) = link {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        archive
            .append_link(&mut h, "usr/lib/libdemo.so", to)
            .unwrap();
    }
    archive.into_inner().unwrap()
}

#[test]
fn prebuilt_layers_resolve_links_rebase_metadata_and_bind_task_local_paths() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let runtime = tar("usr/lib/libdemo.so.1", b"shared", None);
    let dev = tar(
        "usr/lib/pkgconfig/demo.pc",
        b"prefix=/usr\nlibdir=/usr/lib\n",
        Some("libdemo.so.1"),
    );
    let data = ruzstd::encoding::compress_to_vec(
        &runtime[..],
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let mut deb = ar::Builder::new(Vec::new());
    deb.append(
        &ar::Header::new(b"data.tar.zst".to_vec(), data.len() as u64),
        &data[..],
    )
    .unwrap();
    let first = source(d, "runtime.deb", &deb.into_inner().unwrap());
    let second = source(d, "dev.tar", &dev);
    let script = format!(
        r#"import {{native}} from "anvix/native";
import {{toolBuild}} from "anvix/core";
import {{target}} from "anvix/platform";
const sdk=native.prebuilt({{name:"demo",version:"1",sources:{{[target.triple]:[
  {{format:"tar",{second}}},{{format:"deb",{first}}}]}},stripPrefix:"usr",relocatePrefix:"/usr",
  libraryDirs:["lib"],includes:["lib"],files:["lib/libdemo.so"],pkgConfigDirs:["lib/pkgconfig"]}});
toolBuild({{name:"use",native:{{libraries:[sdk.library]}},tool:"sh",args:["-ec",`
  test "$(cat "$1")" = shared
  test "$C_INCLUDE_PATH" = "$CPLUS_INCLUDE_PATH"
  test "$C_INCLUDE_PATH" = "$LIBRARY_PATH"
  cat "$PKG_CONFIG_PATH/demo.pc" > result
`,"_","{{native:libs}}"]}});"#
    );
    fs::write(d.join("BUILD.ts"), script).unwrap();
    for _ in 0..2 {
        cli(d, &["build", "--no-daemon", ":use"], true);
    }
    assert_eq!(
        fs::read_to_string(d.join("result")).unwrap(),
        "prefix=${pcfiledir}/../..\nlibdir=${pcfiledir}/../../lib\n"
    );
}

#[test]
fn explicit_extractor_is_target_specific_cached_and_tracks_inputs() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    let data = source(d, "payload", b"SDK");
    let script = format!(
        r#"import {{native}} from "anvix/native";
const sdk=native.prebuilt({{name:"sdk",version:"1",sources:{{
  "x86_64-pc-windows-msvc":{{format:"exe",{data},extract:{{tool:"sh",srcs:["extract.sh"],roots:["payload"],args:["extract.sh","{{archive}}","{{dir}}"]}}}},
  "aarch64-apple-darwin":{{format:"pkg",{data},extract:{{tool:"missing",args:["{{archive}}","{{dir}}"]}}}}
}}}});
sdk.file({{name:"dll",path:"bin/a.dll"}});"#
    );
    fs::write(d.join("BUILD.ts"), &script).unwrap();
    let path = d.join("extract.sh");
    let sh = "set -eu\nmkdir -p \"$2/payload/bin\"\ncp \"$1\" \"$2/payload/bin/a.dll\"\necho ran >> calls\n";
    fs::write(&path, sh).unwrap();
    let args = ["--target", "x86_64-pc-windows-msvc", ":dll"];
    cli(d, &["check", args[0], args[1], args[2]], true);
    assert!(!d.join("calls").exists());
    let build = ["build", "--no-daemon", args[0], args[1], args[2]];
    let built = cli(d, &build, true);
    let path_out = built
        .lines()
        .find_map(|line| line.strip_prefix("//:dll "))
        .unwrap();
    assert_eq!(fs::read(path_out).unwrap(), b"SDK");
    cli(d, &build, true);
    assert_eq!(fs::read_to_string(d.join("calls")).unwrap(), "ran\n");
    fs::write(&path, format!("{sh}# revision")).unwrap();
    cli(d, &build, true);
    assert_eq!(fs::read_to_string(d.join("calls")).unwrap(), "ran\nran\n");
    fs::write(
        &path,
        "mkdir -p \"$2/payload\"; ln -s ../escape \"$2/payload/alias\"",
    )
    .unwrap();
    assert!(cli(d, &build, false).contains("outside root"));
    fs::write(
        d.join("BUILD.ts"),
        script.replace("format:\"exe\"", "format:\"zip\""),
    )
    .unwrap();
    assert!(cli(d, &["check", args[0], args[1], args[2]], false).contains("error TS"));
}

#[cfg(target_os = "linux")]
#[test]
fn bundled_plugins_pull_in_their_own_libraries_and_keep_soname_links() {
    let tmp = tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("leaf.c"), "int leaf(void){return 42;}").unwrap();
    fs::write(
        d.join("plugin.c"),
        "int leaf(void);int plugin(void){return leaf();}",
    )
    .unwrap();
    fs::write(d.join("main.c"), "int main(void){return 0;}").unwrap();
    for args in [
        &[
            "-fPIC",
            "-shared",
            "leaf.c",
            "-Wl,-soname,libleaf.so.1",
            "-Wl,-rpath,$ORIGIN",
            "-o",
            "libleaf.so.1.2",
        ][..],
        &[
            "-fPIC",
            "-shared",
            "plugin.c",
            "libleaf.so.1.2",
            "-Wl,-rpath,$ORIGIN:$ORIGIN/..",
            "-o",
            "plugin.so",
        ],
        &["main.c", "-Wl,-rpath,$ORIGIN/../lib", "-o", "app"],
    ] {
        assert!(
            Command::new("cc")
                .current_dir(d)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let mut tar = tar::Builder::new(Vec::new());
    tar.append_path_with_name(d.join("libleaf.so.1.2"), "lib/libleaf.so.1.2")
        .unwrap();
    tar.append_path_with_name(d.join("plugin.so"), "lib/extensions/plugin.so")
        .unwrap();
    tar.append_path_with_name(d.join("leaf.c"), "NOTICE")
        .unwrap();
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    tar.append_link(&mut h, "lib/libleaf.so.1", "libleaf.so.1.2")
        .unwrap();
    let input = source(d, "sdk.tar", &tar.into_inner().unwrap());
    // Pre-linked runpaths allow validation on CI hosts without patchelf.
    let script = format!(
        r#"import {{native}} from "anvix/native";
import {{app,archive}} from "anvix/package";
import {{genRule}} from "anvix/core";
import {{target}} from "anvix/platform";
const sdk=native.prebuilt({{name:"codec",version:"1",sources:{{[target.triple]:{{format:"tar",{input}}}}},
  runtime:{{libraries:["libleaf.so.*"],plugins:{{"lib/extensions":["plugin*.so"]}},licenses:["NOTICE"]}}}});
const binary=genRule({{name:"binary",srcs:["app"],tool:"cp",args:["app","{{out}}"],out:"app"}});
const patch=genRule({{name:"patch",tool:"cp",args:["/bin/true","{{out}}"],out:"patch"}});
const tree=app({{name:"stage",binary,executable:"app",runtimeDeps:[sdk],linux:{{patchelf:patch,libraries:{{system:["libc.*","ld-linux*","libgcc_s.*"]}}}}}});
archive({{name:"release",tree,prefix:"demo",format:"tar.gz",out:"demo.tar.gz"}});"#
    );
    fs::write(d.join("BUILD.ts"), &script).unwrap();
    cli(d, &["package", ":release"], true);
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(
        fs::File::open(d.join("dist/demo.tar.gz")).unwrap(),
    ));
    archive.unpack(d.join("out")).unwrap();
    let out = d.join("out/demo");
    assert_eq!(
        fs::read_link(out.join("lib/libleaf.so.1")).unwrap(),
        Path::new("libleaf.so.1.2")
    );
    assert!(out.join("lib/extensions/plugin.so").is_file());
    assert!(out.join("licenses/codec/NOTICE").is_file());
    assert!(
        fs::read_to_string(out.join("libraries.json"))
            .unwrap()
            .contains("lib/extensions/plugin.so")
    );
    fs::write(
        d.join("BUILD.ts"),
        script.replace("plugin*.so", "missing*.so"),
    )
    .unwrap();
    assert!(cli(d, &["package", ":release"], false).contains("missing plugin"));
}
