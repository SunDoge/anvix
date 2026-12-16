//! Symbols belong to one package evaluation. Only text may cross package,
//! cache, and process boundaries.
use super::*;
use lasso::{RodeoResolver, Spur};
use std::borrow::Cow;

#[derive(Clone, Allocative, Deserialize)]
#[serde(from = "Vec<String>")]
pub enum Arguments {
    Plain(Arc<Vec<String>>),
    Packed {
        #[allocative(skip)]
        ids: Arc<[Spur]>,
        #[allocative(skip)]
        strings: Arc<RodeoResolver>,
    },
}

impl From<Vec<String>> for Arguments {
    fn from(args: Vec<String>) -> Self {
        Self::Plain(Arc::new(args))
    }
}

impl Arguments {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        let len = match self {
            Self::Plain(v) => v.len(),
            Self::Packed { ids, .. } => ids.len(),
        };
        (0..len).map(|i| match self {
            Self::Plain(args) => args[i].as_str(),
            Self::Packed { ids, strings } => strings.resolve(&ids[i]),
        })
    }

    // Packaging providers accept &[String]. Ordinary commands can expand
    // placeholders directly from borrowed &str values.
    pub fn strings(&self) -> Cow<'_, [String]> {
        match self {
            Self::Plain(args) => Cow::Borrowed(args.as_slice()),
            Self::Packed { .. } => Cow::Owned(self.iter().map(str::to_owned).collect()),
        }
    }
}

impl std::fmt::Debug for Arguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for Arguments {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Packed { ids: a, strings: x }, Self::Packed { ids: b, strings: y })
                if Arc::ptr_eq(x, y) =>
            {
                Arc::ptr_eq(a, b) || a == b
            }
            _ => self.iter().eq(other.iter()),
        }
    }
}
impl Eq for Arguments {}

impl Serialize for Arguments {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(prefix: &str, value: &str) -> Arguments {
        let mut pool = Rodeo::default();
        pool.get_or_intern(prefix);
        let id = pool.get_or_intern(value);
        Arguments::Packed {
            ids: Arc::from([id]),
            strings: Arc::new(pool.into_resolver()),
        }
    }

    #[test]
    fn identities_and_serialization_use_text_across_packages() {
        let first = packed("a", "a");
        let reordered = packed("b", "a");
        let different = packed("b", "b");
        let plain = Arguments::from(vec!["a".to_owned()]);
        assert_eq!(first, reordered);
        assert_eq!(first, plain);
        assert_ne!(first, different);
        assert_eq!(serde_json::to_string(&first).unwrap(), r#"["a"]"#);
        assert_eq!(
            postcard::to_stdvec(&reordered).unwrap(),
            postcard::to_stdvec(&plain).unwrap()
        );
    }
}
