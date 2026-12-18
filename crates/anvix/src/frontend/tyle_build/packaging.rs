use super::*;

#[derive(Tyle)]
pub(super) struct LibraryBundle<'a> {
    pub(super) id: &'a str,
    pub(super) sdk: &'a str,
    pub(super) directory: Option<&'a str>,
    pub(super) patterns: Vec<&'a str>,
    pub(super) required: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppGroup<'a> {
    pub(super) id: &'a str,
    pub(super) directory: &'a str,
    pub(super) patterns: Vec<&'a str>,
    pub(super) required: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppPolicy<'a> {
    pub(super) os: &'static str,
    pub(super) executable: &'a str,
    pub(super) groups: Vec<AppGroup<'a>>,
    pub(super) system: Vec<&'a str>,
    pub(super) exclude: Vec<&'a str>,
    pub(super) strict: bool,
    pub(super) pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) max_glibc: Option<&'a str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Layout<'a> {
    format: &'a str,
    arch: &'a str,
    paths: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tree_prefix: Option<&'a str>,
    #[serde(flatten)]
    metadata: Metadata<'a>,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum Metadata<'a> {
    Archive {
        #[serde(skip_serializing_if = "Option::is_none")]
        prefix: Option<&'a str>,
    },
    Deb {
        package: &'a str,
        version: &'a str,
        maintainer: &'a str,
        description: &'a str,
        depends: Vec<&'a str>,
    },
}

pub(super) struct Package<'a> {
    pub(super) name: &'a str,
    pub(super) out: &'a str,
    pub(super) format: &'a str,
    pub(super) files: Vec<ArchiveFile<'a>>,
    pub(super) tree: Option<&'a str>,
    pub(super) tree_prefix: Option<&'a str>,
    pub(super) metadata: Metadata<'a>,
}

impl<'a> Package<'a> {
    pub(super) fn lower(mut self, arch: &str) -> Result<RuleParts<'a>> {
        ensure!(
            !self.out.contains(['/', '\\', '\r', '\n'])
                && self.out.ends_with(&format!(".{}", self.format)),
            "expected a .{} package filename",
            self.format
        );
        ensure!(
            !self.files.is_empty() || self.tree.is_some(),
            "empty package {}",
            self.name
        );
        ensure!(
            self.tree_prefix.is_none() || self.tree.is_some(),
            "tree_prefix requires a tree"
        );
        self.files.sort_by(|a, b| a.path.cmp(b.path));
        ensure!(
            !self.files.windows(2).any(|w| w[0].path == w[1].path),
            "duplicate archive path in {}",
            self.name
        );
        let (paths, mut srcs): (Vec<_>, Vec<_>) = self
            .files
            .into_iter()
            .map(|file| (file.path, file.source.to_owned()))
            .unzip();
        srcs.extend(self.tree.map(str::to_owned));
        let spec = serde_json::to_string(&Layout {
            format: self.format,
            arch,
            paths,
            tree_prefix: self.tree_prefix,
            metadata: self.metadata,
        })?;
        Ok((
            self.name,
            srcs,
            vec![],
            Kind::Genrule {
                tool: archive::TOOL.into(),
                args: vec![spec].into(),
                out: self.out.into(),
                env: Default::default(),
                publish: vec![],
                package: false,
            },
        ))
    }
}
