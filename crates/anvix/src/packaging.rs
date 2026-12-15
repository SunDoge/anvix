//! Package immutable build inputs on the host without executing target code.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, Write},
};

pub const TOOL: &str = "anvix:package";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    arch: String,
    paths: Vec<String>,
    tree_prefix: Option<String>,
    #[serde(flatten)]
    format: Format,
}

#[derive(Deserialize)]
#[serde(
    tag = "format",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Format {
    #[serde(rename = "tar.gz")]
    Gzip {
        prefix: Option<String>,
    },
    #[serde(rename = "tar.xz")]
    Xz {
        prefix: Option<String>,
    },
    Zip {
        prefix: Option<String>,
        app: Option<MacApp>,
    },
    Deb {
        package: String,
        version: String,
        maintainer: String,
        description: String,
        #[serde(default)]
        depends: Vec<String>,
    },
    Msi {
        product: String,
        version: String,
        manufacturer: String,
        upgrade_code: String,
    },
    Dmg {
        app: MacApp,
    },
}

#[derive(Deserialize)]
struct MacApp {
    product: String,
    version: String,
    identifier: String,
    executable: String,
}

fn parse(args: &[String]) -> Result<Layout> {
    let [spec] = args else {
        bail!("expected a package layout")
    };
    let layout: Layout = serde_json::from_str(spec).context("invalid package layout")?;
    for path in &layout.paths {
        relative(path)?;
    }
    if let Some(prefix) = &layout.tree_prefix {
        relative(prefix)?;
    }
    if let Format::Gzip {
        prefix: Some(prefix),
    }
    | Format::Zip {
        prefix: Some(prefix),
        ..
    }
    | Format::Xz {
        prefix: Some(prefix),
    } = &layout.format
    {
        relative(prefix)?;
    }
    Ok(layout)
}

pub fn validate(args: &[String], srcs: &[String]) -> Result<()> {
    let layout = parse(args)?;
    let n = layout.paths.len();
    ensure!(
        srcs.len() == n || (srcs.len() == n + 1 && srcs[n].starts_with("//")),
        "expected a generated tree marker"
    );
    if let Format::Msi {
        upgrade_code,
        version,
        ..
    } = &layout.format
    {
        uuid::Uuid::parse_str(upgrade_code).context("invalid MSI upgradeCode")?;
        let fields = version
            .split('.')
            .map(str::parse::<u16>)
            .collect::<Result<Vec<_>, _>>()?;
        ensure!(
            fields.len() == 3 && fields[0] < 256 && fields[1] < 256,
            "invalid MSI product version"
        );
    }
    Ok(())
}

pub fn backend(args: &[String]) -> Result<(PathBuf, String)> {
    let tool = match parse(args)?.format {
        Format::Gzip { .. } | Format::Zip { .. } => None,
        Format::Xz { .. } => Some("xz"),
        Format::Deb { .. } => Some("dpkg-deb"),
        Format::Msi { .. } => Some("wixl"),
        Format::Dmg { .. } => Some("hdiutil"),
    };
    let mut fingerprint = toolchain::compiler_fingerprint()?;
    let mut exe = PathBuf::new();
    if let Some(tool) = tool {
        exe = find(tool)?;
        fingerprint = key((fingerprint, hash(&exe)?))?;
    }
    Ok((exe, fingerprint))
}

fn relative(name: &str) -> Result<()> {
    safe(name)?;
    ensure!(
        !name.contains(['\\', ':'])
            && !name.chars().any(char::is_control)
            && name.split('/').all(|part| !matches!(part, "" | "." | "..")),
        "invalid package path: {name}"
    );
    Ok(())
}

fn leaf(name: &str) -> Result<()> {
    relative(name)?;
    ensure!(!name.contains('/'), "expected a single file name: {name}");
    Ok(())
}

type Files = BTreeMap<String, PathBuf>;

fn add(files: &mut Files, name: String, path: PathBuf) -> Result<()> {
    relative(&name)?;
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected regular file: {}",
        path.display()
    );
    ensure!(
        files.insert(name.clone(), path).is_none(),
        "duplicate package path: {name}"
    );
    Ok(())
}

fn tree(files: &mut Files, dir: &Path, marker: Option<&Path>, prefix: &str) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if Some(path.as_path()) == marker {
            continue;
        }
        let part = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("non-UTF-8 package path"))?;
        let name = format!("{prefix}{part}");
        if entry.file_type()?.is_dir() {
            tree(files, &path, marker, &format!("{name}/"))?;
        } else {
            add(files, name, path)?;
        }
    }
    Ok(())
}

fn stage(files: &Files, root: &Path) -> Result<()> {
    for (name, source) in files {
        let dest = root.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(source, dest)?;
    }
    Ok(())
}

fn tar(files: &Files, writer: impl Write) -> Result<()> {
    let mut tar = tar::Builder::new(writer);
    for (name, path) in files {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let mut header = tar::Header::new_gnu();
        header.set_mode(platform::mode(&meta));
        header.set_size(meta.len());
        header.set_mtime(0);
        tar.append_data(&mut header, name, &mut file)?;
    }
    tar.finish()?;
    Ok(())
}

fn zip(files: &Files, dest: &Path) -> Result<()> {
    let mut writer = zip::ZipWriter::new(File::create(dest)?);
    for (name, path) in files {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let options = zip::write::SimpleFileOptions::default()
            .last_modified_time(zip::DateTime::default())
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(meta.len() >= u32::MAX as u64)
            .unix_permissions(platform::mode(&meta));
        writer.start_file(name, options)?;
        io::copy(&mut file, &mut writer)?;
    }
    writer.finish()?;
    Ok(())
}

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

// wixl resolves sources relative to the WiX document. Use opaque staging
// names so a file name is never interpreted as a WiX variable or directive.
fn msi(
    files: &Files,
    exe: &Path,
    dest: &Path,
    arch: &str,
    metadata: (&str, &str, &str, uuid::Uuid),
) -> Result<()> {
    use std::fmt::Write as _;
    let (product, version, manufacturer, upgrade) = metadata;
    leaf(product)?;
    let (machine, folder, win64) = match arch {
        "x86_64" => ("x64", "ProgramFiles64Folder", "yes"),
        "i686" | "x86" => ("x86", "ProgramFilesFolder", "no"),
        _ => bail!("unsupported MSI architecture: {arch}"),
    };
    let tmp = tempfile::tempdir()?;
    let mut body = String::new();
    let mut refs = String::new();
    let mut previous = Vec::<&str>::new();
    let mut seen = BTreeSet::new();
    for (i, (name, path)) in files.iter().enumerate() {
        ensure!(
            seen.insert(name.to_lowercase()),
            "case-insensitive MSI path collision: {name}"
        );
        let mut parts: Vec<_> = name.split('/').collect();
        let file = parts.pop().unwrap();
        let shared = previous
            .iter()
            .zip(&parts)
            .take_while(|(a, b)| a == b)
            .count();
        body.push_str(&"</Directory>".repeat(previous.len() - shared));
        for (j, part) in parts.iter().enumerate().skip(shared) {
            write!(body, r#"<Directory Id="D{i}_{j}" Name="{}">"#, xml(part))?;
        }
        previous = parts;
        fs::copy(path, tmp.path().join(format!("payload{i}")))?;
        let digest = blake3::hash(format!("{upgrade}/{machine}/{name}").as_bytes());
        let guid = uuid::Builder::from_random_bytes(digest.as_bytes()[..16].try_into().unwrap())
            .into_uuid();
        write!(
            body,
            r#"<Component Id="C{i}" Guid="{guid}" Win64="{win64}"><File Id="F{i}" Name="{}" Source="payload{i}" KeyPath="yes"/></Component>"#,
            xml(file)
        )?;
        write!(refs, r#"<ComponentRef Id="C{i}"/>"#)?;
    }
    body.push_str(&"</Directory>".repeat(previous.len()));
    let product = xml(product);
    let wxs = format!(
        r#"<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
<Product Id="*" Name="{product}" Manufacturer="{}" Language="1033" Version="{}" UpgradeCode="{upgrade}">
<Package InstallerVersion="500" Compressed="yes" InstallScope="perMachine"/>
<MajorUpgrade DowngradeErrorMessage="A newer version is installed."/>
<Media Id="1" Cabinet="app.cab" EmbedCab="yes"/>
<Directory Id="TARGETDIR" Name="SourceDir"><Directory Id="{folder}"><Directory Id="INSTALLDIR" Name="{product}">{body}</Directory></Directory></Directory>
<Feature Id="Main" Title="{product}" Level="1">{refs}</Feature>
</Product></Wix>"#,
        xml(manufacturer),
        xml(version)
    );
    fs::write(tmp.path().join("app.wxs"), wxs)?;
    run(Command::new(exe)
        .current_dir(tmp.path())
        .args(["-a", machine, "-o"])
        .arg(dest)
        .arg("app.wxs"))
}

pub fn build(
    args: &[String],
    sources: &[String],
    pkg: &Path,
    exe: &Path,
    dest: &Path,
) -> Result<()> {
    let Layout {
        arch,
        paths,
        tree_prefix,
        format,
    } = parse(args)?;
    let mut files = Files::new();
    let prefix = match &format {
        Format::Gzip { prefix } | Format::Zip { prefix, .. } | Format::Xz { prefix } => {
            prefix.as_deref()
        }
        _ => None,
    };
    let prefix = prefix.map(|s| format!("{s}/")).unwrap_or_default();
    let count = paths.len();
    ensure!(
        sources.len() == count || sources.len() == count + 1,
        "invalid package sources"
    );
    for (name, source) in paths.into_iter().zip(sources) {
        add(&mut files, format!("{prefix}{name}"), pkg.join(source))?;
    }
    if let Some(source) = sources.get(count) {
        let marker = Path::new(source);
        ensure!(
            marker.is_absolute() && marker.is_file(),
            "expected a generated tree marker"
        );
        let sub = tree_prefix.map(|s| format!("{s}/")).unwrap_or_default();
        tree(
            &mut files,
            marker.parent().unwrap(),
            Some(marker),
            &format!("{prefix}{sub}"),
        )?;
    }
    ensure!(!files.is_empty(), "empty package");
    for name in files.keys() {
        for (index, _) in name.match_indices('/') {
            ensure!(
                !files.contains_key(&name[..index]),
                "package file conflicts with directory: {name}"
            );
        }
    }
    fs::create_dir_all(dest.parent().unwrap())?;
    let disk = matches!(&format, Format::Dmg { .. });
    match format {
        Format::Zip { app: None, .. } => zip(&files, dest)?,
        Format::Gzip { .. } => {
            let mut gz =
                flate2::write::GzEncoder::new(File::create(dest)?, flate2::Compression::default());
            tar(&files, &mut gz)?;
            gz.finish()?;
        }
        Format::Xz { .. } => {
            let tmp = tempfile::tempdir_in(dest.parent().unwrap())?;
            let path = tmp.path().join("archive.tar");
            tar(&files, File::create(&path)?)?;
            run(Command::new(exe).args(["-T1", "--"]).arg(&path))?;
            fs::rename(path.with_extension("tar.xz"), dest)?;
        }
        Format::Deb {
            package,
            version,
            maintainer,
            description,
            depends,
        } => {
            let arch = match arch.as_str() {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                "i686" | "x86" => "i386",
                "riscv64gc" => "riscv64",
                _ => bail!("unsupported Debian architecture: {arch}"),
            };
            ensure!(
                files.keys().all(|n| n.split('/').next() != Some("DEBIAN")),
                "DEBIAN is reserved"
            );
            for field in [&package, &version, &maintainer, &description]
                .into_iter()
                .chain(&depends)
            {
                ensure!(
                    !field.is_empty() && !field.chars().any(char::is_control),
                    "invalid Debian control field"
                );
            }
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("root");
            stage(&files, &root)?;
            fs::create_dir(root.join("DEBIAN"))?;
            let mut control = format!(
                "Package: {package}\nVersion: {version}\nArchitecture: {arch}\nMaintainer: {maintainer}\nDescription: {description}\n"
            );
            if !depends.is_empty() {
                control.push_str(&format!("Depends: {}\n", depends.join(", ")));
            }
            fs::write(root.join("DEBIAN/control"), control)?;
            run(Command::new(exe)
                .stdout(std::io::stderr())
                .env("SOURCE_DATE_EPOCH", "0")
                .args(["--root-owner-group", "--build"])
                .arg(root)
                .arg(dest))?;
        }
        Format::Msi {
            product,
            version,
            manufacturer,
            upgrade_code,
        } => msi(
            &files,
            exe,
            dest,
            &arch,
            (
                &product,
                &version,
                &manufacturer,
                uuid::Uuid::parse_str(&upgrade_code)?,
            ),
        )?,
        Format::Dmg { app } | Format::Zip { app: Some(app), .. } => {
            let MacApp {
                product,
                version,
                identifier,
                executable,
            } = app;
            leaf(&product)?;
            leaf(&executable)?;
            let tmp = tempfile::tempdir()?;
            let contents = tmp.path().join(format!("{product}.app/Contents"));
            stage(&files, &contents)?;
            let binary = contents.join("MacOS").join(&executable);
            ensure!(
                binary.is_file() && platform::mode(&binary.metadata()?) & 0o111 != 0,
                "expected executable MacOS/{executable}"
            );
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleName</key><string>{}</string>
<key>CFBundleIdentifier</key><string>{}</string>
<key>CFBundleExecutable</key><string>{}</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>{}</string>
<key>CFBundleShortVersionString</key><string>{}</string>
</dict></plist>"#,
                xml(&product),
                xml(&identifier),
                xml(&executable),
                xml(&version),
                xml(&version)
            );
            File::create_new(contents.join("Info.plist"))?.write_all(plist.as_bytes())?;
            if disk {
                #[cfg(unix)]
                std::os::unix::fs::symlink("/Applications", tmp.path().join("Applications"))?;
                run(Command::new(exe)
                    .args([
                        "create",
                        "-format",
                        "UDZO",
                        "-volname",
                        &product,
                        "-srcfolder",
                    ])
                    .arg(tmp.path())
                    .arg(dest))?;
            } else {
                let mut bundle = Files::new();
                tree(&mut bundle, tmp.path(), None, "")?;
                zip(&bundle, dest)?;
            }
        }
    }
    let mut hash = Sha256::new();
    let mut file = File::open(dest)?;
    let mut buffer = [0; 65536];
    loop {
        let n = io::Read::read(&mut file, &mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let name = dest.file_name().unwrap().to_string_lossy();
    fs::write(
        dest.with_file_name(format!("{name}.sha256")),
        format!("{}  {name}\n", hex::encode(hash.finalize())),
    )?;
    Ok(())
}

// Reuse one scheduler and workspace lock for the matrix. Collect every result
// before publishing so a failed cross-build cannot leave a partial release.
pub fn export(analysis: cli::Analysis, out: &Path) -> Result<()> {
    let cli::Analysis {
        mut selection,
        cross,
    } = analysis;
    if let Some(dir) = selection.targets.first()
        && !dir.starts_with(':')
        && !dir.starts_with("//")
        && Path::new(dir).is_dir()
    {
        env::set_current_dir(selection.targets.remove(0))?;
    }
    scheduler::select(selection.jobs)?;
    let release = selection.release || !selection.debug;
    let scope = affected::Scope {
        filter: selection.filter,
        since: selection
            .since
            .or_else(|| selection.affected.then(|| "HEAD".to_owned())),
    };
    let targets: Vec<_> = selection
        .targets
        .into_iter()
        .map(|s| if graph::valid(&s) { format!(":{s}") } else { s })
        .collect();
    let matrix: Vec<_> = match cross.target {
        Some(list) => list
            .split(',')
            .map(|target| {
                Some(Cross {
                    target: target.to_owned(),
                    zig: cross.zig,
                })
            })
            .collect(),
        None => vec![None],
    };
    fs::create_dir_all(".anvix")?;
    let (_lock, _index) = workspace()?;
    let runtime = scheduler::runtime()?;
    let mut outputs = BTreeMap::new();
    for platform in matrix {
        let session = trace::Session::start("package", &targets, release, false, false);
        let graph =
            graph::Graph::selected(&targets, "package", platform.as_ref(), &scope, release)?;
        let products = runtime.block_on(async {
            engine::Engine::new()
                .await
                .build(&graph, release, false)
                .await
        })?;
        for (name, product) in graph.roots.into_iter().zip(products) {
            let file = product
                .path
                .file_name()
                .context("missing package filename")?
                .to_owned();
            ensure!(
                outputs.insert(file, (name, product.path)).is_none(),
                "duplicate package filename, use a platform-specific out"
            );
        }
        session.finish();
    }
    fs::create_dir_all(out)?;
    for (file, (name, path)) in outputs {
        let dest = out.join(&file);
        for src in [
            path.clone(),
            path.with_file_name(format!("{}.sha256", file.to_string_lossy())),
        ] {
            let mut tmp = tempfile::NamedTempFile::new_in(out)?;
            io::copy(&mut File::open(&src)?, &mut tmp)?;
            platform::set_mode(tmp.as_file(), 0o644)?;
            tmp.persist(out.join(src.file_name().unwrap()))?;
        }
        progress::artifact(&name, &dest);
    }
    Ok(())
}
