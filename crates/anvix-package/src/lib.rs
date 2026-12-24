//! Package and inspect target binaries without invoking them. The host
//! supplies a command runner to enforce its own resource and logging policy.
pub mod archive;
pub mod runtime;

pub type Run = fn(&mut std::process::Command) -> anyhow::Result<()>;
pub mod size;
