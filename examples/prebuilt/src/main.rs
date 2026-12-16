//! Smoke test the staged runtime without installing the GStreamer development kit.
use std::ffi::{CString, c_char, c_void};

unsafe extern "C" {
    fn gst_version(major: *mut u32, minor: *mut u32, micro: *mut u32, nano: *mut u32);
    fn gst_init(argc: *mut i32, argv: *mut *mut *mut c_char);
    fn gst_plugin_load_file(path: *const c_char, error: *mut *mut c_void) -> *mut c_void;
    fn gst_object_unref(obj: *mut c_void);
}

fn main() {
    let path = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join("../lib/gstreamer-1.0/libgstcoreelements.so")
        .canonicalize()
        .expect("run the executable from the unpacked archive");
    let plugin = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: GStreamer accepts null optional arguments. Keep the filename
    // alive for the call and release the reference returned on success.
    unsafe {
        gst_init(std::ptr::null_mut(), std::ptr::null_mut());
        let loaded = gst_plugin_load_file(plugin.as_ptr(), std::ptr::null_mut());
        assert!(!loaded.is_null(), "failed to load {plugin:?}");
        gst_object_unref(loaded);
        let (mut major, mut minor, mut micro, mut nano) = (0, 0, 0, 0);
        gst_version(&mut major, &mut minor, &mut micro, &mut nano);
        println!("GStreamer {major}.{minor}.{micro} loaded {plugin:?}");
    }
}
