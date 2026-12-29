use crate::{
    native::{alert, wide},
    session::Companion,
    settings::Result,
};
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU32, Ordering},
        mpsc,
    },
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CALLBACK: u32 = WM_APP + 1;
const FINISHED: u32 = WM_APP + 2;
const OPEN_MENU: u32 = WM_APP + 3;
const RESTORE: u32 = WM_APP + 4;
const EXIT_REQUEST: u32 = WM_APP + 5;
static TASKBAR: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn events(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar = TASKBAR.load(Ordering::Acquire);
    let forward = match message {
        CALLBACK if matches!(lparam as u32, WM_LBUTTONUP | WM_RBUTTONUP) => OPEN_MENU,
        id if taskbar != 0 && id == taskbar => RESTORE,
        WM_CLOSE => EXIT_REQUEST,
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    };
    unsafe {
        PostMessageW(window, forward, 0, 0);
    }
    0
}

const ONLINE: u8 = 1;
const MAPPED: u8 = 2;
const BUSY: u8 = 4;

struct Tray {
    window: HWND,
    icon: HICON,
}

fn pixels() -> [u32; 1024] {
    let mut image = [0; 1024];
    for y in 0i32..32 {
        for x in 0i32..32 {
            let r = (x - 15).pow(2) + (y - 15).pow(2);
            let bar = match x {
                6..=8 | 22..=24 => 4,
                10..=12 => 8,
                14..=16 => 11,
                18..=20 => 6,
                _ => -1,
            };
            image[(y * 32 + x) as usize] = if r > 225 {
                0
            } else if (y - 15).abs() <= bar {
                0xffffffff
            } else {
                0xff08776f
            };
        }
    }
    image
}

impl Tray {
    fn new() -> Result<Self> {
        unsafe {
            TASKBAR.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Release,
            );
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(events),
                hInstance: instance,
                lpszClassName: w!("MBRCTrayWindow"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let window = CreateWindowExW(
                0,
                class.lpszClassName,
                w!("MusicBee Remote Runner Tray"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let icon = CreateIcon(
                instance,
                32,
                32,
                1,
                32,
                [0; 128].as_ptr(),
                pixels().as_ptr().cast(),
            );
            if icon.is_null() {
                DestroyWindow(window);
                return Err(io::Error::last_os_error().into());
            }
            Ok(Self { window, icon })
        }
    }

    fn notify(&self, op: u32) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: CALLBACK,
            hIcon: self.icon,
            ..Default::default()
        };
        let tip = wide("MusicBee Remote Runner Tray");
        data.szTip[..tip.len()].copy_from_slice(&tip);
        unsafe { Shell_NotifyIconW(op, &data) != 0 }
    }

    fn menu(&self, state: u8) -> i32 {
        let connected = state & MAPPED != 0;
        let online = state & ONLINE != 0;
        let busy = state & BUSY != 0;
        let entries = [
            (
                0,
                if busy {
                    "Working…"
                } else if online {
                    "QUIC listening"
                } else {
                    "QUIC offline"
                },
            ),
            (1, "MusicBee status…"),
            (2, "Start MusicBee"),
            (3, "Restart MusicBee"),
            (4, "Stop MusicBee"),
            (0, ""),
            (
                5,
                if connected {
                    "Disconnect library"
                } else {
                    "Connect read-only library…"
                },
            ),
            (12, "Forget saved NAS login…"),
            (0, ""),
            (6, "Start listener"),
            (7, "Pair Linux client…"),
            (8, "Revoke Linux client…"),
            (0, ""),
            (9, "View log…"),
            (13, "Check for updates…"),
            (14, "Roll back runner…"),
            (15, "Startup update checks…"),
            (10, "Settings…"),
            (11, "Exit"),
        ];
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            for (id, text) in entries {
                let flags = if text.is_empty() {
                    MF_SEPARATOR
                } else if busy || id == 0 || (online && matches!(id, 6 | 7)) {
                    MF_GRAYED
                } else {
                    MF_STRING
                };
                AppendMenuW(menu, flags, id, wide(text).as_ptr());
            }
            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor);
            SetForegroundWindow(self.window);
            let selected = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                cursor.x,
                cursor.y,
                0,
                self.window,
                null(),
            );
            PostMessageW(self.window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            selected
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.notify(NIM_DELETE);
        unsafe {
            DestroyIcon(self.icon);
            DestroyWindow(self.window);
        }
    }
}

pub fn smoke() -> Result<u8> {
    let tray = Tray::new()?;
    let taskbar = TASKBAR.load(Ordering::Acquire);
    if taskbar == 0 {
        return Err("Failed to register taskbar recreation".into());
    }
    for (event, data, expected) in [
        (CALLBACK, WM_LBUTTONUP, OPEN_MENU),
        (CALLBACK, WM_RBUTTONUP, OPEN_MENU),
        (taskbar, 0, RESTORE),
        (WM_CLOSE, 0, EXIT_REQUEST),
    ] {
        let mut msg = MSG::default();
        unsafe {
            SendMessageW(tray.window, event, 1, data as LPARAM);
            if PeekMessageW(&mut msg, tray.window, expected, expected, PM_REMOVE) == 0 {
                return Err("Tray event delivery failed".into());
            }
        }
    }
    Ok(0)
}

pub fn run(mut app: Companion) -> Result<u8> {
    let tray = Tray::new()?;
    for _ in 0..30 {
        if tray.notify(NIM_ADD) {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    if !tray.notify(NIM_MODIFY) {
        return Err("Windows notification area unavailable".into());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let status = Arc::new(AtomicU8::new(0));
    let state = status.clone();
    let hwnd = tray.window as usize;
    let worker = std::thread::spawn(move || {
        loop {
            let current =
                if app.running() { ONLINE } else { 0 } | if app.mapped() { MAPPED } else { 0 };
            state.store(current, Ordering::Release);
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(action) => {
                    state.store(current | BUSY, Ordering::Release);
                    match app.action(action) {
                        Ok(Some(code)) => {
                            unsafe {
                                PostMessageW(hwnd as HWND, FINISHED, code as usize, 0);
                            }
                            break;
                        }
                        Ok(None) => (),
                        Err(e) => alert(&e.to_string()),
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    });
    let mut message = MSG::default();
    let mut code = 0;
    while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
        if message.message == FINISHED {
            code = message.wParam as u8;
            break;
        }
        if message.message == RESTORE {
            tray.notify(NIM_ADD);
            continue;
        }
        if message.message == EXIT_REQUEST {
            if status.load(Ordering::Acquire) & BUSY == 0 {
                let _ = tx.try_send(11);
            }
            continue;
        }
        if message.message == OPEN_MENU {
            let id = tray.menu(status.load(Ordering::Acquire));
            if id > 0 {
                let _ = tx.try_send(id);
            }
        } else {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    drop(tx);
    worker.join().map_err(|_| "Desktop worker failed")?;
    Ok(code)
}
