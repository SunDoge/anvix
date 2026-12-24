pub const LEGACY: &str = include_str!("../../../sdk/legacy.ts");
pub const CARGO_DECLARATIONS: &str = include_str!("../../../sdk.d.ts");
pub const TEMPLATE: &str = include_str!("../../../template.json");

macro_rules! modules {
    ($($file:literal),+ $(,)?) => {
        pub const MODULES: &[(&str, &str)] = &[
            $(($file, include_str!(concat!("../../../sdk/modules/", $file))),)+
        ];
    };
}
modules!(
    "internal.ts",
    "path.ts",
    "semver.ts",
    "toml.ts",
    "json.ts",
    "hash.ts",
    "core.ts",
    "test.ts",
    "testing.ts",
    "config.ts",
    "tools.ts",
    "workspace.ts",
    "npm.ts",
    "scripts.ts",
    "unsafe.ts",
    "native.ts",
    "cc.ts",
    "docker.ts",
    "cargo.ts",
    "tyle.ts",
    "uv.ts",
    "zig.ts",
    "dart.ts",
    "dotnet.ts",
    "java.ts",
    "proto.ts",
    "platform.ts",
    "package.ts",
    "signing.ts",
    "rust.ts",
    "go.ts",
    "lisette.ts",
    "git.ts",
    "http.ts",
    "external.ts",
    "bun.ts",
    "python.ts",
    "yq.ts",
    "toolchain.ts",
    "mise.ts",
    "system.ts",
    "systemd.ts",
    "launchd.ts",
    "windows.ts",
    "xml.ts",
    "rustup.ts",
    "compression/zstd.ts",
    "cache/http.ts",
    "cache/s3.ts",
    "cache/reapi.ts",
    "providers/archive.ts",
    "providers/bazel.ts"
);
