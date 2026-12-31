//! Confine one newly spawned command and all its descendants to its lifetime.
use std::{
    io,
    mem::size_of_val,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::{ChildExt, CommandExt},
    },
    process::{Child, Command},
    ptr::null,
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    },
    Threading::{ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED},
};

/// The caller must keep the job alive while the command is running.
/// Closing the last handle stops helpers even if the command already exited.
pub fn spawn(cmd: &mut Command) -> io::Result<(Child, OwnedHandle)> {
    // SAFETY: null attributes and name create a private, non-inheritable job.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: this is the sole owner of the newly created handle.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: live job and matching class, structure and length for this call.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }

    // Never let the child run before its descendants are contained.
    let mut child = cmd
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .spawn()?;
    // SAFETY: the job and child own their live handles. Only this child's
    // suspended main thread may resume, and only after assignment succeeds.
    if unsafe {
        AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0
            || ResumeThread(child.main_thread_handle().as_raw_handle()) != 1
    } {
        let error = io::Error::last_os_error();
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, job))
}
