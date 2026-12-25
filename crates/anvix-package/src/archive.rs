//! Package immutable build inputs on the host without executing target code.
use crate::Run;
use anvix_platform as platform;
use anvix_platform::files::safe;
use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub mod signing;
mod windows;
pub const BUNDLE: &str = "anvix:bundle";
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
        #[serde(default)]
        windows: bool,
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
    Nsis {
        defines: BTreeMap<String, String>,
    },
    Msi {
        product: String,
        version: String,
        manufacturer: String,
        upgrade_code: String,
        #[serde(default)]
        services: Vec<Service>,
    },
    Bundle {
        app: MacApp,
    },
    Dmg {
        app: Option<MacApp>,
        product: Option<String>,
    },
}

#[derive(Deserialize)]
enum ServiceAccount {
    LocalService,
    NetworkService,
    LocalSystem,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ServiceStart {
    Automatic,
    Manual,
    Disabled,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Service {
    kind: String,
    name: String,
    display_name: String,
    executable: String,
    description: Option<String>,
    account: ServiceAccount,
    start: ServiceStart,
    start_on_install: bool,
    arguments: Option<String>,
}

impl Service {
    fn validate(&self, paths: &[String]) -> Result<()> {
        ensure!(
            self.kind == "native"
                && !self.name.is_empty()
                && self.name.len() <= 200
                && self
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "invalid MSI service name"
        );
        ensure!(
            self.executable.ends_with(".exe") && paths.contains(&self.executable),
            "MSI service {} requires an explicit files entry for {}",
            self.name,
            self.executable
        );
        ensure!(
            !(matches!(self.start, ServiceStart::Disabled) && self.start_on_install),
            "cannot start a disabled MSI service"
        );
        // These fields are MSI Formatted strings and also pass through WiX preprocessing.
        for value in std::iter::once(&self.display_name)
            .chain(&self.arguments)
            .chain(&self.description)
        {
            ensure!(
                !value.contains(['[', ']'])
                    && !value.contains("$(")
                    && !value.chars().any(char::is_control),
                "invalid MSI service text or formatted placeholder"
            );
        }
        Ok(())
    }

    fn write(&self, body: &mut String, i: usize) -> Result<()> {
        use std::fmt::Write as _;
        let name = &self.name;
        let mode = match self.start {
            ServiceStart::Automatic => "auto",
            ServiceStart::Manual => "demand",
            ServiceStart::Disabled => "disabled",
        };
        let account = match self.account {
            ServiceAccount::LocalService => r"NT AUTHORITY\LocalService",
            ServiceAccount::NetworkService => r"NT AUTHORITY\NetworkService",
            ServiceAccount::LocalSystem => "LocalSystem",
        };
        write!(
            body,
            r#"<ServiceInstall Id="S{i}" Name="{name}" DisplayName="{}" Type="ownProcess" Start="{mode}" Account="{account}" ErrorControl="normal""#,
            xml(&self.display_name)
        )?;
        if let Some(description) = &self.description {
            write!(body, r#" Description="{}""#, xml(description))?;
        }
        if let Some(args) = &self.arguments {
            write!(body, r#" Arguments="{}""#, xml(args))?;
        }
        let start = if self.start_on_install {
            r#" Start="install""#
        } else {
            ""
        };
        write!(
            body,
            r#"/><ServiceControl Id="SC{i}" Name="{name}"{start} Stop="both" Remove="uninstall" Wait="yes"/>"#
        )?;
        Ok(())
    }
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
    if layout.format.windows() {
        windows::paths(layout.paths.iter())?;
        if let Some(prefix) = &layout.tree_prefix {
            windows::paths([prefix])?;
        }
        match &layout.format {
            Format::Msi { product, .. } => windows::paths([product])?,
            Format::Zip {
                prefix: Some(prefix),
                ..
            } => windows::paths([prefix])?,
            Format::Nsis { defines } => windows::defines(defines)?,
            _ => {}
        }
    }
    Ok(layout)
}

impl Format {
    fn windows(&self) -> bool {
        matches!(
            self,
            Self::Msi { .. } | Self::Nsis { .. } | Self::Zip { windows: true, .. }
        )
    }

    // Keep the script outside the payload, including when the payload is a tree.
    fn inputs<'a>(&self, srcs: &'a [String]) -> Result<(&'a [String], Option<&'a str>)> {
        if matches!(self, Self::Nsis { .. }) {
            let (script, payload) = srcs.split_last().context("missing NSIS script")?;
            ensure!(
                !payload.is_empty() && !script.is_empty(),
                "expected NSIS script and payload"
            );
            Ok((payload, Some(script)))
        } else {
            Ok((srcs, None))
        }
    }
}

pub fn validate(args: &[String], srcs: &[String]) -> Result<()> {
    let layout = parse(args)?;
    let (srcs, _) = layout.format.inputs(srcs)?;
    let n = layout.paths.len();
    ensure!(
        srcs.len() == n || (srcs.len() == n + 1 && srcs[n].starts_with("//")),
        "expected a generated tree marker"
    );
    if let Format::Msi {
        upgrade_code,
        services,
        version,
        ..
    } = &layout.format
    {
        let mut names = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for service in services {
            service.validate(&layout.paths)?;
            ensure!(
                names.insert(service.name.to_ascii_lowercase()),
                "duplicate MSI service name"
            );
            ensure!(
                keys.insert(&service.executable),
                "MSI services require distinct executable components"
            );
        }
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

pub fn required_tool(args: &[String]) -> Result<Option<&'static str>> {
    let tool = match parse(args)?.format {
        Format::Gzip { .. } | Format::Zip { .. } | Format::Bundle { .. } => None,
        Format::Xz { .. } => Some("xz"),
        Format::Deb { .. } => Some("dpkg-deb"),
        Format::Msi { .. } => Some("wixl"),
        Format::Nsis { .. } => Some("makensis"),
        Format::Dmg { .. } => Some("hdiutil"),
    };
    Ok(tool)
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
type Links = BTreeMap<String, String>;

fn tree_links(marker: &Path, prefix: &str, files: &Files) -> Result<Links> {
    let mut links = Links::new();
    if marker.file_name().is_some_and(|n| n == ".ready")
        && let Some(data) = fs::read(marker)?.strip_prefix(crate::runtime::LINK_MAGIC)
    {
        for (alias, target) in serde_json::from_slice::<Links>(data)? {
            relative(&alias)?;
            leaf(&target)?;
            let name = format!("{prefix}{alias}");
            let sibling = Path::new(&name)
                .with_file_name(&target)
                .to_string_lossy()
                .replace('\\', "/");
            ensure!(
                files.contains_key(&name) && files.contains_key(&sibling) && name != sibling,
                "invalid runtime alias {name}"
            );
            links.insert(name, target);
        }
    }
    Ok(links)
}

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

fn tar(files: &Files, links: &Links, writer: impl Write) -> Result<()> {
    let mut tar = tar::Builder::new(writer);
    for (name, path) in files {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let mut header = tar::Header::new_gnu();
        if let Some(target) = links.get(name) {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mtime(0);
            header.set_mode(0o777);
            tar.append_link(&mut header, name, target)?;
            continue;
        }
        header.set_mode(platform::mode(&meta));
        header.set_size(meta.len());
        header.set_mtime(0);
        tar.append_data(&mut header, name, &mut file)?;
    }
    tar.finish()?;
    Ok(())
}

fn zip(files: &Files, links: &Links, dest: &Path) -> Result<()> {
    let mut writer = zip::ZipWriter::new(File::create(dest)?);
    for (name, path) in files {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let options = zip::write::SimpleFileOptions::default()
            .last_modified_time(zip::DateTime::default())
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(meta.len() >= u32::MAX as u64)
            .unix_permissions(platform::mode(&meta));
        if let Some(target) = links.get(name) {
            writer.add_symlink(name, target, options)?;
            continue;
        }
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
    run: Run,
    files: &Files,
    exe: &Path,
    dest: &Path,
    arch: &str,
    metadata: (&str, &str, &str, uuid::Uuid),
    services: &[Service],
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
            r#"<Component Id="C{i}" Guid="{guid}" Win64="{win64}"><File Id="F{i}" Name="{}" Source="payload{i}" KeyPath="yes"/>"#,
            xml(file)
        )?;
        if let Some(service) = services.iter().find(|s| s.executable == *name) {
            service.write(&mut body, i)?;
        }
        body.push_str("</Component>");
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
    run: Run,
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
    let (sources, script) = format.inputs(sources)?;
    let count = paths.len();
    ensure!(
        sources.len() == count || sources.len() == count + 1,
        "invalid package sources"
    );
    for (name, source) in paths.into_iter().zip(sources) {
        add(&mut files, format!("{prefix}{name}"), pkg.join(source))?;
    }
    let mut links = Links::new();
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
        links = tree_links(marker, &format!("{prefix}{sub}"), &files)?;
    }
    ensure!(!files.is_empty(), "empty package");
    if format.windows() {
        windows::paths(files.keys())?;
    }
    for name in files.keys() {
        for (index, _) in name.match_indices('/') {
            ensure!(
                !files.contains_key(&name[..index]),
                "package file conflicts with directory: {name}"
            );
        }
    }
    fs::create_dir_all(dest.parent().unwrap())?;
    let staged = matches!(&format, Format::Bundle { .. });
    let disk = matches!(&format, Format::Dmg { .. });
    match format {
        Format::Nsis { defines } => windows::nsis(
            run,
            &files,
            exe,
            dest,
            &arch,
            &pkg.join(script.context("missing NSIS script")?),
            &defines,
        )?,
        Format::Zip { app: None, .. } => zip(&files, &links, dest)?,
        Format::Gzip { .. } => {
            let mut gz =
                flate2::write::GzEncoder::new(File::create(dest)?, flate2::Compression::default());
            tar(&files, &links, &mut gz)?;
            gz.finish()?;
        }
        Format::Xz { .. } => {
            let tmp = tempfile::tempdir_in(dest.parent().unwrap())?;
            let path = tmp.path().join("archive.tar");
            tar(&files, &links, File::create(&path)?)?;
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
            #[cfg(unix)]
            for (name, target) in &links {
                let path = root.join(name);
                fs::remove_file(&path)?;
                std::os::unix::fs::symlink(target, path)?;
            }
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
            services,
        } => msi(
            run,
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
            &services,
        )?,
        Format::Dmg { app: None, product } => {
            let product = product.context("missing disk image product")?;
            leaf(&product)?;
            let prefix = format!("{product}.app/");
            ensure!(
                files.keys().all(|p| p.starts_with(&prefix)),
                "unexpected file outside app"
            );
            let tmp = tempfile::tempdir()?;
            stage(&files, tmp.path())?;
            disk_image(run, exe, tmp.path(), &product, dest)?;
        }
        Format::Bundle { app }
        | Format::Dmg { app: Some(app), .. }
        | Format::Zip { app: Some(app), .. } => {
            let MacApp {
                product,
                version,
                identifier,
                executable,
            } = app;
            leaf(&product)?;
            leaf(&executable)?;
            let tmp = tempfile::tempdir()?;
            let root = if staged {
                dest.parent().unwrap()
            } else {
                tmp.path()
            };
            let contents = root.join(format!("{product}.app/Contents"));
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
            if staged {
                File::create_new(dest)?;
                return Ok(());
            }
            if disk {
                disk_image(run, exe, tmp.path(), &product, dest)?;
            } else {
                let mut bundle = Files::new();
                tree(&mut bundle, tmp.path(), None, "")?;
                zip(&bundle, &Links::new(), dest)?;
            }
        }
    }
    checksum(dest)
}

fn disk_image(run: Run, exe: &Path, root: &Path, product: &str, dest: &Path) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", root.join("Applications"))?;
    run(Command::new(exe)
        .args([
            "create",
            "-format",
            "UDZO",
            "-volname",
            product,
            "-srcfolder",
        ])
        .arg(root)
        .arg(dest))?;
    Ok(())
}

fn checksum(dest: &Path) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_archives_only_require_a_host_tool_for_xz() {
        for (format, tool) in [("zip", None), ("tar.gz", None), ("tar.xz", Some("xz"))] {
            let args = [
                serde_json::json!({"format":format,"arch":"x86_64","paths":["bin/demo"]})
                    .to_string(),
            ];
            assert_eq!(required_tool(&args).unwrap(), tool);
            validate(&args, &["//:demo".into()]).unwrap();
        }
    }
}
