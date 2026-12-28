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
    delete_login(&target(account))
}

fn delete_login(key: &[u16]) -> Result<()> {
    if unsafe { CredDeleteW(key.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
            return Err(error.into());
        }
    }
    Ok(())
}

type Password = Zeroizing<Vec<u16>>;

struct Login {
    account: String,
    password: Password,
}

fn read_saved(key: &[u16]) -> Result<Option<Login>> {
    let mut entry = null_mut();
    if unsafe { CredReadW(key.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(error.into());
    }
    let mut secret = Zeroizing::new(Vec::with_capacity(513));
    let mut account = None;
    unsafe {
        let user = (*entry).UserName;
        if !user.is_null() {
            let size = windows_sys::Win32::Globalization::lstrlenW(user) as usize;
            if (1..=CREDUI_MAX_USERNAME_LENGTH as usize).contains(&size) {
                account = String::from_utf16(std::slice::from_raw_parts(user, size)).ok();
            }
        }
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
    Ok(Some(Login {
        account: account.ok_or("Invalid saved username. Forget the saved login and retry.")?,
        password: secret,
    }))
}

fn prompt(key: &[u16], account: &str, message: &str, offer_save: bool) -> Result<(Login, bool)> {
    let mut user = wide(account);
    user.resize(514, 0);
    let mut password = Zeroizing::new(vec![0u16; 513]);
    let message = wide(message);
    let mut remember = 0;
    let flags = CREDUI_FLAGS_GENERIC_CREDENTIALS
        | CREDUI_FLAGS_ALWAYS_SHOW_UI
        | CREDUI_FLAGS_DO_NOT_PERSIST;
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        pszCaptionText: w!("MusicBee Remote Runner Tray"),
        pszMessageText: message.as_ptr(),
        ..Default::default()
    };
    let code = unsafe {
        CredUIPromptForCredentialsW(
            &info,
            key.as_ptr(),
            null(),
            0,
            user.as_mut_ptr(),
            user.len() as u32,
            password.as_mut_ptr(),
            password.len() as u32,
            &mut remember,
            if offer_save {
                flags | CREDUI_FLAGS_SHOW_SAVE_CHECK_BOX
            } else {
                flags
            },
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    let len = user.iter().position(|v| *v == 0).ok_or("Missing account")?;
    let entered = String::from_utf16(&user[..len])?;
    if entered.trim().is_empty() {
        return Err("A username is required.".into());
    }
    if !account.is_empty() && !entered.eq_ignore_ascii_case(account) {
        return Err("Account changed. Edit tray settings first.".into());
    }
    let size = password
        .iter()
        .position(|v| *v == 0)
        .ok_or("Invalid login")?;
    if size == 0 {
        return Err("A password is required.".into());
    }
    password.truncate(size + 1);
    Ok((
        Login {
            account: entered,
            password,
        },
        offer_save && remember != 0,
    ))
}

fn save(key: &[u16], account: &str, password: &mut Password) -> Result<()> {
    let mut target = key.to_vec();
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
        read_saved(&target(&s.account))?
    } else {
        None
    };
    let reused = saved.is_some();
    let mut password = match saved {
        Some(login) => login.password,
        None => {
            progress("Waiting for Windows password. Check Alt+Tab.");
            prompt(
                &target(&s.account),
                &s.account,
                &format!("Windows password for the local test account {}", s.account),
                false,
            )?
            .0
            .password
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
        && let Err(error) = save(&target(&s.account), &s.account, &mut password)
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
    let key = library_key(&s.share)?;
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpLocalName: local.as_mut_ptr(),
        lpRemoteName: share.as_mut_ptr(),
        ..Default::default()
    };
    if connected {
        let code = unsafe { WNetCancelConnection2W(local.as_ptr(), 0, 0) };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32).into());
        }
        return Ok(());
    }
    let share = &s.share;
    connect_library(
        &key,
        || {
            prompt(
                &key,
                "",
                &format!("Read-only NAS login for {share}. Save only on a trusted test account."),
                true,
            )
        },
        |login| unsafe {
            WNetAddConnection3W(
                null_mut(),
                &resource,
                login.password.as_ptr(),
                wide(&login.account).as_ptr(),
                CONNECT_TEMPORARY,
            )
        },
    )
}

fn library_key(share: &str) -> Result<Vec<u16>> {
    if share.is_empty() {
        return Err("Configure a read-only share in Settings first.".into());
    }
    Ok(wide(format!("MusicBeeRemote/Library/{share}")))
}

pub fn forget_library(s: &Settings) -> Result<()> {
    delete_login(&library_key(&s.share)?)
}

fn connect_library(
    key: &[u16],
    ask: impl FnOnce() -> Result<(Login, bool)>,
    mut connect: impl FnMut(&Login) -> u32,
) -> Result<()> {
    if let Some(login) = read_saved(key)? {
        match connect(&login) {
            0 => return Ok(()),
            ERROR_LOGON_FAILURE | ERROR_INVALID_PASSWORD => delete_login(key)?,
            code => return Err(io::Error::from_raw_os_error(code as i32).into()),
        }
    }
    let (mut login, remember) = ask()?;
    let code = connect(&login);
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32).into());
    }
    if remember && let Err(e) = save(key, &login.account, &mut login.password) {
        alert(&format!(
            "Library connected, but Windows could not save the NAS login. {e}"
        ));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nas_login_is_scoped_to_the_mapping() {
        let first = library_key(r"\\server\media").unwrap();
        assert_ne!(first, library_key(r"\\server\media\test").unwrap());
        assert_ne!(first, library_key(r"\\other\media").unwrap());
        assert_ne!(first, target("test-agent"));
        assert!(library_key("").is_err());
    }

    #[test]
    fn only_remember_successful_mappings_and_retry_rejected_credentials() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let key = wide(format!("MusicBeeRemote/Tests/{}", temp.path().display()));
        let ask = |remember| {
            Ok((
                Login {
                    account: "read-only".into(),
                    password: Zeroizing::new(wide("synthetic")),
                },
                remember,
            ))
        };
        let unexpected = || panic!("unexpected credential prompt");
        assert!(read_saved(&key)?.is_none());
        connect_library(&key, || ask(false), |_| 0)?;
        assert!(read_saved(&key)?.is_none());
        assert!(connect_library(&key, || ask(true), |_| ERROR_LOGON_FAILURE).is_err());
        assert!(read_saved(&key)?.is_none());
        connect_library(&key, || ask(true), |_| 0)?;
        assert!(connect_library(&key, unexpected, |_| ERROR_BAD_NETPATH).is_err());
        connect_library(&key, unexpected, |login| {
            assert_eq!(login.account, "read-only");
            assert_eq!(*login.password, wide("synthetic"));
            0
        })?;
        let mut attempts = 0;
        connect_library(
            &key,
            || ask(true),
            |_| {
                attempts += 1;
                if attempts == 1 {
                    ERROR_LOGON_FAILURE
                } else {
                    0
                }
            },
        )?;
        assert_eq!(attempts, 2);
        delete_login(&key)?;
        assert!(read_saved(&key)?.is_none());
        Ok(())
    }
}
