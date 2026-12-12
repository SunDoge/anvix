use rquickjs::{Context, Function, Runtime};
unsafe extern "C" {
    fn luma(p: *const u8, n: usize) -> i32;
}
fn main() -> rquickjs::Result<()> {
    let frames = include_bytes!(env!("FRAMES"));
    assert_eq!(frames.len(), 3 * 1024);
    let rt = Runtime::new()?;
    Context::full(&rt)?.with(|ctx| {
        let overlay: Function = ctx.eval(include_str!(env!("SCRIPT")))?;
        for (i, p) in frames.chunks_exact(1024).enumerate() {
            // SAFETY: luma only reads the supplied slice during the call.
            let mean = unsafe { luma(p.as_ptr(), p.len()) };
            println!("{}", overlay.call::<_, String>((i, mean))?);
        }
        Ok(())
    })
}
