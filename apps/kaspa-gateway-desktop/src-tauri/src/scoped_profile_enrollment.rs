//! Windows-native approved profile loading. No UI-provided file path, no
//! plaintext profile fallback, no network start. The operator must explicitly
//! provision the protected bundle using a trusted local enrollment workflow.
//! Threat boundary: the current Windows user is trusted; the WebView is not.
#![cfg(all(windows, feature = "official-kaspa-runtime-mainline"))]
use kaspa_gateway_rk_node::{
    KgwNetwork,
    kgw_scoped_desktop::{self, ScopedRpcClientTls},
};
use serde::Deserialize;
use std::{
    ffi::c_void,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LocalFree},
    Security::{
        ACE_HEADER, ACL, ACL_REVISION, ACL_SIZE_INFORMATION, AclSizeInformation,
        AddAccessAllowedAceEx,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo},
        CreateWellKnownSid,
        Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation, GetLengthSid,
        GetSecurityDescriptorControl, GetTokenInformation, InitializeAcl,
        InitializeSecurityDescriptor, IsValidSid, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
        SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
        SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinLocalSystemSid,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};
const ROOT: &str = "KaspaGateway-RC21-ScopedProfiles";
const BUNDLE: &str = "approved-profiles.v1.dpapi";
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROFILES: usize = 16;
const MAX_PEM: usize = 128 * 1024;
const REPARSE: u32 = 0x400;
const OPEN_REPARSE_POINT: u32 = 0x00200000;
const ENTROPY: &[u8] = b"KaspaGateway-RC21-ScopedProfiles-v1";

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0.cast());
            }
        }
    }
}
fn wipe(data: &mut [u8]) {
    for b in data {
        unsafe {
            ptr::write_volatile(b, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}
pub(crate) struct Plaintext(CRYPT_INTEGER_BLOB);
impl Plaintext {
    pub(crate) fn as_bytes(&self) -> &[u8] {
        // The constructor checks the DPAPI allocation and its bounded length.
        unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
    }
}
impl Drop for Plaintext {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // The buffer and byte count originate from the Windows DPAPI API.
            unsafe {
                if self.0.cbData as usize <= MAX_BYTES {
                    wipe(std::slice::from_raw_parts_mut(
                        self.0.pbData,
                        self.0.cbData as usize,
                    ));
                }
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}
struct UserToken {
    _handle: Handle,
    storage: Vec<usize>,
}
impl UserToken {
    fn current() -> Result<Self, String> {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err("native current-user token unavailable".into());
        }
        let handle = Handle(token);
        let mut len = 0u32;
        unsafe {
            GetTokenInformation(handle.0, TokenUser, ptr::null_mut(), 0, &mut len);
        }
        if len < size_of::<TOKEN_USER>() as u32 || len > 65536 {
            return Err("native user SID size invalid".into());
        }
        let mut storage = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                handle.0,
                TokenUser,
                storage.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        } == 0
        {
            return Err("native user SID unavailable".into());
        }
        let value = Self {
            _handle: handle,
            storage,
        };
        if unsafe { IsValidSid(value.sid()) } == 0 {
            return Err("native user SID invalid".into());
        }
        Ok(value)
    }
    fn sid(&self) -> PSID {
        unsafe { (*self.storage.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}
pub(crate) fn private_file_acl(file: &File) -> Result<(), String> {
    let user = UserToken::current()?;
    let mut descriptor = Descriptor(ptr::null_mut());
    let mut owner: PSID = ptr::null_mut();
    let mut dacl: *mut ACL = ptr::null_mut();
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor.0,
        )
    };
    if result != 0 || descriptor.0.is_null() || owner.is_null() || dacl.is_null() {
        return Err("approved bundle requires explicit owner and DACL".into());
    }
    if unsafe { IsValidSid(owner) == 0 || EqualSid(owner, user.sid()) == 0 } {
        return Err("approved bundle is not owned by current Windows user".into());
    }
    let mut control = 0u16;
    let mut revision = 0u32;
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0
        || control & SE_DACL_PROTECTED == 0
    {
        return Err("approved bundle DACL must have inheritance disabled".into());
    }
    let mut info: ACL_SIZE_INFORMATION = unsafe { zeroed() };
    if unsafe {
        GetAclInformation(
            dacl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
        || info.AceCount == 0
        || info.AceCount > 64
    {
        return Err("approved bundle DACL invalid".into());
    }
    let mut user_grant = false;
    for index in 0..info.AceCount {
        let mut ace: *mut c_void = ptr::null_mut();
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 || ace.is_null() {
            return Err("approved bundle ACE unavailable".into());
        }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        // Only ordinary explicit access-allowed ACEs for the current user and
        // LocalSystem are accepted. No inherited/object/callback/unknown ACE.
        if header.AceType != 0 || header.AceFlags != 0 || header.AceSize < 16 {
            return Err("approved bundle has an unsupported access entry".into());
        }
        let sid = unsafe { ace.cast::<u8>().add(8).cast::<c_void>() };
        let subauthorities = unsafe { *sid.cast::<u8>().add(1) } as usize;
        if 8 + 8 + subauthorities * 4 > header.AceSize as usize || unsafe { IsValidSid(sid) } == 0 {
            return Err("approved bundle access SID invalid".into());
        }
        if unsafe { GetLengthSid(sid) } as usize + 8 > header.AceSize as usize {
            return Err("approved bundle access SID size invalid".into());
        }
        if unsafe { EqualSid(sid, user.sid()) } != 0 {
            user_grant = true;
        } else if unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } == 0 {
            return Err(
                "approved bundle grants access outside current user and LocalSystem".into(),
            );
        }
    }
    if !user_grant {
        return Err("approved bundle lacks explicit user grant".into());
    }
    Ok(())
}

pub(crate) fn read_protected_bundle(path: &Path) -> Result<Vec<u8>, String> {
    // Refuse reparse ancestry and open the final component without following
    // a reparse point; inspect the actual open handle, not a second path lookup.
    let parent = path.parent().ok_or("approved bundle path invalid")?;
    crate::startup_gui_entry::verify_plain_ancestry(parent)
        .map_err(|_| "approved bundle ancestry refused")?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| "approved bundle unavailable")?;
    let metadata = file
        .metadata()
        .map_err(|_| "approved bundle metadata unavailable")?;
    if !metadata.is_file()
        || metadata.file_attributes() & REPARSE != 0
        || metadata.len() == 0
        || metadata.len() > MAX_BYTES as u64
    {
        return Err("approved bundle must be a bounded plain file".into());
    }
    private_file_acl(&file)?;
    let mut data = Vec::with_capacity(metadata.len() as usize);
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| "approved bundle read failed")?;
    if data.is_empty() || data.len() > MAX_BYTES {
        return Err("approved bundle size refused".into());
    }
    Ok(data)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedBundle {
    version: u32,
    profiles: Vec<SealedProfile>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedProfile {
    id: String,
    network: String,
    endpoint: String,
    server_dns_name: String,
    server_ca_pem: String,
    client_chain_pem: String,
    client_key_pem: String,
}
impl Drop for SealedProfile {
    fn drop(&mut self) {
        unsafe {
            wipe(self.client_key_pem.as_mut_vec());
        }
    }
}
fn decode_profiles(bytes: &[u8]) -> Result<Vec<(String, KgwNetwork, ScopedRpcClientTls)>, String> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("approved enrollment payload size refused".into());
    }
    let bundle: SealedBundle =
        serde_json::from_slice(bytes).map_err(|_| "approved enrollment schema invalid")?;
    if bundle.version != 1 || bundle.profiles.len() > MAX_PROFILES {
        return Err("approved enrollment version or count invalid".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(bundle.profiles.len());
    for mut p in bundle.profiles {
        if p.id.is_empty()
            || p.id.len() > 64
            || !p
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !seen.insert(p.id.clone())
            || p.network != "testnet10"
        {
            return Err("approved enrollment identifier or network refused".into());
        }
        let endpoint = p
            .endpoint
            .parse::<std::net::SocketAddrV4>()
            .map_err(|_| "approved numeric endpoint required")?;
        for pem in [&p.server_ca_pem, &p.client_chain_pem, &p.client_key_pem] {
            if pem.is_empty() || pem.len() > MAX_PEM {
                return Err("approved enrollment credential size refused".into());
            }
        }
        let config = ScopedRpcClientTls::new(
            endpoint,
            std::mem::take(&mut p.server_dns_name),
            std::mem::take(&mut p.server_ca_pem).into_bytes(),
            std::mem::take(&mut p.client_chain_pem).into_bytes(),
            std::mem::take(&mut p.client_key_pem).into_bytes(),
        )
        .map_err(|_| "approved enrollment TLS policy refused")?;
        out.push((std::mem::take(&mut p.id), KgwNetwork::Testnet10, config));
    }
    Ok(out)
}
fn unseal(ciphertext: &mut [u8]) -> Result<Plaintext, String> {
    unseal_for_entropy(ciphertext, ENTROPY)
}
pub(crate) fn unseal_for_entropy(
    ciphertext: &mut [u8],
    purpose: &[u8],
) -> Result<Plaintext, String> {
    if ciphertext.is_empty()
        || ciphertext.len() > MAX_BYTES
        || purpose.is_empty()
        || purpose.len() > 256
    {
        return Err("approved protected payload bounds refused".into());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_mut_ptr(),
    };
    let mut entropy = purpose.to_vec();
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_mut_ptr(),
    };
    let mut output = Plaintext(CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    });
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            ptr::null_mut(),
            &entropy,
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    };
    if ok == 0
        || output.0.pbData.is_null()
        || output.0.cbData == 0
        || output.0.cbData as usize > MAX_BYTES
    {
        return Err("approved Windows-protected enrollment refused".into());
    }
    Ok(output)
}

/// Trusted native enrollment only. Plaintext stays in the caller's wiping buffer.
pub(crate) fn seal_for_entropy(plaintext: &mut [u8], purpose: &[u8]) -> Result<Vec<u8>, String> {
    if plaintext.is_empty()
        || plaintext.len() > MAX_BYTES
        || purpose.is_empty()
        || purpose.len() > 256
    {
        return Err("native protected payload bounds refused".into());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_mut_ptr(),
    };
    let mut entropy = purpose.to_vec();
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_mut_ptr(),
    };
    let mut output = Plaintext(CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    });
    let ok = unsafe {
        CryptProtectData(
            &input,
            ptr::null(),
            &entropy,
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    };
    if ok == 0
        || output.0.pbData.is_null()
        || output.0.cbData == 0
        || output.0.cbData as usize > MAX_BYTES
    {
        return Err("native current-user protection failed".into());
    }
    Ok(output.as_bytes().to_vec())
}

/// Apply an explicit, non-inherited current-user/LocalSystem DACL to an owned handle.
/// No ownership takeover is permitted, even if the process has administrative rights.
pub(crate) fn harden_owned_file(file: &File) -> Result<(), String> {
    set_private_acl(file, false)
}
/// Only for handles obtained by create_new (or a directory just created by us).
/// An elevated token may default new objects to Administrators ownership; replace
/// that creator default with the current user's SID before writing any bytes.
pub(crate) fn harden_created_file(file: &File) -> Result<(), String> {
    set_private_acl(file, true)
}
fn private_acl_storage(user: &UserToken) -> Result<Vec<usize>, String> {
    let mut system = [0u32; 17];
    let mut system_len = std::mem::size_of_val(&system) as u32;
    if unsafe {
        CreateWellKnownSid(
            WinLocalSystemSid,
            ptr::null_mut(),
            system.as_mut_ptr().cast(),
            &mut system_len,
        )
    } == 0
    {
        return Err("native LocalSystem SID unavailable".into());
    }
    let user_len = unsafe { GetLengthSid(user.sid()) };
    let acl_len = size_of::<ACL>() + 16 + user_len as usize + system_len as usize;
    let mut storage = vec![0usize; acl_len.div_ceil(size_of::<usize>())];
    let acl = storage.as_mut_ptr().cast::<ACL>();
    const FILE_ALL_ACCESS_MASK: u32 = 0x001f01ff;
    if unsafe { InitializeAcl(acl, acl_len as u32, ACL_REVISION) } == 0
        || unsafe { AddAccessAllowedAceEx(acl, ACL_REVISION, 0, FILE_ALL_ACCESS_MASK, user.sid()) }
            == 0
        || unsafe {
            AddAccessAllowedAceEx(
                acl,
                ACL_REVISION,
                0,
                FILE_ALL_ACCESS_MASK,
                system.as_mut_ptr().cast(),
            )
        } == 0
    {
        return Err("native protected DACL construction failed".into());
    }
    Ok(storage)
}
fn set_private_acl(file: &File, created: bool) -> Result<(), String> {
    let user = UserToken::current()?;
    let mut descriptor = Descriptor(ptr::null_mut());
    let mut owner: PSID = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor.0,
        )
    };
    if status != 0
        || owner.is_null()
        || unsafe { IsValidSid(owner) == 0 }
        || (!created && unsafe { EqualSid(owner, user.sid()) == 0 })
    {
        return Err("native enrollment file is not owned by current user".into());
    }
    let mut storage = private_acl_storage(&user)?;
    let acl = storage.as_mut_ptr().cast::<ACL>();
    let status = unsafe {
        SetSecurityInfo(
            file.as_raw_handle().cast(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION,
            user.sid(),
            ptr::null_mut(),
            acl,
            ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err("native protected DACL application failed".into());
    }
    private_file_acl(file)
}

pub(crate) fn ensure_owned_directory(path: &Path) -> Result<File, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    let parent = path.parent().ok_or("native enrollment directory invalid")?;
    crate::startup_gui_entry::verify_plain_ancestry(parent)
        .map_err(|_| "native enrollment ancestry refused")?;
    // The owner and protected DACL are supplied at creation, so even an elevated
    // creator never leaves an Administrators-owned or inherited-access directory.
    let user = UserToken::current()?;
    let mut acl = private_acl_storage(&user)?;
    let mut descriptor: SECURITY_DESCRIPTOR = unsafe { zeroed() };
    let sd = (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast();
    if unsafe { InitializeSecurityDescriptor(sd, 1) } == 0
        || unsafe { SetSecurityDescriptorOwner(sd, user.sid(), 0) } == 0
        || unsafe { SetSecurityDescriptorDacl(sd, 1, acl.as_mut_ptr().cast(), 0) } == 0
        || unsafe { SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) } == 0
    {
        return Err("native directory security descriptor unavailable".into());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) } == 0
        && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
    {
        return Err("native enrollment directory unavailable".into());
    }
    crate::startup_gui_entry::verify_plain_ancestry(path)
        .map_err(|_| "native enrollment ancestry refused")?;
    // No delete sharing: the directory cannot be substituted while this handle lives.
    let dir = OpenOptions::new()
        .read(true)
        .access_mode(0x000e0000)
        .share_mode(3)
        .custom_flags(OPEN_REPARSE_POINT | 0x02000000)
        .open(path)
        .map_err(|_| "native enrollment directory handle unavailable")?;
    let meta = dir
        .metadata()
        .map_err(|_| "native enrollment directory metadata unavailable")?;
    if !meta.is_dir() || meta.file_attributes() & REPARSE != 0 {
        return Err("native enrollment directory is not plain".into());
    }
    harden_owned_file(&dir)?;
    Ok(dir)
}

/// Atomic ciphertext/public-output persistence. This function never receives private PEM
/// except after seal_for_entropy has returned ciphertext.
pub(crate) fn write_atomic_owned(path: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err("native enrollment output bounds refused".into());
    }
    let parent = path
        .parent()
        .ok_or("native enrollment output path invalid")?;
    let _directory = ensure_owned_directory(parent)?;
    match fs::symlink_metadata(path) {
        Ok(_) => {
            if !replace {
                return Err("native enrollment output already exists".into());
            }
            read_protected_bundle(path)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err("native enrollment output metadata unavailable".into()),
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "native enrollment clock unavailable")?
        .as_nanos();
    let temp = parent.join(format!(
        ".enrollment-{}-{stamp}-{sequence}.tmp",
        std::process::id()
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(0)
            .access_mode(0xc00e0000)
            .custom_flags(OPEN_REPARSE_POINT)
            .open(&temp)
            .map_err(|_| "native enrollment temporary file unavailable")?;
        harden_created_file(&file)?;
        file.write_all(bytes)
            .map_err(|_| "native enrollment output write failed")?;
        file.sync_all()
            .map_err(|_| "native enrollment output flush failed")?;
        drop(file);
        let from: Vec<u16> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let flags = 0x8 | if replace { 0x1 } else { 0 };
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
            return Err("native enrollment atomic replace failed".into());
        }
        if read_protected_bundle(path)? != bytes {
            return Err("native enrollment output readback differs".into());
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub(crate) fn validate_client_bundle(bytes: &[u8]) -> Result<(), String> {
    decode_profiles(bytes).map(|_| ())
}
/// Native read-only selection for explicit authenticated preflight. The caller
/// supplies an identifier, never a filesystem path. No profile registry is changed.
pub(crate) fn load_current_user_profile(id: &str) -> Result<ScopedRpcClientTls, String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("approved profile identifier refused".into());
    }
    let base = crate::startup_gui_entry::local_app_data()
        .map_err(|_| "Windows local data folder unavailable")?;
    let path = base.join(ROOT).join(BUNDLE);
    let mut ciphertext = read_protected_bundle(&path)?;
    let plain = unseal(&mut ciphertext)?;
    let profiles = decode_profiles(plain.as_bytes())?;
    let mut selected = None;
    for (profile_id, network, config) in profiles {
        if profile_id == id {
            if network != KgwNetwork::Testnet10 || selected.is_some() {
                return Err("exact approved Testnet10 profile required".into());
            }
            selected = Some(config);
        }
    }
    selected.ok_or_else(|| "approved profile identifier is not enrolled".into())
}

/// Native bootstrap only: no auto-connection, no credential material in return
/// values or logs. Missing enrollment is normal; malformed enrollment fails closed.
pub(crate) fn load_current_user() -> Result<usize, String> {
    let base = crate::startup_gui_entry::local_app_data()
        .map_err(|_| "Windows local data folder unavailable")?;
    let path = base.join(ROOT).join(BUNDLE);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("approved bundle metadata unavailable".into()),
        Ok(_) => {}
    }
    let mut data = read_protected_bundle(&path)?;
    let plain = unseal(&mut data)?;
    let bytes = unsafe { std::slice::from_raw_parts(plain.0.pbData, plain.0.cbData as usize) };
    let profiles = decode_profiles(bytes)?;
    kgw_scoped_desktop::replace_approved_profiles_v1(profiles)
}

static BOOTSTRAP: std::sync::OnceLock<Result<usize, String>> = std::sync::OnceLock::new();
pub(crate) fn bootstrap() -> Result<usize, String> {
    BOOTSTRAP.get_or_init(load_current_user).clone()
}
pub(crate) fn require_bootstrap() -> Result<(), String> {
    match BOOTSTRAP.get() {
        Some(Ok(_)) => Ok(()),
        Some(Err(error)) => Err(error.clone()),
        None => Err("native protected enrollment not initialized".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> serde_json::Value {
        serde_json::json!({"version":1,"profiles":[
            {"id":"qa","network":"testnet10","endpoint":"100.64.1.1:36229","server_dns_name":"kgw-qa.test",
            "server_ca_pem":"public synthetic fixture","client_chain_pem":"public synthetic fixture","client_key_pem":"NONSECRET_TEST_FIXTURE"}
        ]})
    }
    fn decode(
        v: &serde_json::Value,
    ) -> Result<Vec<(String, KgwNetwork, ScopedRpcClientTls)>, String> {
        decode_profiles(&serde_json::to_vec(v).unwrap())
    }
    #[test]
    fn valid_schema_is_native_scoped_only() {
        let p = decode(&fixture()).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].0, "qa");
        assert_eq!(p[0].2.url(), "https://100.64.1.1:36229");
    }
    #[test]
    fn empty_or_unknown_schema_rejected() {
        assert!(decode_profiles(b"").is_err());
        let mut v = fixture();
        v["unexpected"] = true.into();
        assert!(decode(&v).is_err());
        v = fixture();
        v["version"] = 2.into();
        assert!(decode(&v).is_err());
    }
    #[test]
    fn duplicate_profiles_rejected() {
        let mut v = fixture();
        let p = v["profiles"][0].clone();
        v["profiles"].as_array_mut().unwrap().push(p);
        assert!(decode(&v).is_err());
    }
    #[test]
    fn wrong_network_public_endpoint_and_paths_rejected() {
        for (field, value) in [
            ("network", "mainnet"),
            ("endpoint", "8.8.8.8:36229"),
            ("id", "../qa"),
            ("server_dns_name", "https://kgw.test"),
        ] {
            let mut v = fixture();
            v["profiles"][0][field] = value.into();
            assert!(decode(&v).is_err());
        }
    }
    #[test]
    fn native_windows_protection_roundtrip_synthetic_only() {
        use windows_sys::Win32::Security::Cryptography::CryptProtectData;
        let mut data = serde_json::to_vec(&fixture()).unwrap();
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_mut_ptr(),
        };
        let mut entropy = ENTROPY.to_vec();
        let entropy = CRYPT_INTEGER_BLOB {
            cbData: entropy.len() as u32,
            pbData: entropy.as_mut_ptr(),
        };
        let mut sealed = Plaintext(CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        });
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut sealed.0,
            )
        };
        assert_ne!(ok, 0);
        assert!(!sealed.0.pbData.is_null());
        assert!(sealed.0.cbData > 0);
        assert!((sealed.0.cbData as usize) <= MAX_BYTES);
        let ciphertext =
            unsafe { std::slice::from_raw_parts_mut(sealed.0.pbData, sealed.0.cbData as usize) };
        let decoded = unseal(ciphertext).expect("native synthetic DPAPI roundtrip");
        let bytes =
            unsafe { std::slice::from_raw_parts(decoded.0.pbData, decoded.0.cbData as usize) };
        assert_eq!(bytes, data.as_slice());
        let profiles = decode_profiles(bytes).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].2.url(), "https://100.64.1.1:36229");
        wipe(&mut data);
    }
    #[test]
    fn plaintext_not_accepted_as_windows_protected_bundle() {
        let mut v = serde_json::to_vec(&fixture()).unwrap();
        assert!(unseal(&mut v).is_err());
    }
    #[test]
    fn native_atomic_owned_public_fixture_only() {
        // Exercises actual Windows ownership/ACL/atomic replacement with public,
        // noncredential bytes in a unique test-only directory. No enrollment key,
        // certificate, node, network listener or operational profile is created.
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = crate::startup_gui_entry::local_app_data().unwrap();
        let cleanup = Cleanup(base.join(format!(
            "KGW-Native-Storage-Synthetic-{}-{stamp}",
            std::process::id()
        )));
        let dir =
            ensure_owned_directory(&cleanup.0).expect("create explicitly protected test directory");
        private_file_acl(&dir).expect("directory owner and explicit user/System ACL");
        drop(dir);
        let path = cleanup.0.join("public-fixture.json");
        let first = b"{\"synthetic_public_fixture\":1}";
        let second = b"{\"synthetic_public_fixture\":2}";
        write_atomic_owned(&path, first, false).expect("initial protected atomic write");
        assert_eq!(read_protected_bundle(&path).unwrap(), first);
        assert!(write_atomic_owned(&path, second, false).is_err());
        assert_eq!(read_protected_bundle(&path).unwrap(), first);
        write_atomic_owned(&path, second, true).expect("atomic protected replacement");
        assert_eq!(read_protected_bundle(&path).unwrap(), second);
    }
}
