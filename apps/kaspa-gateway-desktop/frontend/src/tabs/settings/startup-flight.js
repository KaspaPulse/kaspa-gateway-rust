import init,{StartupRequestGate} from "../../../generated/kgw_frontend_wasm/kgw_frontend_wasm.js";
await init();

// Thin platform adapter; the Rust gate owns flight identity and deadline.
export function createStartupFlight({invoke,onTimeout,onSettled,now=()=>performance.now(),arm=(f,ms)=>window.setTimeout(f,ms),disarm=id=>window.clearTimeout(id)}){
 const gate=new StartupRequestGate();
 function run(write,args,accept,reject){
  const token=gate.begin(write,now());
  if(!token)return false;
  let expired=false,timer;
  const timeout=()=>{if(gate.expire(token)){expired=true;onTimeout();}};
  void (async()=>{
   let reply,error,failed=false;
   try{
    timer=arm(timeout,gate.timeoutMs(token));
    reply=await invoke(write,args);
   }catch(e){failed=true;error=e;}
   finally{if(timer!==undefined)disarm(timer);}
   const accepted=gate.finish(token,now());
   try{
    if(!accepted){if(!expired)onTimeout();}
    else if(failed)reject(error);
    else{
     try{accept(reply);}catch(e){reject(e);}
    }
   }finally{onSettled();}
  })();
  return true;
 }
 return {active:()=>gate.active(),run};
}
