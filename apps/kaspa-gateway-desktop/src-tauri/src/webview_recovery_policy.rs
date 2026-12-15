//! Bounded UI-only recovery decisions. Monotonic time; no process operations.
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub enum Failure { Renderer, Browser }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Decision { Wait, MemoryHeld, Exhausted, Recover(Failure) }
pub const MAX_ATTEMPTS:u8=3;
pub const COOLDOWN_SECS:u64=30;
#[derive(Debug,Default)]
pub struct Policy {
    pending:Option<Failure>, active:Option<Failure>, attempts:u8,
    next_attempt:u64, closing:bool, held_reported:bool, exhausted_reported:bool,
}
impl Policy {
    pub fn report(&mut self,f:Failure)->bool{
        if self.closing || self.active.is_some_and(|a|a>=f) || self.pending.is_some_and(|p|p>=f){return false;}
        self.pending=Some(f);true
    }
    pub fn closing(&self)->bool{self.closing}
    pub fn probe_allowed(&self)->bool{!self.closing&&self.active.is_none()&&self.pending.is_none()&&self.attempts<MAX_ATTEMPTS}
    pub fn needs_sample(&self)->bool{
        !self.closing && self.active.is_none() && self.pending.is_some() && self.attempts<MAX_ATTEMPTS
    }
    pub fn tick(&mut self,now:u64,memory_ok:bool)->Decision{
        if self.closing||self.active.is_some()||self.pending.is_none(){return Decision::Wait;}
        if self.attempts>=MAX_ATTEMPTS{
            if self.exhausted_reported{return Decision::Wait;}
            self.exhausted_reported=true;return Decision::Exhausted;
        }
        if !memory_ok{
            if self.held_reported{return Decision::Wait;}
            self.held_reported=true;return Decision::MemoryHeld;
        }
        self.held_reported=false;
        if now<self.next_attempt{return Decision::Wait;}
        let f=self.pending.take().expect("checked pending");
        self.attempts+=1;self.active=Some(f);
        self.next_attempt=now.saturating_add(COOLDOWN_SECS);
        Decision::Recover(f)
    }
    pub fn finish(&mut self,success:bool){
        if self.active.take().is_none(){return;}
        if !success && !self.closing {self.pending=Some(Failure::Browser);}
    }
    pub fn begin_close(&mut self)->bool{
        if self.active.is_some(){return false;}
        self.closing=true;self.pending=None;true
    }
    pub fn cancel_close(&mut self){self.closing=false;}
    pub fn busy(&self)->bool{self.active.is_some()}
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn renderer_reload_requested_once(){let mut p=Policy::default();p.report(Failure::Renderer);assert_eq!(p.tick(0,true),Decision::Recover(Failure::Renderer));p.report(Failure::Renderer);assert_eq!(p.tick(1,true),Decision::Wait);p.finish(true);assert_eq!(p.tick(31,true),Decision::Wait);}
 #[test]fn browser_wins_over_pending_renderer(){let mut p=Policy::default();p.report(Failure::Renderer);p.report(Failure::Browser);assert_eq!(p.tick(0,true),Decision::Recover(Failure::Browser));}
 #[test]fn browser_escalates_during_reload(){let mut p=Policy::default();p.report(Failure::Renderer);assert_eq!(p.tick(0,true),Decision::Recover(Failure::Renderer));p.report(Failure::Browser);p.finish(true);assert_eq!(p.tick(29,true),Decision::Wait);assert_eq!(p.tick(30,true),Decision::Recover(Failure::Browser));}
 #[test]fn critical_or_unknown_memory_never_spends_retry(){let mut p=Policy::default();p.report(Failure::Browser);assert_eq!(p.tick(0,false),Decision::MemoryHeld);assert_eq!(p.tick(1,false),Decision::Wait);assert_eq!(p.tick(2,true),Decision::Recover(Failure::Browser));}
 #[test]fn failed_reload_requires_recreate(){let mut p=Policy::default();p.report(Failure::Renderer);assert_eq!(p.tick(0,true),Decision::Recover(Failure::Renderer));p.finish(false);assert_eq!(p.tick(30,true),Decision::Recover(Failure::Browser));}
 #[test]fn retry_budget_bounded_even_after_success(){let mut p=Policy::default();for i in 0..3{p.report(Failure::Browser);assert_eq!(p.tick(i*30,true),Decision::Recover(Failure::Browser));p.finish(true);}p.report(Failure::Browser);assert_eq!(p.tick(90,true),Decision::Exhausted);assert_eq!(p.tick(1000,true),Decision::Wait);}
 #[test]fn user_close_during_attempt_held(){let mut p=Policy::default();p.report(Failure::Renderer);assert_eq!(p.tick(0,true),Decision::Recover(Failure::Renderer));assert!(!p.begin_close());p.finish(true);assert!(p.begin_close());p.report(Failure::Browser);assert_eq!(p.tick(100,true),Decision::Wait);}
 #[test]fn duplicate_failure_not_reported_twice(){let mut p=Policy::default();assert!(p.report(Failure::Renderer));assert!(!p.report(Failure::Renderer));assert!(p.report(Failure::Browser));assert!(!p.report(Failure::Renderer));assert!(!p.probe_allowed());}
 #[test]fn heartbeat_disabled_when_busy_or_closing(){let mut p=Policy::default();assert!(p.probe_allowed());p.report(Failure::Renderer);assert!(!p.probe_allowed());assert_eq!(p.tick(0,true),Decision::Recover(Failure::Renderer));assert!(!p.probe_allowed());p.finish(true);assert!(p.probe_allowed());assert!(p.begin_close());assert!(p.closing());assert!(!p.probe_allowed());}
 #[test]fn failed_user_close_reallows_events(){let mut p=Policy::default();assert!(p.begin_close());p.cancel_close();p.report(Failure::Browser);assert_eq!(p.tick(0,true),Decision::Recover(Failure::Browser));}
}
