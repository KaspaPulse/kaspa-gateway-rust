//! Windows OpenCL adapter for the pinned upstream Kaspa kernel.
use anyhow::{bail, ensure, Result};
use std::{
    ffi::{c_void, CStr},
    ptr::null_mut,
    time::Instant,
};
type H = *mut c_void;
const Z: H = null_mut();
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(n: *const u16, f: H, flags: u32) -> H;
    fn GetProcAddress(m: H, n: *const u8) -> H;
    fn FreeLibrary(m: H) -> i32;
}
macro_rules! api {
    ($l:expr,$n:ident,$t:ty) => {{
        let p = GetProcAddress($l, concat!(stringify!($n), "\0").as_ptr());
        ensure!(!p.is_null(), "missing {}", stringify!($n));
        std::mem::transmute::<H, $t>(p)
    }};
}
macro_rules! ok {
    ($x:expr) => {{
        let e = $x;
        ensure!(e == 0, "OpenCL {} returned {}", stringify!($x), e);
    }};
}
type Release = unsafe extern "system" fn(H) -> i32;
#[derive(Default)]
pub struct Engine {
    l: H,
    ctx: H,
    q: H,
    k: H,
    buf: [H; 6],
    owned: Vec<(H, Release)>,
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            for (h, f) in self.owned.drain(..).rev() {
                f(h);
            }
            if !self.l.is_null() {
                FreeLibrary(self.l);
            }
        }
    }
}
impl Engine {
    fn devices(&mut self) -> Result<Vec<(String, H)>> {
        unsafe {
            let name: Vec<u16> = "OpenCL.dll\0".encode_utf16().collect();
            self.l = LoadLibraryExW(name.as_ptr(), Z, 0x800);
            let l = self.l;
            ensure!(!l.is_null(), "OpenCL unavailable");
            let platforms = api!(l, clGetPlatformIDs, unsafe extern "system" fn(u32, *mut H, *mut u32) -> i32);
            let devices = api!(l, clGetDeviceIDs, unsafe extern "system" fn(H, u64, u32, *mut H, *mut u32) -> i32);
            let info = api!(l, clGetDeviceInfo, unsafe extern "system" fn(H, u32, usize, H, H) -> i32);
            let mut ps = [Z; 32];
            let mut np = 0;
            ok!(platforms(32, ps.as_mut_ptr(), &mut np));
            ensure!(np <= 32);
            let mut list = vec![];
            for &p in ps.iter().take(np as usize) {
                let mut ds = [Z; 32];
                let mut nd = 0;
                let e = devices(p, 4, 32, ds.as_mut_ptr(), &mut nd);
                if e == -1 {
                    continue;
                }
                ok!(e);
                ensure!(nd <= 32);
                for &d in ds.iter().take(nd as usize) {
                    let mut label = String::new();
                    for key in [0x102c, 0x102b, 0x102d] {
                        let mut buf = [0u8; 512];
                        ok!(info(d, key, 512, buf.as_mut_ptr().cast(), Z));
                        label.push_str(&CStr::from_bytes_until_nul(&buf)?.to_string_lossy());
                        label.push('|');
                    }
                    let mut uuid = [0u8; 16];
                    let id = if info(d, 0x106A, 16, uuid.as_mut_ptr().cast(), Z) == 0 && uuid != [0; 16] {
                        format!("GPU-CL-{:032x}", u128::from_be_bytes(uuid))
                    } else {
                        use std::hash::{Hash, Hasher};
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        label.hash(&mut h);
                        format!("GPU-CL-{:016x}", h.finish())
                    };
                    list.push((id, d));
                }
            }
            Ok(list)
        }
    }
    pub fn first() -> Option<String> {
        let mut e = Self::default();
        let list = e.devices().ok()?;
        list.iter().find(|(id, _)| list.iter().filter(|(k, _)| k == id).count() == 1).map(|v| v.0.clone())
    }
    pub fn new(id: &str) -> Result<Self> {
        unsafe {
            let mut x = Self::default();
            let list = x.devices()?;
            let mut found = list.iter().filter(|v| v.0 == id);
            let d = found.next().ok_or_else(|| anyhow::anyhow!("OpenCL device gone"))?.1;
            ensure!(found.next().is_none(), "ambiguous OpenCL device");
            let l = x.l;
            let mut err = 0;
            macro_rules! keep {
                ($v:expr,$f:ident) => {{
                    let release = api!(l, $f, Release);
                    let h = $v;
                    ok!(err);
                    ensure!(!h.is_null());
                    x.owned.push((h, release));
                    h
                }};
            }
            x.ctx = keep!(
                api!(l, clCreateContext, unsafe extern "system" fn(H, u32, *const H, H, H, &mut i32) -> H)(Z, 1, &d, Z, Z, &mut err),
                clReleaseContext
            );
            x.q = keep!(
                api!(l, clCreateCommandQueue, unsafe extern "system" fn(H, H, u64, &mut i32) -> H)(x.ctx, d, 0, &mut err),
                clReleaseCommandQueue
            );
            let src = include_bytes!("../third-party/kgw-opencl/kaspa-opencl.cl");
            let prog =
                keep!(
                    api!(
                        l,
                        clCreateProgramWithSource,
                        unsafe extern "system" fn(H, u32, *const *const u8, *const usize, &mut i32) -> H
                    )(x.ctx, 1, &src.as_ptr(), &src.len(), &mut err),
                    clReleaseProgram
                );
            let status = api!(l, clBuildProgram, unsafe extern "system" fn(H, u32, *const H, H, H, H) -> i32)(prog, 1, &d, Z, Z, Z);
            if status != 0 {
                let mut buf = [0u8; 8192];
                api!(l, clGetProgramBuildInfo, unsafe extern "system" fn(H, H, u32, usize, H, H) -> i32)(
                    prog,
                    d,
                    0x1183,
                    8192,
                    buf.as_mut_ptr().cast(),
                    Z,
                );
                bail!("OpenCL build {} {}", status, String::from_utf8_lossy(&buf).trim_matches('\0'))
            }
            x.k = keep!(
                api!(l, clCreateKernel, unsafe extern "system" fn(H, *const i8, &mut i32) -> H)(
                    prog,
                    c"heavy_hash".as_ptr(),
                    &mut err
                ),
                clReleaseKernel
            );
            for (i, size) in [72, 4096, 32, 8, 8, 32].into_iter().enumerate() {
                x.buf[i] = keep!(
                    api!(l, clCreateBuffer, unsafe extern "system" fn(H, u64, usize, H, &mut i32) -> H)(x.ctx, 1, size, Z, &mut err),
                    clReleaseMemObject
                );
            }
            Ok(x)
        }
    }
    fn write(&self, i: usize, b: &[u8]) -> Result<()> {
        unsafe {
            ok!(api!(self.l, clEnqueueWriteBuffer, unsafe extern "system" fn(H, H, u32, usize, usize, *const u8, u32, H, H) -> i32)(
                self.q,
                self.buf[i],
                1,
                0,
                b.len(),
                b.as_ptr(),
                0,
                Z,
                Z
            ));
            Ok(())
        }
    }
    fn successor(mut t: [u8; 32]) -> Result<[u8; 32]> {
        for b in &mut t {
            let (v, c) = b.overflowing_add(1);
            *b = v;
            if !c {
                return Ok(t);
            }
        }
        bail!("maximum target")
    }
    pub fn set_work(&mut self, h: &[u8; 72], m: &[u8; 4096], t: [u8; 32]) -> Result<()> {
        self.write(0, h)?;
        self.write(1, m)?;
        self.write(2, &Self::successor(t)?)
    }
    pub fn verify_boundary(&mut self, n: u64, h: [u8; 32]) -> Result<()> {
        ensure!(n != 0);
        self.write(2, &h)?;
        ensure!(self.search_batch(n, 1)?.is_none(), "OpenCL equality mismatch");
        self.write(2, &Self::successor(h)?)?;
        ensure!(self.search_batch(n, 1)? == Some(n), "OpenCL consensus mismatch");
        Ok(())
    }
    pub fn search_batch(&mut self, seed: u64, count: u32) -> Result<Option<u64>> {
        unsafe {
            ensure!(count.is_power_of_two() && count <= 65536 && seed >= count as u64);
            let start = Instant::now();
            self.write(3, &seed.to_le_bytes())?;
            self.write(4, &[0; 8])?;
            let arg = api!(self.l, clSetKernelArg, unsafe extern "system" fn(H, u32, usize, *const c_void) -> i32);
            for (i, v) in [count as u64, u64::MAX, 0].iter().enumerate() {
                ok!(arg(self.k, i as u32, 8, std::ptr::from_ref(v).cast()));
            }
            for (i, b) in self.buf.iter().enumerate() {
                ok!(arg(
                    self.k,
                    if i < 3 { i as u32 + 3 } else { i as u32 + 4 },
                    std::mem::size_of::<H>(),
                    std::ptr::from_ref(b).cast()
                ));
            }
            ok!(arg(self.k, 6, 1, std::ptr::from_ref(&0u8).cast()));
            ok!(api!(self.l, clEnqueueNDRangeKernel, unsafe extern "system" fn(H, H, u32, H, &usize, H, u32, H, H) -> i32)(
                self.q,
                self.k,
                1,
                Z,
                &(count as usize),
                Z,
                0,
                Z,
                Z
            ));
            let mut n = 0u64;
            ok!(api!(self.l, clEnqueueReadBuffer, unsafe extern "system" fn(H, H, u32, usize, usize, &mut u64, u32, H, H) -> i32)(
                self.q,
                self.buf[4],
                1,
                0,
                8,
                &mut n,
                0,
                Z,
                Z
            ));
            ensure!(start.elapsed().as_millis() <= 400, "OpenCL batch exceeded 400ms");
            ensure!(n == 0 || (n ^ seed) < count as u64);
            Ok((n != 0).then_some(n))
        }
    }
}
