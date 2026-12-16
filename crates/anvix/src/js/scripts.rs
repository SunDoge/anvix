//! A deliberately small, opt-in subset of package scripts. Analysis never
//! starts a shell, resolves executables or installs dependencies.
use super::*;

fn chain(text: &str) -> Result<Vec<Vec<String>>> {
    let mut commands = Vec::new();
    let mut add = |part: &str| -> Result<()> {
        let args = shlex::split(part).context("invalid shell quoting")?;
        let tool = args
            .first()
            .filter(|s| !s.is_empty())
            .context("empty command")?;
        ensure!(
            !tool.contains('=')
                && !matches!(
                    tool.as_str(),
                    "cd" | "export"
                        | "unset"
                        | "source"
                        | "."
                        | "eval"
                        | "exec"
                        | "exit"
                        | "set"
                        | "trap"
                        | "return"
                        | "umask"
                        | "alias"
                        | "if"
                        | "for"
                        | "while"
                        | "case"
                ),
            "unsupported shell command {tool}"
        );
        commands.push(args);
        Ok(())
    };
    let mut chars = text.char_indices().peekable();
    let mut quote = None;
    let mut start = 0;
    while let Some((i, ch)) = chars.next() {
        match ch {
            '\0' | '\n' | '\r' => bail!("unsupported multiline or NUL script"),
            c if quote == Some(c) => quote = None,
            _ if quote == Some('\'') => (),
            '\\' => {
                let (_, next) = chars.next().context("unfinished escape")?;
                ensure!(
                    !matches!(next, '\n' | '\r' | '\0'),
                    "unsupported escaped newline or NUL"
                );
            }
            '$' | '`' => bail!("unsupported shell expansion"),
            _ if quote.is_some() => (),
            '\'' | '"' => quote = Some(ch),
            '&' if chars.next_if(|(_, c)| *c == '&').is_some() => {
                add(&text[start..i])?;
                start = i + 2;
            }
            '&' | '|' | ';' | '<' | '>' | '(' | ')' | '*' | '?' | '[' | ']' | '{' | '}' | '#'
            | '~' | '!' => bail!("unsupported shell syntax {ch}"),
            _ => (),
        }
    }
    ensure!(quote.is_none(), "unterminated quote");
    add(&text[start..])?;
    Ok(commands)
}

pub(super) fn parse(scripts: &BTreeMap<String, String>, name: &str) -> Result<Vec<Vec<String>>> {
    fn visit<'a>(
        scripts: &'a BTreeMap<String, String>,
        name: &'a str,
        active: &mut Vec<&'a str>,
        commands: &mut Vec<Vec<String>>,
        budget: &mut usize,
    ) -> Result<()> {
        ensure!(
            !active.contains(&name),
            "script cycle: {} -> {name}",
            active.join(" -> ")
        );
        ensure!(active.len() < 64, "script nesting limit exceeded");
        let text = scripts
            .get(name)
            .with_context(|| format!("missing package.json script {name}"))?;
        *budget = budget
            .checked_sub(text.len() + 1)
            .context("expanded script is too large")?;
        for prefix in ["pre", "post"] {
            ensure!(
                !scripts.contains_key(&format!("{prefix}{name}")),
                "{name} has a {prefix} hook"
            );
        }
        active.push(name);
        for args in chain(text)? {
            if matches!(args[0].as_str(), "bun" | "npm" | "pnpm" | "yarn")
                && args
                    .get(1)
                    .is_some_and(|arg| matches!(arg.as_str(), "run" | "run-script"))
            {
                ensure!(
                    args.len() == 3 && !args[2].starts_with('-'),
                    "unsupported nested run arguments"
                );
                let (nested, _) = scripts
                    .get_key_value(&args[2])
                    .with_context(|| format!("missing package.json script {}", args[2]))?;
                visit(scripts, nested, active, commands, budget)?;
            } else {
                commands.push(args);
            }
        }
        active.pop();
        Ok(())
    }
    let mut commands = vec![];
    let mut budget = 1024 * 1024;
    visit(scripts, name, &mut vec![], &mut commands, &mut budget)?;
    Ok(commands)
}

pub(super) fn execute(
    commands: &[Vec<String>],
    pkg: &Path,
    exe: &Path,
    manager: Manager,
) -> Result<()> {
    let root = env::current_dir()?;
    let dir = root.join(pkg);
    let paths = dir
        .ancestors()
        .take_while(|p| p.starts_with(&root))
        .map(|p| p.join("node_modules/.bin"));
    let search = env::join_paths(paths.chain(env::split_paths(&workspace::tool_path(exe)?)))?;
    for args in commands {
        let program = if args[0] == manager.as_str() {
            exe
        } else {
            Path::new(&args[0])
        };
        let mut cmd = Command::new(program);
        cmd.current_dir(pkg).env("PATH", &search).args(&args[1..]);
        run(&mut cmd)?;
    }
    Ok(())
}
