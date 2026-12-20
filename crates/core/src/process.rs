//! Child-process hygiene: no orphaned CLI processes.
//!
//! On Windows every child we spawn is assigned to a process-wide job object
//! configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. The job handle is
//! held for the lifetime of our process, so when we exit (even by crashing)
//! the OS terminates the children and their descendants (npm shims spawn
//! `node`, which `kill_on_drop` alone would not reach).
//!
//! On macOS/Linux children are spawned with `kill_on_drop` and shut down
//! explicitly; app-server exits when its stdin closes.

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    struct Job(HANDLE);
    // SAFETY: a job handle is a kernel handle usable from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    fn job() -> Option<&'static Job> {
        static JOB: OnceLock<Option<Job>> = OnceLock::new();
        JOB.get_or_init(|| unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            (ok != 0).then_some(Job(h))
        })
        .as_ref()
    }

    pub fn adopt_raw(handle: HANDLE) -> bool {
        match job() {
            // SAFETY: both handles are valid for the duration of the call.
            Some(j) => unsafe { AssignProcessToJobObject(j.0, handle) != 0 },
            None => false,
        }
    }
}

/// Place a spawned tokio child under our lifetime-bound job (Windows only).
pub fn adopt_child(_child: &tokio::process::Child) -> bool {
    #[cfg(windows)]
    {
        if let Some(h) = _child.raw_handle() {
            return imp::adopt_raw(h as _);
        }
        false
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Same for a std child.
pub fn adopt_std_child(_child: &std::process::Child) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        imp::adopt_raw(_child.as_raw_handle() as _)
    }
    #[cfg(not(windows))]
    {
        true
    }
}
