//! Portable Windows entry point. Does not require a resident process or service.
//! The signed-in user's engine owns single-instance, profile and worker policy.
//! A fresh, inherited pipe carries one draft. Never pass it on a command line.
#![windows_subsystem = "windows"]
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
    ptr::{null, null_mut},
    sync::mpsc::{Receiver, Sender, channel},
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    Security::Cryptography::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const ENGINE_SHA: &str = env!("KGW_DESKTOP_SHA256");
const TITLE: &str = "KaspaGateway V0.1.11";
const BACK: u32 = 0x1d130c;
const INK: u32 = 0xf7f4ed;
const FIELD: u32 = 0x362519;
const MINT: u32 = 0xc7df73;
const EDIT_ID: i32 = 110;
const OPEN_ERR: &str =
    "Cannot open KaspaGateway. Extract the complete ZIP into a new folder and try again.";
enum Status {
    Ready,
    Shown,
    Failed(&'static str),
    AlreadyOpen,
}

fn wide(t: &str) -> Vec<u16> {
    t.encode_utf16().chain(Some(0)).collect()
}

fn verify(file: &mut File) -> io::Result<()> {
    struct Provider(BCRYPT_ALG_HANDLE);
    impl Drop for Provider {
        fn drop(&mut self) {
            unsafe {
                BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
    struct Digest(BCRYPT_HASH_HANDLE);
    impl Drop for Digest {
        fn drop(&mut self) {
            unsafe {
                BCryptDestroyHash(self.0);
            }
        }
    }
    fn check(rc: i32) -> io::Result<()> {
        if rc < 0 {
            Err(io::Error::other("Cannot check engine identity"))
        } else {
            Ok(())
        }
    }
    let mut bytes = vec![0u8; 1024 * 1024];
    let mut digest = [0u8; 32];
    // SAFETY: Windows receives live buffers of the given length and the hash
    // handle is destroyed before its provider on every exit.
    unsafe {
        let mut alg = null_mut();
        check(BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            null(),
            0,
        ))?;
        let alg = Provider(alg);
        let mut hash = null_mut();
        check(BCryptCreateHash(
            alg.0,
            &mut hash,
            null_mut(),
            0,
            null(),
            0,
            0,
        ))?;
        let hash = Digest(hash);
        loop {
            let n = file.read(&mut bytes)?;
            if n == 0 {
                break;
            }
            check(BCryptHashData(hash.0, bytes.as_ptr(), n as u32, 0))?;
        }
        check(BCryptFinishHash(hash.0, digest.as_mut_ptr(), 32, 0))?;
    }
    let found: String = digest.iter().map(|n| format!("{n:02x}")).collect();
    if found != ENGINE_SHA {
        return Err(io::Error::other("Wrong engine version"));
    }
    Ok(())
}

fn verified_engine(dir: &Path) -> io::Result<(std::path::PathBuf, File)> {
    let target = dir.join("kaspa-gateway-desktop.exe");
    for p in [dir, target.as_path()] {
        if p.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Unexpected reparse point"));
        }
    }
    let mut file = File::options().read(true).share_mode(1).open(&target)?;
    verify(&mut file)?;
    Ok((target, file))
}

fn launch(status: &Sender<Status>, input: Receiver<Option<String>>) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| io::Error::other("no parent"))?
        .join("runtime");
    let (path, guard) = verified_engine(&dir)?;
    if let Ok(None) = input.try_recv() {
        return Ok(());
    }
    let mut child = Command::new(path)
        .current_dir(&dir)
        .env("KGW_NATIVE_EXPLORER_V1", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    drop(guard);
    let mut source = BufReader::new(child.stdout.take().unwrap());
    let mut sink = child.stdin.take().unwrap();
    let mut buffer = Vec::with_capacity(256);
    let mut transferred = false;
    loop {
        buffer.clear();
        if source.by_ref().take(4096).read_until(b'\n', &mut buffer)? == 0 {
            let code = child.try_wait()?;
            let _ = status.send(if code.is_some_and(|s| s.success()) {
                Status::AlreadyOpen
            } else {
                Status::Failed(OPEN_ERR)
            });
            return Ok(());
        }
        match buffer.as_slice() {
            b"KGW_READY_V1\n" | b"KGW_READY_V1\r\n" if !transferred => {
                transferred = true;
                let _ = status.send(Status::Ready);
                match input.recv() {
                    Ok(Some(draft)) => {
                        writeln!(sink, "DRAFT:{draft}")?;
                        sink.flush()?;
                    }
                    _ => {
                        sink.write_all(b"CANCEL\n")?;
                        sink.flush()?;
                        return Ok(());
                    }
                }
            }
            b"KGW_SHOWN_V1\n" | b"KGW_SHOWN_V1\r\n" => {
                let _=status.send(if transferred {Status::Shown} else {
                    Status::Failed("Explorer opened without transferring your input. Copy the address before closing this window.")
                });
                return Ok(());
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: all window and DC operations run on the owning thread.
    unsafe {
        match msg {
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let dc = w as HDC;
                let edit = msg == WM_CTLCOLOREDIT;
                let color = if edit { FIELD } else { BACK };
                SetTextColor(
                    dc,
                    if GetDlgCtrlID(l as HWND) == 101 {
                        MINT
                    } else {
                        INK
                    },
                );
                SetBkColor(dc, color);
                SetDCBrushColor(dc, color);
                GetStockObject(DC_BRUSH) as LRESULT
            }
            WM_SETFOCUS => {
                SetFocus(GetDlgItem(hwnd, EDIT_ID));
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}

fn labels() -> (&'static str, &'static str, &'static str) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // Only this first, pre-profile input uses the OS language. The complete
    // Explorer loads the user's saved language and currencies as usual.
    let lang = unsafe { GetUserDefaultUILanguage() } & 0x03ff;
    match lang {
        0x01 => (
            "\u{627}\u{644}\u{645}\u{633}\u{62a}\u{643}\u{634}\u{641}",
            "\u{639}\u{646}\u{648}\u{627}\u{646} Kaspa",
            "\u{64a}\u{645}\u{643}\u{646}\u{643} \u{643}\u{62a}\u{627}\u{628}\u{629} \u{627}\u{644}\u{639}\u{646}\u{648}\u{627}\u{646} \u{623}\u{648} \u{644}\u{635}\u{642}\u{647} \u{627}\u{644}\u{622}\u{646} \u{623}\u{62b}\u{646}\u{627}\u{621} \u{641}\u{62a}\u{62d} \u{627}\u{644}\u{628}\u{631}\u{646}\u{627}\u{645}\u{62c}.",
        ),
        0x07 => (
            "Explorer",
            "Kaspa-Adresse",
            "Sie k\u{f6}nnen bereits eine Adresse eingeben oder einf\u{fc}gen.",
        ),
        0x0a => (
            "Explorador",
            "Direcci\u{f3}n de Kaspa",
            "Ya puede escribir o pegar una direcci\u{f3}n.",
        ),
        0x0c => (
            "Explorateur",
            "Adresse Kaspa",
            "Vous pouvez d\u{e9}j\u{e0} saisir ou coller une adresse.",
        ),
        0x39 => (
            "\u{90f}\u{915}\u{94d}\u{938}\u{92a}\u{94d}\u{932}\u{94b}\u{930}\u{930}",
            "Kaspa \u{92a}\u{924}\u{93e}",
            "\u{906}\u{92a} \u{905}\u{92d}\u{940} \u{92a}\u{924}\u{93e} \u{91f}\u{93e}\u{907}\u{92a} \u{92f}\u{93e} \u{92a}\u{947}\u{938}\u{94d}\u{91f} \u{915}\u{930} \u{938}\u{915}\u{924}\u{947} \u{939}\u{948}\u{902}\u{964}",
        ),
        0x21 => (
            "Penjelajah",
            "Alamat Kaspa",
            "Anda sudah bisa mengetik atau menempelkan alamat.",
        ),
        0x11 => (
            "\u{30a8}\u{30af}\u{30b9}\u{30d7}\u{30ed}\u{30fc}\u{30e9}\u{30fc}",
            "Kaspa \u{30a2}\u{30c9}\u{30ec}\u{30b9}",
            "\u{4eca}\u{3059}\u{3050}\u{30a2}\u{30c9}\u{30ec}\u{30b9}\u{306e}\u{5165}\u{529b}\u{3084}\u{8cbc}\u{308a}\u{4ed8}\u{3051}\u{304c}\u{3067}\u{304d}\u{307e}\u{3059}\u{3002}",
        ),
        0x12 => (
            "\u{d0d0}\u{c0c9}\u{ae30}",
            "Kaspa \u{c8fc}\u{c18c}",
            "\u{c9c0}\u{ae08} \u{c8fc}\u{c18c}\u{b97c} \u{c785}\u{b825}\u{d558}\u{ac70}\u{b098} \u{bd99}\u{c5ec}\u{b123}\u{c744} \u{c218} \u{c788}\u{c2b5}\u{b2c8}\u{b2e4}.",
        ),
        0x19 => (
            "\u{41e}\u{431}\u{43e}\u{437}\u{440}\u{435}\u{432}\u{430}\u{442}\u{435}\u{43b}\u{44c}",
            "\u{410}\u{434}\u{440}\u{435}\u{441} Kaspa",
            "\u{423}\u{436}\u{435} \u{43c}\u{43e}\u{436}\u{43d}\u{43e} \u{432}\u{432}\u{435}\u{441}\u{442}\u{438} \u{438}\u{43b}\u{438} \u{432}\u{441}\u{442}\u{430}\u{432}\u{438}\u{442}\u{44c} \u{430}\u{434}\u{440}\u{435}\u{441}.",
        ),
        0x1f => (
            "Gezgin",
            "Kaspa adresi",
            "\u{15e}imdi adresi yazabilir veya yap\u{131}\u{15f}t\u{131}rabilirsiniz.",
        ),
        0x04 => (
            "\u{6d4f}\u{89c8}\u{5668}",
            "Kaspa \u{5730}\u{5740}",
            "\u{73b0}\u{5728}\u{53ef}\u{4ee5}\u{8f93}\u{5165}\u{6216}\u{7c98}\u{8d34}\u{5730}\u{5740}\u{3002}",
        ),
        _ => (
            "Explorer",
            "Kaspa Address",
            "Opening KaspaGateway\u{2026}  You can type or paste an address now.",
        ),
    }
}

fn main() {
    // SAFETY: Win32 controls, GDI objects and window lifetime are kept local
    // to the UI thread. The engine thread communicates only by owned values.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem() as i32;
        let px = |n: i32| (n * dpi + 48) / 96;
        let name = wide("KaspaGateway.Explorer.Entry.v1");
        let instance = GetModuleHandleW(null());
        let background = CreateSolidBrush(BACK);
        let cls = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hIcon: LoadIconW(instance, 1usize as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: background,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&cls) == 0 {
            return;
        }
        let width = px(670).min(GetSystemMetrics(SM_CXSCREEN));
        let height = px(208);
        let hwnd = CreateWindowExW(
            0,
            name.as_ptr(),
            wide(TITLE).as_ptr(),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        let mut fonts = Vec::new();
        let (title, address, note) = labels();
        for (id, label, y, h, size, weight) in [
            (101, title, 16, 32, 22, 600),
            (102, address, 58, 22, 14, 500),
            (EDIT_ID, "", 83, 32, 16, 400),
            (103, note, 129, 26, 13, 400),
        ] {
            let edit = id == EDIT_ID;
            let class = wide(if edit { "EDIT" } else { "STATIC" });
            let control = CreateWindowExW(
                if edit {
                    WS_EX_CLIENTEDGE
                } else if title.starts_with('\u{627}') {
                    WS_EX_RTLREADING
                } else {
                    0
                },
                class.as_ptr(),
                wide(label).as_ptr(),
                WS_CHILD
                    | WS_VISIBLE
                    | if edit {
                        WS_TABSTOP | ES_AUTOHSCROLL as u32
                    } else if title.starts_with('\u{627}') {
                        2
                    } else {
                        0
                    },
                px(24),
                px(y),
                rect.right - px(48),
                px(h),
                hwnd,
                id as HMENU,
                instance,
                null(),
            );
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            );
            fonts.push(font);
            SendMessageW(control, WM_SETFONT, font as usize, 1);
        }
        let field = GetDlgItem(hwnd, EDIT_ID);
        SendMessageW(field, 0x00c5, 128, 0); // EM_SETLIMITTEXT
        SendMessageW(field, 0x00d3, 3, (px(8) * 65537) as isize); // EM_SETMARGINS
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetFocus(field);
        UpdateWindow(hwnd);
        let (report, events) = channel();
        let (input, source) = channel();
        let worker = thread::spawn(move || {
            if launch(&report, source).is_err() {
                let _ = report.send(Status::Failed(OPEN_ERR));
            }
        });
        SetTimer(hwnd, 1, 16, None);
        let mut m = MSG::default();
        let mut done = false;
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if m.message == WM_KEYDOWN && m.wParam == VK_ESCAPE as usize {
                DestroyWindow(hwnd);
                continue;
            }
            if m.message == WM_KEYDOWN && m.wParam == 65 && GetKeyState(VK_CONTROL as i32) < 0 {
                SendMessageW(field, 0x00b1, 0, -1);
                continue;
            }
            if m.message == WM_TIMER && m.wParam == 1 {
                if let Ok(state) = events.try_recv() {
                    match state {
                        Status::Ready => {
                            let mut draft = [0u16; 129];
                            let n = GetWindowTextW(field, draft.as_mut_ptr(), 129).max(0) as usize;
                            SendMessageW(field, 0x00cf, 1, 0); // EM_SETREADONLY
                            let _ = input.send(Some(String::from_utf16_lossy(&draft[..n])));
                        }
                        Status::Shown => {
                            done = true;
                            DestroyWindow(hwnd);
                        }
                        Status::AlreadyOpen => {
                            done = true;
                            DestroyWindow(hwnd);
                        }
                        Status::Failed(text) => {
                            KillTimer(hwnd, 1);
                            MessageBoxW(
                                hwnd,
                                wide(text).as_ptr(),
                                wide(TITLE).as_ptr(),
                                MB_ICONERROR | MB_OK,
                            );
                            if GetWindowTextLengthW(field) == 0 {
                                DestroyWindow(hwnd);
                            } else {
                                SetWindowTextW(
                                    GetDlgItem(hwnd, 103),
                                    wide("Copy your address before closing this window.").as_ptr(),
                                );
                            }
                        }
                    }
                }
                continue;
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if !done {
            let _ = input.send(None);
        }
        let _ = worker.join();
        for font in fonts {
            DeleteObject(font);
        }
        UnregisterClassW(name.as_ptr(), instance);
        DeleteObject(background);
    }
}
