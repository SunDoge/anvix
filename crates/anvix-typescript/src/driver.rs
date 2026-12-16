// The upstream noembed system requires loose files beside the executable.
// Standalone tsrs actions instead overlay the same libraries on the real OS.
use super::libraries::{self, WithLibraries};
use std::{
    io::{self, BufWriter, IsTerminal, Write},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tsrs_core::stdout::StdoutWriter;
use tsrs_execute::tsc::{ReadWriteCloser, System};
use tsrs_vfs::{FS, osvfs};

pub struct Driver {
    writer: Mutex<BufWriter<StdoutWriter>>,
    fs: Arc<dyn FS>,
    libs: String,
    cwd: String,
    start: Instant,
}

impl Driver {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            writer: Mutex::new(BufWriter::new(StdoutWriter::new())),
            fs: Arc::new(WithLibraries(osvfs::fs(), &[])),
            libs: std::env::var("TSRS_LIB_PATH")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|path| tsrs_core::tspath::normalize_path(&path))
                .unwrap_or_else(|| libraries::ROOT.into()),
            cwd: tsrs_core::tspath::normalize_path(&osvfs::getwd()?),
            start: Instant::now(),
        })
    }
}

impl System for Driver {
    fn fs(&self) -> Arc<dyn FS> {
        self.fs.clone()
    }
    fn default_library_path(&self) -> &str {
        &self.libs
    }
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
    fn write(&self, text: &str) {
        check_output(self.writer.lock().unwrap().write_all(text.as_bytes()));
    }
    fn flush(&self) {
        check_output(self.writer.lock().unwrap().flush());
    }
    fn write_output_is_tty(&self) -> bool {
        std::io::stdout().is_terminal()
    }
    fn get_environment_variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn spawn(
        &self,
        command: &[String],
        dir: &str,
        stderr: Option<Box<dyn Write + Send>>,
    ) -> Result<ReadWriteCloser, String> {
        tsrs_contentmapper::spawn_process(command, dir, stderr)
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn since_start(&self) -> Duration {
        self.start.elapsed()
    }
}

fn check_output(result: io::Result<()>) {
    if let Err(error) = result {
        if error.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("tsrs stdout: {error}");
        }
        std::process::exit(1);
    }
}
