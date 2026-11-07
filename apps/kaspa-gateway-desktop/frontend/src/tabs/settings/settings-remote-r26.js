// Hand-authored R26 bridge into the EXISTING Settings/General panel.
// No generated WASM/JS overrides, no auto-start, schedules, secrets, or firewall writes.
const node = (id) => document.getElementById(id);
const modes = new Set(["managed", "remote"]);
const networks = new Set(["mainnet", "testnet10"]);
let inflight = false;
const defaultEndpoint = { mainnet: "127.0.0.1:16110", testnet10: "127.0.0.1:16210" };
const localState = {selected: "managed", network: "mainnet", last: null};
function render(message, warning = false) {
  const output = node("kgwRemoteStatus");
  if (!output) return;
  output.textContent = message;
  output.dataset.state = warning ? "error" : "ready";
}
function readSettings() {
  const mode = node("kgwRemoteSettings")?.dataset.mode;
  const network = node("kgwRemoteSettings")?.dataset.network;
  if (!modes.has(mode) || !networks.has(network)) {
    throw new Error("Unsupported Remote selection or network; Testnet13 is not qualified.");
  }
  return {mode, network, endpoint: String(node("kgwRemoteEndpoint")?.value || "").trim()};
}
function validatedTarget(endpoint) {
  // Only numeric loopback, RFC1918 or RFC6598/Tailnet v4 addresses. Reject
  // public IPs, wildcard, DNS rebinding, IPv6-only browser ambiguity, URLs.
  const match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3}):(\d{1,5})$/.exec(endpoint);
  if (!match) throw new Error("Remote RPC must be a numeric IPv4:port, no URL or hostname.");
  const bytes = match.slice(1, 5).map(Number);
  const port = Number(match[5]);
  if (bytes.some(value => value < 0 || value > 255) || port < 1024 || port > 65535) {
    throw new Error("Remote RPC requires a valid nonprivileged port and IPv4 address.");
  }
  const [a, b] = bytes;
  const accepted = a === 127 || a === 10 || (a === 172 && b >= 16 && b <= 31)
    || (a === 192 && b === 168) || (a === 100 && b >= 64 && b <= 127);
  if (!accepted || bytes.join(".") === "0.0.0.0") {
    throw new Error("Remote RPC is restricted to loopback, private LAN or Tailnet IPs.");
  }
  return `${bytes.join(".")}:${port}`;
}
async function invoke(command, args = {}) {
  const tauri = window.__TAURI__?.core?.invoke;
  if (typeof tauri !== "function") throw new Error("Native Tauri RPC is unavailable.");
  return await tauri(command, args);
}
function describe(status) {
  if (!status) return "Remote not started. No local core started.";
  const state = String(status.state || "unknown");
  const verified = status.network_verified === true && status.attached === true;
  const text = `Remote ${state} | ${status.network} | ${status.endpoint} | `
    + `identity verified=${verified} | heartbeat=${status.successful_heartbeats ?? 0} | `
    + `reconnections=${status.reconnections ?? 0} | local core started=false | mining=false`;
  return status.last_error ? text + ` | error=${String(status.last_error)}` : text;
}
async function withAction(task) {
  if (inflight) return;
  inflight = true;
  const keys = ["kgwRemoteStart", "kgwRemoteStop", "kgwRemoteRefresh"];
  keys.forEach(id => { if (node(id)) node(id).disabled = true; });
  try { await task(); }
  catch (error) { render(`Remote action rejected: ${String(error)}`, true); }
  finally {
    inflight = false;
    keys.forEach(id => { if (node(id)) node(id).disabled = false; });
  }
}
async function startRemote() {
  await withAction(async () => {
    const {mode, network, endpoint} = readSettings();
    if (mode !== "remote") throw new Error("Choose Remote explicitly before Start.");
    const target = validatedTarget(endpoint);
    render(`Connecting ${network} to ${target}; network identity not verified yet.`);
    const state = await invoke("kgw_remote_session_start_v1", {network, endpoint:target});
    if (state.network !== network || state.endpoint !== target || state.local_core_started !== false
      || state.mining_enabled !== false || state.persistent_connection !== true) {
      throw new Error("Native Remote ownership envelope was inconsistent. Explicit Stop required.");
    }
    localState.last = state;
    render(describe(state));
  });
}
async function refreshRemote() {
  await withAction(async () => {
    const state = await invoke("kgw_remote_session_status_v1");
    localState.last = state;
    render(describe(state), state?.state === "identity_mismatch");
  });
}
async function stopRemote() {
  await withAction(async () => {
    const state = await invoke("kgw_remote_session_stop_v1");
    if (state?.attached !== false || state?.state !== "stopped") {
      throw new Error("Native Remote Stop did not verify detached state.");
    }
    localState.last = null;
    render("Remote stopped (verified). No local node or mining started.");
  });
}
function applyMode() {
  const root = node("kgwRemoteSettings");
  if (!root) return;
  const mode = root.dataset.mode || "managed";
  root.dataset.mode = mode;
  ["kgwRemoteEndpoint", "kgwRemoteStart"].forEach(id => {
    if (node(id)) node(id).disabled = mode !== "remote";
  });
  const choices = {
    kgwRemoteChooseManaged: mode === "managed",
    kgwRemoteChooseRemote: mode === "remote",
    kgwRemoteChooseMainnet: root.dataset.network === "mainnet",
    kgwRemoteChooseTestnet10: root.dataset.network === "testnet10"
  };
  for (const [key, active] of Object.entries(choices)) {
    if (node(key)) node(key).setAttribute("aria-pressed", active ? "true" : "false");
  }
  if (mode === "managed") {
    render("Managed local node selected. Start/Stop the managed node in the Kaspa Node tab. Remote is not auto-started.");
  } else if (!inflight) {
    render(describe(localState.last));
  }
}
document.addEventListener("click", event => {
  const id = event.target?.closest?.("button")?.id;
  const root = node("kgwRemoteSettings");
  if (id === "kgwRemoteChooseManaged" || id === "kgwRemoteChooseRemote") {
    event.preventDefault();
    if (root) root.dataset.mode = id === "kgwRemoteChooseRemote" ? "remote" : "managed";
    applyMode();
  }
  if (id === "kgwRemoteChooseMainnet" || id === "kgwRemoteChooseTestnet10") {
    event.preventDefault();
    const network = id === "kgwRemoteChooseTestnet10" ? "testnet10" : "mainnet";
    if (root) root.dataset.network = network;
    if (node("kgwRemoteEndpoint")) node("kgwRemoteEndpoint").value = defaultEndpoint[network];
    applyMode();
    render("Remote target network updated. Explicit Start required.");
  }
  if (id === "kgwRemoteStart") { event.preventDefault(); void startRemote(); }
  if (id === "kgwRemoteRefresh") { event.preventDefault(); void refreshRemote(); }
  if (id === "kgwRemoteStop") { event.preventDefault(); void stopRemote(); }
});
const observer = new MutationObserver(() => {
  const element = node("kgwRemoteSettings");
  if (!element || element.dataset.r26Initialized === "true") return;
  element.dataset.r26Initialized = "true";
  applyMode();
});
observer.observe(document.documentElement, {childList:true,subtree:true});
applyMode();
// Native state remains authoritative; no saved session or automatic RPC startup.
export const remoteSettingsR26 = Object.freeze({validatedTarget, describe});
