use anyhow::{Result, ensure};
use relative_path::RelativePath;
use rquickjs::{
    Array, CatchResultExt, Ctx, Exception, Function, IntoJs, Object, Result as JsResult, Value,
    function::Rest, object::Property,
};
use semver::{Version, VersionReq};
use std::{fs::File, io::Read, path::Path};

type Track = fn(Option<&Path>);

fn relative_path(s: &str) -> Result<&RelativePath> {
    ensure!(
        !s.starts_with('/') && !s.contains(['\\', ':', '\0']),
        "expected a relative path with forward slashes: {s}"
    );
    Ok(RelativePath::new(s))
}

fn display(path: &RelativePath) -> String {
    if path.as_str().is_empty() {
        ".".into()
    } else {
        path.to_string()
    }
}

fn read(package: &Path, name: &str, track: Track) -> Result<String> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let normalized = relative_path(name)?.normalize();
    crate::files::safe(normalized.as_str())?;
    let path = package.join(normalized.as_str());
    track(Some(&path));
    let root = Path::new(".").join(package).canonicalize()?;
    let resolved = path.canonicalize()?;
    ensure!(resolved.starts_with(root), "file is outside the package");
    let metadata = resolved.metadata()?;
    ensure!(metadata.is_file(), "expected a regular file");
    ensure!(metadata.len() <= LIMIT, "file exceeds 8 MiB");
    let mut text = String::new();
    File::open(resolved)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    track(Some(&path));
    ensure!(text.len() as u64 <= LIMIT, "file exceeds 8 MiB");
    Ok(text)
}

fn convert<'js>(ctx: &Ctx<'js>, v: toml::Value) -> JsResult<Value<'js>> {
    use toml::Value as T;
    match v {
        T::String(s) => s.into_js(ctx),
        T::Datetime(d) => d.to_string().into_js(ctx),
        T::Integer(i) if i.unsigned_abs() > 9_007_199_254_740_991 => Err(Exception::throw_range(
            ctx,
            "TOML integer exceeds Number safe range",
        )),
        T::Integer(i) => i.into_js(ctx),
        T::Float(f) => f.into_js(ctx),
        T::Boolean(b) => b.into_js(ctx),
        T::Array(items) => {
            let array = Array::new(ctx.clone())?;
            for (index, item) in items.into_iter().enumerate() {
                array.set(index, convert(ctx, item)?)?;
            }
            Ok(array.into_value())
        }
        T::Table(table) => {
            let obj = Object::new(ctx.clone())?;
            for (key, item) in table {
                obj.prop(
                    key,
                    Property::from(convert(ctx, item)?)
                        .enumerable()
                        .writable()
                        .configurable(),
                )?;
            }
            Ok(obj.into_value())
        }
    }
}

pub(super) fn bindings<'js>(ctx: &Ctx<'js>, package: &Path, track: Track) -> JsResult<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    for api in ["readJson", "readToml"] {
        let package = package.to_owned();
        let reader = Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| {
            let fail = |error: &dyn std::fmt::Display| {
                Exception::throw_message(&ctx, &format!("{api}({name}): {error}"))
            };
            let text = read(&package, &name, track).map_err(|e| {
                // A caught I/O error may itself affect the graph.
                track(None);
                fail(&e)
            })?;
            if api == "readJson" {
                ctx.json_parse(text).catch(&ctx).map_err(|e| fail(&e))
            } else {
                let table = toml::from_str::<toml::Table>(&text).map_err(|e| fail(&e.message()))?;
                convert(&ctx, toml::Value::Table(table))
            }
        })?;
        obj.set(api, reader)?;
    }
    macro_rules! bind {
        ($name:literal, |$($arg:ident:$ty:ty),*| $body:expr) => {
            obj.set(
                $name,
                Function::new(ctx.clone(), |ctx: Ctx<'js>, $($arg: $ty),*| {
                    (|| -> Result<_> { Ok($body) })()
                        .map_err(|e| Exception::throw_message(&ctx, &format!("{}: {e}", $name)))
                })?,
            )?;
        };
    }
    bind!("join", |parts: Rest<String>| {
        for part in &parts.0 {
            relative_path(part)?;
        }
        display(&RelativePath::new(&parts.0.join("/")).normalize())
    });
    bind!("normalize", |s: String| display(
        &relative_path(&s)?.normalize()
    ));
    bind!("dirname", |s: String| relative_path(&s)?
        .parent()
        .map(display)
        .unwrap_or_else(|| ".".into()));
    bind!("basename", |s: String| relative_path(&s)?
        .file_name()
        .unwrap_or_default()
        .to_owned());
    bind!("extname", |s: String| relative_path(&s)?
        .extension()
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default());
    bind!("relative", |a: String, b: String| display(
        &relative_path(&a)?.relative(relative_path(&b)?)
    ));
    bind!(
        "compare",
        |a: String, b: String| Version::parse(&a)?.cmp_precedence(&Version::parse(&b)?) as i32
    );
    bind!("satisfies", |s: String, req: String| {
        VersionReq::parse(&req)?.matches(&Version::parse(&s)?)
    });
    obj.set(
        "blake3",
        Function::new(ctx.clone(), |s: rquickjs::CString<'js, rquickjs::Utf8>| {
            blake3::hash(s.as_bytes()).to_hex().to_string()
        })?,
    )?;
    Ok(obj)
}
