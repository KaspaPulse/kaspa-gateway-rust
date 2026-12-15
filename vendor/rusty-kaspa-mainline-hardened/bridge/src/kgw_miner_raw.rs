//! Exact native miner messages sent only by an explicitly scoped local worker.
//! No mining decisions, no remote log fetching, no UI-generated lines.
use std::{fmt,io::Write,sync::OnceLock};
const ENV:&str="KGW_LOCAL_MINER_RAW_EPOCH";
const PREFIX:&str="KGW_MINER_RAW_V1";
const MAX:usize=16*1024;
pub(crate) fn epoch()->Option<&'static str>{
    static EPOCH:OnceLock<Option<String>>=OnceLock::new();
    EPOCH.get_or_init(||std::env::var(ENV).ok().filter(|v|v.parse::<u64>().is_ok_and(|n|n>0&&n.to_string()==*v))).as_deref()
}
pub(crate) fn encode(epoch:&str,engine:&str,level:&str,text:&str)->Option<String>{
    if !matches!(engine,"cpu"|"gpu")||!matches!(level,"stderr"|"info"|"warn"|"error")||text.len()>MAX||!text.ends_with('\n'){return None;}
    let mut out=format!("{PREFIX} {epoch} {engine} {level} ");
    use fmt::Write as _;
    for b in text.as_bytes(){write!(&mut out,"{b:02x}").ok()?;}
    out.push('\n');Some(out)
}
pub(crate) fn emit(epoch:&str,engine:&str,level:&str,message:fmt::Arguments<'_>){
    let text=format!("{message}\n");
    let mut sink=std::io::stderr().lock();
    if let Some(frame)=encode(epoch,engine,level,&text){
        let _=sink.write_all(frame.as_bytes());
    }else{
        // Explicit non-payload control record; receiver counts loss but never renders it.
        let _=writeln!(sink,"{PREFIX} {epoch} {engine} dropped -");
    }
}
