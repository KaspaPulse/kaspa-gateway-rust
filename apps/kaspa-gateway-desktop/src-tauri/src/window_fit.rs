//! Set only the normal startup size before showing the window.
//! No persisted size preferences, custom controls or resize enforcement.
#![cfg(windows)]
use crate::window_fit_policy::{self as policy,Rect};
use std::{ffi::c_void,io};
use tauri::{App,Manager};
type Handle=*mut c_void;
#[repr(C)]
#[derive(Clone,Copy,Default)]
struct WinRect{left:i32,top:i32,right:i32,bottom:i32}
#[repr(C)]
struct MonitorInfo{size:u32,monitor:WinRect,work:WinRect,flags:u32}
#[link(name="user32")]
unsafe extern "system"{
 fn MonitorFromWindow(hwnd:Handle,flags:u32)->Handle;
 fn GetMonitorInfoW(monitor:Handle,info:*mut MonitorInfo)->i32;
 fn GetDpiForWindow(hwnd:Handle)->u32;
 fn SetWindowPos(hwnd:Handle,after:Handle,x:i32,y:i32,cx:i32,cy:i32,flags:u32)->i32;
}
#[link(name="shcore")]
unsafe extern "system"{fn GetDpiForMonitor(monitor:Handle,kind:i32,x:*mut u32,y:*mut u32)->i32;}
fn apply(hwnd:Handle)->Result<(),String>{
 let mon=unsafe{MonitorFromWindow(hwnd,2)};
 if mon.is_null(){return Err("Windows monitor unavailable".into());}
 let mut m=MonitorInfo{size:std::mem::size_of::<MonitorInfo>() as u32,monitor:WinRect::default(),work:WinRect::default(),flags:0};
 if unsafe{GetMonitorInfoW(mon,&mut m)}==0{return Err(io::Error::last_os_error().to_string());}
 let w=i64::from(m.work.right)-i64::from(m.work.left);
 let h=i64::from(m.work.bottom)-i64::from(m.work.top);
 if !(1..=32768).contains(&w)||!(1..=32768).contains(&h){return Err("Invalid monitor work area".into());}
 let(mut x,mut y)=(0,0);
 let rc=unsafe{GetDpiForMonitor(mon,0,&mut x,&mut y)};
 let dpi=if rc==0&&(48..=960).contains(&x){x}else{unsafe{GetDpiForWindow(hwnd)}};
 let target=policy::preferred(Rect{x:m.work.left,y:m.work.top,w:w as u32,h:h as u32},dpi).ok_or("Invalid startup geometry")?;
 // Only at initial show. Afterward Windows and the user own all resizing.
 const FLAGS:u32=0x0004|0x0010|0x0200;
 for _ in 0..2{
  if unsafe{SetWindowPos(hwnd,std::ptr::null_mut(),target.x,target.y,target.w as i32,target.h as i32,FLAGS)}==0{return Err(io::Error::last_os_error().to_string());}
 }
 Ok(())
}
pub fn startup(app:&App)->Result<(),Box<dyn std::error::Error>>{
 let Some(w)=app.get_webview_window("main")else{return Ok(());};
 if let Err(e)=w.hwnd().map_err(|e|e.to_string()).and_then(|h|apply(h.0 as Handle)){
  tracing::warn!(%e,"Normal startup sizing failed; using default window");
 }
 if !crate::first_input::active(){w.show()?;}
 Ok(())
}
