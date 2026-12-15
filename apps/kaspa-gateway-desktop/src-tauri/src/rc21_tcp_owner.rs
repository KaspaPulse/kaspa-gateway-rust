//! Read-only native IPv4 listener-to-process evidence; never acquires or stops a process.
#![cfg(windows)]
use std::{ffi::c_void,io,net::SocketAddrV4,ptr};
const AF_INET:u32=2;
const LISTENERS:u32=3;
const INSUFFICIENT_BUFFER:u32=122;
const MAX_BYTES:u32=16*1024*1024;
#[link(name="iphlpapi")]
unsafe extern "system" {
    fn GetExtendedTcpTable(table:*mut c_void,size:*mut u32,order:i32,family:u32,class:u32,reserved:u32)->u32;
}
fn bad(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,s)}
/// A unique exact listener only. Wildcard or same-port competing listeners are conflicts.
pub fn unique_listener_pid(endpoint:SocketAddrV4)->io::Result<u32>{
    let mut needed=0u32;
    let first=unsafe{GetExtendedTcpTable(ptr::null_mut(),&mut needed,0,AF_INET,LISTENERS,0)};
    if first!=INSUFFICIENT_BUFFER{return Err(io::Error::from_raw_os_error(first as i32));}
    for _ in 0..3{
        if !(4..=MAX_BYTES).contains(&needed){return Err(bad("Invalid TCP table size"));}
        let mut words=vec![0u32;(needed as usize).div_ceil(4)];
        let mut size=(words.len()*4) as u32;
        let rc=unsafe{GetExtendedTcpTable(words.as_mut_ptr().cast(),&mut size,0,AF_INET,LISTENERS,0)};
        if rc==INSUFFICIENT_BUFFER{needed=size;continue;}
        if rc!=0{return Err(io::Error::from_raw_os_error(rc as i32));}
        let count=words[0] as usize;
        let end=1usize.checked_add(count.checked_mul(6).ok_or_else(||bad("TCP row count overflow"))?).ok_or_else(||bad("TCP table overflow"))?;
        if end>words.len()||end*4>size as usize{return Err(bad("Truncated TCP table"));}
        let mut matches=Vec::new();
        for row in words[1..end].chunks_exact(6){
            // MIB_TCPROW_OWNER_PID: state, local address/port, remote address/port, PID.
            let b=row[2].to_ne_bytes();
            let port=u16::from_be_bytes([b[0],b[1]]);
            if port==endpoint.port(){matches.push((row[1].to_ne_bytes(),row[5]));}
        }
        return match matches.as_slice(){
            [(ip,pid)] if *ip==endpoint.ip().octets()&&*pid>0=>Ok(*pid),
            _=>Err(bad("Listener absent, wildcard, conflicting or owner unavailable"))
        };
    }
    Err(bad("TCP table changed during observation"))
}
/// Exact IPv4 established connection ownership, including both endpoints.
pub fn unique_established_pid(local:SocketAddrV4,remote:SocketAddrV4)->io::Result<u32>{
    const CONNECTIONS:u32=4; // TCP_TABLE_OWNER_PID_CONNECTIONS
    if !local.ip().is_loopback()||!remote.ip().is_loopback()||local.port()==0||remote.port()==0{return Err(bad("Invalid loopback connection tuple"));}
    let mut needed=0u32;
    let first=unsafe{GetExtendedTcpTable(ptr::null_mut(),&mut needed,0,AF_INET,CONNECTIONS,0)};
    if first!=INSUFFICIENT_BUFFER{return Err(io::Error::from_raw_os_error(first as i32));}
    for _ in 0..3{
        if !(4..=MAX_BYTES).contains(&needed){return Err(bad("Invalid TCP connection table size"));}
        let mut words=vec![0u32;(needed as usize).div_ceil(4)];
        let mut size=(words.len()*4) as u32;
        let rc=unsafe{GetExtendedTcpTable(words.as_mut_ptr().cast(),&mut size,0,AF_INET,CONNECTIONS,0)};
        if rc==INSUFFICIENT_BUFFER{needed=size;continue;}
        if rc!=0{return Err(io::Error::from_raw_os_error(rc as i32));}
        let count=words[0] as usize;
        let end=1usize.checked_add(count.checked_mul(6).ok_or_else(||bad("TCP connection row overflow"))?).ok_or_else(||bad("TCP connection table overflow"))?;
        if end>words.len()||end*4>size as usize{return Err(bad("Truncated TCP connection table"));}
        let port=|n:u32|{let b=n.to_ne_bytes();u16::from_be_bytes([b[0],b[1]])};
        let mut matches=Vec::new();
        for row in words[1..end].chunks_exact(6){
            if row[0]==5 && row[1].to_ne_bytes()==local.ip().octets() && port(row[2])==local.port()
                && row[3].to_ne_bytes()==remote.ip().octets() && port(row[4])==remote.port(){
                matches.push(row[5]);
            }
        }
        return match matches.as_slice(){[pid] if *pid>0=>Ok(*pid),_=>Err(bad("Established loopback tuple missing or ambiguous"))};
    }
    Err(bad("TCP connection table changed during observation"))
}
/// Read-only bounded snapshot of either IPv4 or IPv6 owner-PID rows.
fn owner_rows(family:u32,class:u32,stride:usize)->io::Result<Vec<u32>>{
    let mut needed=0u32;
    let first=unsafe{GetExtendedTcpTable(ptr::null_mut(),&mut needed,0,family,class,0)};
    if first!=INSUFFICIENT_BUFFER{return Err(io::Error::from_raw_os_error(first as i32));}
    for _ in 0..3{
        if !(4..=MAX_BYTES).contains(&needed){return Err(bad("Invalid owner table size"));}
        let mut words=vec![0u32;(needed as usize).div_ceil(4)];let mut size=(words.len()*4) as u32;
        let rc=unsafe{GetExtendedTcpTable(words.as_mut_ptr().cast(),&mut size,0,family,class,0)};
        if rc==INSUFFICIENT_BUFFER{needed=size;continue;}
        if rc!=0{return Err(io::Error::from_raw_os_error(rc as i32));}
        let count=words[0] as usize;
        let end=1usize.checked_add(count.checked_mul(stride).ok_or_else(||bad("TCP row overflow"))?).ok_or_else(||bad("TCP table overflow"))?;
        if end>words.len()||end.checked_mul(4).is_none_or(|n|n>size as usize){return Err(bad("Truncated owner table"));}
        words.truncate(end);return Ok(words);
    }
    Err(bad("Owner table changed during observation"))
}
/// RPC-only bridge may own no TCP listener on either address family.
pub fn no_tcp_listeners(pid:u32)->io::Result<()>{
    if pid==0{return Err(bad("Zero worker PID"));}
    for (family,stride,index) in [(AF_INET,6,5),(23,14,13)]{
        let rows=owner_rows(family,LISTENERS,stride)?;
        if rows[1..].chunks_exact(stride).any(|r|r[index]==pid){return Err(bad("RPC-only worker owns an unexpected TCP listener"));}
    }
    Ok(())
}
/// Positive evidence that the exact bridge worker has a live connection to
/// the verified local node RPC, not simply a process or a free port.
pub fn established_to_peer(pid:u32,endpoint:SocketAddrV4)->io::Result<()>{
    if pid==0||!endpoint.ip().is_loopback()||endpoint.port()==0{return Err(bad("Invalid local RPC peer"));}
    let rows=owner_rows(AF_INET,4,6)?;
    let port=|n:u32|{let b=n.to_ne_bytes();u16::from_be_bytes([b[0],b[1]])};
    if rows[1..].chunks_exact(6).any(|r|r[0]==5&&r[5]==pid&&std::net::Ipv4Addr::from(r[1].to_ne_bytes()).is_loopback()&&port(r[2])>0&&r[3].to_ne_bytes()==endpoint.ip().octets()&&port(r[4])==endpoint.port()){Ok(())}
    else{Err(bad("RPC-only worker has no established connection to its exact node RPC"))}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn actual_loopback_listener_pid_matches_current_process(){
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=match listener.local_addr().unwrap(){std::net::SocketAddr::V4(a)=>a,_=>panic!("IPv4 fixture")};
        assert_eq!(unique_listener_pid(addr).unwrap(),std::process::id());
    }
    #[test]fn rpc_only_rejects_live_ipv4_listener_and_verifies_peer(){
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=match listener.local_addr().unwrap(){std::net::SocketAddr::V4(a)=>a,_=>panic!("IPv4 fixture")};
        let pid=std::process::id();
        assert!(no_tcp_listeners(pid).is_err());assert!(no_tcp_listeners(0).is_err());
        assert!(established_to_peer(pid,addr).is_err());
        let client=std::net::TcpStream::connect(addr).unwrap();let (server,_)=listener.accept().unwrap();
        assert!(established_to_peer(pid,addr).is_ok());assert!(established_to_peer(0,addr).is_err());
        drop(client);drop(server);drop(listener);
    }
    #[test]fn rpc_only_rejects_ipv6_listener(){
        let pid=std::process::id();
        assert!(no_tcp_listeners(pid).is_ok(),"clean test process must have no listeners");
        let listener=std::net::TcpListener::bind("[::1]:0").unwrap();
        assert_eq!(no_tcp_listeners(pid).unwrap_err().to_string(),"RPC-only worker owns an unexpected TCP listener");
        drop(listener);assert!(no_tcp_listeners(pid).is_ok());
    }
    #[test]fn wildcard_never_attests_loopback_identity(){
        let listener=std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let addr=SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST,listener.local_addr().unwrap().port());
        assert!(unique_listener_pid(addr).is_err());
    }
}
