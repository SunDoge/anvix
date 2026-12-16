use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use serde_json::json;
use sha2::{Digest, Sha512};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
};

fn cli(root: &Path, command: &str, locked: bool, success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_anvix"))
        .current_dir(root)
        .arg(command)
        .env("ANVIX_OFFLINE", if locked { "1" } else { "0" })
        .env("ANVIX_LOCKED", if locked { "1" } else { "0" })
        .env("ANVIX_CACHE_DIR", "off")
        .env_remove("ANVIX_CACHE_URL")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.success(), success, "{stderr}");
    stderr.into_owned()
}

fn package(main: &str) -> Vec<u8> {
    with_peer(main, true)
}

fn with_peer(main: &str, optional: bool) -> Vec<u8> {
    let manifest = json!({
        "name":"@example/demo","version":"1.2.3","type":"module",
        "exports":{".":{"import":{"types":"./index.d.mts","default":"./index.mjs"}}},
        "scripts":{"postinstall":"exit 1"},
        "peerDependencies":{"typescript":">=5"},
        "peerDependenciesMeta":{"typescript":{"optional":optional}}
    })
    .to_string();
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (file, body) in [
        ("package.json", manifest.as_str()),
        ("index.mjs", main),
        ("nested/value.js", "export const value = 'demo';"),
        (
            "index.d.mts",
            "export {default} from './nested/types.mjs'; export type Web = Blob | File;",
        ),
        (
            "nested/types.d.mts",
            "export default function name(s: string): string;",
        ),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(body.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, format!("package/{file}"), body.as_bytes())
            .unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn project(root: &Path, body: Vec<u8>, corrupt: bool) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let registry = format!("http://{}", server.local_addr().unwrap());
    let integrity = STANDARD.encode(Sha512::digest(if corrupt { &[][..] } else { &body }));
    let metadata = json!({
        "name":"@example/demo", "version":"1.2.3",
        "dist":{"tarball":format!("{registry}/package.tgz"),"integrity":format!("sha512-{integrity}")}
    });
    std::thread::spawn(move || {
        for data in [metadata.to_string().into_bytes(), body] {
            let (mut stream, _) = server.accept().unwrap();
            let mut request = BufReader::new(&stream).lines();
            assert!(request.next().unwrap().unwrap().starts_with("GET /"));
            for line in request {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len()
            )
            .unwrap();
            stream.write_all(&data).unwrap();
        }
    });
    fs::write(root.join("WORKSPACE.ts"), format!(r#"
        import {{ workspace }} from "anvix/workspace";
        import {{ npm }} from "anvix/npm";
        workspace({{ name:"sample", dependencies:[npm({{ name:"@example/demo", version:"1.2.3", opaqueTypes:["Blob","File"], registry:"{registry}" }})] }});
    "#)).unwrap();
    fs::create_dir(root.join("rules")).unwrap();
    fs::write(
        root.join("rules/name.ts"),
        r#"import name from "@example/demo"; export const target = name("demo");"#,
    )
    .unwrap();
    fs::write(
        root.join("BUILD.ts"),
        r#"
        import { genRule } from "anvix/core";
        import { target } from "./rules/name.ts";
        if (target !== "demo-demo") throw Error("unexpected result");
        genRule({name:target,tool:"cp",args:[],out:"out"});
    "#,
    )
    .unwrap();
}

#[test]
fn checked_esm_with_relative_imports_lock_offline_and_editor() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    project(
        root,
        package("import {value} from './nested/value.js'; export default s => s + '-' + value;"),
        false,
    );
    assert!(cli(root, "check", true, false).contains("anvix.lock needs an update"));
    cli(root, "check", false, true);
    let lock = fs::read_to_string(root.join("anvix.lock")).unwrap();
    assert!(lock.contains("sha512-"));
    assert!(!root.join("node_modules").exists());
    cli(root, "check", true, true);
    cli(root, "tsconfig", true, true);
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("tsconfig.json")).unwrap()).unwrap();
    let entry = config["compilerOptions"]["paths"]["@example/demo"][0]
        .as_str()
        .unwrap();
    assert!(root.join(entry).is_file());
    let helper = root.join("rules/name.ts");
    let valid = fs::read_to_string(&helper).unwrap();
    fs::write(&helper, valid.replace("name(\"demo\")", "name(1)")).unwrap();
    assert!(cli(root, "check", true, false).contains("TS2345"));
    fs::write(&helper, valid).unwrap();
    fs::write(
        root.join("WORKSPACE.ts"),
        "import {workspace} from 'anvix/workspace'; workspace({name:'sample'});",
    )
    .unwrap();
    assert!(cli(root, "check", false, false).contains("TS2307"));
    assert!(
        !fs::read_to_string(root.join("anvix.lock"))
            .unwrap()
            .contains("@example/demo")
    );
}

#[test]
fn reject_corrupt_npm_and_forbidden_host_imports() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path(), package("export default () => '';"), true);
    assert!(cli(tmp.path(), "check", false, false).contains("SHA-512 integrity mismatch"));
    assert!(!tmp.path().join("anvix.lock").exists());
    let tmp = tempfile::tempdir().unwrap();
    project(
        tmp.path(),
        package("import 'node:fs'; export default () => '';"),
        false,
    );
    let error = cli(tmp.path(), "check", false, false);
    assert!(error.contains("node:fs"), "{error}");
}

#[test]
fn reject_required_peers_and_keep_declaration_imports_local() {
    let tmp = tempfile::tempdir().unwrap();
    project(
        tmp.path(),
        with_peer("export default s => s;", false),
        false,
    );
    assert!(cli(tmp.path(), "check", false, false).contains("requires peer dependency typescript"));
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    project(root, package("export default s => s + '-' + s;"), false);
    cli(root, "check", false, true);
    let workspace = root.join("WORKSPACE.ts");
    let original = fs::read_to_string(&workspace).unwrap();
    fs::write(
        &workspace,
        original.replace("opaqueTypes:[\"Blob\",\"File\"],", ""),
    )
    .unwrap();
    let error = cli(root, "check", false, false);
    assert!(error.contains("Cannot find name 'Blob'"), "{error}");
    fs::write(&workspace, original).unwrap();
    fs::write(root.join("rules/web.ts"), "export type Web = File;").unwrap();
    let error = cli(root, "check", false, false);
    assert!(
        error.contains("rules/web.ts") && error.contains("Cannot find name 'File'"),
        "{error}"
    );
}
