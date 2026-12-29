//! Read-only capabilities. The package root comes from the loader, never from VM data.
use super::*;
use anvix_runtime::path;
use sha2::{Digest, Sha256, Sha512};
use std::sync::OnceLock;
use tyle::{Input, Read, Trap, Type, Value};

pub(crate) struct Errors(Arc<OnceLock<String>>);

impl Errors {
    fn fail(&self, error: anyhow::Error) -> Trap {
        let _ = self.0.set(format!("{error:#}"));
        Trap::HostError
    }
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(error) = self.0.get() {
            bail!("{error}");
        }
        Ok(())
    }
}

fn read(package: &Path, path: &str, toml: bool) -> Result<String> {
    let text = anvix_runtime::read_configuration(package, path, |path| {
        incremental::track(|s| s.file(path?))
    })?;
    if toml {
        let table = toml::from_str::<toml::Table>(&text)?;
        Ok(serde_json::to_string(&table)?)
    } else {
        serde_json::from_str::<serde::de::IgnoredAny>(&text)?;
        Ok(text)
    }
}

pub(crate) fn link(module: &Module, vm: &mut Vm<'_, '_>, path: &Path) -> Result<Errors> {
    let package = path.parent().context("invalid build script path")?;
    let errors = Arc::new(OnceLock::new());
    vm.runtime
        .grant("anvix_input_json", &[], Type::Str, 4096, |heap, _| {
            heap.take_text(crate::input::json())
        });
    for (api, is_toml) in [("anvix_read_json", false), ("anvix_read_toml", true)] {
        let root = package.to_owned();
        let error = Errors(errors.clone());
        vm.runtime
            .grant(api, &[Type::Str], Type::Str, 4096, move |heap, args| {
                let path = heap.as_str(args[0])?;
                let data = read(&root, path, is_toml)
                    .with_context(|| format!("{api}({path})"))
                    .map_err(|e| error.fail(e))?;
                heap.take_text(data)
            });
    }
    let strings = Vec::<String>::ty(module.registry())?;
    let root = package.to_owned();
    let m = module.clone();
    let error = Errors(errors.clone());
    vm.runtime.grant(
        "anvix_glob",
        &[strings, strings],
        strings,
        65536,
        move |heap, args| {
            let patterns = |v| Vec::<String>::read(Input::new(&m, heap, v));
            let files = files::glob(&root, patterns(args[0])?, patterns(args[1])?)
                .context("glob")
                .map_err(|e| error.fail(e))?;
            files.write(&m, heap)
        },
    );
    for api in ["anvix_sha256", "anvix_sha512", "anvix_blake3"] {
        vm.runtime
            .grant(api, &[Type::Str], Type::Str, 64, move |heap, args| {
                let bytes = heap.as_str(args[0])?.as_bytes();
                let digest = match api {
                    "anvix_sha256" => hex::encode(Sha256::digest(bytes)),
                    "anvix_sha512" => hex::encode(Sha512::digest(bytes)),
                    _ => blake3::hash(bytes).to_hex().to_string(),
                };
                heap.take_text(digest)
            });
    }
    for (api, operation) in [
        (
            "anvix_normalize",
            path::normalize as fn(&str) -> Result<String>,
        ),
        ("anvix_dirname", path::dirname),
        ("anvix_basename", path::basename),
        ("anvix_extname", path::extname),
    ] {
        let error = Errors(errors.clone());
        vm.runtime
            .grant(api, &[Type::Str], Type::Str, 64, move |heap, args| {
                let value = operation(heap.as_str(args[0])?).map_err(|e| error.fail(e))?;
                heap.take_text(value)
            });
    }
    let error = Errors(errors.clone());
    let m = module.clone();
    vm.runtime.grant(
        "anvix_join",
        &[strings],
        Type::Str,
        64,
        move |heap, args| {
            let parts = Vec::<String>::read(Input::new(&m, heap, args[0]))?;
            let joined = path::join(&parts).map_err(|e| error.fail(e))?;
            heap.take_text(joined)
        },
    );
    for (api, output) in [
        ("anvix_relative", Type::Str),
        ("anvix_compare", Type::I64),
        ("anvix_satisfies", Type::Bool),
    ] {
        let error = Errors(errors.clone());
        vm.runtime.grant(
            api,
            &[Type::Str, Type::Str],
            output,
            64,
            move |heap, args| {
                let a = heap.as_str(args[0])?;
                let b = heap.as_str(args[1])?;
                match api {
                    "anvix_compare" => anvix_runtime::compare(a, b)
                        .map(|n| Value::I64(n.into()))
                        .map_err(|e| error.fail(e)),
                    "anvix_satisfies" => anvix_runtime::satisfies(a, b)
                        .map(Value::Bool)
                        .map_err(|e| error.fail(e)),
                    _ => {
                        let s = path::relative(a, b).map_err(|e| error.fail(e))?;
                        heap.take_text(s)
                    }
                }
            },
        );
    }
    vm.runtime.link(module)?;
    Ok(Errors(errors))
}
