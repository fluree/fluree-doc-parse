//! What each system holds ffmpeg to. The table of `lib.rs` says which of it
//! is the kernel's and which is looked after from here.

#[cfg(unix)]
pub(crate) use unix::{prepare, Guard};
#[cfg(windows)]
pub(crate) use windows::{prepare, Guard};

/// The environment ffmpeg is started with: what finds its libraries and, on
/// Windows, the system. Nothing else: `FFREPORT` has it write a file.
pub(crate) const ENVIRONMENT: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "SystemRoot",
    "windir",
    "TEMP",
    "TMP",
];

#[cfg(unix)]
mod unix {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// The limits of the process to come, and a process group of its own, so
    /// that what it starts is killed with it.
    pub(crate) fn prepare(command: &mut Command, memory: u64) {
        command.process_group(0);
        #[cfg(target_os = "linux")]
        let parent = std::process::id();
        #[cfg(not(target_os = "linux"))]
        let _ = memory;
        // SAFETY: the closure runs in the child between fork and exec, and
        // calls only async-signal-safe functions (setrlimit, prctl, getppid,
        // and reading errno); it allocates nothing.
        unsafe {
            command.pre_exec(move || {
                limit(libc::RLIMIT_CORE as _, 0)?;
                limit(libc::RLIMIT_FSIZE as _, 0)?;
                #[cfg(target_os = "linux")]
                {
                    limit(libc::RLIMIT_DATA as _, memory)?;
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    // The parent died before the line above: no signal comes.
                    if libc::getppid() as u32 != parent {
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                }
                Ok(())
            });
        }
    }

    /// One limit, never above the one already set on this process.
    fn limit(what: libc::c_int, most: u64) -> io::Result<()> {
        let mut now = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `now` is a valid rlimit for both calls.
        unsafe {
            if libc::getrlimit(what as _, &mut now) != 0 {
                return Err(io::Error::last_os_error());
            }
            let most = (most as libc::rlim_t).min(now.rlim_max);
            now.rlim_cur = most;
            now.rlim_max = most;
            if libc::setrlimit(what as _, &now) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// The process group of a child not yet waited for.
    pub(crate) struct Guard(libc::pid_t);

    impl Guard {
        pub(crate) fn new(child: &Child, _memory: u64) -> io::Result<Guard> {
            Ok(Guard(child.id() as libc::pid_t))
        }

        /// Kills the group. Only before the child is waited for: its number
        /// is its own until then.
        pub(crate) fn kill(&self) {
            // SAFETY: kill takes no pointer; the group is the child's own.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
        }

        /// Whether the child has ended, without waiting for it: its number
        /// stays its own, so that its group can still be killed.
        pub(crate) fn ended(&self, _: &mut Child) -> io::Result<bool> {
            // SAFETY: an all-zero siginfo_t is a valid one, and waitid writes
            // one at most.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let how = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
                if libc::waitid(libc::P_PID, self.0 as libc::id_t, &mut info, how) == 0 {
                    // Still zero where nothing has changed.
                    return Ok(info.si_signo != 0);
                }
            }
            match io::Error::last_os_error() {
                e if e.kind() == io::ErrorKind::Interrupted => Ok(false),
                e => Err(e),
            }
        }

        /// The memory it holds, where the kernel does not cap it.
        #[cfg(target_vendor = "apple")]
        pub(crate) fn resident(&self) -> Option<u64> {
            // SAFETY: an all-zero proc_taskinfo is a valid one, and the call
            // writes at most `size` bytes of it.
            unsafe {
                let mut info: libc::proc_taskinfo = std::mem::zeroed();
                let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
                let info_ptr = std::ptr::addr_of_mut!(info).cast();
                let n = libc::proc_pidinfo(self.0, libc::PROC_PIDTASKINFO, 0, info_ptr, size);
                (n == size).then_some(info.pti_resident_size)
            }
        }

        /// The memory it holds, where the kernel does not cap it.
        #[cfg(not(target_vendor = "apple"))]
        pub(crate) fn resident(&self) -> Option<u64> {
            None
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    pub(crate) fn prepare(command: &mut Command, _memory: u64) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// A job the child is in: its memory capped, and all of it killed when
    /// the last handle on the job closes, this process dying included.
    pub(crate) struct Guard(HANDLE);

    // SAFETY: a job handle is a number the kernel takes from any thread.
    unsafe impl Send for Guard {}
    unsafe impl Sync for Guard {}

    impl Guard {
        pub(crate) fn new(child: &Child, memory: u64) -> io::Result<Guard> {
            // SAFETY: null attributes and name are allowed; `limits` is a
            // valid structure of the size given; the child's handle is open
            // while `child` is.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let guard = Guard(job);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY;
                limits.JobMemoryLimit = usize::try_from(memory).unwrap_or(usize::MAX);
                let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    std::ptr::addr_of!(limits).cast(),
                    size,
                );
                if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(guard)
            }
        }

        pub(crate) fn kill(&self) {
            // SAFETY: the handle is open until this is dropped.
            unsafe { TerminateJobObject(self.0, 1) };
        }

        /// Whether the child has ended. Its job is told by a handle, not by
        /// its number, and is killed all the same once it has.
        pub(crate) fn ended(&self, child: &mut Child) -> io::Result<bool> {
            child.try_wait().map(|s| s.is_some())
        }

        pub(crate) fn resident(&self) -> Option<u64> {
            None
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: opened by `new`, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}
