//! Each optional helper belongs to a separate Windows job. Closing SkyRise or
//! dropping the job handle ends that helper and its descendants, not other apps.
use std::process::Child;

#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

pub struct ChildJob {
    #[cfg(windows)]
    _handle: OwnedHandle,
}
impl ChildJob {
    #[cfg(not(windows))]
    pub fn attach(_: &mut Child) -> Result<Self, String> {
        Ok(Self {})
    }

    #[cfg(windows)]
    pub fn attach(child: &mut Child) -> Result<Self, String> {
        use windows_sys::Win32::System::JobObjects::*;
        let mut settings = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        settings.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the job is unnamed, non-inheritable and newly owned. The
        // settings and both borrowed process handles live through each call.
        let handle = unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                None
            } else {
                let job = OwnedHandle::from_raw_handle(h);
                let ok = SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&settings).cast(),
                    std::mem::size_of_val(&settings) as u32,
                ) != 0
                    && AssignProcessToJobObject(h, child.as_raw_handle()) != 0;
                ok.then_some(job)
            }
        };
        if let Some(job) = handle {
            return Ok(Self { _handle: job });
        }
        let _ = child.kill();
        let _ = child.wait();
        Err("无法托管辅助进程，已取消操作。".to_owned())
    }
}
