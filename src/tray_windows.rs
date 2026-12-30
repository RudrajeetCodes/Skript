use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, LoadImageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE,
    MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_COMMAND,
    WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSEXW,
};

const TRAY_ICON_ID: u32 = 1;
const WM_TRAYICON: u32 = 0x8000 + 1;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;

#[derive(Clone, Copy, Debug)]
pub enum TrayEvent {
    Open,
    Quit,
}

static TRAY_EVENTS: OnceLock<Sender<TrayEvent>> = OnceLock::new();

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn notify(event: TrayEvent) {
    if let Some(sender) = TRAY_EVENTS.get() {
        let _ = sender.send(event);
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let open = wide("Open Skript");
    let quit = wide("Quit Skript");
    AppendMenuW(menu, MF_STRING, MENU_OPEN, open.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, MENU_QUIT, quit.as_ptr());

    let mut cursor = POINT { x: 0, y: 0 };
    GetCursorPos(&mut cursor);
    SetForegroundWindow(hwnd);
    let command = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        cursor.x,
        cursor.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);
    PostMessageW(hwnd, 0, 0, 0);

    match command as usize {
        MENU_OPEN => notify(TrayEvent::Open),
        MENU_QUIT => notify(TrayEvent::Quit),
        _ => {}
    }
}

unsafe extern "system" fn tray_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAYICON => {
            let event = (lparam as u32) & 0xFFFF;
            match event {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => notify(TrayEvent::Open),
                WM_RBUTTONUP => show_tray_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            match (wparam & 0xFFFF) as usize {
                MENU_OPEN => notify(TrayEvent::Open),
                MENU_QUIT => notify(TrayEvent::Quit),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn load_tray_icon(icon_path: Option<&Path>) -> HICON {
    if let Some(path) = icon_path {
        if path.is_file() {
            let path_wide: Vec<u16> = OsStr::new(path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe {
                LoadImageW(
                    std::ptr::null_mut(),
                    path_wide.as_ptr(),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_LOADFROMFILE | LR_DEFAULTSIZE,
                )
            };
            if !handle.is_null() {
                return handle as HICON;
            }
        }
    }
    unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) }
}

fn run_tray(
    hwnd_slot: Arc<AtomicIsize>,
    events: Sender<TrayEvent>,
    icon_path: Option<PathBuf>,
) {
    let _ = TRAY_EVENTS.set(events);
    let icon = load_tray_icon(icon_path.as_deref());

    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("SkriptTrayWindow");
        let title = wide("Skript");
        let window_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(tray_window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: icon,
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: icon,
        };
        if RegisterClassExW(&window_class) == 0 {
            eprintln!(
                "[Skript] Could not register tray window class: {}",
                std::io::Error::last_os_error()
            );
            return;
        }

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            eprintln!(
                "[Skript] Could not create tray window: {}",
                std::io::Error::last_os_error()
            );
            return;
        }
        hwnd_slot.store(hwnd as isize, Ordering::SeqCst);

        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = TRAY_ICON_ID;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_TRAYICON;
        data.hIcon = icon;
        for (slot, unit) in data.szTip.iter_mut().zip("Skript".encode_utf16()) {
            *slot = unit;
        }

        if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            eprintln!(
                "[Skript] Could not add tray icon: {}",
                std::io::Error::last_os_error()
            );
        }

        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        Shell_NotifyIconW(NIM_DELETE, &data);
        if !icon.is_null() {
            DestroyIcon(icon);
        }
    }
}

pub struct TrayHandle {
    hwnd: Arc<AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayHandle {
    pub fn shutdown(&mut self) {
        let hwnd = self.hwnd.load(Ordering::SeqCst) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn spawn(events: Sender<TrayEvent>, icon_path: Option<PathBuf>) -> TrayHandle {
    let hwnd = Arc::new(AtomicIsize::new(0));
    let hwnd_for_thread = hwnd.clone();
    let thread = std::thread::Builder::new()
        .name("skript-tray".into())
        .spawn(move || run_tray(hwnd_for_thread, events, icon_path))
        .ok();
    TrayHandle { hwnd, thread }
}
