//! The SDK and user modules consume the same normalized target description.
use crate::Configuration;
use rquickjs::{Ctx, Object, Result};
use target_lexicon::{Environment, HOST, OperatingSystem as Os, Triple};

pub fn describe_target<'js>(ctx: Ctx<'js>, triple: String) -> Result<Object<'js>> {
    triple
        .parse::<Triple>()
        .map_err(|_| rquickjs::Exception::throw_message(&ctx, "Invalid target triple"))?;
    describe(&ctx, &triple)
}

/// OS, architecture and ABI shared by both build frontends.
pub fn target_parts(triple: &str) -> (&'static str, &str, String) {
    let parsed = triple
        .parse::<Triple>()
        .unwrap_or_else(|_| Triple::unknown());
    let os = match (parsed.operating_system, parsed.environment) {
        (_, Environment::Android | Environment::Androideabi) => "android",
        (Os::Darwin(_) | Os::MacOSX(_), _) => "macos",
        (Os::IOS(_), _) => "ios",
        (Os::Wasi | Os::WasiP1 | Os::WasiP2, _) => "wasi",
        (Os::Linux, _) => "linux",
        (Os::Windows, _) => "windows",
        (Os::Freebsd, _) => "freebsd",
        (Os::Openbsd, _) => "openbsd",
        (Os::Netbsd, _) => "netbsd",
        (Os::None_, _) => "none",
        (Os::Emscripten, _) => "emscripten",
        _ => "unknown",
    };
    (
        os,
        triple.split('-').next().unwrap_or("unknown"),
        parsed.environment.to_string(),
    )
}

fn describe<'js>(ctx: &Ctx<'js>, triple: &str) -> Result<Object<'js>> {
    let (os, arch, abi) = target_parts(triple);
    let platform = Object::new(ctx.clone())?;
    platform.set("os", os)?;
    platform.set("arch", arch)?;
    platform.set("abi", abi)?;
    platform.set("triple", triple)?;
    Ok(platform)
}

pub fn context<'js>(
    ctx: &Ctx<'js>,
    config: Configuration<'_>,
    package: &str,
) -> Result<Object<'js>> {
    let context = Object::new(ctx.clone())?;
    let host = describe(ctx, &HOST.to_string())?;
    let target = match config.target {
        Some(triple) => describe(ctx, triple)?,
        None => host.clone(),
    };
    let settings = Object::new(ctx.clone())?;
    settings.set("profile", if config.release { "release" } else { "debug" })?;
    settings.set("cross", config.target.is_some())?;
    settings.set("zig", config.zig)?;
    settings.set("package", package)?;
    context.set("host", host)?;
    context.set("target", target)?;
    context.set("config", settings)?;
    Ok(context)
}
