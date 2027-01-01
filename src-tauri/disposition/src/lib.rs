//! Narrow Win32 interfaces to files and processes on pinned handles.
pub mod process;
use std::{fs::File, io, mem::size_of_val, os::windows::io::AsRawHandle};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileStreamInfo, GetFileInformationByHandleEx, SetFileInformationByHandle,
    FILE_DISPOSITION_INFO,
};

// FILE_STREAM_INFO starts with two DWORDs, two LARGE_INTEGERs, then UTF-16.
// Reject additional streams and any unsupported or truncated result.
pub fn single_stream(file: &File) -> io::Result<bool> {
    let mut buf = [0u64; 64];
    // SAFETY: live handle and an aligned, writable buffer with its exact byte size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        // NTFS directories normally have no $DATA stream at all.
        if e.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_HANDLE_EOF as i32)
            && file.metadata()?.is_dir()
        {
            return Ok(true);
        }
        return Err(e);
    }
    if file.metadata()?.is_dir() {
        return Ok(buf[0] == 0);
    }
    let mut name = [0u8; 16];
    name[..8].copy_from_slice(&buf[3].to_le_bytes());
    name[8..].copy_from_slice(&buf[4].to_le_bytes());
    Ok(buf[0] == (14u64 << 32) && &name[..14] == b":\0:\0$\0D\0A\0T\0A\0")
}

/// Change delete disposition on the open object, never a replacement at its path.
pub fn mark(file: &File, delete: bool) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: the handle is borrowed for this synchronous call. Class, type and size match.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of_val(&info) as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Same-volume rename of the opened file. No replace, copy or unlink fallback.
pub fn rename_new(file: &File, dest: &std::path::Path) -> io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::ffi::OsStrExt,
    };
    use windows_sys::Win32::Storage::FileSystem::{FileRenameInfo, FILE_RENAME_INFO};
    let name: Vec<u16> = dest.as_os_str().encode_wide().collect();
    if !dest.is_absolute() || name.contains(&0) || name.len() > 32760 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let bytes = size_of_val(name.as_slice());
    let len = size_of::<FILE_RENAME_INFO>() + bytes;
    // Zero initialization leaves ReplaceIfExists false and RootDirectory NULL.
    let mut buf = vec![0u64; len.div_ceil(8)];
    let base = buf.as_mut_ptr().cast::<u8>();
    // SAFETY: storage has at least the header and the entire UTF-16 name,
    // aligned for FILE_RENAME_INFO. Windows borrows both for this call only.
    let ok = unsafe {
        (*base.cast::<FILE_RENAME_INFO>()).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            base.add(offset_of!(FILE_RENAME_INFO, FileName))
                .cast::<u16>(),
            name.len(),
        );
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            base.cast(),
            len as u32,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Available to this user on the volume containing the private profile.
pub fn available_bytes(path: &std::path::Path) -> io::Result<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if !path.is_absolute() || name.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    let mut available = 0;
    // SAFETY: a terminated UTF-16 directory name and a live output pointer.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut available,
            null_mut(),
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}
