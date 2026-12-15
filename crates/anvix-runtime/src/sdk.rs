// The editor opens individual sources. QuickJS and init use the same rules
// as one global script, with no runtime imports or filesystem dependency.
macro_rules! rules {
    ($($file:literal),+ $(,)?) => {
        pub const RULES: &str = concat!($(include_str!(concat!("../../../sdk/", $file)), "\n",)+);
        pub const SOURCES: &[(&str, &str)] = &[
            $((concat!("sdk/", $file), include_str!(concat!("../../../sdk/", $file))),)+
        ];
    };
}

rules!(
    "core.ts",
    "config.ts",
    "cc.ts",
    "cargo.ts",
    "uv.ts",
    "tools.ts",
    "lisette.ts",
    "scripts.ts",
    "workspace.ts",
);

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
    "cc.ts",
    "cargo.ts",
    "uv.ts",
    "zig.ts",
    "dart.ts",
    "dotnet.ts",
    "java.ts",
    "proto.ts",
    "package.ts",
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
    "rustup.ts",
    "compression/zstd.ts",
    "cache/http.ts",
    "cache/s3.ts",
    "cache/reapi.ts",
    "providers/archive.ts",
    "providers/bazel.ts"
);
