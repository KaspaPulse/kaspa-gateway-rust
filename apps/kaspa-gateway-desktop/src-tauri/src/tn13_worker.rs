//! TN13 lives only in the existing, supervised Windows self-worker.
use super::{
    KgwOfficialShutdownFailureV1, KgwPostReadyStopOutcomeV1, KgwSupervisedStopContextV1,
    kgw_execute_supervised_stop_request_v1, kgw_write_startup_control_v1,
};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::Read,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

type Call = unsafe extern "system" fn(u32, *const u8, usize, *mut u8, usize) -> i32;
fn load() -> Result<Call, String> {
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let path = exe.with_file_name("kgw_tn13.dll");
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .map_err(|e| format!("TN13 engine unavailable: {e}"))?;
    if path.canonicalize().map_err(|e| e.to_string())? != path {
        return Err("TN13 engine path redirected".into());
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        != env!("KGW_TN13_SHA256")
    {
        return Err("TN13 engine hash mismatch".into());
    }
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // Keep the verified file locked through loading. This worker owns the module
    // until process exit, including TLS destructors from the native runtime.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return Err(format!("TN13 load: {}", std::io::Error::last_os_error()));
    }
    let entry = unsafe { GetProcAddress(module, c"kgw_tn13_v1".as_ptr().cast()) }
        .ok_or("TN13 entrypoint missing")?;
    // The pinned build exports exactly the v1 system ABI.
    Ok(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Call>(entry) })
}
fn invoke(call: Call, op: u32, payload: &[u8]) -> Result<String, String> {
    let mut out = vec![0u8; 65536];
    // No pointer is retained by the callee.
    let n = unsafe {
        call(
            op,
            payload.as_ptr(),
            payload.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    };
    let data = out
        .get(..n.unsigned_abs() as usize)
        .ok_or("TN13 invalid response length")?;
    let msg = std::str::from_utf8(data)
        .map_err(|_| "TN13 invalid response encoding")?
        .to_owned();
    if n < 0 { Err(msg) } else { Ok(msg) }
}
pub(super) fn run(
    context: KgwSupervisedStopContextV1<'_>,
    startup: Option<&Path>,
    payload: Vec<u8>,
) -> Result<KgwPostReadyStopOutcomeV1, String> {
    let path = startup.ok_or("missing startup path")?;
    let call = load()?;
    let ready = invoke(call, 1, &payload)?;
    if let Err(e) = kgw_write_startup_control_v1(
        Some(path),
        context.role,
        context.network,
        "READY",
        Some(&ready),
        None,
    ) {
        invoke(call, 3, &[])?;
        return Err(e);
    }
    Ok(kgw_execute_supervised_stop_request_v1(
        context,
        move || match invoke(call, 2, &[]) {
            Ok(_) => Ok(None),
            Err(e) => Ok(Some(e)),
        },
        move || invoke(call, 3, &[]).map_err(KgwOfficialShutdownFailureV1::not_proven),
    ))
}
