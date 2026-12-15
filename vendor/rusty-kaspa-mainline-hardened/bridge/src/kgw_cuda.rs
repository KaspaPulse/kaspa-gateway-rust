//! Experimental Windows CUDA backend; only qualified SM75 is admitted.
//! The upstream PTX is Apache-2.0, pinned in third-party notices.
//! Every returned nonce is verified by the current Kaspa CPU consensus code.
#[cfg(target_os = "windows")]
mod imp {
    use std::{ffi::{c_void, CString}, ptr, time::{Duration, Instant}};
    use anyhow::{anyhow, bail, ensure, Result};

    type Handle = *mut c_void;
    type DevicePtr = u64;
    type Init = unsafe extern "system" fn(u32) -> i32;
    type Count = unsafe extern "system" fn(*mut i32) -> i32;
    type Device = unsafe extern "system" fn(*mut i32, i32) -> i32;
    type Compute = unsafe extern "system" fn(*mut i32, *mut i32, i32) -> i32;
    #[repr(C)] struct CuUuid { bytes:[u8;16] }
    type GetUuid=unsafe extern "system" fn(*mut CuUuid,i32)->i32;
    type CtxCreate = unsafe extern "system" fn(*mut Handle, u32, i32) -> i32;
    type Destroy = unsafe extern "system" fn(Handle) -> i32;
    type ModLoad = unsafe extern "system" fn(*mut Handle, *const c_void) -> i32;
    type ModGet = unsafe extern "system" fn(*mut Handle, Handle, *const u8) -> i32;
    type Global = unsafe extern "system" fn(*mut DevicePtr, *mut usize, Handle, *const u8) -> i32;
    type Alloc = unsafe extern "system" fn(*mut DevicePtr, usize) -> i32;
    type Free = unsafe extern "system" fn(DevicePtr) -> i32;
    type HtoD = unsafe extern "system" fn(DevicePtr, *const c_void, usize) -> i32;
    type DtoH = unsafe extern "system" fn(*mut c_void, DevicePtr, usize) -> i32;
    type Launch = unsafe extern "system" fn(Handle,u32,u32,u32,u32,u32,u32,u32,Handle,*mut *mut c_void,*mut *mut c_void)->i32;
    type NoArgs = unsafe extern "system" fn()->i32;
    type NvCount = unsafe extern "system" fn(*mut u32)->i32;
    type NvHandle = unsafe extern "system" fn(u32,*mut Handle)->i32;
    type NvTemp = unsafe extern "system" fn(Handle,u32,*mut u32)->i32;
    type NvPower = unsafe extern "system" fn(Handle,*mut u32)->i32;

    #[link(name="kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name:*const u16, file:Handle, flags:u32)->Handle;
        fn GetProcAddress(module:Handle, name:*const u8)->Handle;
        fn FreeLibrary(module:Handle)->i32;
    }
    struct Library(Handle);
    impl Library {
        fn system32(name:&str)->Result<Self>{
            let wide:Vec<u16>=name.encode_utf16().chain(std::iter::once(0)).collect();
            let h=unsafe{LoadLibraryExW(wide.as_ptr(),ptr::null_mut(),0x800)};
            ensure!(!h.is_null(),"Cannot load trusted System32 driver {name}");
            Ok(Self(h))
        }
        fn symbol<T:Copy>(&self,name:&[u8])->Result<T>{
            ensure!(name.last()==Some(&0)&&std::mem::size_of::<T>()==std::mem::size_of::<Handle>(),"invalid driver symbol");
            let p=unsafe{GetProcAddress(self.0,name.as_ptr())};
            ensure!(!p.is_null(),"Required driver symbol unavailable: {}",String::from_utf8_lossy(name));
            // All callers specify the exact CUDA/NVML ABI type for the named symbol.
            Ok(unsafe{std::mem::transmute_copy(&p)})
        }
    }
    impl Drop for Library{fn drop(&mut self){unsafe{FreeLibrary(self.0);}}}
    fn ck(code:i32,op:&str)->Result<()>{if code==0{Ok(())}else{Err(anyhow!("{op} failed: {code}"))}}
    struct Nvml {
        _lib:Library, shutdown:NoArgs, temp:NvTemp, power:NvPower,
        device:Handle, active:bool,
    }
    impl Nvml{
        fn new()->Result<Self>{
            let lib=Library::system32("nvml.dll")?;
            let init:NoArgs=lib.symbol(b"nvmlInit_v2\0")?;
            let mut x=Self{shutdown:lib.symbol(b"nvmlShutdown\0")?,temp:lib.symbol(b"nvmlDeviceGetTemperature\0")?,
                power:lib.symbol(b"nvmlDeviceGetPowerUsage\0")?,_lib:lib,device:ptr::null_mut(),active:false};
            ck(unsafe{init()},"NVML init")?;x.active=true;
            let count:NvCount=x._lib.symbol(b"nvmlDeviceGetCount_v2\0")?;
            let handle:NvHandle=x._lib.symbol(b"nvmlDeviceGetHandleByIndex_v2\0")?;
            let mut n=0;ck(unsafe{count(&mut n)},"NVML count")?;
            ensure!(n==1,"Experimental CUDA backend requires exactly one NVIDIA GPU");
            ck(unsafe{handle(0,&mut x.device)},"NVML device")?;
            x.measure()?;Ok(x)
        }
        fn measure(&self)->Result<(u32,u32)>{
            let(mut t,mut p)=(0,0);
            ck(unsafe{(self.temp)(self.device,0,&mut t)},"NVML GPU temperature")?;
            ck(unsafe{(self.power)(self.device,&mut p)},"NVML GPU power")?;
            ensure!(t<78,"CUDA thermal stop: {t} C >= 78 C");
            Ok((t,p))
        }
    }
    impl Drop for Nvml{fn drop(&mut self){if self.active{unsafe{(self.shutdown)();}}}}
    pub(crate) struct Engine {
        _lib:Library,nvml:Nvml,ctx:Handle,module:Handle,func:Handle,
        ctx_destroy:Destroy,unload:Destroy,free:Free,upload:HtoD,download:DtoH,launch:Launch,sync:NoArgs,
        state:DevicePtr,result:DevicePtr,header:DevicePtr,matrix:DevicePtr,target:DevicePtr,last_thermal:Instant,
    }
    fn strict_successor(mut target:[u8;32])->Result<[u8;32]>{
        for b in &mut target{let (v,carry)=b.overflowing_add(1);*b=v;if !carry{return Ok(target)}}
        bail!("invalid maximum target for CUDA strict comparison")
    }
    impl Engine{
        pub(crate) fn new_for_uuid(expected:Option<&str>)->Result<Self>{
            let lib=Library::system32("nvcuda.dll")?;
            let init:Init=lib.symbol(b"cuInit\0")?;
            let count:Count=lib.symbol(b"cuDeviceGetCount\0")?;
            let get_dev:Device=lib.symbol(b"cuDeviceGet\0")?;
            let compute:Compute=lib.symbol(b"cuDeviceComputeCapability\0")?;
            let create:CtxCreate=lib.symbol(b"cuCtxCreate_v2\0")?;
            let load:ModLoad=lib.symbol(b"cuModuleLoadData\0")?;
            let get_func:ModGet=lib.symbol(b"cuModuleGetFunction\0")?;
            let get_global:Global=lib.symbol(b"cuModuleGetGlobal_v2\0")?;
            let alloc:Alloc=lib.symbol(b"cuMemAlloc_v2\0")?;
            let mut e=Self{nvml:Nvml::new()?,ctx:ptr::null_mut(),module:ptr::null_mut(),func:ptr::null_mut(),
                ctx_destroy:lib.symbol(b"cuCtxDestroy_v2\0")?,unload:lib.symbol(b"cuModuleUnload\0")?,
                free:lib.symbol(b"cuMemFree_v2\0")?,upload:lib.symbol(b"cuMemcpyHtoD_v2\0")?,
                download:lib.symbol(b"cuMemcpyDtoH_v2\0")?,launch:lib.symbol(b"cuLaunchKernel\0")?,
                sync:lib.symbol(b"cuCtxSynchronize\0")?,_lib:lib,state:0,result:0,header:0,matrix:0,target:0,last_thermal:Instant::now()};
            ck(unsafe{init(0)},"CUDA init")?;let(mut n,mut d,mut major,mut minor)=(0,0,0,0);
            ck(unsafe{count(&mut n)},"CUDA count")?;ensure!(n==1,"Exactly one CUDA device is required in this test backend");
            ck(unsafe{get_dev(&mut d,0)},"CUDA device")?;
            if let Some(expected)=expected{
                let get_uuid:GetUuid=e._lib.symbol(b"cuDeviceGetUuid_v2\0")?;
                let mut uuid=CuUuid{bytes:[0;16]};
                ck(unsafe{get_uuid(&mut uuid,d)},"CUDA device UUID")?;
                let mut actual=String::from("GPU-");
                for (i,byte) in uuid.bytes.iter().enumerate(){
                    if matches!(i,4|6|8|10){actual.push('-');}
                    actual.push_str(&format!("{byte:02x}"));
                }
                ensure!(actual.eq_ignore_ascii_case(expected),"CUDA device identity changed");
            }
            ck(unsafe{compute(&mut major,&mut minor,d)},"CUDA compute capability")?;
            ensure!(major==7&&minor==5,"Only attested SM75 CUDA kernel supported, got {major}.{minor}");
            ck(unsafe{create(&mut e.ctx,4,d)},"CUDA context")?;
            let ptx=CString::new(include_str!("kgw_cuda_sm75.ptx"))?;
            ck(unsafe{load(&mut e.module,ptx.as_ptr().cast())},"CUDA PTX load")?;
            ck(unsafe{get_func(&mut e.func,e.module,b"heavy_hash\0".as_ptr())},"CUDA kernel")?;
            for (name,size,out) in [(b"hash_header\0".as_slice(),72,&mut e.header),(b"matrix\0".as_slice(),4096,&mut e.matrix),(b"target\0".as_slice(),32,&mut e.target)]{
                let mut bytes=0;
                ck(unsafe{get_global(out,&mut bytes,e.module,name.as_ptr())},"CUDA global")?;
                ensure!(bytes==size,"CUDA global length mismatch");
            }
            ck(unsafe{alloc(&mut e.state,8)},"CUDA seed allocation")?;
            ck(unsafe{alloc(&mut e.result,8)},"CUDA result allocation")?;
            Ok(e)
        }
        fn put(&self,p:DevicePtr,b:&[u8])->Result<()>{ck(unsafe{(self.upload)(p,b.as_ptr().cast(),b.len())},"CUDA upload")}
        pub(crate) fn set_work(&mut self,h:&[u8;72],m:&[u8;4096],target:[u8;32])->Result<()>{
            self.put(self.header,h)?;self.put(self.matrix,m)?;self.set_threshold(strict_successor(target)?)
        }
        pub(crate) fn set_threshold(&self,t:[u8;32])->Result<()>{self.put(self.target,&t)}
        pub(crate) fn verify_boundary(&mut self,nonce:u64,hash:[u8;32])->Result<()>{
            self.set_threshold(hash)?;
            ensure!(self.search(1,0,nonce,1)?.is_none(),"CUDA strict equality self-test failed");
            self.set_threshold(strict_successor(hash)?)?;
            ensure!(self.search(1,0,nonce,1)?==Some(nonce),"CUDA consensus vector self-test failed");
            Ok(())
        }
        pub(crate) fn search_batch(&mut self,seed:u64,count:u32)->Result<Option<u64>>{
            ensure!(count>0&&count<=262_144&&count.is_power_of_two(),"CUDA batch outside bounded workload");
            let v=self.search(seed,u64::MAX,0,count)?;
            ensure!(v.is_none_or(|n|(n^seed)<u64::from(count)),"CUDA returned nonce outside assigned batch");
            Ok(v)
        }
        fn search(&mut self,seed:u64,mut mask:u64,mut fixed:u64,count:u32)->Result<Option<u64>>{
            if self.last_thermal.elapsed()>=Duration::from_millis(500){self.nvml.measure()?;self.last_thermal=Instant::now();}
            self.put(self.state,&seed.to_le_bytes())?;self.put(self.result,&[0;8])?;
            let mut n=u64::from(count);let mut mode=0u8;let mut state=self.state;let mut result=self.result;
            let mut args=[(&mut mask as *mut u64).cast(),(&mut fixed as *mut u64).cast(),(&mut n as *mut u64).cast(),(&mut mode as *mut u8).cast(),(&mut state as *mut u64).cast(),(&mut result as *mut u64).cast()];
            ck(unsafe{(self.launch)(self.func,count.div_ceil(128),1,1,128,1,1,0,ptr::null_mut(),args.as_mut_ptr(),ptr::null_mut())},"CUDA launch")?;
            ck(unsafe{(self.sync)()},"CUDA synchronize")?;
            let mut out=[0u8;8];ck(unsafe{(self.download)(out.as_mut_ptr().cast(),self.result,8)},"CUDA download")?;
            let nonce=u64::from_le_bytes(out);Ok((nonce!=0).then_some(nonce))
        }
    }
    impl Drop for Engine{
        fn drop(&mut self){unsafe{
            if self.result!=0{(self.free)(self.result);}
            if self.state!=0{(self.free)(self.state);}
            if !self.module.is_null(){(self.unload)(self.module);}
            if !self.ctx.is_null(){(self.ctx_destroy)(self.ctx);}
        }}
    }
}
#[cfg(target_os="windows")]
pub(crate) use imp::Engine;
