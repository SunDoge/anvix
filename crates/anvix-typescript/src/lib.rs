//! In-process TypeScript frontend. Only the declared files and embedded libs
//! exist in this filesystem, including during module and config resolution.
pub mod coverage;
use anyhow::{Context as _, Result, bail, ensure};
use std::sync::{Arc, Mutex};
use std::{collections::BTreeMap, fs, path::Path};
use tsrs_compiler::{self as compiler, diagnosticwriter};
pub use tsrs_core::version;
use tsrs_core::{P, tspath::ComparePathsOptions};
use tsrs_incremental::{self as incremental, emit::ProgramLike};
use tsrs_tsoptions::ParseConfigHost;
use tsrs_vfs::{FS, vfstest};

mod driver;
mod libraries;

const ROOT: &str = "/src";
struct Host(Arc<dyn FS>);
impl ParseConfigHost for Host {
    fn fs(&self) -> &dyn FS {
        self.0.as_ref()
    }
    fn get_current_directory(&self) -> &str {
        ROOT
    }
}

pub type Modules = BTreeMap<String, String>;

pub const MODULES_FILE: &str = "modules.postcard";

pub fn read_modules(path: &Path) -> Result<Modules> {
    let data = fs::read(path)?;
    let (modules, tail) = postcard::take_from_bytes(&data)?;
    ensure!(tail.is_empty(), "trailing module data");
    Ok(modules)
}

const INFO: &str = "anvix.tsbuildinfo";

#[derive(Default)]
pub struct Snapshot {
    pub modules: Modules,
    info: String,
}

impl Snapshot {
    pub fn read(dir: &Path) -> Result<Self> {
        Ok(Self {
            modules: read_modules(&dir.join(MODULES_FILE))?,
            info: fs::read_to_string(dir.join(INFO))?,
        })
    }

    pub fn write(&self, dir: &Path) -> Result<()> {
        fs::write(dir.join(MODULES_FILE), postcard::to_stdvec(&self.modules)?)?;
        fs::write(dir.join(INFO), &self.info)?;
        Ok(())
    }
}

pub fn compile(
    mut files: Modules,
    sdk: &'static [(&'static str, &'static str)],
    previous: Option<Snapshot>,
    mut on_check: impl FnMut(&str, bool),
) -> Result<Snapshot> {
    let mut saved = previous.unwrap_or_default();
    // A BOM-only edit changes the action hash but not tsrs's normalized
    // input. With no affected files tsrs emits neither new JS nor new info.
    if !saved.info.is_empty() {
        files.insert(INFO.into(), saved.info.clone());
    }
    // Release configuration and diagnostic allocations with each compilation.
    let region = tsrs_core::arena::Region::new(64 << 10);
    let _scope = region.enter();
    let fs = vfstest::from_map(
        files
            .into_iter()
            .map(|(name, body)| (format!("{ROOT}/{name}"), body))
            // Mount names only. The overlay supplies source text if tsrs resolves
            // an import, including type-only and transitive SDK dependencies.
            .chain(
                sdk.iter()
                    .map(|(name, _)| (format!("{ROOT}/anvix/{name}"), String::new())),
            ),
        true,
    );
    let host = Host(Arc::new(libraries::WithLibraries(fs, sdk)));
    let format = diagnosticwriter::FormattingOptions {
        compare_paths_options: ComparePathsOptions {
            current_directory: ROOT.into(),
            use_case_sensitive_file_names: true,
        },
        new_line: "\n".into(),
    };
    let report = |errors: Vec<_>| -> Result<()> {
        if errors.is_empty() {
            return Ok(());
        }
        let mut message = Vec::new();
        for diagnostic in compiler::sort_and_deduplicate_diagnostics(&errors) {
            diagnosticwriter::write_format_diagnostic(&mut message, diagnostic, &format);
        }
        bail!("{}", String::from_utf8_lossy(&message).trim_end())
    };
    let (config, errors) = tsrs_tsoptions::get_parsed_command_line_of_config_file(
        "/src/tsconfig.json",
        None,
        None,
        &host,
        None,
    );
    report(errors)?;
    let config = config.context("invalid embedded TypeScript configuration")?;
    let compiler_host =
        compiler::new_cached_fs_compiler_host(ROOT, host.0, libraries::ROOT, None, None, None);
    let ctx = compiler::Context::background();
    let config = P::new(config);
    let old = incremental::read_build_info_program(
        config,
        &*incremental::new_build_info_reader_with_canonical_diagnostics(
            compiler_host.clone(),
            false,
        ),
        &*compiler_host,
    );
    if old.is_none() {
        saved = Snapshot::default();
    }
    let mut options = compiler::ProgramOptions::new(config, compiler_host.clone());
    options.canonical_diagnostics = false;
    // Each package is small. Keep parser allocations in the caller's
    // scoped arena instead of retaining data on worker threads.
    options.single_threaded = tsrs_core::Tristate::True;
    options.checker_regions = true;
    options.checker_diagnostic_regions = true;
    let program = compiler::new_program(&ctx, options)
        .map_err(|_| anyhow::anyhow!("TypeScript compilation cancelled"))?;
    let result = (|| {
        let current = incremental::new_program(
            program,
            old,
            incremental::create_host(compiler_host),
            None,
            false,
        )
        .get();
        let errors = compiler::get_diagnostics_of_any_program_like(
            &ctx,
            &current,
            None,
            false,
            &mut |ctx, file| current.get_bind_diagnostics(ctx, file),
            &mut |ctx, file| current.get_semantic_diagnostics(ctx, file),
        );
        // The previous program may have emitted SDK modules that are no
        // longer reachable. Never pass stale code to the runtime.
        let mut live_sdk = std::collections::BTreeSet::new();
        // tsrs shares the exact diagnostics Arc for an unaffected file.
        // A fresh, empty diagnostics list still counts as a real check.
        for file in program.source_files() {
            let path = file.path();
            let Some(relative) = path.as_str().strip_prefix("/src/") else {
                continue;
            };
            if let Some(name) = relative
                .strip_prefix("anvix/")
                .and_then(|s| s.strip_suffix(".ts"))
            {
                live_sdk.insert(format!("anvix/{name}.js"));
            }
            let Some(now) = current.snapshot.semantic_diagnostics_per_file.load(path) else {
                continue;
            };
            let reused = old
                .and_then(|p| p.snapshot.semantic_diagnostics_per_file.load(path))
                .is_some_and(|before| Arc::ptr_eq(&before, &now));
            on_check(relative, reused);
        }
        report(errors)?;
        saved
            .modules
            .retain(|name, _| !name.starts_with("anvix/") || live_sdk.contains(name));
        let output = Mutex::new(saved);
        let emit = current
            .emit(
                &ctx,
                compiler::EmitOptions {
                    write_file: Some(&|name, body, _| {
                        let mut output = output.lock().unwrap();
                        if name == "/src/anvix.tsbuildinfo" {
                            output.info = body.into();
                            return Ok(());
                        }
                        let module = name
                            .strip_prefix("/js/")
                            .ok_or_else(|| format!("unexpected compiler output {name}"))?;
                        output.modules.insert(module.into(), body.into());
                        Ok(())
                    }),
                    ..Default::default()
                },
            )
            .context("TypeScript emit cancelled")?;
        report(emit.diagnostics)?;
        ensure!(!emit.emit_skipped, "TypeScript emit skipped");
        let output = output.into_inner().unwrap();
        ensure!(!output.info.is_empty(), "missing TypeScript build info");
        Ok(output)
    })();
    // SAFETY: this one-shot program was never shared or updated. All compiler
    // work is joined and only owned strings escape, including on diagnostics.
    unsafe { compiler::free_unshared_program(program) };
    result
}

// Explicit tool actions need tsc's CLI parsing and real project filesystem.
// They run in a fresh Anvix process, keeping CLI globals out of the daemon.
pub fn driver(args: Vec<String>) -> Result<()> {
    use tsrs_execute::{execute, tsc};
    let sys = Box::leak(Box::new(driver::Driver::new()?));
    let result = execute::command_line(&compiler::Context::background(), sys, args);
    tsc::System::flush(sys);
    ensure!(
        matches!(result.status, tsc::ExitStatus::Success),
        "tsrs exited with status {}",
        result.status as i32
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unused_rule_files_still_receive_semantic_checks() {
        let files = Modules::from([
            ("tsconfig.json".into(), r#"{"compilerOptions":{"strict":true,"incremental":true,"tsBuildInfoFile":"anvix.tsbuildinfo","outDir":"/js"},"files":["BUILD.ts","rules/unused.ts"]}"#.into()),
            ("BUILD.ts".into(), "export {};".into()),
            ("rules/unused.ts".into(), "export const bad: number = 'bad';".into()),
        ]);
        let error = compile(files, &[], None, |_, _| {})
            .err()
            .expect("type error");
        assert!(error.to_string().contains("TS2322"), "{error}");
    }

    #[test]
    fn sdk_follows_imports_across_incremental_edits() {
        let sdk: &[(&str, &str)] = &[
            ("first.ts", "export { n } from './helper';"),
            ("helper.ts", "export const n = 1;"),
            ("second.ts", "export type N = number;"),
            ("unused.ts", "const bad: number = 'bad';"),
        ];
        let check = |script: &str, previous| {
            let files = Modules::from([
                ("tsconfig.json".into(),r#"{"compilerOptions":{"module":"esnext","moduleResolution":"bundler","strict":true,"incremental":true,"tsBuildInfoFile":"/src/anvix.tsbuildinfo","outDir":"/js","paths":{"anvix/*":["./anvix/*.ts"]}},"files":["BUILD.ts"]}"#.into()),
                ("BUILD.ts".into(),script.to_owned()),
            ]);
            compile(files, sdk, previous, |_, _| {}).unwrap()
        };
        let first = "import {n} from 'anvix/first';export const a = n;";
        let snapshot = check(first, None);
        assert!(snapshot.modules.contains_key("anvix/helper.js"));
        assert!(!snapshot.modules.contains_key("anvix/second.js"));
        let snapshot = check(
            "import type {N} from 'anvix/second';export const x:N=1;",
            Some(snapshot),
        );
        assert!(!snapshot.modules.contains_key("anvix/first.js"));
        assert!(!snapshot.modules.contains_key("anvix/helper.js"));
        let snapshot = check(first, Some(snapshot));
        assert!(snapshot.modules.contains_key("anvix/first.js"));
        assert!(snapshot.modules.contains_key("anvix/helper.js"));
    }
}
