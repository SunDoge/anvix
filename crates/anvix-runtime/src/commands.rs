//! Batch-local IDs are translated into package-local symbols before the VM exits.
use crate::utf8::Strings;
use anyhow::{Context, Result, ensure};
use lasso::{Rodeo, Spur};
use std::{collections::HashSet, sync::Arc};

#[derive(Debug)]
pub struct Command {
    pub name: String,
    pub kind: CommandKind,
    pub srcs: Vec<String>,
    pub deps: Vec<String>,
}

#[derive(Debug)]
pub enum CommandKind {
    Genrule {
        tool: Arc<str>,
        out: Arc<str>,
        args: Arc<[Spur]>,
    },
    Alias,
    Filegroup,
}

#[derive(Default, Debug)]
pub(super) struct Pool {
    pub args: Rodeo,
    templates: HashSet<Arc<[Spur]>>,
    names: HashSet<Arc<str>>,
}

impl Pool {
    fn shared(&mut self, text: &str) -> Arc<str> {
        if let Some(value) = self.names.get(text) {
            return value.clone();
        }
        let value: Arc<str> = text.into();
        self.names.insert(value.clone());
        value
    }
}

// A handle indexes an earlier packed declaration in this evaluation, never
// a JSON declaration or a serialized graph. Dictionary IDs use the low range.
const HANDLE: u32 = 1 << 31;
// Mirrors the SDK's internal TargetTag. Tags occupy the first word only,
// whereas handles are legal only in source and dependency positions.
const FILEGROUP: u32 = 0x8000_0000;
const ALIAS: u32 = 0x8000_0001;

fn references(
    ids: &[u32],
    strings: &Strings<'_>,
    arena: &[(usize, Command)],
) -> Result<Vec<String>> {
    ids.iter()
        .map(|&id| {
            if id & HANDLE == 0 {
                return strings
                    .get(id)
                    .map(str::to_owned)
                    .context("invalid reference string index");
            }
            let (_, rule) = arena
                .get((id ^ HANDLE) as usize)
                .context("invalid artifact handle")?;
            let mut label = String::with_capacity(rule.name.len() + 1);
            label.push(':');
            label.push_str(&rule.name);
            Ok(label)
        })
        .collect()
}

pub(super) fn append(
    arena: &mut Vec<(usize, Command)>,
    ordinary: usize,
    words: &[u32],
    strings: &Strings<'_>,
    pool: &mut Pool,
) -> Result<()> {
    ensure!(!words.is_empty(), "empty command batch");
    let checkpoint = arena.len();
    let result = decode(arena, ordinary, words, strings, pool);
    if result.is_err() {
        arena.truncate(checkpoint);
    }
    result
}

fn decode(
    arena: &mut Vec<(usize, Command)>,
    ordinary: usize,
    mut words: &[u32],
    strings: &Strings<'_>,
    pool: &mut Pool,
) -> Result<()> {
    let text = |id: u32| strings.get(id).context("invalid command string index");
    let mut symbols = Vec::new();
    let mut local = std::collections::HashMap::<&[u32], Arc<[Spur]>>::new();
    while !words.is_empty() {
        // A genrule starts with a dictionary index. The high bit in this
        // position selects a short record [tag, name, count, ...references].
        if words[0] & HANDLE != 0 {
            let [tag, name, count, tail @ ..] = words else {
                anyhow::bail!("truncated target header")
            };
            let (ids, tail) = tail
                .split_at_checked(*count as usize)
                .context("truncated target references")?;
            let (kind, srcs, deps) = match *tag {
                FILEGROUP => (
                    CommandKind::Filegroup,
                    references(ids, strings, arena)?,
                    vec![],
                ),
                ALIAS if ids.len() == 1 => {
                    (CommandKind::Alias, vec![], references(ids, strings, arena)?)
                }
                _ => anyhow::bail!("invalid target tag or arity"),
            };
            arena.push((
                ordinary + arena.len(),
                Command {
                    name: text(*name)?.to_owned(),
                    kind,
                    srcs,
                    deps,
                },
            ));
            words = tail;
            continue;
        }
        let [name, tool, out, argc, nsrc, ndep, tail @ ..] = words else {
            anyhow::bail!("truncated command header")
        };
        let (args, tail) = tail
            .split_at_checked(*argc as usize)
            .context("truncated arguments")?;
        let (srcs, tail) = tail
            .split_at_checked(*nsrc as usize)
            .context("truncated sources")?;
        let (deps, tail) = tail
            .split_at_checked(*ndep as usize)
            .context("truncated dependencies")?;
        // Compare dictionary indices first. Repeated templates need no
        // string hashing, and identical templates in later batches share IDs.
        let args = if let Some(shared) = local.get(args) {
            shared.clone()
        } else {
            symbols.clear();
            for &id in args {
                symbols.push(pool.args.get_or_intern(text(id)?));
            }
            let shared = if let Some(existing) = pool.templates.get(symbols.as_slice()) {
                existing.clone()
            } else {
                let shared: Arc<[Spur]> = symbols.as_slice().into();
                pool.templates.insert(shared.clone());
                shared
            };
            local.insert(args, shared.clone());
            shared
        };
        arena.push((
            ordinary + arena.len(),
            Command {
                name: text(*name)?.to_owned(),
                kind: CommandKind::Genrule {
                    tool: pool.shared(text(*tool)?),
                    out: pool.shared(text(*out)?),
                    args,
                },
                srcs: references(srcs, strings, arena)?,
                deps: references(deps, strings, arena)?,
            },
        ));
        words = tail;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utf8::Dictionary;

    #[test]
    fn rejects_invalid_counts_and_ids_before_reading() {
        let strings = Strings::Converted(Dictionary::from_strings(&["x"]));
        for input in [
            &[0, 0][..],
            &[FILEGROUP, 0],
            &[FILEGROUP, 0, 1],
            &[FILEGROUP, 0, 1, HANDLE],
            &[ALIAS, 0, 0],
            &[ALIAS, 0, 2, 0, 0],
            &[ALIAS + 1, 0, 0],
            &[0, 0, 0, u32::MAX, 0, 0],
            &[0, 0, 0, 0, 1, 0],
            &[0, 0, 0, 0, 0, 1],
            &[0, 1, 0, 0, 0, 0],
            &[0, 0, 0, 1, 0, 0, 1],
        ] {
            assert!(append(&mut Vec::new(), 0, input, &strings, &mut Pool::default()).is_err());
        }
    }

    #[test]
    fn repeated_argument_slices_share_owned_storage() {
        let mut pool = Pool::default();
        let mut arena = Vec::new();
        append(
            &mut arena,
            0,
            &[0, 1, 2, 1, 0, 0, 3, 2, 1, 0, 1, 0, 0, 3],
            &Strings::Converted(Dictionary::from_strings(&["a", "cp", "b", "{out}"])),
            &mut pool,
        )
        .unwrap();
        append(
            &mut arena,
            1,
            &[1, 2, 3, 1, 0, 0, 0],
            &Strings::Converted(Dictionary::from_strings(&["{out}", "a", "cp", "b"])),
            &mut pool,
        )
        .unwrap();
        let mut it = arena.iter().map(|(_, cmd)| {
            let CommandKind::Genrule { args, tool, .. } = &cmd.kind else {
                panic!("expected genrule")
            };
            (args, tool)
        });
        let (args, tool) = it.next().unwrap();
        for (more, other) in it {
            assert!(Arc::ptr_eq(args, more));
            assert!(Arc::ptr_eq(tool, other));
        }
        let resolver = pool.args.into_resolver();
        assert_eq!(resolver.resolve(&args[0]), "{out}");
    }

    #[test]
    fn handles_span_batches_but_cannot_point_forward_or_escape_an_evaluation() {
        let mut pool = Pool::default();
        let mut arena = Vec::new();
        let dict = Strings::Converted(Dictionary::from_strings(&[
            "中文", "tool", "out", ":literal",
        ]));
        let first = [0, 1, 2, 0, 0, 0];
        let next = [1, 1, 2, 0, 1, 2, HANDLE, 3, HANDLE];
        assert!(append(&mut arena, 0, &next, &dict, &mut pool).is_err());
        let mut bad = first.to_vec();
        bad.extend([1, 1, 2, 0, 1, 0, HANDLE + 1]);
        assert!(append(&mut arena, 0, &bad, &dict, &mut pool).is_err());
        assert!(arena.is_empty());
        append(&mut arena, 0, &first, &dict, &mut pool).unwrap();
        append(&mut arena, 2, &next, &dict, &mut pool).unwrap();
        assert_eq!(arena[1].0, 3);
        assert_eq!(arena[1].1.srcs, [":中文"]);
        assert_eq!(arena[1].1.deps, [":literal", ":中文"]);
    }
}
