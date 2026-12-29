//! Resolve the caller's input before changing directories or contacting the worker.
use anyhow::{Context, Result, ensure};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, Read},
    rc::Rc,
};

const LIMIT: usize = 1 << 20;
thread_local! {
    // Analysis is synchronous. Each daemon request enters its own scope.
    static CURRENT: RefCell<Option<Rc<str>>> = const { RefCell::new(None) };
}

pub struct Scope(Option<Rc<str>>);

impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

pub fn enter(json: Option<&str>) -> Scope {
    Scope(CURRENT.replace(json.map(Rc::from)))
}

pub fn json() -> String {
    CURRENT.with_borrow(|s| s.as_deref().unwrap_or("{}").to_owned())
}

fn read(reader: impl Read) -> Result<String> {
    let mut data = String::new();
    reader
        .take((LIMIT + 1) as u64)
        .read_to_string(&mut data)
        .context("reading UTF-8 --input")?;
    Ok(data)
}

pub fn load(arg: Option<&str>) -> Result<Scope> {
    let Some(arg) = arg else {
        return Ok(enter(None));
    };
    let text = if arg == "-" {
        read(io::stdin().lock())?
    } else if let Some(path) = arg.strip_prefix('@') {
        ensure!(!path.is_empty(), "--input @ requires a file path");
        read(File::open(path).with_context(|| format!("opening --input file {path}"))?)?
    } else {
        arg.to_owned()
    };
    ensure!(text.len() <= LIMIT, "--input exceeds 1 MiB");
    let value: serde_json::Value = serde_json::from_str(&text).context("invalid --input JSON")?;
    ensure!(value.is_object(), "--input must be a JSON object");
    Ok(enter(Some(&text)))
}
