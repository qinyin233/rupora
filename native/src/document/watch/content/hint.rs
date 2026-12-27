//! Use the OS's separate change time only to short-circuit recent *successful*
//! comparisons. Neither a save nor a conflict resolution trusts this hint.

use std::fs::{File, Metadata};

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Hint(u64, u64, i64, i64);

#[cfg(unix)]
pub(super) fn hint(_: &File, meta: &Metadata) -> Option<Hint> {
    use std::os::unix::fs::MetadataExt as _;
    Some(Hint(
        meta.dev(),
        meta.ino(),
        meta.ctime(),
        meta.ctime_nsec(),
    ))
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Hint(i64, i64);

#[cfg(windows)]
pub(super) fn hint(file: &File, _: &Metadata) -> Option<Hint> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: The handle is borrowed from a live file and FileBasicInfo
    // writes one FILE_BASIC_INFO to the aligned output of that exact size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_mut(&mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    (ok != 0 && info.ChangeTime != 0).then_some(Hint(info.CreationTime, info.ChangeTime))
}

#[cfg(not(any(windows, unix)))]
pub(super) type Hint = ();

#[cfg(not(any(windows, unix)))]
pub(super) fn hint(_: &File, _: &Metadata) -> Option<Hint> {
    None
}
