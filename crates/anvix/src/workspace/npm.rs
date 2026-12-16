//! Exact, dependency-free ESM imports for the build graph. Never install into
//! node_modules, run package scripts, or extract registry files onto disk.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::io::Read;

const LIMIT: u64 = 16 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    kind: Kind,
    pub name: String,
    version: String,
    #[serde(default = "registry")]
    registry: String,
    #[serde(
        default,
        rename = "opaqueTypes",
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    opaque_types: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Npm,
}

fn registry() -> String {
    "https://registry.npmjs.org/".into()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub dependency: Dependency,
    tarball: String,
    integrity: String,
}

impl Dependency {
    pub fn validate(&self) -> Result<()> {
        let valid = |s: &str| {
            !s.is_empty()
                && !s.starts_with(['.', '_'])
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
        };
        let name = &self.name;
        let ok = match name.strip_prefix('@') {
            Some(rest) => rest
                .split_once('/')
                .is_some_and(|(scope, pkg)| valid(scope) && valid(pkg)),
            None => valid(name),
        };
        ensure!(
            ok && name.len() <= 214
                && !matches!(name.as_str(), "anvix" | "node_modules" | "rules" | "npm"),
            "invalid or reserved npm name {name}"
        );
        ensure!(
            self.opaque_types
                .iter()
                .all(|s| matches!(s.as_str(), "Blob" | "File")),
            "unsupported opaque npm type"
        );
        let version =
            semver::Version::parse(&self.version).context("expected exact npm version")?;
        ensure!(
            version.build.is_empty(),
            "npm version cannot include build metadata"
        );
        let url = Url::parse(&self.registry)?;
        ensure!(
            (url.scheme() == "https"
                || (url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))))
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected HTTPS npm registry (HTTP allowed on loopback)"
        );
        Ok(())
    }

    pub fn reuse(&self, pin: &Pin) -> Option<Pin> {
        let mut previous = pin.clone();
        previous
            .dependency
            .opaque_types
            .clone_from(&self.opaque_types);
        (previous.dependency == *self).then_some(previous)
    }

    pub fn resolve(self) -> Result<Pin> {
        let url = format!(
            "{}/{}/{}",
            self.registry.trim_end_matches('/'),
            self.name.replace('/', "%2f"),
            self.version
        );
        let bytes = archive::registry_bytes(&url, 2 << 20)?;
        #[derive(Deserialize)]
        struct Dist {
            tarball: String,
            integrity: String,
        }
        #[derive(Deserialize)]
        struct Metadata {
            name: String,
            version: String,
            dist: Dist,
        }
        let meta: Metadata =
            serde_json::from_slice(&bytes).context("invalid npm registry metadata")?;
        ensure!(
            meta.name == self.name && meta.version == self.version,
            "npm registry identity mismatch"
        );
        Ok(Pin {
            dependency: self,
            tarball: meta.dist.tarball,
            integrity: meta.dist.integrity,
        })
    }
}

impl Pin {
    fn verify(&self, bytes: &[u8]) -> Result<()> {
        ensure!(
            format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes))) == self.integrity,
            "npm SHA-512 integrity mismatch for {}",
            self.dependency.name
        );
        Ok(())
    }

    fn download(&self) -> Result<Vec<u8>> {
        let url = Url::parse(&self.tarball)?;
        ensure!(
            url.origin() == Url::parse(&self.dependency.registry)?.origin()
                && url.username().is_empty()
                && url.password().is_none(),
            "npm tarball must use the registry origin"
        );
        let id = key("npm-tgz-v1", &self.integrity)?;
        let path = action(
            &format!("npm {}@{}", self.dependency.name, self.dependency.version),
            &id,
            "package.tgz",
            |dir| {
                let bytes = archive::registry_bytes(&self.tarball, LIMIT)?;
                self.verify(&bytes)?;
                fs::write(dir.join("package.tgz"), bytes)?;
                Ok(())
            },
        )?;
        let bytes = fs::read(&path)?;
        self.verify(&bytes)?;
        incremental::track(|state| {
            state.file(&cache::manifest_path(path.parent()?))?;
            state.file(&path)
        });
        Ok(bytes)
    }
}

#[derive(Default)]
pub struct Packages {
    pub digest: String,
    pub types: BTreeMap<String, String>,
    pub declarations: typescript::Modules,
    pub entries: BTreeMap<String, String>,
    pub modules: typescript::Modules,
}

impl Packages {
    pub fn load(pins: &BTreeMap<String, Pin>) -> Result<Self> {
        let mut result = Self::default();
        if !pins.is_empty() {
            result.digest = key("npm-esm-v2", config_digest(pins)?)?;
        }
        for (name, pin) in pins {
            result
                .add(&pin.dependency, &pin.download()?)
                .with_context(|| format!("loading npm {name}"))?;
        }
        Ok(result)
    }

    fn add(&mut self, dep: &Dependency, bytes: &[u8]) -> Result<()> {
        let prefix = format!("npm/{}/", dep.name);
        let mut manifest = None;
        let stream = flate2::read::GzDecoder::new(bytes).take(4 * LIMIT);
        let mut tar = tar::Archive::new(stream);
        for (index, item) in tar.entries()?.enumerate() {
            ensure!(index < 8192, "too many npm archive entries");
            let mut item = item?;
            if item.header().entry_type().is_dir() {
                continue;
            }
            ensure!(
                item.header().entry_type().is_file(),
                "npm archive contains a link or special file"
            );
            let path = item.path()?;
            let file = path
                .to_str()
                .context("non-UTF8 npm path")?
                .strip_prefix("package/")
                .context("invalid npm archive prefix")?;
            check_path(file)?;
            let dest = format!("{prefix}{file}");
            let mut body = String::new();
            if file == "package.json" {
                ensure!(manifest.is_none(), "duplicate npm manifest");
                item.read_to_string(&mut body)?;
                manifest = Some(serde_json::from_str::<Value>(&body)?);
                continue;
            }
            let output = if file.ends_with(".d.ts")
                || file.ends_with(".d.mts")
                || file.ends_with(".d.cts")
            {
                &mut self.declarations
            } else if file.ends_with(".js") || file.ends_with(".mjs") {
                &mut self.modules
            } else {
                continue;
            };
            item.read_to_string(&mut body)?;
            ensure!(output.insert(dest, body).is_none(), "duplicate npm file");
        }
        let pkg = manifest.context("missing npm package.json")?;
        ensure!(
            pkg["name"] == dep.name && pkg["version"] == dep.version,
            "npm archive identity mismatch"
        );
        for field in ["dependencies", "optionalDependencies"] {
            ensure!(
                pkg[field].is_null() || pkg[field].as_object().is_some_and(|m| m.is_empty()),
                "npm package requires {field}; only standalone ESM packages are supported"
            );
        }
        if !pkg["peerDependencies"].is_null() {
            let peers = pkg["peerDependencies"]
                .as_object()
                .context("invalid npm peerDependencies")?;
            for name in peers.keys() {
                ensure!(
                    pkg["peerDependenciesMeta"][name]["optional"] == true,
                    "npm package requires peer dependency {name}; only standalone ESM packages are supported"
                );
            }
        }
        let exports = &pkg["exports"];
        let root = exports.get(".").unwrap_or(exports);
        let import = root.get("import").unwrap_or(root);
        let entry = import
            .as_str()
            .or_else(|| import["default"].as_str())
            .or_else(|| {
                exports
                    .is_null()
                    .then(|| pkg["module"].as_str().or_else(|| pkg["main"].as_str()))
                    .flatten()
            })
            .context("missing npm ESM root export")?;
        ensure!(
            entry.ends_with(".mjs")
                || pkg["type"] == "module"
                || root.get("import").is_some()
                || pkg["module"] == entry,
            "expected ESM, not CommonJS"
        );
        let types = import["types"]
            .as_str()
            .or_else(|| root["types"].as_str())
            .or_else(|| pkg["types"].as_str())
            .or_else(|| pkg["typings"].as_str())
            .context("npm package needs declaration files")?;
        let path = |s: &str| -> Result<String> {
            let file = s.strip_prefix("./").unwrap_or(s);
            check_path(file)?;
            Ok(format!("{prefix}{file}"))
        };
        let entry = path(entry)?;
        let types = path(types)?;
        ensure!(
            self.modules.contains_key(&entry) && self.declarations.contains_key(&types),
            "missing npm entry or declaration"
        );
        if !dep.opaque_types.is_empty() {
            // Scope these names to the entry module, leaving both the original
            // line numbers and the ambient types of all consumers untouched.
            let names = dep
                .opaque_types
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let declaration = self
                .declarations
                .get_mut(&types)
                .context("missing npm declaration")?;
            declaration.push_str(&format!(
                "\nimport type {{ {names} }} from \"anvix/npm\";\n"
            ));
        }
        self.types.insert(dep.name.clone(), types);
        self.entries.insert(dep.name.clone(), entry);
        Ok(())
    }
}

fn check_path(file: &str) -> Result<()> {
    ensure!(
        file.len() <= 1024
            && !file.contains(['\\', ':', '\0'])
            && file
                .split('/')
                .all(|part| !matches!(part, "" | "." | ".." | "node_modules")),
        "unsafe npm path {file}"
    );
    Ok(())
}
