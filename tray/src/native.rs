use crate::settings::{Result, Settings};
use std::{
    ffi::{OsStr, OsString},
    io,
    mem::size_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        NetworkManagement::WNet::*,
        Security::Credentials::*,
        System::{
            SystemInformation::GetSystemDirectoryW, Threading::*, WindowsProgramming::GetUserNameW,
        },
        UI::{Shell::IsUserAnAdmin, WindowsAndMessaging::*},
    },
    core::w,
};
use zeroize::{Zeroize, Zeroizing};

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

pub fn alert(message: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            w!("MusicBee Remote Runner Tray"),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
}

pub fn confirm(message: &str) -> bool {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            w!("MusicBee Remote Runner Tray"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION | MB_SETFOREGROUND,
        ) == IDYES
    }
}

pub fn powershell() -> Result<PathBuf> {
    let mut buffer = [0; 512];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err("Windows system directory unavailable".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

pub fn username() -> Result<String> {
    if unsafe { IsUserAnAdmin() } != 0 {
        return Err("Start MusicBee Remote Runner Tray without elevation.".into());
    }
    let mut buffer = [0; 257];
    let mut len = buffer.len() as u32;
    if unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut len) } == 0 || len == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(String::from_utf16(&buffer[..len as usize - 1])?)
}

fn target(account: &str) -> Vec<u16> {
    wide(format!(
        "MusicBeeRemote/Tray/{}",
        account.to_ascii_lowercase()
    ))
}

pub fn forget(account: &str) -> Result<()> {
    if unsafe { CredDeleteW(target(account).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
            return Err(error.into());
        }
    }
    Ok(())
}

type Password = Zeroizing<Vec<u16>>;

fn read_saved(account: &str) -> Result<Option<Password>> {
    let mut entry = null_mut();
    if unsafe { CredReadW(target(account).as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(error.into());
    }
    let mut secret = Zeroizing::new(Vec::with_capacity(513));
    unsafe {
        let len = (*entry).CredentialBlobSize as usize;
        let ptr = (*entry).CredentialBlob;
        if !ptr.is_null() && (2..=1024).contains(&len) && len.is_multiple_of(2) {
            let bytes = std::slice::from_raw_parts_mut(ptr, len);
            secret.extend(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes([p[0], p[1]])),
            );
            bytes.zeroize();
        }
        CredFree(entry.cast());
    }
    if secret.is_empty() || secret.contains(&0) {
        return Err("Invalid stored credential. Use tray settings to forget it.".into());
    }
    secret.push(0);
    Ok(Some(secret))
}

fn prompt(account: &str) -> Result<Password> {
    let mut user = wide(account);
    user.resize(514, 0);
    let mut password = Zeroizing::new(vec![0u16; 513]);
    let message = wide(format!(
        "Windows password for the local test account {account}"
    ));
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        pszCaptionText: w!("MusicBee Remote Runner Tray"),
        pszMessageText: message.as_ptr(),
        ..Default::default()
    };
    let code = unsafe {
        CredUIPromptForCredentialsW(
            &info,
            target(account).as_ptr(),
            null(),
            0,
            user.as_mut_ptr(),
            user.len() as u32,
            password.as_mut_ptr(),
            password.len() as u32,
            null_mut(),
            CREDUI_FLAGS_GENERIC_CREDENTIALS
                | CREDUI_FLAGS_ALWAYS_SHOW_UI
                | CREDUI_FLAGS_DO_NOT_PERSIST,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    let len = user.iter().position(|v| *v == 0).ok_or("Missing account")?;
    if !String::from_utf16(&user[..len])?.eq_ignore_ascii_case(account) {
        return Err("Account changed. Edit tray settings first.".into());
    }
    let size = password
        .iter()
        .position(|v| *v == 0)
        .ok_or("Invalid login")?;
    if size == 0 {
        return Err("A Windows password is required.".into());
    }
    password.truncate(size + 1);
    Ok(password)
}

fn save(account: &str, password: &mut Password) -> Result<()> {
    let mut target = target(account);
    let mut user = wide(account);
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlob: password.as_mut_ptr().cast(),
        CredentialBlobSize: ((password.len() - 1) * 2) as u32,
        ..Default::default()
    };
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub fn launch(s: &Settings, progress: &dyn Fn(&str)) -> Result<u32> {
    launch_session(s, progress, s.remember)
}

fn launch_session(s: &Settings, progress: &dyn Fn(&str), use_saved: bool) -> Result<u32> {
    if username()?.eq_ignore_ascii_case(&s.account) {
        return Err("Choose a separate limited test account.".into());
    }
    let exe = std::env::current_exe()?.with_file_name("mbrc-tray-agent.exe");
    let cwd = wide(exe.parent().ok_or("Invalid installation")?);
    let application = wide(&exe);
    let mut command = wide(format!("mbrc-tray-agent.exe --agent {}", s.encode()?));
    if command.len() > 1024 {
        return Err("Shorten the portable path or share name.".into());
    }
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    progress("Checking saved Windows login");
    let saved = if use_saved {
        read_saved(&s.account)?
    } else {
        None
    };
    let reused = saved.is_some();
    let mut password = match saved {
        Some(p) => p,
        None => {
            progress("Waiting for Windows password. Check Alt+Tab.");
            prompt(&s.account)?
        }
    };
    progress("Starting limited account. Check Windows Secondary Logon.");
    let ok = unsafe {
        CreateProcessWithLogonW(
            wide(&s.account).as_ptr(),
            w!("."),
            password.as_ptr(),
            LOGON_WITH_PROFILE,
            application.as_ptr(),
            command.as_mut_ptr(),
            0,
            null(),
            cwd.as_ptr(),
            &startup,
            &mut process,
        )
    };
    if ok == 0 {
        let error = io::Error::last_os_error();
        if reused && error.raw_os_error() == Some(ERROR_LOGON_FAILURE as i32) {
            forget(&s.account)?;
            drop(password);
            return launch_session(s, progress, false);
        }
        return Err(error.into());
    }
    progress("Limited process started. Check the hidden icons or desktop prompts.");
    let handle = Process(process.hProcess);
    unsafe {
        CloseHandle(process.hThread);
    }
    if s.remember
        && !reused
        && let Err(error) = save(&s.account, &mut password)
    {
        alert(&format!("Could not save Windows login. {error}"));
    }
    drop(password);
    let mut code = 0;
    if unsafe { WaitForSingleObject(handle.0, INFINITE) } != WAIT_OBJECT_0
        || unsafe { GetExitCodeProcess(handle.0, &mut code) } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(code)
}

pub fn library(s: &Settings, connected: bool) -> Result<()> {
    let mut local = wide(format!("{}:", s.drive));
    let mut share = wide(&s.share);
    if s.share.is_empty() {
        return Err("Configure a read-only share in Settings first.".into());
    }
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpLocalName: local.as_mut_ptr(),
        lpRemoteName: share.as_mut_ptr(),
        ..Default::default()
    };
    let code = unsafe {
        if connected {
            WNetCancelConnection2W(local.as_ptr(), 0, 0)
        } else {
            WNetAddConnection3W(
                null_mut(),
                &resource,
                null(),
                null(),
                CONNECT_TEMPORARY | CONNECT_INTERACTIVE | CONNECT_PROMPT,
            )
        }
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    Ok(())
}

pub fn private_dir() -> Result<PathBuf> {
    let mut buffer = [0; 260];
    if unsafe {
        windows_sys::Win32::UI::Shell::SHGetFolderPathW(
            null_mut(),
            windows_sys::Win32::UI::Shell::CSIDL_LOCAL_APPDATA as i32,
            null_mut(),
            0,
            buffer.as_mut_ptr(),
        )
    } != 0
    {
        return Err("Local application data unavailable".into());
    }
    let len = buffer
        .iter()
        .position(|v| *v == 0)
        .ok_or("Invalid folder")?;
    let dir = PathBuf::from(OsString::from_wide(&buffer[..len])).join("MBRC-Runner");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}
