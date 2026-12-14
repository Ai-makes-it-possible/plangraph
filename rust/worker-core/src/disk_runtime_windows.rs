//! Validate local Windows drive roots and measure free space without a subprocess.
use crate::{disk_runtime::DiskSpace, host_profile::windows_drive_letter};
use std::{
    io,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};
use windows_sys::Win32::{
    Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationW},
    System::{SystemServices::FILE_READ_ONLY_VOLUME, WindowsProgramming::DRIVE_FIXED},
};

/// Measure bytes available to this caller on the filesystem containing `path`.
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "disk path contains a NUL",
        ));
    }
    wide.push(0);
    let (mut free, mut total) = (0, 0);
    // SAFETY: The path is NUL-terminated and both output pointers are writable.
    if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, ptr::null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(DiskSpace { free, total })
}

/// Verify that a configured mount is a writable fixed local drive.
pub(crate) fn fixed_drive(mount: &Path) -> io::Result<PathBuf> {
    let letter = mount
        .to_str()
        .and_then(windows_drive_letter)
        .ok_or_else(|| io::Error::other("expected a Windows drive root such as D:/"))?;
    let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: The drive root is NUL-terminated.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return Err(io::Error::other(
            "configured work drive is unavailable or is not fixed",
        ));
    }
    let mut flags = 0;
    // SAFETY: The drive root is terminated, flags is writable, and the other outputs are optional.
    if unsafe {
        GetVolumeInformationW(
            drive.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if flags & FILE_READ_ONLY_VOLUME != 0 {
        return Err(io::Error::other("work drive is read-only"));
    }
    let drive = mount.canonicalize()?;
    let mut components = drive.components();
    let same_volume = matches!(
        components.next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(disk) | Prefix::VerbatimDisk(disk) if disk == letter)
    );
    if !same_volume || components.next() != Some(Component::RootDir) || components.next().is_some()
    {
        return Err(io::Error::other(
            "work drive resolves to a directory on another volume",
        ));
    }
    Ok(drive)
}
