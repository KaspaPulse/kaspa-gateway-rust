import { config as base } from "./wdio.conf.mjs";
// R26 Mainnet fresh-root UI/loopback E2E only. Wider IPC time budget
// permits bounded native PDF writes and slow official-core Stop; no replay.
export const config={
  ...base,
  services:base.services.map(([name,opts])=>{
    if(name!=="@wdio/tauri-service")throw new Error("FAIL_CLOSED_UNEXPECTED_SERVICE");
    return [name,{...opts,commandTimeout:300000,startTimeout:120000}];
  }),
  mochaOpts:{...base.mochaOpts,timeout:12*60*1000},
};
