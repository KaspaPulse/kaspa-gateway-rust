//! Stop and join the local RPC observer before stopping its owner.
use std::{sync::mpsc, thread::JoinHandle};

pub struct RuntimeObserver {
    pub(super) stop: mpsc::Sender<()>,
    pub(super) owner: Option<JoinHandle<()>>,
}
impl RuntimeObserver {
    fn join(&mut self) -> Result<(),String> {
        let _=self.stop.send(());
        if let Some(owner)=self.owner.take(){
            owner.join().map_err(|_|"Runtime observation thread panicked during shutdown".to_string())?;
        }
        Ok(())
    }
    pub fn stop_and_join(mut self)->Result<(),String>{self.join()}
}
impl Drop for RuntimeObserver{fn drop(&mut self){let _=self.join();}}
#[cfg(test)]
mod tests{
    use super::*;
    use std::sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}};
    use std::time::Duration;
    #[test] fn join_finishes_active_sample_before_owner_stop(){
        let(stop,rx)=mpsc::channel();let(entered,ready)=mpsc::channel();
        let sampling=Arc::new(AtomicBool::new(false));let count=Arc::new(AtomicUsize::new(0));
        let s=sampling.clone();let n=count.clone();
        let owner=std::thread::spawn(move||{
            s.store(true,Ordering::SeqCst);n.fetch_add(1,Ordering::SeqCst);entered.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(30));
            s.store(false,Ordering::SeqCst);assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
        });
        ready.recv_timeout(Duration::from_secs(1)).unwrap();
        RuntimeObserver{stop,owner:Some(owner)}.stop_and_join().unwrap();
        assert!(!sampling.load(Ordering::SeqCst));assert_eq!(count.load(Ordering::SeqCst),1);
    }
    #[test] fn drop_joins_sleeping_observer(){
        let(stop,rx)=mpsc::channel();let done=Arc::new(AtomicBool::new(false));let d=done.clone();
        let owner=std::thread::spawn(move||{rx.recv().unwrap();d.store(true,Ordering::SeqCst);});
        drop(RuntimeObserver{stop,owner:Some(owner)});assert!(done.load(Ordering::SeqCst));
    }
    #[test] fn panic_is_reported(){
        let(stop,_rx)=mpsc::channel();let owner=std::thread::spawn(||panic!("fixture observer panic"));
        assert!(RuntimeObserver{stop,owner:Some(owner)}.stop_and_join().unwrap_err().contains("panicked"));
    }
}
