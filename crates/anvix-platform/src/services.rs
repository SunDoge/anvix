use anyhow::{Result, ensure};
use std::{
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub fn run(mut commands: Vec<(&str, Command)>) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    let mut group = {
        use rustix::process::{Pid, Signal, kill_process_group};
        struct Group(Vec<std::process::Child>);
        impl Drop for Group {
            fn drop(&mut self) {
                for child in &self.0 {
                    if let Some(pid) = Pid::from_raw(child.id() as i32) {
                        let _ = kill_process_group(pid, Signal::TERM);
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
                for child in &mut self.0 {
                    if let Some(pid) = Pid::from_raw(child.id() as i32) {
                        let _ = kill_process_group(pid, Signal::KILL);
                    }
                    let _ = child.wait();
                }
            }
        }

        for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(sig, stop.clone())?;
        }
        Group(vec![])
    };
    #[cfg(windows)]
    let mut group = windows::Group::new()?;
    for (_, cmd) in &mut commands {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            group.0.push(cmd.process_group(0).spawn()?);
        }
        #[cfg(windows)]
        group.spawn(cmd)?;
    }
    while !stop.load(Ordering::Relaxed) {
        for ((name, _), child) in commands.iter().zip(&mut group.0) {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "{name} exited with {status}");
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use std::{
        io,
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::{Child, Command},
    };
    use windows_sys::Win32::System::JobObjects::*;

    // Closing the last handle also stops descendants of service launchers.
    pub struct Group(pub Vec<Child>, OwnedHandle);
    impl Group {
        pub fn new() -> io::Result<Self> {
            // SAFETY: the unnamed job is uniquely owned, and the limits
            // structure has the size and layout required by the API.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let handle = OwnedHandle::from_raw_handle(job);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(Vec::new(), handle))
            }
        }
        pub fn spawn(&mut self, cmd: &mut Command) -> io::Result<()> {
            let mut child = cmd.spawn()?;
            // SAFETY: both handles are borrowed for the duration of the call.
            if unsafe { AssignProcessToJobObject(self.1.as_raw_handle(), child.as_raw_handle()) }
                == 0
            {
                let err = io::Error::last_os_error();
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
            self.0.push(child);
            Ok(())
        }
    }
}
