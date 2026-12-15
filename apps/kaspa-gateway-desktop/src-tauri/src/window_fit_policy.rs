//! Normal startup window; scale with display DPI, shrink only if necessary.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Rect{pub x:i32,pub y:i32,pub w:u32,pub h:u32}
fn scale(n:u32,dpi:u32,from:u32)->u32{
    ((u64::from(n)*u64::from(dpi)+u64::from(from)/2)/u64::from(from)) as u32
}
pub fn preferred(work:Rect,dpi:u32)->Option<Rect>{
    if work.w==0||work.h==0||work.w>32768||work.h>32768||!(48..=960).contains(&dpi){return None;}
    // Keep the familiar 1400 x 800 logical size on larger monitors.
    // A small margin on smaller screens leaves the taskbar and desktop accessible.
    let w=scale(1400,dpi,96).min(scale(work.w,95,100)).max(1);
    let h=scale(800,dpi,96).min(scale(work.h,95,100)).max(1);
    Some(Rect{x:(i64::from(work.x)+i64::from((work.w-w)/2)).try_into().ok()?,
              y:(i64::from(work.y)+i64::from((work.h-h)/2)).try_into().ok()?,w,h})
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn asus_exact(){assert_eq!(preferred(Rect{x:0,y:0,w:2560,h:1392},96),Some(Rect{x:580,y:296,w:1400,h:800}));}
 #[test]fn large_monitor_same_size(){let r=preferred(Rect{x:0,y:0,w:3840,h:2120},96).unwrap();assert_eq!((r.w,r.h),(1400,800));}
 #[test]fn smaller_monitor_clamped(){let r=preferred(Rect{x:0,y:40,w:1366,h:728},96).unwrap();assert_eq!((r.w,r.h),(1298,692));assert_eq!(r.y,58);}
 #[test]fn dpi_125(){let r=preferred(Rect{x:0,y:0,w:2560,h:1392},120).unwrap();assert_eq!((r.w,r.h),(1750,1000));}
 #[test]fn left_monitor_and_dpi_150(){let r=preferred(Rect{x:-1920,y:40,w:1920,h:1040},144).unwrap();assert_eq!(r,Rect{x:-1872,y:66,w:1824,h:988});}
 #[test]fn invalid_geometry(){assert!(preferred(Rect{x:0,y:0,w:0,h:900},96).is_none());assert!(preferred(Rect{x:0,y:0,w:1920,h:1040},0).is_none());}
}
