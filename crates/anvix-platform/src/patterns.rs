//! Keep glob's grammar and Unicode semantics. Compile common literal, *
//! and ** patterns as a set. Unusual patterns and dot paths use the exact
//! matcher, compiled once alongside the set.
use anyhow::Result;
use glob::{MatchOptions, Pattern};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::path::Path;

pub fn validate(pattern: &str) -> Result<()> {
    Pattern::new(pattern)?;
    Ok(())
}

pub struct Patterns {
    set: GlobSet,
    exact: Vec<Pattern>,
    options: MatchOptions,
    fallback: usize,
}

impl Patterns {
    pub fn paths(raw: &[String]) -> Result<Self> {
        for s in raw {
            super::files::safe(s)?;
        }
        Self::compile(
            raw,
            MatchOptions {
                case_sensitive: true,
                require_literal_separator: true,
                require_literal_leading_dot: true,
            },
        )
    }

    // Remote script output validation historically uses glob's Default
    // (ASCII case-insensitive, leading dots allowed), with literal separators.
    pub fn remote_outputs(raw: &[String]) -> Result<Self> {
        Self::compile(
            raw,
            MatchOptions {
                require_literal_separator: true,
                ..Default::default()
            },
        )
    }

    pub fn names(raw: &[String], case_sensitive: bool) -> Result<Self> {
        Self::compile(
            raw,
            MatchOptions {
                case_sensitive,
                ..MatchOptions::new()
            },
        )
    }

    fn compile(raw: &[String], options: MatchOptions) -> Result<Self> {
        let mut builder = GlobSetBuilder::new();
        let mut exact = Vec::new();
        let mut common = Vec::new();
        for s in raw {
            let pattern = Pattern::new(s)?;
            if s.contains(['?', '[', ']', '{', '}', '\\'])
                || s.contains("**/**")
                || s.ends_with("**/")
            {
                exact.push(pattern);
            } else {
                builder.add(
                    GlobBuilder::new(s)
                        .case_insensitive(!options.case_sensitive)
                        .literal_separator(options.require_literal_separator)
                        .backslash_escape(false)
                        .build()?,
                );
                common.push(pattern);
            }
        }
        let fallback = exact.len();
        exact.extend(common);
        Ok(Self {
            set: builder.build()?,
            exact,
            options,
            fallback,
        })
    }

    pub fn matches(&self, path: &Path) -> bool {
        if self.exact.is_empty() {
            return false;
        }
        let Some(s) = path.to_str() else { return false };
        let slow = (self.options.require_literal_leading_dot
            && (s.starts_with('.') || s.contains("/.") || cfg!(windows) && s.contains("\\.")))
            || (!self.options.case_sensitive && !s.is_ascii());
        let patterns = if slow {
            &self.exact[..]
        } else {
            if self.set.is_match(path) {
                return true;
            }
            &self.exact[..self.fallback]
        };
        patterns.iter().any(|p| p.matches_with(s, self.options))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_output_policy_preserves_separator_case_and_dot_rules() {
        let set = Patterns::remote_outputs(&["dist/*.js".into()]).unwrap();
        assert!(set.matches(Path::new("DIST/.main.JS")));
        assert!(!set.matches(Path::new("dist/sub/main.js")));
    }

    #[test]
    fn matches_original_grammar() {
        for raw in [
            "**",
            "*",
            "src/**",
            "src/*",
            "src/**/*.rs",
            "**/a.rs",
            "**/*.rs",
            "**/.env",
            "**/**/a.rs",
            "src/.cache/**",
            "*.DLL",
            "?",
            "[!a]",
            "{a,b}",
            "a\\b",
            "**/.*",
        ] {
            for (names, sensitive) in [(false, true), (true, true), (true, false)] {
                let items = [raw.to_owned()];
                let set = if names {
                    Patterns::names(&items, sensitive)
                } else {
                    Patterns::paths(&items)
                }
                .unwrap();
                let pattern = Pattern::new(raw).unwrap();
                for path in [
                    "a.rs",
                    "src",
                    "src/a.rs",
                    "src/foo/a.rs",
                    "src/.cache/a.rs",
                    "src/.env",
                    ".env",
                    "a.dll",
                    "a.DLL",
                    "中",
                    "{a,b}",
                    "a\\b",
                    "src/中.rs",
                    "foo/.hidden/a.rs",
                    "a",
                    "b",
                ] {
                    assert_eq!(
                        set.matches(Path::new(path)),
                        pattern.matches_with(path, set.options),
                        "{raw} vs {path}, {names} {sensitive}"
                    );
                }
            }
        }
        assert!(Patterns::paths(&["a**b".into()]).is_err());
    }
}
