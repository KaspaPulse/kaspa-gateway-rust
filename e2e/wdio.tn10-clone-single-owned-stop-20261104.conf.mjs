import { config as base } from "./wdio.conf.mjs";

// Only for the one-shot, preapproved Testnet10 research clone Stop.
// Official in-process Rusty Kaspa core deliberately has no forced timeout.
// Keep the WebDriver bridge open long enough for a single owned IPC Stop.
export const config = {
  ...base,
  services: base.services.map(([name, options]) => {
    if (name !== "@wdio/tauri-service") {
      throw new Error("FAIL_CLOSED_UNEXPECTED_WEBDRIVER_SERVICE");
    }
    return [name, { ...options, commandTimeout: 420000 }];
  }),
  mochaOpts: { ...base.mochaOpts, timeout: 11 * 60 * 1000 },
};
