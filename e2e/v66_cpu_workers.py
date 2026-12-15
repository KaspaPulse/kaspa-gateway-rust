"""Isolated worker smoke test. No node, wallet, external network or submission path.
Use the same compiler, target and dependency directory as the Windows bridge unit tests.
"""
from pathlib import Path
from tempfile import TemporaryDirectory
import subprocess as sp
import sys,os
deps=Path(sys.argv[1]).resolve()
cpu=Path("vendor/rusty-kaspa-mainline-hardened/bridge/src/rkstratum_cpu_miner.rs").read_text(encoding="utf-8")
def part(a,b):
 i=cpu.index(a)
 return cpu[i:cpu.index(b,i)]
source=part("use kaspa_consensus_core::block::Block;", "use tokio::sync::")+"""
use kaspa_consensus_core::config::genesis::TESTNET_GENESIS;
macro_rules! engine_log { ($raw:expr, stderr, $($arg:tt)*) => { let _=(&$raw,format_args!($($arg)*)); }; }
"""+part("pub struct InternalMinerMetrics", "/// Owner of exactly one CPU engine.")+"""
#[derive(Default)]
struct Workers {workers: Vec<std::thread::JoinHandle<()>>}
fn trial(requested:usize)->std::io::Result<()>{
    let cfg=InternalCpuMinerConfig{enabled:true,mining_address:String::new(),threads:requested,throttle:None,template_poll_interval:Duration::from_secs(1)};
    let mut owner=Workers::default();
    let work=Arc::new(SharedWork::new());
    let shutdown_flag=Arc::new(AtomicBool::new(false));
    let metrics=Arc::new(InternalMinerMetrics::default());
    let raw:Option<()>=None;
    let (submit_tx,_discard)=std::sync::mpsc::sync_channel::<Block>(2);
"""+part("    let threads = cfg.threads.max(1);","    Ok(owner)\n}")+"""
    assert_eq!(owner.workers.len(),requested);
    for (i,h) in owner.workers.iter().enumerate() {
        assert_eq!(h.thread().name(),Some(format!("kgw-cpu-{i}").as_str()));
    }
    for id in 1..=3 {
        let before=metrics.hashes_tried.load(Ordering::Relaxed);
        let block=Block::from(&TESTNET_GENESIS);
        let pow_state=Arc::new(kaspa_pow::State::new(&block.header));
        work.publish(Work{id,block,pow_state},&shutdown_flag);
        let start=Instant::now();
        while metrics.hashes_tried.load(Ordering::Relaxed)<=before {
            assert!(start.elapsed()<Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(5));
        }
        if id==2 {work.invalidate();}
    }
    let start=Instant::now();
    work.cancel(&shutdown_flag);
    for h in owner.workers {h.join().unwrap();}
    let elapsed=start.elapsed();
    assert!(elapsed<Duration::from_secs(2));
    let count=metrics.hashes_tried.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(metrics.hashes_tried.load(Ordering::Relaxed),count);
    println!("WORKER_JOINED threads={requested} hashes={count} cancellation_us={}",elapsed.as_micros());
    Ok(())
}
fn main(){for n in [1,3,2,4,1]{trial(n).unwrap();}println!("CPU_OFFLINE_PASS");}
"""
with TemporaryDirectory() as tmp:
 f=Path(tmp)/"isolated_cpu.rs"
 f.write_text(source,encoding="utf-8")
 exe=Path(tmp)/"isolated_cpu.exe"
 args=[os.environ["RUSTC"],"--edition=2024","-Ctarget-feature=+crt-static","--target","x86_64-pc-windows-msvc","--cfg",'feature="rkstratum_cpu_miner"',"-L","dependency="+str(deps),"-L","dependency="+str(deps.parents[2]/'debug/deps'),str(f),"-o",str(exe)]
 for name in ["kaspa_consensus_core","kaspa_pow","parking_lot"]:
  path=max(deps.glob("lib"+name+"-*.rlib"),key=lambda p:p.stat().st_mtime)
  args.extend(["--extern",name+"="+str(path)])
 for directory in sorted(set(p.parent for p in (Path.home()/".cargo/registry/src").glob("*/windows_x86_64_msvc-*/lib/*.lib"))):
  args+=["-L","native="+str(directory)]
 for directory in sorted(set(p.parent for p in (deps.parent/"build").glob("*/out/*.lib"))):
  args+=["-L","native="+str(directory)]
 sp.run(args,check=True,timeout=90)
 sp.run([str(exe)],check=True,timeout=60)
