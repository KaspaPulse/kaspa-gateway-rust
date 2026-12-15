"""Test the generated TN10 controls through the real WASM frontend and a simulated native IPC.
Run after codegen with Python, Playwright and Chromium. No production settings or node are used.
"""
import os
from pathlib import Path
import functools,http.server,threading,re,json
from playwright.sync_api import sync_playwright,expect
front=Path(__file__).resolve().parents[1]/'apps/kaspa-gateway-desktop/frontend'
mock=r'''window.calls=[];window.qaFailDiscovery=false;const profile={id:"qa-tn10",network:"testnet10",endpoint:"https://127.0.0.1:26210"};
const state={selected_profile:null,remote:null,bridge_state:"stopped",controlled_miner_attached:false,controlled_miner_release_qualified:true};
const rpc={network:"testnet10",endpoint:profile.endpoint,state:"attached",attached:true,network_verified:true,persistent_connection:true,local_core_started:false,mining_enabled:false};
let plain=null; const ownerState=()=>({...state,can_start_bridge:!!state.remote&&state.bridge_state==="stopped",can_start_controlled_miner:!!state.remote&&state.bridge_state==="stopped",can_control_miner:state.controlled_miner_attached});
const address="kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya";
localStorage.setItem("kgw.bridge.direct.v51.saved:testnet10",JSON.stringify({"bridge-testnet10-internalCpuMinerAddress":{type:"value",value:address}}));
const invoke=async (cmd,args={})=>{calls.push({cmd,args});
switch(cmd){
 case 'kgw_settings_context_v1':return {network:'testnet10',availableCpuThreads:16};
 case 'kgw_runtime_owner_status_v1':{
  if(args.network!=='testnet10'||!window.session4)return '';
  const pid=window.qaOwnerPid||42, epoch=window.qaOwnerEpoch||'1';
  const result='role=bridge;network=testnet10;running=true;readiness=ready;independent_owner_worker_pid='+pid+';independent_owner_bridge_epoch='+epoch+';independent_owner_channel_established=true';
  if(window.qaHoldOwner)await new Promise(resolve=>{window.qaReleaseOwner=()=>{window.qaReleaseOwner=null;resolve()};});
  return result;
 }
 case 'kgw_independent_miner_status_v1':{
  const active=!!window.liveThreads;
  const sequence=String(window.qaSequenceOverride??(window.seq4=(window.seq4||0)+1));
  const result=JSON.stringify({frame:{version:2,network:'testnet10',workerPid:args.workerPid||42,bridgeEpoch:args.bridgeEpoch||'1',sequence,sessionOpen:true,measurementsCurrent:true,devices:[{deviceId:'cpu',backend:'cpu',lastState:active?'running':'stopped',requested:active,ticket:active?'1':'0',threads:window.liveThreads||1,maxThreads:8,computeDutyPercent:null,dutyControlVerified:null,live:null}]},combinedLiveHashrateHs:null});
  if(window.qaHoldStatus)await new Promise(resolve=>{window.qaReleaseStatus=()=>{window.qaReleaseStatus=null;resolve()};});
  return result;
 }
 case 'kgw_independent_miner_request_v1':
  if(window.qaRejectAction){window.session4=false;return JSON.stringify({admitted:false,executionVerified:false,errorCode:'safety_closed'});}
  window.liveThreads=Number(args.operation.split(' ')[1])||0;return JSON.stringify({admitted:true,executionVerified:false});

 case "kgw_scoped_desktop_profiles_v1":return [profile];
 case "kgw_scoped_desktop_status_v1":
  if(window.qaFailDiscovery)throw Error("unavailable");
  if(window.qaHoldScopedStatus)return await new Promise(resolve=>{window.qaScopedPending.push(resolve);});
  return ownerState();
 case "kgw_scoped_desktop_start_v1":state.selected_profile=profile;state.remote=rpc;return ownerState();
 case "kgw_scoped_desktop_stop_v1":state.selected_profile=null;state.remote=null;return ownerState();
 case "kgw_scoped_desktop_bridge_start_v1":case "kgw_scoped_desktop_miner_start_v1":
  state.bridge_state="running"; state.controlled_miner_attached=cmd.includes("miner");state.controlled_miner_pid=42; state.controlled_miner_epoch="1"; return ownerState();
 case "kgw_scoped_desktop_bridge_stop_v1":state.bridge_state="stopped";state.controlled_miner_attached=false;return ownerState();
 case "kgw_scoped_desktop_miner_view_v1":{const log={generation:"1",active:true,text:"fixture log",discarded:0};return {network:"testnet10",sessionOpen:true,workerPid:42,bridgeEpoch:"1",cpu:{...log,text:"CPU fixture"},gpu:{...log,text:"GPU fixture"},devices:{frame:{version:2,sequence:String(window.qaScopedSequenceOverride??(window.qaScopedSeq=(window.qaScopedSeq||0)+1)),network:"testnet10",workerPid:42,bridgeEpoch:"1",sessionOpen:true,measurementsCurrent:true,devices:[{backend:"cpu",deviceId:"cpu",threads:1,maxThreads:8,requested:false,lastState:"stopped"},{backend:"gpu",deviceId:"gpu:GPU-abcdef01-1111-2222-3333-444455556666",requested:false,lastState:"stopped"}]}}};}
 case "kgw_scoped_desktop_miner_request_v1":return {admitted:true,executionVerified:false};
 case "kgw_local_miner_raw_pair_v1":return {version:1,network:"testnet10",configured:true,workerPid:39,epoch:"112",readerState:"open",invalid:0,cpu:{text:"CPU native",discarded:0},gpu:{text:"GPU native",discarded:0}};
 case "kgw_remote_probe_envelope_v2":return {ok:false,error:"KGW_RPC_REQUIRES_MTLS"};
 case "kgw_runtime_settings_preview_v1":return {runtimeRole:"bridge",network:args.network||"testnet10",bridgeKind:"official-external-node",effectiveBridgeSettings:{global:{kaspaRpcEndpoint:"127.0.0.1:16210",blockWaitTimeMs:1000,printStats:true,logToFile:true,varDiff:true,sharesPerMin:20,varDiffStats:false,extranonceSize:0,pow2Clamp:false},instances:[]}};
 case "kgw_remote_session_start_v1":return plain={...rpc,network:args.network,endpoint:args.endpoint};
 case "kgw_remote_session_status_v1":return plain;
 case "kgw_remote_session_stop_v1":plain=null;return {state:"stopped",network:args.network};
 default:return "";
}}; if(sessionStorage.getItem('scoped4')){state.selected_profile=profile;state.remote=rpc;state.bridge_state='running';state.controlled_miner_attached=true;state.controlled_miner_pid=42;state.controlled_miner_epoch='1';}
window.qaVerified=flag=>{rpc.network_verified=flag}; window.__TAURI__={core:{invoke}};window.__TAURI_INVOKE__=invoke;'''
class Handler(http.server.SimpleHTTPRequestHandler):
 def do_GET(self):
  if self.path=='/favicon.ico':
   self.send_response(204)
   self.end_headers()
   return
  super().do_GET()
 def log_message(self,*args):pass
srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),functools.partial(Handler,directory=str(front)))
threading.Thread(target=srv.serve_forever,daemon=True).start()
with sync_playwright() as pw:
 browser=pw.chromium.launch(executable_path=os.getenv('KGW_QA_CHROME'),headless=True)
 page=browser.new_page(viewport={'width':1050,'height':600},device_scale_factor=1)
 page.set_default_timeout(9500)
 errs=[]
 def log(e):errs.append(str(e)[:180]);print('ERROR',errs[-1],flush=True)
 page.on('pageerror',log)
 page.on('response',lambda r: print('HTTP',r.status,r.url[:95]) if r.status>=400 else None)
 page.on('console',lambda msg:print('CONSOLE',msg.text[:145],flush=True) if msg.type=='error' else None)
 page.add_init_script("""localStorage.setItem('kgw.shell.display.preferences.v71',JSON.stringify({languages:['en','ar'],currencies:['USD'],tabs:['kaspa-node','kaspa-bridge','settings']}));"""+mock)
 page.goto('http://127.0.0.1:'+str(srv.server_port)+'/index.html',wait_until='domcontentloaded')
 page.wait_for_function("()=>typeof window.kgwOpenTab==='function'")
 loc=page.locator
 def open_cpu():
  page.evaluate("window.kgwOpenTab('kaspa-bridge')")
  expect(loc('#kaspa-bridge')).to_be_visible()
  loc('[data-bridge-network-tab=testnet10]').click()
  loc('[data-bridge-inner-tab=settings][data-net=testnet10]').click()
  loc('#kgw-bridge-settings-panel-testnet10 [data-settings-tab=cpu]').click()
  loc('#bridge-testnet10-cpu-controls-tab').click()
  expect(count).to_be_visible()
 count=loc('#kgw-independent-tn10-cpu-count')
 save=loc('#tn10-cpu-save')
 open_cpu()
 # V71: unrelated DOM churn must not trigger a bridge owner lookup.
 owner_lookups=page.evaluate("""async ()=>{
   const original=document.querySelector;
   const probe=document.createElement('div');
   probe.hidden=true;
   document.body.append(probe);
   await Promise.resolve();
   let reads=0;
   document.querySelector=function(selector,...args){
     if(selector==='#kaspa-bridge [data-bridge-network-tab][aria-selected=true]')reads++;
     return original.call(this,selector,...args);
   };
   try {
     for(let i=0;i<20;i++){
       const child=document.createElement('span');
       probe.append(child);
       child.setAttribute('aria-selected','true');
       child.remove();
     }
     await Promise.resolve();
     const unrelated=reads;
     const selected=original.call(document,'#kaspa-bridge [data-bridge-network-tab][aria-selected=true]');
     selected.setAttribute('aria-selected','true');
     await Promise.resolve();
     return {unrelated,bridge:reads-unrelated};
   } finally {
     document.querySelector=original;
     probe.remove();
   }
 }""")
 assert owner_lookups['unrelated']==0,owner_lookups
 assert owner_lookups['bridge']>0,owner_lookups
 print('V71_A1_OBSERVER_SCOPE_PASS',owner_lookups,flush=True)
 # A35: repeated network changes cannot queue parallel owner-status IPC.
 page.evaluate("window.qaScopedPending=[];window.qaHoldScopedStatus=true")
 loc('[data-bridge-network-tab=mainnet]').click()
 loc('[data-bridge-network-tab=testnet10]').click()
 page.wait_for_function("()=>window.qaScopedPending.length===1")
 for _ in range(3):
  loc('[data-bridge-network-tab=mainnet]').click()
  loc('[data-bridge-network-tab=testnet10]').click()
 assert page.evaluate("window.qaScopedPending.length")==1
 expect(loc('#kgwRemoteSettings')).to_have_attribute('data-checking','true')
 # Release a stale active owner after an ABA navigation. It must not switch mode.
 page.evaluate("""window.qaScopedPending[0]({selected_profile:{id:'obsolete',network:'testnet10',endpoint:'https://127.0.0.1:26210'},remote:null,bridge_state:'stopped',controlled_miner_attached:false})""")
 page.wait_for_function("()=>window.qaScopedPending.length===2")
 expect(loc('#kgwRemoteSettings')).to_have_attribute('data-mode','managed')
 expect(loc('#kgwRemoteSettings')).to_have_attribute('data-checking','true')
 # A malformed reply cannot reveal managed controls as if there were no owner.
 page.evaluate("window.qaHoldScopedStatus=false;window.qaScopedPending[1]({})")
 expect(loc('#kgwOwnerUnavailable')).to_be_visible()
 expect(loc('#kgwRemoteSettings')).to_have_attribute('data-checking','true')
 loc('#kgwRetryOwner').click()
 expect(loc('#kgwRemoteSettings')).not_to_have_attribute('data-checking','true')
 expect(loc('#kgwOwnerUnavailable')).to_be_hidden()
 assert not page.evaluate("calls.some(e=>/_(start|stop|request)_v1$/.test(e.cmd))")
 print('A35_SCOPED_DISCOVERY_SINGLE_FLIGHT_ABA_PASS',flush=True)
 open_cpu()
 # V70: verify manual outer-tab activation and localised accessibility before any mock action.
 for lang in ['en','ar']:
  loc('#shellLanguageSelect').select_option(lang)
  expect(loc('html')).to_have_attribute('dir','rtl' if lang=='ar' else 'ltr')
  network=loc('#kaspa-bridge .bridge-v7-network-tabs')
  expect(network).to_have_attribute('aria-label','Bridge networks' if lang=='en' else 'شبكات الجسر')
  tn10=network.locator('[data-bridge-network-tab=testnet10]')
  expect(tn10).to_have_attribute('role','tab')
  expect(tn10).to_have_attribute('tabindex','0')
  assert network.locator('[role=tab]').count()==4
  assert network.locator('[role=tab][tabindex="0"]').count()==1
  assert network.locator('[role=tab][aria-selected=true]').count()==1
  # Every tab references the actual panel controlled by the existing Rust owner.
  for t in network.locator('[role=tab]').all():
   control=t.get_attribute('aria-controls')
   panel=loc('[id="'+control+'"]')
   expect(panel).to_have_attribute('role','tabpanel')
   expect(panel).to_have_attribute('aria-labelledby',t.get_attribute('id'))
  # Arrow navigation is focus-only for network tabs. No activation, no prompt.
  tn10.focus()
  page.keyboard.press('ArrowRight' if lang=='en' else 'ArrowLeft')
  assert page.evaluate("document.activeElement.dataset.bridgeNetworkTab")=='testnet13'
  expect(tn10).to_have_attribute('aria-selected','true')
  page.keyboard.press('End')
  assert page.evaluate("document.activeElement.dataset.bridgeNetworkTab")=='testnet14'
  expect(tn10).to_have_attribute('aria-selected','true')
  page.keyboard.press('Home')
  assert page.evaluate("document.activeElement.dataset.bridgeNetworkTab")=='mainnet'
  tn10.focus()
  level=loc('#kgw-bridge-settings-panel-testnet10 .bridge-v7-section-tabs')
  expect(level).to_have_attribute('aria-label','Settings level' if lang=='en' else 'مستوى الإعدادات')
  general=level.locator('[data-bridge-section-tab=general]')
  advanced=level.locator('[data-bridge-section-tab=advanced]')
  general.click()
  expect(general).to_have_attribute('tabindex','0')
  expect(advanced).to_have_attribute('tabindex','-1')
  general.focus()
  page.keyboard.press('ArrowRight' if lang=='en' else 'ArrowLeft')
  assert page.evaluate("document.activeElement.dataset.bridgeSectionTab")=='advanced'
  expect(general).to_have_attribute('aria-selected','true')
  page.keyboard.press('Enter')
  expect(advanced).to_have_attribute('aria-selected','true')
  expect(advanced).to_have_attribute('tabindex','0')
  expect(general).to_have_attribute('tabindex','-1')
  expect(loc('[id="'+advanced.get_attribute('aria-controls')+'"]')).to_be_visible()
  page.keyboard.press('Home')
  assert page.evaluate("document.activeElement.dataset.bridgeSectionTab")=='general'
  page.keyboard.press('Space')
  expect(general).to_have_attribute('aria-selected','true')
  expect(general).to_have_attribute('tabindex','0')
  group=loc('#kgw-bridge-settings-panel-testnet10 [data-bridge-section-panel=general] > [data-settings-tab-group] > .kgw-settings-subtabs')
  expect(group).to_have_attribute('aria-label','General settings' if lang=='en' else 'الإعدادات العامة')
  group.locator('[data-settings-tab=cpu]').click()
  expect(loc('#bridge-testnet10-cpu-controls-tab').locator('..')).to_have_attribute('aria-label','CPU settings and logs' if lang=='en' else 'إعدادات المعالج وسجلاته')
  # Internal settings panels are local and auto-activate; outer tabs remain manual.
  forward='ArrowRight' if lang=='en' else 'ArrowLeft'
  backward='ArrowLeft' if lang=='en' else 'ArrowRight'
  inner=group.locator('[data-settings-tab]')
  assert inner.count()>2
  inner.first.focus()
  page.keyboard.press('Home')
  expect(inner.first).to_be_focused()
  expect(inner.first).to_have_attribute('aria-selected','true')
  page.keyboard.press(forward)
  expect(inner.nth(1)).to_be_focused()
  expect(inner.nth(1)).to_have_attribute('aria-selected','true')
  page.keyboard.press(backward)
  page.keyboard.press(backward)
  expect(inner.last).to_be_focused()
  expect(inner.last).to_have_attribute('aria-selected','true')
  page.keyboard.press(forward)
  expect(inner.first).to_be_focused()
  page.keyboard.press('Control+'+forward)
  expect(inner.first).to_be_focused()
  group.locator('[data-settings-tab=cpu]').click()
  controls=loc('#bridge-testnet10-cpu-controls-tab')
  raw=loc('#bridge-testnet10-cpu-raw-tab')
  controls.click()
  controls.focus()
  page.keyboard.press(forward)
  expect(raw).to_be_focused()
  expect(raw).to_have_attribute('aria-selected','true')
  expect(loc('#bridge-testnet10-cpu-raw-panel')).to_be_visible()
  page.keyboard.press(backward)
  expect(controls).to_be_focused()
  expect(controls).to_have_attribute('aria-selected','true')
  print('V70_A2_INTERNAL_DIRECTION_PASS',lang,flush=True)
  for w in [320,480,760,1050]:
   page.set_viewport_size({'width':w,'height':720})
   assert loc('html').evaluate('e=>e.scrollWidth<=e.clientWidth+1')
   assert loc('#tn10-cpu-options').evaluate('e=>e.scrollWidth<=e.clientWidth+1')
  print('V70_INTEGRATED_A11Y_PASS',lang,flush=True)
 assert not page.evaluate("calls.some(e=>/_(start|stop|request)_v1$/.test(e.cmd))")
 print('V70_INTEGRATED_NO_MUTATING_IPC_PASS',flush=True)
 page.set_viewport_size({'width':1050,'height':600})
 open_cpu()
 expect(count).to_have_value('1')
 expect(count).to_have_attribute('max','16')
 assert page.locator('#tn10-cpu-options').count()==1
 for lang in ['en','ar']:
  loc('#shellLanguageSelect').select_option(lang)
  expect(loc('html')).to_have_attribute('lang',lang)
  expect(loc('html')).to_have_attribute('dir','rtl' if lang=='ar' else 'ltr')
  assert loc('html').evaluate('e=>getComputedStyle(e).direction') == ('rtl' if lang=='ar' else 'ltr')
  assert count.evaluate('e=>getComputedStyle(e).direction')=='ltr'
  print('DIRECTION_PASS',lang,flush=True)
  for value in ['0','-2','17','257','1.4','']:
   count.fill(value)
   expect(save).to_be_disabled()
   expect(count).to_have_attribute('aria-invalid','true')
  count.fill('4')
  expect(save).to_be_enabled()
  save.click()
  expect(loc('#tn10-cpu-feedback')).to_contain_text('saved' if lang=='en' else 'حُفظ')
  assert page.evaluate("localStorage.getItem('kgw.bridge.testnet10.cpu.threads.v1')")=='4'
  expect(loc('#kgw-independent-tn10-cpu-start')).to_be_disabled()
  for w in [1050,760,1420]:
   page.set_viewport_size({'width':w,'height':710 if w>900 else 615})
   count.scroll_into_view_if_needed()
   page.wait_for_timeout(120)
   assert loc('#tn10-cpu-options').evaluate('e=>e.scrollWidth<=e.clientWidth+1')
  print('LAYOUT_AND_VALIDATION_PASS',lang,flush=True)
  loc('#tn10-cpu-connection').click()
  expect(loc('#kgw-bridge-settings-panel-testnet10 [data-settings-tab=connection]')).to_have_attribute('aria-selected','true')
  for engine in ['gpu','cpu']:
   loc('#kgw-bridge-settings-panel-testnet10 [data-settings-tab='+engine+']').click()
   if engine=='gpu':expect(count).not_to_be_visible()
   loc('#bridge-testnet10-'+engine+'-raw-tab').click()
   expect(loc('#bridge-testnet10-'+engine+'-raw-panel')).to_be_visible()
   loc('#bridge-testnet10-'+engine+'-controls-tab').click()
  expect(count).to_have_value('4')
  expect(count).to_have_attribute("max","16")
  print('SCOPE_AND_LIMITS_PASS',lang,flush=True)
 page.reload(wait_until='domcontentloaded')
 page.wait_for_function("()=>typeof window.kgwOpenTab==='function'")
 open_cpu()
 expect(count).to_have_value('4')
 expect(loc('html')).to_have_attribute('lang','ar')
 expect(loc('html')).to_have_attribute('dir','rtl')
 print('RTL_RELOAD_PERSISTENCE_PASS',flush=True)
 print('PERSISTENCE_PASS',flush=True)
 calls=page.evaluate('window.calls')
 print('COMMANDS',str(calls[:2])[:170],flush=True)
 bad=[i for i in calls if re.search(r'(start|stop|restart|mine|attach|connect)(_|$)',str(i if isinstance(i,str) else i[0] if isinstance(i,list) else i.get('cmd','')),re.I) and 'startup' not in str(i).lower() and 'start_trace' not in str(i).lower()]
 assert not bad,str(bad)[:240]
 assert not errs
 print('UI_OK')
 page.evaluate("window.session4=true")
 page.wait_for_timeout(3000)
 start=loc('#kgw-independent-tn10-cpu-start')
 stop=loc('#kgw-independent-tn10-cpu-stop')
 expect(start).to_be_enabled()
 expect(count).to_have_attribute("max","8")
 def ops():return page.evaluate("calls.filter(e=>e.cmd.endsWith('miner_request_v1')).map(e=>e.args.operation)")
 count.fill('9')
 start.click()
 assert not ops()
 count.fill('3')
 start.dblclick()
 expect(stop).to_be_enabled()
 assert ops()==['start-cpu 3'],ops()
 expect(loc('#kgw-independent-tn10-cpu-state')).to_contain_text('3/8')
 count.fill('5')
 save.click()
 assert ops()==['start-cpu 3']
 expect(loc('#kgw-independent-tn10-cpu-state')).to_contain_text('3/8')
 stop.click()
 expect(start).to_be_enabled()
 start.click()
 expect(stop).to_be_enabled()
 assert ops()==['start-cpu 3','disable cpu','start-cpu 5'],ops()
 stop.click()
 expect(start).to_be_enabled()
 print('LOCAL_REQUESTS_PASS',ops(),flush=True)
 # A hung device-status invocation must not keep a prior observation live.
 # The explicit deadline starts before the original owner-status request.
 page.evaluate("window.qaHoldStatus=true")
 page.wait_for_function("()=>typeof window.qaReleaseStatus==='function'")
 page.wait_for_timeout(2800)
 expect(start).to_be_disabled(timeout=1000)
 expect(loc('#kgw-independent-tn10-total')).to_have_text('—',timeout=1000)
 before=ops()
 page.evaluate("document.getElementById('kgw-independent-tn10-cpu-start').click()")
 assert ops()==before
 # Keep the following owner lookup pending: the expired reply cannot rearm.
 page.evaluate("window.qaHoldOwner=true;window.qaReleaseStatus()")
 page.wait_for_function("()=>typeof window.qaReleaseOwner==='function'")
 expect(start).to_be_disabled(timeout=1000)
 print('MANAGED_DEVICE_EXPIRY_PASS',flush=True)
 # Release a fresh owner observation and then deliberately change scope
 # while the replacement device status is held. Clear old UI immediately.
 page.evaluate("window.qaHoldOwner=false;window.qaHoldStatus=false;window.qaReleaseOwner()")
 expect(start).to_be_enabled()
 page.evaluate("window.qaOwnerPid=43;window.qaOwnerEpoch='2';window.qaHoldStatus=true")
 page.wait_for_function("()=>typeof window.qaReleaseStatus==='function'")
 expect(start).to_be_disabled(timeout=750)
 expect(loc('#kgw-independent-tn10-total')).to_have_text('—',timeout=750)
 page.evaluate("window.qaHoldStatus=false;window.qaReleaseStatus()")
 expect(start).to_be_enabled()
 print('MANAGED_SCOPE_CHANGE_PASS',flush=True)
 # Delay the owner reply itself. A subsequent device read must not renew it.
 page.evaluate("window.qaHoldOwner=true")
 page.wait_for_function("()=>typeof window.qaReleaseOwner==='function'")
 page.wait_for_timeout(2800)
 expect(start).to_be_disabled(timeout=1000)
 prior=page.evaluate("calls.filter(e=>e.cmd==='kgw_independent_miner_status_v1').length")
 page.evaluate("window.qaReleaseOwner()")
 page.wait_for_function("()=>typeof window.qaReleaseOwner==='function'")
 assert page.evaluate("calls.filter(e=>e.cmd==='kgw_independent_miner_status_v1').length")==prior
 expect(start).to_be_disabled(timeout=1000)
 page.evaluate("window.qaHoldOwner=false;window.qaReleaseOwner()")
 expect(start).to_be_enabled()
 print('MANAGED_OWNER_EXPIRY_PASS',flush=True)
 # A repeated frame in the same scope cannot extend the freshness deadline.
 page.evaluate("window.qaSequenceOverride=window.seq4")
 expect(start).to_be_disabled()
 expect(loc('#kgw-independent-tn10-total')).to_have_text('—')
 page.evaluate("delete window.qaSequenceOverride")
 expect(start).to_be_enabled()
 print('MANAGED_REPLAY_DENIED_PASS',flush=True)
 assert ops()==before
 # A closed session must clear live data, not erase the rejection reason.
 page.evaluate("window.qaRejectAction=true")
 start.click()
 expect(loc('#kgw-independent-tn10-result')).to_contain_text('شروط أمان التعدين')
 page.wait_for_timeout(1600)
 expect(start).to_be_disabled()
 expect(loc('#kgw-independent-tn10-result')).to_contain_text('شروط أمان التعدين')
 expect(loc('#kgw-independent-tn10-total')).to_have_text('—')
 assert len(ops())==len(before)+1
 print('MANAGED_REJECTION_REASON_RETAINED_PASS',flush=True)
 assert not errs
 page.evaluate("sessionStorage.setItem('scoped4','1')")
 page.reload(wait_until='domcontentloaded')
 page.wait_for_function("()=>typeof window.kgwOpenTab==='function'")
 open_cpu()
 button=loc('#kgwScopedMinerDevice-cpu button')
 expect(button).to_be_visible()
 expect(count).to_have_attribute('max','8')
 # Freeze the native frame sequence. Polling must not renew stale control.
 page.evaluate("window.qaScopedSequenceOverride=window.qaScopedSeq")
 expect(button).not_to_be_visible(timeout=8000)
 assert not ops()
 # Language repaint may not renew a rejected frame or issue a new native read.
 page.evaluate("window.dispatchEvent(new Event('kgw:language-applied'))")
 expect(button).not_to_be_visible()
 page.evaluate("delete window.qaScopedSequenceOverride")
 expect(button).to_be_enabled(timeout=8000)
 print('A37_SCOPED_REPLAY_DENIED_AND_RECOVERED_PASS',flush=True)
 count.fill('9')
 button.click()
 assert not ops()
 count.fill('5')
 expect(button).to_be_enabled()
 button.click()
 page.wait_for_function("calls.some(e=>e.cmd==='kgw_scoped_desktop_miner_request_v1')")
 assert ops()==['start-cpu 5'],ops()
 expect(button).to_be_enabled()
 loc('#kgw-bridge-settings-panel-testnet10 [data-settings-tab=gpu]').click()
 g=loc('#bridge-testnet10-gpu-devices button')
 expect(g).to_be_enabled()
 g.click()
 page.wait_for_function("calls.filter(e=>e.cmd==='kgw_scoped_desktop_miner_request_v1').length===2")
 assert ops()[1]=='enable GPU-abcdef01-1111-2222-3333-444455556666'
 assert not errs
 print('SCOPED_DEDICATED_REQUESTS_PASS',ops(),flush=True)
 browser.close()
srv.shutdown()
