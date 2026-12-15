//! First input for the Windows portable bundle. Only the normal GUI with
//! inherited anonymous pipes opts in. Direct launches keep the standard path.
use std::{
    io::{self, BufRead, Read, Write},
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};
use tauri::Manager;
const OFF: u8 = 0;
const WAITING: u8 = 1;
const TRANSFER: u8 = 2;
const FINISHED: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(OFF);
static DRAFT: OnceLock<std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<String>>>> =
    OnceLock::new();

#[cfg(windows)]
fn inherited() -> bool {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileType(file: RawHandle) -> u32;
    }
    std::env::args_os().len() == 1
        && std::env::var("KGW_NATIVE_EXPLORER_V1").as_deref() == Ok("1")
        && unsafe {
            GetFileType(io::stdin().as_raw_handle()) == 3
                && GetFileType(io::stdout().as_raw_handle()) == 3
        }
}

pub(crate) fn arm() -> bool {
    #[cfg(windows)]
    if inherited() {
        STATE.store(WAITING, Ordering::Release);
        return true;
    }
    false
}
pub(crate) fn active() -> bool {
    matches!(STATE.load(Ordering::Acquire), WAITING | TRANSFER)
}

fn notify(msg: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "\n{msg}");
    let _ = out.flush();
}

fn reveal(app: &tauri::AppHandle) {
    if !active() {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        if window.show().is_ok() && STATE.swap(FINISHED, Ordering::AcqRel) != FINISHED {
            let _ = window.set_focus();
            notify("KGW_SHOWN_V1");
        }
    }
}

pub(crate) fn listen(app: &tauri::AppHandle) -> io::Result<()> {
    if !active() {
        return Ok(());
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    let _ = DRAFT.set(std::sync::Mutex::new(Some(receive)));
    let handle = app.clone();
    std::thread::Builder::new()
        .name("ExplorerInput".into())
        .spawn(move || {
            let mut line = String::new();
            let mut input = io::stdin().lock().take(1025);
            if input.read_line(&mut line).is_ok() && line.len() <= 1024 {
                if line == "CANCEL\n" && active() {
                    STATE.store(FINISHED, Ordering::Release);
                    handle.exit(0);
                    return;
                }
                if let Some(value) = line
                    .strip_prefix("DRAFT:")
                    .and_then(|s| s.strip_suffix('\n'))
                {
                    if value.chars().count() <= 128 && !value.chars().any(char::is_control) {
                        let _ = send.send(value.to_owned());
                        return;
                    }
                }
            }
            // A closed pipe must never leave the user's main window hidden.
            reveal(&handle);
        })?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        reveal(&handle);
    });
    Ok(())
}

#[tauri::command]
pub(crate) async fn kgw_explorer_first_input_v1(window: tauri::WebviewWindow) -> Option<String> {
    if window.label() != "main"
        || STATE
            .compare_exchange(WAITING, TRANSFER, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        return None;
    }
    let receive = DRAFT.get()?.lock().ok()?.take()?;
    notify("KGW_READY_V1");
    let draft = tokio::time::timeout(Duration::from_secs(4), receive)
        .await
        .ok()?
        .ok()?;
    active().then_some(draft)
}

#[tauri::command]
pub(crate) fn kgw_explorer_show_v1(window: tauri::WebviewWindow) {
    if window.label() == "main" && STATE.load(Ordering::Acquire) == TRANSFER {
        reveal(window.app_handle());
    }
}
