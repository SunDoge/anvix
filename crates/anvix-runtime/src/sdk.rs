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
    "cc.ts",
    "cargo.ts",
    "uv.ts",
    "tools.ts",
    "scripts.ts",
    "workspace.ts",
);

pub const CARGO_DECLARATIONS: &str = include_str!("../../../sdk.d.ts");
pub const TEMPLATE: &str = include_str!("../../../template.json");
