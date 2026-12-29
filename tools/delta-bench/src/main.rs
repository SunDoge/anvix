use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Cursor, Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::Command,
    time::Instant,
};

type Tree = BTreeMap<PathBuf, (u32, blake3::Hash)>;

fn tree(root: &Path) -> Result<Tree> {
    ensure!(root.is_dir(), "expected input directory");
    let mut files = Tree::new();
    for e in walkdir::WalkDir::new(root).min_depth(1) {
        let e = e?;
        if e.file_type().is_dir() {
            continue;
        }
        ensure!(
            e.file_type().is_file(),
            "only regular files supported: {:?}",
            e.path()
        );
        let hash = blake3::Hasher::new()
            .update_reader(fs::File::open(e.path())?)?
            .finalize();
        files.insert(
            e.path().strip_prefix(root)?.to_owned(),
            (e.metadata()?.mode() & 0o777, hash),
        );
    }
    ensure!(!files.is_empty(), "empty input");
    Ok(files)
}

fn archive(root: &Path) -> Result<Vec<u8>> {
    let mut tar = tar::Builder::new(Vec::new());
    for e in walkdir::WalkDir::new(root).min_depth(1).sort_by_file_name() {
        let e = e?;
        if e.file_type().is_dir() {
            continue;
        }
        ensure!(e.file_type().is_file());
        let mut h = tar::Header::new_gnu();
        h.set_size(e.metadata()?.len());
        h.set_mode(e.metadata()?.mode() & 0o777);
        tar.append_data(
            &mut h,
            e.path().strip_prefix(root)?,
            fs::File::open(e.path())?,
        )?;
    }
    Ok(tar.into_inner()?)
}

fn level() -> Result<i32> {
    let n = env::var("DELTA_LEVEL")
        .unwrap_or_else(|_| "19".to_owned())
        .parse()?;
    ensure!((1..=22).contains(&n));
    Ok(n)
}

fn encode(base: &[u8], new: &[u8]) -> Result<Vec<u8>> {
    let level = level()?;
    let mut enc = zstd::stream::write::Encoder::with_ref_prefix(Vec::new(), level, base)?;
    enc.long_distance_matching(true)?;
    enc.window_log(
        (base.len() + new.len())
            .max(1)
            .next_power_of_two()
            .ilog2()
            .clamp(20, 31),
    )?;
    enc.set_pledged_src_size(Some(new.len() as u64))?;
    enc.write_all(new)?;
    Ok(enc.finish()?)
}

fn decode(base: &[u8], patch: &[u8], pure: bool) -> Result<Vec<u8>> {
    if pure {
        if base.is_empty() {
            return Ok(mzstd::Decompressor::default().decompress(patch)?);
        }
        use mzstd::dictionary::{DecodeDictionary, DictionaryContent};
        let dict = DecodeDictionary::new(base, DictionaryContent::Raw)?;
        return Ok(mzstd::Decompressor::default().decompress_with_dictionary(&dict, patch)?);
    }
    let mut d = zstd::stream::read::Decoder::with_ref_prefix(patch, base)?;
    d.window_log_max(31)?;
    let mut out = vec![];
    d.read_to_end(&mut out)?;
    Ok(out)
}

#[derive(Serialize, Deserialize)]
enum Data {
    Reuse(PathBuf),
    Full(Vec<u8>),
    Prefix(Vec<u8>),
    Bsdiff(Vec<u8>),
}
type Manifest = BTreeMap<PathBuf, (u32, Data)>;

fn make(old: &Path, new: &Path, method: &str) -> Result<Vec<u8>> {
    if method == "full" {
        return encode(&[], &archive(new)?);
    }
    if method == "tar" {
        return encode(&archive(old)?, &archive(new)?);
    }
    let mut index = BTreeMap::new();
    for (path, (_, hash)) in tree(old)? {
        index.insert(*hash.as_bytes(), path);
    }
    let mut files = Manifest::new();
    for (path, (mode, hash)) in tree(new)? {
        let data = if let Some(src) = index.get(hash.as_bytes()) {
            Data::Reuse(src.clone())
        } else {
            let bytes = fs::read(new.join(&path))?;
            let full = encode(&[], &bytes)?;
            if old.join(&path).is_file() {
                let base = fs::read(old.join(&path))?;
                if method == "bsdiff" {
                    let mut patch = Vec::new();
                    qbsdiff::Bsdiff::new(&base, &bytes).compare(Cursor::new(&mut patch))?;
                    if patch.len() < full.len() {
                        Data::Bsdiff(patch)
                    } else {
                        Data::Full(full)
                    }
                } else {
                    let patch = encode(&base, &bytes)?;
                    if patch.len() < full.len() {
                        Data::Prefix(patch)
                    } else {
                        Data::Full(full)
                    }
                }
            } else {
                Data::Full(full)
            }
        };
        files.insert(path, (mode, data));
    }
    Ok(postcard::to_stdvec(&files)?)
}

fn relative(p: &Path) -> Result<&Path> {
    ensure!(!p.as_os_str().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_))));
    Ok(p)
}

fn apply(old: &Path, out: &Path, method: &str, patch: &[u8]) -> Result<()> {
    fs::create_dir(out)?;
    if matches!(method, "full" | "tar" | "tar-rust") {
        let base = if method == "full" {
            Vec::new()
        } else {
            archive(old)?
        };
        let bytes = decode(&base, patch, method == "tar-rust")?;
        tar::Archive::new(&bytes[..]).unpack(out)?;
        return Ok(());
    }
    let files: Manifest = postcard::from_bytes(patch)?;
    for (path, (mode, data)) in files {
        let dst = out.join(relative(&path)?);
        fs::create_dir_all(dst.parent().unwrap())?;
        let base = || fs::read(old.join(&path));
        match data {
            Data::Reuse(src) => {
                fs::copy(old.join(relative(&src)?), &dst)?;
            }
            Data::Full(b) => fs::write(&dst, decode(&[], &b, method == "files-rust")?)?,
            Data::Prefix(b) => fs::write(&dst, decode(&base()?, &b, method == "files-rust")?)?,
            Data::Bsdiff(b) => {
                let mut f = std::io::BufWriter::new(fs::File::create(&dst)?);
                qbsdiff::Bspatch::new(&b)?.apply(&base()?, &mut f)?;
                f.flush()?;
            }
        }
        fs::set_permissions(dst, fs::Permissions::from_mode(mode & 0o777))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() >= 2,
        "delta-bench OLD_DIR NEW_DIR [full tar files bsdiff]"
    );
    let old = Path::new(&args[0]);
    let new = Path::new(&args[1]);
    if args.get(2).is_some_and(|s| s == "--worker") {
        ensure!(args.len() == 6);
        let start = Instant::now();
        let dir = Path::new(&args[3]);
        let method = &args[4];
        ensure!(matches!(
            method.as_str(),
            "tar" | "files" | "full" | "bsdiff" | "tar-rust" | "files-rust"
        ));
        let patch = dir.join("patch");
        if args[5] == "make" {
            fs::File::create_new(&patch)?.write_all(&make(old, new, method)?)?
        } else {
            ensure!(args[5] == "apply");
            apply(old, &dir.join(method), method, &fs::read(&patch)?)?
        }
        let elapsed = start.elapsed().as_secs_f64();
        let status = fs::read_to_string("/proc/self/status")?;
        let rss = status
            .lines()
            .find(|l| l.starts_with("VmHWM:"))
            .and_then(|line| line.split_whitespace().nth(1))
            .context("VmHWM unavailable")?;
        println!(
            "{method},{},{},{elapsed:.4},{rss}",
            args[5],
            fs::metadata(patch)?.len()
        );
        return Ok(());
    }
    eprintln!("Zstd level {}", level()?);
    let expected = tree(new)?;
    let previous = tree(old)?;
    let unchanged = expected
        .iter()
        .filter(|(p, v)| previous.get(*p) == Some(*v))
        .count();
    eprintln!("{} files, {unchanged} unchanged", expected.len());
    println!("method,phase,bytes,seconds,peak_kib");
    let defaults = ["full", "tar", "files", "bsdiff"].map(String::from);
    for method in if args.len() == 2 {
        &defaults[..]
    } else {
        &args[2..]
    } {
        ensure!(defaults.contains(method));
        let tmp = tempfile::tempdir()?;
        let run = |m: &str, phase: &str| -> Result<()> {
            let status = Command::new(env::current_exe()?)
                .args([old, new])
                .arg("--worker")
                .arg(tmp.path())
                .args([m, phase])
                .status()?;
            ensure!(status.success(), "{m} {phase} failed");
            if phase == "apply" {
                ensure!(
                    tree(&tmp.path().join(m))? == expected,
                    "{m} verification failed"
                );
            }
            Ok(())
        };
        run(method, "make")?;
        run(method, "apply")?;
        if matches!(method.as_str(), "files" | "tar") {
            run(&format!("{method}-rust"), "apply")?;
        }
    }
    Ok(())
}
