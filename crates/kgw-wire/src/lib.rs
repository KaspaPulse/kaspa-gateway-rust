//! Read-only common subset of the three independently pinned Kaspa proto schemas.
//! No consensus engine dependency, no write/mining RPC methods.
use prost::{Message,Oneof};
use std::{collections::HashSet,io,net::SocketAddrV4,time::Duration};
use tonic::{client::Grpc,transport::Endpoint,codegen::http::uri::PathAndQuery};
#[derive(Clone,PartialEq,Message)] struct Empty{}
#[derive(Clone,PartialEq,Message)] struct RpcError {#[prost(string,tag="1")] message:String}
#[derive(Clone,PartialEq,Message)] struct Req {
 #[prost(uint64,tag="101")] id:u64,
 #[prost(oneof="RequestPayload",tags="1001,1016,1092,1094")] payload:Option<RequestPayload>,
}
#[derive(Clone,PartialEq,Oneof)] enum RequestPayload{
 #[prost(message,tag="1001")] Network(Empty),
 #[prost(message,tag="1016")] Peers(Empty),
 #[prost(message,tag="1092")] Server(Empty),
 #[prost(message,tag="1094")] Sync(Empty),
}
#[derive(Clone,PartialEq,Message)] struct Res {
 #[prost(uint64,tag="101")] id:u64,
 #[prost(oneof="ResponsePayload",tags="1002,1017,1093,1095")] payload:Option<ResponsePayload>,
}
#[derive(Clone,PartialEq,Oneof)] enum ResponsePayload{
 #[prost(message,tag="1002")] Network(NetworkInfo),
 #[prost(message,tag="1017")] Peers(Peers),
 #[prost(message,tag="1093")] Server(Server),
 #[prost(message,tag="1095")] Sync(Sync),
}
#[derive(Clone,PartialEq,Message)] struct NetworkInfo{
 #[prost(string,tag="1")] current_network:String,
 #[prost(message,optional,tag="1000")] error:Option<RpcError>,
}
#[derive(Clone,PartialEq,Message)] struct Peer{#[prost(string,tag="1")] id:String}
#[derive(Clone,PartialEq,Message)] struct Peers{
 #[prost(message,repeated,tag="1")] infos:Vec<Peer>,
 #[prost(message,optional,tag="1000")] error:Option<RpcError>,
}
#[derive(Clone,PartialEq,Message)] struct Server{
 #[prost(uint32,tag="1")] rpc_api_version:u32,
 #[prost(uint32,tag="2")] rpc_api_revision:u32,
 #[prost(string,tag="3")] server_version:String,
 #[prost(string,tag="4")] network_id:String,
 #[prost(bool,tag="5")] has_utxo_index:bool,
 #[prost(bool,tag="6")] is_synced:bool,
 #[prost(uint64,tag="7")] virtual_daa_score:u64,
 #[prost(message,optional,tag="1000")] error:Option<RpcError>,
}
#[derive(Clone,PartialEq,Message)] struct Sync{
 #[prost(bool,tag="1")] is_synced:bool,
 #[prost(message,optional,tag="1000")] error:Option<RpcError>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum Network {Mainnet,Tn10,Tn13,Tn14}
impl Network{
 fn identity(self)->(&'static str,&'static str,&'static str){match self{
  Self::Mainnet=>("mainnet","2.3.0","mainnet"),Self::Tn10=>("testnet-10","2.3.0","testnet"),Self::Tn13=>("testnet-13","2.0.1","testnet"),Self::Tn14=>("testnet-14","2.3.0","testnet")}}
}
#[derive(Debug,PartialEq,Eq)] pub struct Observation{pub network_id:String,pub server_version:String,pub synced:bool,pub connected_peers:u64}
fn bad(s:&str)->io::Error{io::Error::other(s)}
fn checked(res:Res,id:u64)->io::Result<ResponsePayload>{
 if res.id!=id{return Err(bad("RPC correlation ID mismatch"))}
 let p=res.payload.ok_or_else(||bad("unknown or absent RPC response"))?;
 let error=match &p{ResponsePayload::Network(v)=>&v.error,ResponsePayload::Peers(v)=>&v.error,ResponsePayload::Server(v)=>&v.error,ResponsePayload::Sync(v)=>&v.error};
 if error.is_some(){return Err(bad("RPC reported an error"))}Ok(p)
}
fn validate(n:Network,server:Server,net:NetworkInfo,sync:Sync,peers:Peers)->io::Result<Observation>{
 let (name,version,kind)=n.identity();
 if server.error.is_some()||net.error.is_some()||sync.error.is_some()||peers.error.is_some(){return Err(bad("RPC error"))}
 if server.network_id!=name||net.current_network!=kind||!(server.server_version==version||server.server_version.strip_prefix(version).is_some_and(|s|s.starts_with('-')&&s.len()>1))||server.is_synced!=sync.is_synced{return Err(bad("network/version/sync mismatch"))}
 let mut ids=HashSet::new();
 for peer in &peers.infos {if peer.id.is_empty()||!ids.insert(peer.id.as_str()){return Err(bad("empty or duplicate peer identity"))}}
 Ok(Observation{network_id:server.network_id,server_version:server.server_version,synced:sync.is_synced,connected_peers:ids.len() as u64})
}
/// The private caller must supply an OS ownership verifier. It is called
/// before and after every response; transport does not grant a bridge permit.
pub async fn observe(endpoint:SocketAddrV4,network:Network,mut verify:impl FnMut()->io::Result<()>)->io::Result<Observation>{
 if !endpoint.ip().is_loopback()||endpoint.port()==0{return Err(bad("non-loopback RPC denied"))}
 tokio::time::timeout(Duration::from_secs(8),async {
  let channel=Endpoint::from_shared(format!("http://{endpoint}")).map_err(|_|bad("invalid endpoint"))?.connect_timeout(Duration::from_secs(3)).connect().await.map_err(|_|bad("RPC connection failed"))?;
  observe_channel(channel,network,&mut verify).await
 }).await.map_err(|_|bad("absolute RPC observation deadline"))?
}
async fn observe_channel(channel:tonic::transport::Channel,network:Network,mut verify:impl FnMut()->io::Result<()>)->io::Result<Observation>{
  verify()?;
  let mut grpc=Grpc::new(channel).max_decoding_message_size(1024*1024).max_encoding_message_size(4096);
  grpc.ready().await.map_err(|_|bad("RPC transport not ready"))?;
  let (tx,rx)=tokio::sync::mpsc::channel(1);
  tx.send(Req{id:1,payload:Some(RequestPayload::Server(Empty{}))}).await.map_err(|_|bad("RPC send failed"))?;
  let mut stream=grpc.streaming(tonic::Request::new(tokio_stream::wrappers::ReceiverStream::new(rx)),PathAndQuery::from_static("/protowire.RPC/MessageStream"),tonic_prost::ProstCodec::<Req,Res>::default()).await.map_err(|_|bad("RPC stream failed"))?.into_inner();
  let first=checked(stream.message().await.map_err(|_|bad("RPC response failed"))?.ok_or_else(||bad("RPC response absent"))?,1)?;
  verify()?;
  let ResponsePayload::Server(server)=first else{return Err(bad("wrong server response type"))};
  let mut values=Vec::new();
  for (id,payload) in [(2,RequestPayload::Network(Empty{})),(3,RequestPayload::Sync(Empty{})),(4,RequestPayload::Peers(Empty{}))]{
   verify()?;
   tx.send(Req{id,payload:Some(payload)}).await.map_err(|_|bad("RPC send failed"))?;
   let value=checked(stream.message().await.map_err(|_|bad("RPC response failed"))?.ok_or_else(||bad("RPC response absent"))?,id)?;
   verify()?;values.push(value);
  }
  let mut i=values.into_iter();
  let (Some(ResponsePayload::Network(net)),Some(ResponsePayload::Sync(sync)),Some(ResponsePayload::Peers(peers)))=(i.next(),i.next(),i.next())else{return Err(bad("unexpected RPC response order or type"))};
  drop(tx);drop(stream);drop(grpc);
  validate(network,server,net,sync,peers)
}
pub mod secure_remote;
#[cfg(test)]mod tests{
 use super::*;
 fn fixture(n:Network)->(Server,NetworkInfo,Sync,Peers){let (id,v,kind)=n.identity();(Server{network_id:id.into(),server_version:v.into(),is_synced:true,..Default::default()},NetworkInfo{current_network:kind.into(),error:None},Sync{is_synced:true,error:None},Peers{infos:vec![Peer{id:"one".into()}],error:None})}
 #[test]fn four_identities(){for n in [Network::Mainnet,Network::Tn10,Network::Tn13,Network::Tn14]{let(a,b,c,d)=fixture(n);assert_eq!(validate(n,a,b,c,d).unwrap().connected_peers,1)}}
 #[test]fn cross_network_denied(){let(a,b,c,d)=fixture(Network::Tn13);assert!(validate(Network::Tn14,a,b,c,d).is_err())}
 #[test]fn contradictory_sync_denied(){let(a,b,mut c,d)=fixture(Network::Tn14);c.is_synced=false;assert!(validate(Network::Tn14,a,b,c,d).is_err())}
 #[test]fn wrong_version_denied(){let(mut a,b,c,d)=fixture(Network::Tn13);a.server_version="2.3.0".into();assert!(validate(Network::Tn13,a,b,c,d).is_err())}
 #[test]fn duplicate_peer_denied(){let(a,b,c,mut d)=fixture(Network::Mainnet);d.infos.push(Peer{id:"one".into()});assert!(validate(Network::Mainnet,a,b,c,d).is_err())}
 #[test]fn missing_peer_id_denied(){let(a,b,c,mut d)=fixture(Network::Tn10);d.infos[0].id.clear();assert!(validate(Network::Tn10,a,b,c,d).is_err())}
 #[test]fn unsynced_is_reported_not_ready(){let(mut a,b,mut c,mut d)=fixture(Network::Tn14);a.is_synced=false;c.is_synced=false;d.infos.clear();let x=validate(Network::Tn14,a,b,c,d).unwrap();assert!(!x.synced);assert_eq!(x.connected_peers,0)}
 #[test]fn error_and_id_denied(){let mut v=Sync{is_synced:true,error:None};assert!(checked(Res{id:2,payload:Some(ResponsePayload::Sync(v.clone()))},1).is_err());v.error=Some(RpcError{message:"failure".into()});assert!(checked(Res{id:1,payload:Some(ResponsePayload::Sync(v))},1).is_err());assert!(checked(Res{id:1,payload:None},1).is_err())}
 #[test]fn wire_tags_exact(){let bytes=Req{id:1,payload:Some(RequestPayload::Server(Empty{}))}.encode_to_vec();assert_eq!(bytes,vec![0xa8,0x06,0x01,0xa2,0x44,0x00]);let r=Res{id:1,payload:Some(ResponsePayload::Sync(Sync{is_synced:true,error:None}))};assert_eq!(Res::decode(r.encode_to_vec().as_slice()).unwrap(),r);}
}
