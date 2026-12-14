//! Exercise the CLI against a loopback object store, without cloud credentials.
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    thread,
};
use tempfile::tempdir;

fn serve(listener: TcpListener, s3: bool) -> Vec<String> {
    let mut objects = HashMap::<String, Vec<u8>>::new();
    let mut requests = Vec::new();
    for stream in listener.incoming() {
        let mut socket = stream.unwrap();
        let mut reader = BufReader::new(&socket);
        let mut request = String::new();
        if reader.read_line(&mut request).unwrap() == 0 {
            break;
        }
        let mut parts = request.split_whitespace();
        let method = parts.next().unwrap();
        let path = parts.next().unwrap().split('?').next().unwrap();
        let key = path.strip_prefix("/bucket/cache/").unwrap();
        let mut signed = false;
        let mut len = 0;
        for line in reader.by_ref().lines() {
            let line = line.unwrap().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            if let Some(value) = line.strip_prefix("content-length: ") {
                len = value.parse().unwrap();
            }
            signed |= line.starts_with("authorization: aws4-hmac-sha256 ")
                && line.contains("/auto/s3/aws4_request");
        }
        assert_eq!(signed, s3);
        requests.push(format!("{method} {}", key.split('/').next().unwrap()));
        let (status, body) = match method {
            "PUT" => {
                let mut data = vec![0; len];
                reader.read_exact(&mut data).unwrap();
                objects.insert(key.into(), data);
                ("200 OK", &[][..])
            }
            "GET" => match objects.get(key) {
                Some(data) => ("200 OK", data.as_slice()),
                None => ("404 Not Found", &[][..]),
            },
            _ => panic!("unexpected request {request}"),
        };
        write!(socket,"HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\nETag: \"test\"\r\n\r\n",body.len()).unwrap();
        socket.write_all(body).unwrap();
    }
    requests
}

fn roundtrip(s3: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || serve(listener, s3));
    let url = if s3 {
        "s3://bucket/cache".to_string()
    } else {
        format!("http://{address}/bucket/cache")
    };
    let dir = tempdir().unwrap();
    for project in ["writer", "reader"] {
        let root = dir.path().join(project);
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("BUILD.ts"),
            r#"genrule({name:"copy",tool:"cp",srcs:["in"],args:["{src:0}","{out}"],out:"out"});"#,
        )
        .unwrap();
        fs::write(root.join("in"), "portable").unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(root)
            .env("ANVIX_CACHE_URL", &url)
            .env("ANVIX_CACHE_GENRULES", "1")
            .env(
                "ANVIX_CACHE_WRITE",
                if project == "writer" { "1" } else { "0" },
            )
            .env("NO_PROXY", "127.0.0.1")
            .env("AWS_ENDPOINT_URL_S3", format!("http://{address}"))
            .env("AWS_REGION", "auto")
            .env("AWS_ACCESS_KEY_ID", "test")
            .env("AWS_SECRET_ACCESS_KEY", "test")
            .env_remove("AWS_SESSION_TOKEN")
            .args(["build", "--no-daemon", "-j", "1", ":copy"])
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(
            result.status.success() && !log.contains("warning:"),
            "{log}"
        );
        assert_eq!(
            log.contains("REMOTE  //:copy"),
            project == "reader",
            "{log}"
        );
        let out = String::from_utf8(result.stdout).unwrap();
        assert_eq!(
            fs::read_to_string(out.trim().strip_prefix("//:copy ").unwrap()).unwrap(),
            "portable"
        );
    }
    drop(TcpStream::connect(address).unwrap());
    assert_eq!(
        server.join().unwrap(),
        ["GET ac", "PUT cas", "PUT ac", "GET ac", "GET cas"]
    );
}

#[test]
fn signed_s3_cache() {
    roundtrip(true);
}

#[test]
fn http_cache_preserves_get_and_put() {
    roundtrip(false);
}

#[test]
#[ignore = "set ANVIX_TEST_REAPI_URL to a writable bazel-remote instance"]
fn reapi_bytestream_roundtrip() {
    let dir = tempdir().unwrap();
    let data = vec![13_u8; 6 << 20];
    for writer in [true, false] {
        let root = dir.path().join(if writer { "writer" } else { "reader" });
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("BUILD.ts"),
            r#"genrule({name:"copy",tool:"cp",srcs:["in"],args:["{src:0}","{out}"],out:"out"});"#,
        )
        .unwrap();
        fs::write(root.join("in"), &data).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_anvix"))
            .current_dir(root)
            .env(
                "ANVIX_CACHE_URL",
                std::env::var("ANVIX_TEST_REAPI_URL").unwrap(),
            )
            .env("ANVIX_CACHE_GENRULES", "1")
            .env("ANVIX_CACHE_SALT", dir.path())
            .env("ANVIX_CACHE_WRITE", if writer { "1" } else { "0" })
            .args(["build", "--no-daemon", ":copy"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success()
                && !log.contains("warning:")
                && log.contains("REMOTE  //:copy") != writer,
            "{log}"
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(fs::read(stdout.trim().strip_prefix("//:copy ").unwrap()).unwrap() == data);
    }
}
