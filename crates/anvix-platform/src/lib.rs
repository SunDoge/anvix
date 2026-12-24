//! Host operations. Cross compilation never selects the target's host APIs.
use std::{
    fs::{File, Metadata},
    io,
    path::Path,
};

#[cfg(target_os = "linux")]
pub mod changes;
pub mod files;
pub mod parallel;
pub mod patterns;
pub mod services;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

#[cfg(unix)]
pub fn mode(meta: &Metadata) -> u32 {
    meta.permissions().mode() & 0o777
}

#[cfg(windows)]
pub fn mode(_: &Metadata) -> u32 {
    // The Windows read-only attribute also prevents normal cache eviction.
    0o644
}

#[cfg(unix)]
pub fn set_mode(file: &File, mode: u32) -> io::Result<()> {
    file.set_permissions(std::fs::Permissions::from_mode(mode))
}

#[cfg(windows)]
pub fn set_mode(_: &File, _: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub fn ctime(meta: &Metadata) -> u64 {
    (meta.ctime() as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.ctime_nsec() as u64)
}

#[cfg(windows)]
pub fn ctime(_: &Metadata) -> u64 {
    // Standard Windows metadata lacks a reliable change time. Always rehash.
    0
}

pub fn stamp(meta: &Metadata) -> [u8; 56] {
    #[cfg(unix)]
    let fields = [
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
    ];
    #[cfg(windows)]
    let fields = {
        use std::os::windows::fs::MetadataExt;
        [
            meta.creation_time(),
            meta.last_write_time(),
            meta.len(),
            meta.file_attributes() as u64,
            0,
            0,
            0,
        ]
    };
    let mut bytes = [0; 56];
    for (dst, n) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(fields) {
        dst.copy_from_slice(&n.to_le_bytes());
    }
    bytes
}

pub fn copy_data(mut input: &File, mut output: &File, recent: bool) -> io::Result<&'static str> {
    #[cfg(target_os = "linux")]
    {
        use io::{Read, Write};
        // Reflinking a fresh, large Btrfs extent can block on writeback.
        if recent
            && input.metadata()?.len() >= 64 * 1024 * 1024
            && rustix::fs::fstatfs(input).is_ok_and(|s| s.f_type as u32 == 0x9123_683e)
        {
            let mut buf = vec![0; 1024 * 1024];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    return Ok("buffered");
                }
                output.write_all(&buf[..n])?;
            }
        }
        if rustix::fs::ioctl_ficlone(output, input).is_ok() {
            return Ok("reflink");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = recent;
    io::copy(&mut input, &mut output)?;
    Ok("fallback")
}

#[cfg(unix)]
pub fn publish_directory(src: &Path, dst: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, src, CWD, dst, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(windows)]
pub fn publish_directory(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    // SAFETY: both paths remain NUL-terminated and live throughout the call.
    if unsafe { MoveFileW(wide(src).as_ptr(), wide(dst).as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Read the running image even if a concurrent self-build replaced its path.
pub fn running_image() -> io::Result<std::path::PathBuf> {
    // QEMU user-mode can emulate readlink and open on /proc/self/exe
    // differently from stat. Prefer the resolved executable while it exists.
    let path = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if !path.try_exists()? {
        return Ok("/proc/self/exe".into());
    }
    Ok(path)
}

pub use dunce::canonicalize;

/// Render a path for a host tool. Do not canonicalize package-relative inputs
/// or rewrite surrounding argument text such as NSIS /D options.
pub fn command_path(path: &Path) -> std::borrow::Cow<'_, str> {
    render_path(path, std::path::MAIN_SEPARATOR_STR)
}

fn render_path<'a>(path: &'a Path, separator: &str) -> std::borrow::Cow<'a, str> {
    let text = path.to_string_lossy();
    if separator != "/" && text.contains('/') {
        return text.replace('/', separator).into();
    }
    text
}

/// Avoid rendering or allocating paths for placeholders absent from this argument.
pub fn replace_command_path(value: &mut String, token: &str, path: &Path) {
    if value.contains(token) {
        *value = value.replace(token, &command_path(path));
    }
}

pub fn is_tool_path(tool: &str) -> bool {
    tool.contains(std::path::is_separator)
}

pub fn find_tool(tool: impl AsRef<std::ffi::OsStr>) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context;
    let tool = tool.as_ref();
    let found = which::which(tool)
        .with_context(|| format!("missing tool {} on PATH", Path::new(tool).display()))?;
    // Keep the invocation name for multicall executables such as rustup.
    let path = std::path::absolute(found)?;
    Ok(dunce::simplified(&path).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_paths_only_replace_the_placeholder() {
        let mut arg = "/DICON={src:3} /DURL=https://example.org/a/b".to_owned();
        replace_command_path(
            &mut arg,
            "{src:3}",
            Path::new("packaging/icons/App Name.ico"),
        );
        let expected = if cfg!(windows) {
            r"/DICON=packaging\icons\App Name.ico /DURL=https://example.org/a/b"
        } else {
            "/DICON=packaging/icons/App Name.ico /DURL=https://example.org/a/b"
        };
        assert_eq!(arg, expected);
        let mixed = Path::new(r"C:\stage/bin/tool.exe");
        assert_eq!(render_path(mixed, r"\"), r"C:\stage\bin\tool.exe");
        assert_eq!(render_path(mixed, "/"), r"C:\stage/bin/tool.exe");
        assert_eq!(
            render_path(Path::new("packaging/icons/plicowarden.ico"), r"\"),
            r"packaging\icons\plicowarden.ico"
        );
    }

    #[cfg(unix)]
    #[test]
    fn tools_require_execute_permission_and_keep_aliases() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let alias = dir.path().join("my tool");
        std::fs::write(&alias, "")?;
        assert!(find_tool(&alias).is_err());
        std::fs::remove_file(&alias)?;
        std::os::unix::fs::symlink(std::env::current_exe()?, &alias)?;
        assert_eq!(find_tool(&alias)?, alias);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_tool_paths() -> anyhow::Result<()> {
        assert!(is_tool_path(r"tools\build"));
        assert!(is_tool_path("tools/build"));
        assert!(!is_tool_path("build"));
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("my tool.exe");
        std::fs::write(&exe, "")?;
        let resolved = find_tool(dir.path().join("my tool"))?;
        assert_eq!(canonicalize(&resolved)?, canonicalize(&exe)?);
        assert_eq!(
            canonicalize(&exe)?,
            canonicalize(dir.path())?.join("my tool.exe")
        );
        assert!(!canonicalize(&exe)?.to_string_lossy().starts_with(r"\\?\"));
        Ok(())
    }

    #[test]
    fn snapshots_are_independent() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source");
        let copy = dir.path().join("copy");
        std::fs::write(&source, b"before")?;
        copy_data(&File::open(&source)?, &File::create(&copy)?, true)?;
        std::fs::write(&source, b"after")?;
        assert_eq!(std::fs::read(copy)?, b"before");
        Ok(())
    }

    #[test]
    fn publication_refuses_an_empty_existing_directory() -> io::Result<()> {
        let parent = tempfile::tempdir()?;
        let src = parent.path().join("stage");
        let dst = parent.path().join("output");
        std::fs::create_dir(&src)?;
        std::fs::create_dir(&dst)?;
        assert!(publish_directory(&src, &dst).is_err());
        assert!(src.is_dir());
        Ok(())
    }
}
