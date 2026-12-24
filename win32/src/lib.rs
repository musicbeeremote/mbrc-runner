#![cfg(windows)]
use std::path::{Component, Path, Prefix};
use windows_sys::Win32::{
    Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_FIXED,
};

pub fn fixed_disk(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [u16::from(letter), 58, 92, 0];
    path.is_absolute() && unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

pub fn available(path: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    wide.push(0);
    let mut bytes = 0;
    if unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(bytes)
}
