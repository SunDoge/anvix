//! Borrow flat ASCII strings for the duration of a callback. For Unicode
//! batches decode UTF-16 into a shared Rust scratch buffer.
use rquickjs::{Array, Error, Exception, Result, qjs};
use std::ptr::NonNull;

struct Utf16<'js> {
    value: rquickjs::String<'js>,
    ptr: NonNull<u16>,
}

impl Drop for Utf16<'_> {
    fn drop(&mut self) {
        // SAFETY: the value keeps the originating context alive. Each
        // successful JS_ToCStringLenUTF16 has exactly one matching release.
        unsafe { qjs::JS_FreeCStringUTF16(self.value.ctx().as_raw().as_ptr(), self.ptr.as_ptr()) }
    }
}

pub(super) fn append(dst: &mut String, value: rquickjs::String<'_>) -> Result<()> {
    let ctx = value.ctx().as_raw().as_ptr();
    let mut len = 0;
    // SAFETY: value is a live string belonging to ctx, len is writable.
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(ctx, &mut len, value.as_raw()) };
    let ptr = NonNull::new(ptr.cast_mut()).ok_or(Error::Exception)?;
    let text = Utf16 { value, ptr };
    // SAFETY: QuickJS returns len native-endian u16s, valid until text is
    // dropped. The VM limits strings to fewer than 2^30 code units.
    let units = unsafe { std::slice::from_raw_parts(text.ptr.as_ptr(), len as usize) };
    let start = dst.len();
    dst.reserve(units.len());
    for ch in char::decode_utf16(units.iter().copied()) {
        match ch {
            Ok(ch) => dst.push(ch),
            Err(_) => {
                dst.truncate(start);
                return Err(Exception::throw_type(
                    text.value.ctx(),
                    "unpaired UTF-16 surrogate in declaration",
                ));
            }
        }
    }
    Ok(())
}

// The SDK hint is only an optimization. CString<Utf8> validates the
// actual bytes even if the caller misclassifies a batch.
pub(super) enum Strings<'js> {
    Borrowed(Vec<rquickjs::CString<'js, rquickjs::Utf8>>),
    Converted(Dictionary),
}

impl<'js> Strings<'js> {
    pub(super) fn read(array: Array<'js>, ascii: bool) -> Result<Self> {
        if ascii {
            Ok(Self::Borrowed(array.iter().collect::<Result<_>>()?))
        } else {
            Ok(Self::Converted(Dictionary::read(array)?))
        }
    }

    pub(super) fn get(&self, id: u32) -> Option<&str> {
        match self {
            Self::Borrowed(values) => values.get(id as usize).map(|s| s.as_str()),
            Self::Converted(values) => values.get(id),
        }
    }
}

#[derive(Default)]
pub(super) struct Dictionary {
    data: String,
    offsets: Vec<usize>,
}

impl Dictionary {
    pub(super) fn read(array: Array<'_>) -> Result<Self> {
        let mut dictionary = Self {
            data: String::new(),
            offsets: Vec::with_capacity(array.len() + 1),
        };
        dictionary.offsets.push(0);
        for value in array.iter::<rquickjs::String>() {
            append(&mut dictionary.data, value?)?;
            dictionary.offsets.push(dictionary.data.len());
        }
        Ok(dictionary)
    }

    pub(super) fn get(&self, id: u32) -> Option<&str> {
        let [start, end, ..] = self.offsets.get(id as usize..)? else {
            return None;
        };
        self.data.get(*start..*end)
    }

    #[cfg(test)]
    pub(super) fn from_strings(strings: &[&str]) -> Self {
        let mut dictionary = Self::default();
        dictionary.offsets.push(0);
        for s in strings {
            dictionary.data.push_str(s);
            dictionary.offsets.push(dictionary.data.len());
        }
        dictionary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rquickjs::{Context, Runtime};

    #[test]
    fn dictionary_preserves_byte_boundaries_after_vm_drop() {
        let dictionary = {
            let rt = Runtime::new().unwrap();
            let ctx = Context::full(&rt).unwrap();
            ctx.with(|ctx| {
                let strings = ctx
                    .json_parse(r#"["","a\u0000b","é","中文","\ud83e\udd80","e\u0301",""]"#)
                    .unwrap()
                    .into_array()
                    .unwrap();
                Dictionary::read(strings).unwrap()
            })
        };
        for (id, text) in ["", "a\0b", "é", "中文", "🦀", "e\u{301}", ""]
            .iter()
            .enumerate()
        {
            assert_eq!(dictionary.get(id as u32), Some(*text));
        }
        assert_eq!(dictionary.get(7), None);
        assert_eq!(dictionary.get(u32::MAX), None);
    }

    #[test]
    fn invalid_surrogates_cannot_leave_partial_utf8() {
        let rt = Runtime::new().unwrap();
        let ctx = Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            let mut dst = String::from("prefix");
            for json in [r#""partial\ud800""#, r#""\udc00""#, r#""\ud800x""#] {
                let value = ctx.json_parse(json).unwrap().into_string().unwrap();
                assert!(matches!(append(&mut dst, value), Err(Error::Exception)));
                let _ = ctx.catch();
                assert_eq!(dst, "prefix");
            }
        });
    }
}
