//! RC21 staged reconciliation engine. Dispatch is delegated only to a trusted native adapter.
//! No automatic mining API; no commands or database paths accepted from UI text.
use super::{startup_policy::{self as policy,Action,BridgeEvidence,BridgeMode,Desired,Network,NodeEvidence},startup_profile::{BridgePreference,StartupProfile}};
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Target{Node(Network),Bridge(BridgePreference)}
#[derive(Debug,Clone,Copy)]
pub enum Evidence{Node(NodeEvidence),Bridge(BridgeEvidence)}
pub trait RuntimeAdapter{
    fn observe(&mut self,target:&Target)->Result<Evidence,String>;
    /// Must use the authoritative native owner/lease guard again at dispatch time.
    fn start(&mut self,target:&Target)->Result<(),String>;
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum State{
    Disabled, Held, Waiting, Blocked(String), Observed, StartedVerified,
    Backoff{until:u64}, Failed{reason:String,next:Option<u64>}, Exhausted,
}
#[derive(Debug,Default)]
struct Ledger{failures:usize,next:Option<u64>,observed_running:bool,uncertain_start:bool,exhausted:bool}
struct Entry{target:Target,desired:Desired,ledger:Ledger,slot_conflict:bool}
pub struct Reconciler{entries:Vec<Entry>,host:String,last_tick:Option<u64>}
fn desired_active(d:Desired)->bool{d.enabled&&!d.manually_stopped}
fn decision(target:&Target,d:Desired,e:Evidence)->Action{
    match(target,e){
        (Target::Node(n),Evidence::Node(e))=>policy::decide_node(true,*n,d,e),
        (Target::Bridge(b),Evidence::Bridge(e)) if b.mode==e.mode=>policy::decide_bridge(true,b.network,d,e),
        _=>Action::Blocked,
    }
}
impl Reconciler{
    /// Snapshot the validated profile at the start of an explicitly qualified session.
    /// Do not rebuild this object on refresh: its bounded retry ledger belongs to that session.
    pub fn new(profile:&StartupProfile,actual_host:&str)->Result<Self,String>{
        profile.validate(actual_host).map_err(|e|e.to_string())?;
        let mut entries=vec![
            Entry{target:Target::Node(Network::Mainnet),desired:profile.mainnet,ledger:Ledger::default(),slot_conflict:false},
            Entry{target:Target::Node(Network::Testnet10),desired:profile.testnet10,ledger:Ledger::default(),slot_conflict:false}
        ];
        for b in &profile.bridges{
            // RC20 owns one bridge worker per network (possibly multiple listeners).
            // Separate enabled bridge IDs cannot yet independently own that worker slot.
            let conflict=desired_active(b.desired)&&profile.bridges.iter().filter(|x|x.network==b.network&&desired_active(x.desired)).count()>1;
            entries.push(Entry{target:Target::Bridge(b.clone()),desired:b.desired,ledger:Ledger::default(),slot_conflict:conflict});
        }
        Ok(Self{entries,host:profile.host.clone(),last_tick:None})
    }
    /// Manual stop suppresses future dispatch. Caller must also persist and stop the
    /// actual owner through its graceful stop API; this does not kill any process.
    pub fn suppress(&mut self,target:&Target)->bool{
        if let Some(e)=self.entries.iter_mut().find(|e|&e.target==target){e.desired.manually_stopped=true;e.ledger.next=None;true}else{false}
    }
    /// elapsed seconds must be monotonic, supplied by a trusted native Instant.
    pub fn tick(&mut self,actual_host:&str,qualified:bool,now:u64,a:&mut impl RuntimeAdapter)->Result<Vec<(Target,State)>,String>{
        if !policy::host_matches(&self.host,actual_host){return Err("Host identity changed".into());}
        if self.last_tick.is_some_and(|last|now<last){return Err("Monotonic clock regressed".into());}
        self.last_tick=Some(now);
        Ok(self.entries.iter_mut().map(|e|{
            let state=step(e,qualified,now,a);
            (e.target.clone(),state)
        }).collect())
    }
}
fn schedule(e:&mut Entry,now:u64,reason:String)->State{
    e.ledger.failures=e.ledger.failures.saturating_add(1);
    e.ledger.next=policy::restart_delay_seconds(e.desired,e.ledger.failures).and_then(|d|now.checked_add(d));
    e.ledger.exhausted=e.ledger.next.is_none();
    State::Failed{reason,next:e.ledger.next}
}
fn step(e:&mut Entry,qualified:bool,now:u64,a:&mut impl RuntimeAdapter)->State{
    if !desired_active(e.desired){return State::Disabled;}
    if e.slot_conflict{return State::Blocked("Multiple enabled bridge IDs share one RC20 owner slot".into());}
    if matches!(&e.target,Target::Bridge(b) if b.mode==BridgeMode::InProcess){
        return State::Blocked("In-process bridge owner handoff is not qualified".into());
    }
    let evidence=match a.observe(&e.target){Ok(x)=>x,Err(reason)=>return State::Blocked(reason)};
    match decision(&e.target,e.desired,evidence){
        Action::Disabled=>return State::Disabled,
        Action::Observe=>{
            e.ledger.observed_running=true;e.ledger.uncertain_start=false;e.ledger.next=None;
            // Do not reset accumulated retry budget on transient success.
            return State::Observed;
        }
        Action::Pending=>return State::Waiting,
        Action::Blocked=>return State::Blocked("Native evidence is insufficient or conflicting".into()),
        Action::StartNode|Action::StartExternalBridge=>()
    }
    if !qualified{return State::Held;}
    if e.ledger.uncertain_start{return State::Blocked("Previous start outcome unverified; explicit owner reconciliation required".into());}
    if e.ledger.exhausted{return State::Exhausted;}
    if e.ledger.observed_running{
        e.ledger.observed_running=false;
        return schedule(e,now,"Previously observed owner no longer running".into());
    }
    if let Some(until)=e.ledger.next{
        if now<until{return State::Backoff{until};}
        e.ledger.next=None;
    }
    match a.start(&e.target){
        Ok(())=>{
            // A successful call is not proof: read authoritative ownership again.
            match a.observe(&e.target){
                Ok(after) if decision(&e.target,e.desired,after)==Action::Observe=>{
                    e.ledger.observed_running=true;State::StartedVerified
                }
                _=>{e.ledger.uncertain_start=true;State::Blocked("Start returned without verified owner".into())}
            }
        }
        Err(reason)=>{
            // A failed start may have created a worker. Require fresh evidence next tick;
            // the adapter must never classify a possibly-live/unknown owner as absent.
            schedule(e,now,reason)
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use policy::Owner;
    const D:Desired=Desired{enabled:true,manually_stopped:false,restart_failed:true};
    fn node(n:Network,owner:Owner)->NodeEvidence{NodeEvidence{network:n,owner,existing_canonical_db_verified:true,db_network_verified:true,db_version_verified:true,exclusive_db_access_verified:true,port_available:true,disk_and_temperature_ok:true,loopback_only:true}}
    fn bridge(b:&BridgePreference,owner:Owner,synced:bool)->BridgeEvidence{BridgeEvidence{network:b.network,mode:b.mode,owner,node_network_verified:true,rpc_ready:true,node_synced:synced,port_available:true,loopback_only:true,mining_disabled_verified:true,distinct_owner_slot_verified:true}}
    #[derive(Default)]
    struct Fake{running:Vec<Target>,calls:Vec<Target>,fail:bool,uncertain:bool,synced:bool}
    impl RuntimeAdapter for Fake{
        fn observe(&mut self,t:&Target)->Result<Evidence,String>{
            let owner=if self.running.contains(t){Owner::MatchingVerified}else{Owner::AbsentVerified};
            Ok(match t{Target::Node(n)=>Evidence::Node(node(*n,owner)),Target::Bridge(b)=>Evidence::Bridge(bridge(b,owner,self.synced))})
        }
        fn start(&mut self,t:&Target)->Result<(),String>{
            self.calls.push(t.clone());
            if self.fail{return Err("fixture startup failed".into());}
            if !self.uncertain{self.running.push(t.clone());}Ok(())
        }
    }
    fn profile()->StartupProfile{let mut p=StartupProfile::disabled("ASUS");p.mainnet=D;p.testnet10=D;p}
    fn pref(id:&str,n:Network)->BridgePreference{BridgePreference{id:id.into(),network:n,mode:BridgeMode::External,desired:D}}
    #[test]fn held_profile_never_dispatches(){
        let mut r=Reconciler::new(&profile(),"ASUS").unwrap();let mut f=Fake::default();
        assert!(r.tick("ASUS",false,0,&mut f).unwrap().iter().all(|x|x.1==State::Held));
        assert!(f.calls.is_empty());assert!(r.tick("MINI",true,1,&mut f).is_err());
    }
    #[test]fn starts_independent_nodes_once_then_observes(){
        let mut r=Reconciler::new(&profile(),"ASUS").unwrap();let mut f=Fake::default();
        assert!(r.tick("ASUS",true,0,&mut f).unwrap().iter().all(|x|x.1==State::StartedVerified));
        assert_eq!(f.calls.len(),2);
        assert!(r.tick("ASUS",true,1,&mut f).unwrap().iter().all(|x|x.1==State::Observed));
        assert_eq!(f.calls.len(),2);
    }
    #[test]fn bridge_waits_and_duplicate_slots_fail_closed(){
        let mut p=StartupProfile::disabled("ASUS");p.bridges.push(pref("one",Network::Mainnet));
        let mut r=Reconciler::new(&p,"ASUS").unwrap();let mut f=Fake::default();
        assert_eq!(r.tick("ASUS",true,0,&mut f).unwrap()[2].1,State::Waiting);
        assert!(f.calls.is_empty());f.synced=true;
        assert_eq!(r.tick("ASUS",true,1,&mut f).unwrap()[2].1,State::StartedVerified);
        p.bridges.push(pref("two",Network::Mainnet));
        let mut r=Reconciler::new(&p,"ASUS").unwrap();let mut f=Fake{synced:true,..Default::default()};
        assert!(r.tick("ASUS",true,0,&mut f).unwrap()[2..].iter().all(|x|matches!(x.1,State::Blocked(_))));
        assert!(f.calls.is_empty());
    }
    #[test]fn bounded_retries_and_manual_stop_take_precedence(){
        let mut p=profile();p.testnet10=Desired::default();
        let mut r=Reconciler::new(&p,"ASUS").unwrap();let mut f=Fake{fail:true,..Default::default()};
        for t in [0,5,20,50,110,410]{assert!(matches!(r.tick("ASUS",true,t,&mut f).unwrap()[0].1,State::Failed{..}));}
        assert_eq!(r.tick("ASUS",true,1000,&mut f).unwrap()[0].1,State::Exhausted);
        assert_eq!(f.calls.len(),6);
        assert!(r.suppress(&Target::Node(Network::Mainnet)));
        assert_eq!(r.tick("ASUS",true,1001,&mut f).unwrap()[0].1,State::Disabled);
        assert_eq!(f.calls.len(),6);
    }
    #[test]fn no_duplicate_when_start_readback_unverified(){
        let mut p=profile();p.testnet10=Desired::default();
        let mut r=Reconciler::new(&p,"ASUS").unwrap();let mut f=Fake{uncertain:true,..Default::default()};
        assert!(matches!(r.tick("ASUS",true,0,&mut f).unwrap()[0].1,State::Blocked(_)));
        assert!(matches!(r.tick("ASUS",true,1000,&mut f).unwrap()[0].1,State::Blocked(_)));
        assert_eq!(f.calls.len(),1);
    }
    #[test]fn observed_owner_loss_respects_restart_and_clock(){
        let mut p=profile();p.testnet10=Desired::default();p.mainnet.restart_failed=false;
        let mut r=Reconciler::new(&p,"ASUS").unwrap();let mut f=Fake{running:vec![Target::Node(Network::Mainnet)],..Default::default()};
        assert_eq!(r.tick("ASUS",true,10,&mut f).unwrap()[0].1,State::Observed);
        f.running.clear();
        assert!(matches!(r.tick("ASUS",true,11,&mut f).unwrap()[0].1,State::Failed{next:None,..}));
        assert_eq!(r.tick("ASUS",true,12,&mut f).unwrap()[0].1,State::Exhausted);
        assert!(r.tick("ASUS",true,9,&mut f).is_err());assert!(f.calls.is_empty());
    }
}
