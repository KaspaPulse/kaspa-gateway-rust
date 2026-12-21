#[cfg(not(windows))]
fn main() {
    eprintln!("Windows OpenCL probe only");
    std::process::exit(2)
}
#[cfg(windows)]
fn main() {
    platform::run()
}
#[cfg(windows)]
mod platform {
    use std::ffi::{c_void, CStr};
    type H = *mut c_void;
    const Z: H = std::ptr::null_mut();
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(n: *const u16, f: H, flags: u32) -> H;
        fn GetProcAddress(m: H, n: *const u8) -> H;
    }
    macro_rules! api {
        ($lib:expr,$n:ident,$t:ty) => {{
            let p = GetProcAddress($lib, concat!(stringify!($n), "\0").as_ptr());
            assert!(!p.is_null(), stringify!($n));
            std::mem::transmute::<H, $t>(p)
        }};
    }
    macro_rules! ok {
        ($x:expr) => {
            assert_eq!($x, 0, "{}", stringify!($x))
        };
    }
    pub fn run() {
        unsafe {
            let name: Vec<u16> = "OpenCL.dll\0".encode_utf16().collect();
            let l = LoadLibraryExW(name.as_ptr(), Z, 0x800);
            assert!(!l.is_null(), "No OpenCL loader");
            let platforms = api!(
                l,
                clGetPlatformIDs,
                extern "system" fn(u32, *mut H, *mut u32) -> i32
            );
            let devices = api!(
                l,
                clGetDeviceIDs,
                extern "system" fn(H, u64, u32, *mut H, *mut u32) -> i32
            );
            let info = api!(
                l,
                clGetDeviceInfo,
                extern "system" fn(H, u32, usize, H, H) -> i32
            );
            let mut ps = [Z; 32];
            let mut np = 0;
            ok!(platforms(32, ps.as_mut_ptr(), &mut np));
            assert!(np <= 32);
            let mut tested = 0;
            let mut found = 0;
            let selected = std::env::args().nth(1).map(|n| n.parse::<usize>().unwrap());
            for &p in ps.iter().take(np as usize) {
                let mut ds = [Z; 32];
                let mut nd = 0;
                let e = devices(p, 4, 32, ds.as_mut_ptr(), &mut nd);
                if e == -1 {
                    continue;
                }
                ok!(e);
                assert!(nd <= 32);
                for &d in ds.iter().take(nd as usize) {
                    let index = found;
                    found += 1;
                    if selected.is_none() {
                        let mut child =
                            std::process::Command::new(std::env::current_exe().unwrap())
                                .arg(index.to_string())
                                .spawn()
                                .unwrap();
                        let start = std::time::Instant::now();
                        loop {
                            if let Some(status) = child.try_wait().unwrap() {
                                if status.success() {
                                    tested += 1
                                } else {
                                    eprintln!("device {index} failed");
                                }
                                break;
                            }
                            if start.elapsed().as_secs() >= 20 {
                                let _ = child.kill();
                                let _ = child.wait();
                                eprintln!("device {index} timeout");
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                        continue;
                    }
                    if selected != Some(index) {
                        continue;
                    }
                    print!("device {index} | ");
                    for key in [0x102c, 0x102b, 0x102d, 0x102f] {
                        let mut buf = [0u8; 512];
                        ok!(info(d, key, 512, buf.as_mut_ptr().cast(), Z));
                        print!(
                            "{} | ",
                            CStr::from_bytes_until_nul(&buf).unwrap().to_string_lossy()
                        );
                    }
                    println!();
                    let mut err = 0;
                    let ctx = api!(
                        l,
                        clCreateContext,
                        extern "system" fn(H, u32, *const H, H, H, &mut i32) -> H
                    )(Z, 1, &d, Z, Z, &mut err);
                    ok!(err);
                    let q = api!(
                        l,
                        clCreateCommandQueue,
                        extern "system" fn(H, H, u64, &mut i32) -> H
                    )(ctx, d, 0, &mut err);
                    ok!(err);
                    let src=b"__kernel void probe(__global uint* out){uint i=get_global_id(0);out[i]=i*37u+19u;}\0".as_ptr();
                    let prog = api!(
                        l,
                        clCreateProgramWithSource,
                        extern "system" fn(H, u32, *const *const u8, H, &mut i32) -> H
                    )(ctx, 1, &src, Z, &mut err);
                    ok!(err);
                    ok!(api!(
                        l,
                        clBuildProgram,
                        extern "system" fn(H, u32, *const H, H, H, H) -> i32
                    )(prog, 1, &d, Z, Z, Z));
                    let k = api!(
                        l,
                        clCreateKernel,
                        extern "system" fn(H, *const u8, &mut i32) -> H
                    )(prog, b"probe\0".as_ptr(), &mut err);
                    ok!(err);
                    let mem = api!(
                        l,
                        clCreateBuffer,
                        extern "system" fn(H, u64, usize, H, &mut i32) -> H
                    )(ctx, 2, 4096, Z, &mut err);
                    ok!(err);
                    ok!(api!(
                        l,
                        clSetKernelArg,
                        extern "system" fn(H, u32, usize, *const H) -> i32
                    )(k, 0, std::mem::size_of::<H>(), &mem));
                    ok!(api!(
                        l,
                        clEnqueueNDRangeKernel,
                        extern "system" fn(H, H, u32, H, &usize, H, u32, H, H) -> i32
                    )(q, k, 1, Z, &1024, Z, 0, Z, Z));
                    let mut out = [0u32; 1024];
                    ok!(api!(
                        l,
                        clEnqueueReadBuffer,
                        extern "system" fn(H, H, u32, usize, usize, H, u32, H, H) -> i32
                    )(
                        q, mem, 1, 0, 4096, out.as_mut_ptr().cast(), 0, Z, Z
                    ));
                    for (i, v) in out.iter().enumerate() {
                        assert_eq!(*v, i as u32 * 37 + 19);
                    }
                    macro_rules! release {
                        ($n:ident,$v:expr) => {
                            ok!(api!(l, $n, extern "system" fn(H) -> i32)($v))
                        };
                    }
                    release!(clReleaseMemObject, mem);
                    release!(clReleaseKernel, k);
                    release!(clReleaseProgram, prog);
                    release!(clReleaseCommandQueue, q);
                    release!(clReleaseContext, ctx);
                    tested += 1;
                    println!("OpenCL GPU compute verified 1024/1024");
                }
            }
            if selected.is_none() {
                println!("OpenCL compute passed {tested}/{found}, mining not tested");
                assert_eq!(tested, found);
            }
            assert!(tested > 0, "No passing GPU");
        }
    }
}
