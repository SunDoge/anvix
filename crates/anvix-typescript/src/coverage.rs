//! Instrument function entry in checked ESM. Never modify the cached compiler
//! output or inject counters into the TS sources seen by the type checker.
use anyhow::{Context, Result, ensure};
use tsrs_ast::{Kind, Node};
use tsrs_core::P;

pub fn instrument(path: &str, source: &mut String) -> Result<usize> {
    let region = tsrs_core::arena::Region::new(64 << 10);
    let _scope = region.enter();
    let file = tsrs_parser::parse_source_file(
        tsrs_ast::SourceFileParseOptions {
            file_name: format!("/js/{path}"),
            ..Default::default()
        },
        source,
        tsrs_core::ScriptKind::JS,
    );
    let mut edits = vec![];
    let mut count = 0;
    let mut ident = "__anvixHit".to_owned();
    while source.contains(&ident) {
        ident.push('_');
    }
    let mut stack = vec![file.as_node()];
    while let Some(node) = stack.pop() {
        node.for_each_child(&mut |child: P<Node>| {
            stack.push(child);
            false
        });
        if !tsrs_ast::is_function_like_declaration(node) {
            continue;
        }
        let Some(body) = node.body() else { continue };
        let call = format!("{ident}({}, {count})", serde_json::to_string(path)?);
        count += 1;
        if body.kind() == Kind::Block {
            let pos = body
                .as_block()
                .statements
                .pos()
                .source_offset()
                .context("missing body position")? as usize;
            ensure!(
                source.get(..pos).is_some_and(|s| s.ends_with('{')),
                "unexpected block position in {path}"
            );
            edits.push((pos, format!("{call};")));
        } else {
            edits.push((
                body.pos()
                    .source_offset()
                    .context("missing body position")? as usize,
                format!("({call},"),
            ));
            edits.push((
                body.end()
                    .source_offset()
                    .context("missing body position")? as usize,
                ")".into(),
            ));
        }
    }
    if count > 0 {
        edits.sort_by_key(|e| e.0);
        let mut text = String::with_capacity(source.len() + count * 24);
        let mut last = 0;
        for (pos, edit) in edits {
            ensure!(
                source.is_char_boundary(pos),
                "invalid function position in {path}"
            );
            text.push_str(&source[last..pos]);
            text.push_str(&edit);
            last = pos;
        }
        text.push_str(&source[last..]);
        text.push_str(&format!(
            "\nimport {{recordHit as {ident}}} from \"anvix/test\";\n"
        ));
        *source = text;
    }
    Ok(count)
}
