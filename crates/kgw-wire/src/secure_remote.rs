//! Authenticated read-only remote RPC transport. No process ownership or bridge/mining permit.
//! Endpoint, DNS certificate name, dedicated CA pin and client identity must come from the trusted host.
use super::{bad,observe_channel,Network};
use sha2::{Digest,Sha256};
use std::{io,net::SocketAddr,time::{Duration,Instant}};
use tonic::transport::{Certificate,ClientTlsConfig,Endpoint,Identity};

pub struct SecureRemote {endpoint:SocketAddr,name:String,ca:Certificate,identity:Identity}
fn valid_dns(s:&str)->bool{
 s.len()<=253&&s.parse::<std::net::IpAddr>().is_err()&&s.contains('.')&&s.split('.').all(|l|!l.is_empty()&&l.len()<=63&&!l.starts_with('-')&&!l.ends_with('-')&&l.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'))
}
impl SecureRemote{
 pub fn new(endpoint:SocketAddr,name:&str,ca_pem:&[u8],approved_ca_sha256:&str,client_cert:&[u8],client_key:&[u8])->io::Result<Self>{
  let ip=endpoint.ip();
  if endpoint.port()==0||ip.is_unspecified()||ip.is_multicast()||matches!(ip,std::net::IpAddr::V4(v) if v.is_broadcast())||!valid_dns(name){return Err(bad("unapproved secure endpoint or certificate DNS name"))}
  if ca_pem.is_empty()||client_cert.is_empty()||client_key.is_empty()||ca_pem.len()>65536||client_cert.len()>65536||client_key.len()>65536||approved_ca_sha256.len()!=64||format!("{:x}",Sha256::digest(ca_pem))!=approved_ca_sha256{return Err(bad("missing identity or dedicated CA pin mismatch"))}
  Ok(Self{endpoint,name:name.into(),ca:Certificate::from_pem(ca_pem),identity:Identity::from_pem(client_cert,client_key)})
 }
 /// Fixed numeric endpoint avoids DNS rebinding. TLS certificate name is independently verified.
 /// A dedicated CA is the only trust root; no system roots, key logs or plaintext fallback.
 pub async fn observe(&self,network:Network)->io::Result<SecureObservation>{
  tokio::time::timeout(Duration::from_secs(8),async{
   let tls=ClientTlsConfig::new().domain_name(self.name.clone()).ca_certificate(self.ca.clone()).identity(self.identity.clone()).timeout(Duration::from_secs(3));
   let channel=Endpoint::from_shared(format!("https://{}",self.endpoint)).map_err(|_|bad("invalid TLS endpoint"))?.connect_timeout(Duration::from_secs(3)).tls_config(tls).map_err(|_|bad("TLS configuration rejected"))?.connect().await.map_err(|_|bad("authenticated TLS connection failed"))?;
   // No fabricated OS ownership proof; transport identity is TLS, not a local owner.
   let v=observe_channel(channel,network,||Ok(())).await?;
   Ok(SecureObservation{at:Instant::now(),network_id:v.network_id,server_version:v.server_version,synced:v.synced,peers:v.connected_peers})
  }).await.map_err(|_|bad("absolute secure RPC deadline"))?
 }
}
#[derive(Debug)]
pub struct SecureObservation{at:Instant,network_id:String,server_version:String,synced:bool,peers:u64}
#[derive(Debug,PartialEq,Eq)]
pub struct RemoteStatus{pub rpc_attached:bool,pub node_running:bool,pub bridge_running:bool,pub synced:bool,pub peers:u64}
impl SecureObservation{
 pub fn network_id(&self)->&str{&self.network_id}
 pub fn server_version(&self)->&str{&self.server_version}
 pub fn status(&self)->RemoteStatus{self.status_at(Instant::now())}
 fn status_at(&self,now:Instant)->RemoteStatus{
  let fresh=now.checked_duration_since(self.at).is_some_and(|age|age<Duration::from_secs(10));
  RemoteStatus{rpc_attached:fresh,node_running:false,bridge_running:false,synced:fresh&&self.synced&&self.peers>0,peers:if fresh{self.peers}else{0}}
 }
}

#[cfg(test)]
mod tests{
 use super::*;use crate::{Req,Res,RequestPayload,ResponsePayload,NetworkInfo,Server,Sync,Peers,Peer};
 use rcgen::{BasicConstraints,CertificateParams,ExtendedKeyUsagePurpose,IsCa,KeyPair,KeyUsagePurpose};
 use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 use tonic::{codegen::*,transport::{Server as TlsServer,ServerTlsConfig},Request,Response,Status,Streaming};
 use tokio_stream::wrappers::{ReceiverStream,TcpListenerStream};
 struct TestCa{cert:rcgen::Certificate,key:KeyPair}
 impl TestCa{
  fn new()->Self{let mut p=CertificateParams::new(Vec::<String>::new()).unwrap();p.is_ca=IsCa::Ca(BasicConstraints::Unconstrained);p.key_usages=vec![KeyUsagePurpose::KeyCertSign,KeyUsagePurpose::DigitalSignature];let key=KeyPair::generate().unwrap();let cert=p.self_signed(&key).unwrap();Self{cert,key}}
  fn leaf(&self,name:&str,usage:ExtendedKeyUsagePurpose)->(String,String){let mut p=CertificateParams::new(vec![name.to_owned()]).unwrap();p.extended_key_usages=vec![usage];p.key_usages=vec![KeyUsagePurpose::DigitalSignature];let k=KeyPair::generate().unwrap();let c=p.signed_by(&k,&self.cert,&self.key).unwrap();(c.pem(),k.serialize_pem())}
 }
 #[derive(Clone)]struct Fixture{calls:Arc<AtomicUsize>,network:Network}
 impl tonic::server::NamedService for Fixture{const NAME:&'static str="protowire.RPC";}
 impl<B> Service<http::Request<B>> for Fixture where B:Body+Send+'static,B::Error:Into<StdError>+Send+'static{
  type Response=http::Response<tonic::body::Body>;type Error=std::convert::Infallible;type Future=BoxFuture<Self::Response,Self::Error>;
  fn poll_ready(&mut self,_:&mut Context<'_>)->Poll<Result<(),Self::Error>>{Poll::Ready(Ok(()))}
  fn call(&mut self,req:http::Request<B>)->Self::Future{
   let fixture=self.clone();
   Box::pin(async move{
    if req.uri().path()!="/protowire.RPC/MessageStream"{let mut r=http::Response::new(tonic::body::Body::default());r.headers_mut().insert(tonic::Status::GRPC_STATUS,(tonic::Code::Unimplemented as i32).into());r.headers_mut().insert(http::header::CONTENT_TYPE,tonic::metadata::GRPC_CONTENT_TYPE);return Ok(r)}
    struct StreamSvc(Fixture);
    impl tonic::server::StreamingService<Req> for StreamSvc{
     type Response=Res;type ResponseStream=ReceiverStream<Result<Res,Status>>;type Future=BoxFuture<Response<Self::ResponseStream>,Status>;
     fn call(&mut self,request:Request<Streaming<Req>>)->Self::Future{
      let f=self.0.clone();let mut incoming=request.into_inner();
      Box::pin(async move{
       let (tx,rx)=tokio::sync::mpsc::channel(1);
       tokio::spawn(async move{
        let (id,version,kind)=f.network.identity();
        while let Ok(Some(q))=incoming.message().await{
         f.calls.fetch_add(1,Ordering::SeqCst);
         let payload=match q.payload{
          Some(RequestPayload::Server(_))=>ResponsePayload::Server(Server{server_version:version.into(),network_id:id.into(),is_synced:true,..Default::default()}),
          Some(RequestPayload::Network(_))=>ResponsePayload::Network(NetworkInfo{current_network:kind.into(),error:None}),
          Some(RequestPayload::Sync(_))=>ResponsePayload::Sync(Sync{is_synced:true,error:None}),
          Some(RequestPayload::Peers(_))=>ResponsePayload::Peers(Peers{infos:vec![Peer{id:"fixture-peer".into()}],error:None}),
          None=>{let _=tx.send(Err(Status::invalid_argument("fixture only"))).await;break}
         };
         if tx.send(Ok(Res{id:q.id,payload:Some(payload)})).await.is_err(){break}
        }
       });
       Ok(Response::new(ReceiverStream::new(rx)))
      })
     }
    }
    let mut grpc=tonic::server::Grpc::new(tonic_prost::ProstCodec::default());Ok(grpc.streaming(StreamSvc(fixture),req).await)
   })
  }
 }
 fn digest(pem:&str)->String{format!("{:x}",Sha256::digest(pem.as_bytes()))}
 fn config(ep:SocketAddr,name:&str,ca:&str,client:&(String,String))->SecureRemote{SecureRemote::new(ep,name,ca.as_bytes(),&digest(ca),client.0.as_bytes(),client.1.as_bytes()).unwrap()}
 #[test]fn endpoint_and_ca_pin_policy(){
  let ca=TestCa::new();let pem=ca.cert.pem();let client=ca.leaf("client.kgw.invalid",ExtendedKeyUsagePurpose::ClientAuth);
  for a in ["0.0.0.0:443","127.0.0.1:0","224.0.0.1:443","255.255.255.255:443"]{assert!(SecureRemote::new(a.parse().unwrap(),"kgw.invalid",pem.as_bytes(),&digest(&pem),client.0.as_bytes(),client.1.as_bytes()).is_err())}
  for domain in ["","*","*.kgw.invalid","abc/def.invalid","-bad.invalid","127.0.0.1.","127.0.0.1"]{assert!(SecureRemote::new("127.0.0.1:443".parse().unwrap(),domain,pem.as_bytes(),&digest(&pem),client.0.as_bytes(),client.1.as_bytes()).is_err())}
  assert!(SecureRemote::new("127.0.0.1:443".parse().unwrap(),"kgw.invalid",pem.as_bytes(),&"0".repeat(64),client.0.as_bytes(),client.1.as_bytes()).is_err());
  assert!(SecureRemote::new("127.0.0.1:443".parse().unwrap(),"kgw.invalid",pem.as_bytes(),&digest(&pem),client.0.as_bytes(),b"").is_err());
 }
 #[test]fn actual_mutual_tls_readonly_and_rejections(){
  let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
  rt.block_on(async{
   let ca=TestCa::new();let alien=TestCa::new();let pem=ca.cert.pem();let unfamiliar=alien.cert.pem();
   let srv=ca.leaf("kgw-fixture.invalid",ExtendedKeyUsagePurpose::ServerAuth);
   let client=ca.leaf("kgw-client.invalid",ExtendedKeyUsagePurpose::ClientAuth);
   let rogue=alien.leaf("rogue.invalid",ExtendedKeyUsagePurpose::ClientAuth);
   let sock=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let ep=sock.local_addr().unwrap();
   let calls=Arc::new(AtomicUsize::new(0));let f=Fixture{calls:calls.clone(),network:Network::Mainnet};
   let (tx,rx)=tokio::sync::oneshot::channel();
   let tls=ServerTlsConfig::new().identity(Identity::from_pem(srv.0,srv.1)).client_ca_root(Certificate::from_pem(&pem)).client_auth_optional(false);
   let server=tokio::spawn(async move{TlsServer::builder().tls_config(tls).unwrap().add_service(f).serve_with_incoming_shutdown(TcpListenerStream::new(sock),async{let _=rx.await;}).await.unwrap()});
   let valid=config(ep,"kgw-fixture.invalid",&pem,&client);
   let o=valid.observe(Network::Mainnet).await.unwrap();assert_eq!(o.network_id(),"mainnet");assert_eq!(o.server_version(),"2.3.0");let v=o.status();assert!(v.rpc_attached&&v.synced&&v.peers==1&&!v.node_running&&!v.bridge_running);assert_eq!(calls.load(Ordering::SeqCst),4);
   let stale=o.status_at(o.at+Duration::from_secs(10));assert!(!stale.rpc_attached&&!stale.synced&&!stale.node_running&&!stale.bridge_running);
   assert!(config(ep,"wrong.invalid",&pem,&client).observe(Network::Mainnet).await.is_err());assert_eq!(calls.load(Ordering::SeqCst),4);
   assert!(config(ep,"kgw-fixture.invalid",&unfamiliar,&client).observe(Network::Mainnet).await.is_err());assert_eq!(calls.load(Ordering::SeqCst),4);
   assert!(config(ep,"kgw-fixture.invalid",&pem,&rogue).observe(Network::Mainnet).await.is_err());assert_eq!(calls.load(Ordering::SeqCst),4);
   let no_identity=ClientTlsConfig::new().domain_name("kgw-fixture.invalid").ca_certificate(Certificate::from_pem(&pem));
   let attempt=async {let channel=Endpoint::from_shared(format!("https://{ep}")).unwrap().connect_timeout(Duration::from_secs(3)).tls_config(no_identity).unwrap().connect().await.map_err(|_|bad("client auth required"))?;observe_channel(channel,Network::Mainnet,||Ok(())).await};
   assert!(tokio::time::timeout(Duration::from_secs(5),attempt).await.is_ok_and(|r|r.is_err()));assert_eq!(calls.load(Ordering::SeqCst),4);
   assert!(valid.observe(Network::Tn10).await.is_err());assert_eq!(calls.load(Ordering::SeqCst),8);
   assert!(crate::observe(match ep{SocketAddr::V4(v)=>v,_=>unreachable!()},Network::Mainnet,||Ok(())).await.is_err());assert_eq!(calls.load(Ordering::SeqCst),8);
   tx.send(()).unwrap();tokio::time::timeout(Duration::from_secs(3),server).await.unwrap().unwrap();
  });
 }

 #[test]fn four_networks_over_authenticated_tls(){
  let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
  rt.block_on(async{
   let ca=TestCa::new();let pem=ca.cert.pem();
   let client=ca.leaf("kgw-client.invalid",ExtendedKeyUsagePurpose::ClientAuth);
   for n in [Network::Mainnet,Network::Tn10,Network::Tn13,Network::Tn14]{
    let srv=ca.leaf("kgw-fixture.invalid",ExtendedKeyUsagePurpose::ServerAuth);
    let sock=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let ep=sock.local_addr().unwrap();
    let calls=Arc::new(AtomicUsize::new(0));let f=Fixture{calls:calls.clone(),network:n};let (tx,rx)=tokio::sync::oneshot::channel();
    let tls=ServerTlsConfig::new().identity(Identity::from_pem(srv.0,srv.1)).client_ca_root(Certificate::from_pem(&pem)).client_auth_optional(false);
    let server=tokio::spawn(async move{TlsServer::builder().tls_config(tls).unwrap().add_service(f).serve_with_incoming_shutdown(TcpListenerStream::new(sock),async{let _=rx.await;}).await.unwrap()});
    let v=config(ep,"kgw-fixture.invalid",&pem,&client).observe(n).await.unwrap();let (id,ver,_)=n.identity();assert_eq!(v.network_id(),id);assert_eq!(v.server_version(),ver);assert!(v.status().rpc_attached&&!v.status().bridge_running&&!v.status().node_running);assert_eq!(calls.load(Ordering::SeqCst),4);
    tx.send(()).unwrap();tokio::time::timeout(Duration::from_secs(3),server).await.unwrap().unwrap();
   }
  });
 }
}
