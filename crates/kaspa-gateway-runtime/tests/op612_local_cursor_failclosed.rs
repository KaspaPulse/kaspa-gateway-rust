//! OP612: isolated local HTTP + SQLite acceptance tests for V612's exact runtime.
#![cfg(feature = "atomic-history-test-harness")]
use kaspa_gateway_api::transactions::TransactionFetchConfig;
use kaspa_gateway_db::{DatabaseManager,DatabasePaths,TransactionRecord,TransactionsRepository};
use kaspa_gateway_runtime::transaction_sync::{sync_transactions_with_test_config,TransactionSyncRequest};
use std::{io::{Read,Write},net::TcpListener,path::PathBuf,thread,time::{Duration,Instant}};
const ADDRESS:&str="kaspa:qz0yqq8z3twwgg7lq2mjzg6w4edqys45w2wslz7tym2tc6s84580vvx9zr44g";
const BASE:i64=1_700_000_000;
const ART:&str=r"C:\Users\kgw-test\KGW-R26-Migration-Stage\R26_EXPORT_DEEP_AUDIT_OP520_20261108\OP612R25_TEST_SUITE_HERMETIC_FIXTURES";
fn repo(id:&str)->(PathBuf,TransactionsRepository){
 let root=PathBuf::from(ART).join(id);
 assert!(!root.exists(),"never overwrite existing isolated fixture {id}");
 let db=DatabaseManager::new(DatabasePaths::new(&root).expect("isolated paths"));
 let repo=db.transactions_repository().expect("fixture repository");
 let mut existing=TransactionRecord::new("op612-old-trusted",ADDRESS,"coinbase","incoming",42).unwrap();
 existing.timestamp_ms=(BASE+10)*1000;
 existing.raw_json=Some(r#"{"trusted":true}"#.into());
 repo.upsert(&existing).expect("seed only test DB");
 (root,repo)
}
fn body(rows:usize,base_time:i64)->String{
 serde_json::to_string(&(0..rows).map(|i|serde_json::json!({
 "is_accepted":true,"transaction_id":format!("op612-accepted-{i:05}"),
 "inputs":[],"outputs":[{"script_public_key_address":ADDRESS,"amount":2000+i}],
 "block_time":base_time+(i as i64)%5
 })).collect::<Vec<_>>()).unwrap()
}
fn mock(responses:Vec<(String,Vec<(String,String)>)>)->(String,thread::JoinHandle<usize>){
 let listener=TcpListener::bind("127.0.0.1:0").expect("local loopback only");
 listener.set_nonblocking(true).unwrap();
 let url=format!("http://{}",listener.local_addr().unwrap());
 let h=thread::spawn(move||{
  let mut served=0;let started=Instant::now();
  while served<responses.len() && started.elapsed()<Duration::from_secs(10){
   match listener.accept(){
    Ok((mut stream,_))=>{
     stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
     stream.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
     let mut req=[0u8;8192];let n=stream.read(&mut req).unwrap_or(0);
     assert!(n>0 && String::from_utf8_lossy(&req[..n]).starts_with("GET "),"only local accepted HTTP");
     let (body,headers)=&responses[served];
     let custom=headers.iter().map(|(k,v)|format!("{k}: {v}\r\n")).collect::<String>();
     let wire=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{custom}Content-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body);
     stream.write_all(wire.as_bytes()).unwrap();served+=1;
    },
    Err(ref err) if err.kind()==std::io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(8)),
    Err(err)=>panic!("local mock accept failed: {err}")
   }
  }
  assert!(served>0,"mock never received HTTP request");
  served
 });
 (url,h)
}
fn cfg(base_url:String)->TransactionFetchConfig{
 TransactionFetchConfig{base_url,max_retries:0,retry_base_delay_ms:1,retry_max_delay_ms:5,..TransactionFetchConfig::default()}
}
fn req(id:&str,limit:usize,span_days:i64)->TransactionSyncRequest{
 TransactionSyncRequest{
 address:ADDRESS.into(),start_ts:Some(BASE),end_ts:Some(BASE+span_days*86400),
 force:true,page_limit:Some(limit),max_pages:Some(if span_days>=120 {100} else {5}),
 request_id:Some(format!("op612-{id}")),tx_type:None,direction:None,search_query:None
 }
}
fn trusted_preserved(repo:&TransactionsRepository){
 let rows=repo.list_for_address(ADDRESS,1000).unwrap();
 assert_eq!(rows.len(),1,"original record count must survive failure");
 assert_eq!(rows[0].txid,"op612-old-trusted");
 assert_eq!(rows[0].amount_sompi,42);
}
#[tokio::test(flavor="current_thread")]
async fn op612_serial_full_missing_cursor_force_rolls_back(){
 let (_,repo)=repo("serial-full-missing-cursor");
 let (url,server)=mock(vec![(body(25,BASE+100),vec![])]);
 let error=sync_transactions_with_test_config(&repo,req("serial-no-cursor",25,1),cfg(url))
  .await.expect_err("full accepted page without cursor MUST reject");
 assert!(error.contains("full page without next cursor"),"{error}");
 assert_eq!(server.join().unwrap(),1);
 trusted_preserved(&repo);
 println!("PASS_OP612_SERIAL_FULL_NO_CURSOR_ROLLBACK");
}
#[tokio::test(flavor="current_thread")]
async fn op612_serial_short_no_cursor_promotes(){
 let (_,repo)=repo("serial-short-valid");
 let (url,server)=mock(vec![(body(3,BASE+100),vec![])]);
 let result=sync_transactions_with_test_config(&repo,req("serial-short",25,1),cfg(url))
  .await.expect("short last page without cursor is valid");
 assert_eq!(server.join().unwrap(),1);
 assert_eq!(result.pages,1);
 let rows=repo.list_for_address(ADDRESS,1000).unwrap();
 assert_eq!(rows.len(),3,"complete 3 accepted transactions replace old trusted fixture");
 assert!(!rows.iter().any(|r|r.txid=="op612-old-trusted"));
 println!("PASS_OP612_SERIAL_SHORT_NO_CURSOR_COMMIT");
}
#[tokio::test(flavor="current_thread")]
async fn op612_serial_overfull_page_rolls_back(){
 let (_,repo)=repo("serial-overfull");
 let (url,server)=mock(vec![(body(26,BASE+100),vec![])]);
 let error=sync_transactions_with_test_config(&repo,req("serial-overfull",25,1),cfg(url))
  .await.expect_err("overfull page MUST reject");
 assert!(error.contains("overfull accepted transaction page"),"{error}");
 assert_eq!(server.join().unwrap(),1);
 trusted_preserved(&repo);
 println!("PASS_OP612_SERIAL_OVERFULL_ROLLBACK");
}
#[tokio::test(flavor="current_thread")]
async fn op612_parallel_full_missing_cursor_force_rolls_back(){
 let (_,repo)=repo("parallel-full-missing-cursor");
 let long=req("parallel-no-cursor",500,150);
 let (url,server)=mock(vec![
 (body(500,BASE+140*86400),vec![]),
 (body(500,BASE+140*86400),vec![])
 ]);
 let error=sync_transactions_with_test_config(&repo,long,cfg(url))
  .await.expect_err("parallel full page without cursor MUST reject");
 assert!(error.contains("full parallel page without next cursor") || error.contains("unverifiable accepted history"),"{error}");
 let accepted=server.join().unwrap();
 assert!(accepted==1||accepted==2,"parallel bounded requests {accepted}");
 trusted_preserved(&repo);
 println!("PASS_OP612_PARALLEL_FULL_NO_CURSOR_ROLLBACK served={accepted}");
}
