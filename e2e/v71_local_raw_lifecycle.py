"""Offline browser test of the actual local-node raw log module; no native runtime."""
import functools
import http.server
import os
from pathlib import Path
import threading

from playwright.sync_api import sync_playwright, expect

FRONT = Path(__file__).resolve().parents[1] / "apps/kaspa-gateway-desktop/frontend"
MODULE = "/src/tabs/kaspa-node/local-raw-node-log-v43.js"

class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/__v71_fixture__":
            body = (
                '<!doctype html><html lang="en"><body>'
                '<div data-node-inner-panel="log" data-net="mainnet"><p class="node-v6-log">fallback</p></div>'
                '<div data-node-inner-panel="log" data-net="testnet10" hidden></div>'
                '<script type="module" src="' + MODULE + '"></script></body></html>'
            ).encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            super().do_GET()

    def log_message(self, *args):
        pass

INIT = """() => {
  window.qaNow = 1000;
  Object.defineProperty(performance, 'now', { value: () => window.qaNow });
  const origSetInterval = window.setInterval.bind(window);
  window.setInterval = (cb, ms, ...args) => {
    if (ms === 2000) { window.qaTick = cb; return 1; }
    return origSetInterval(cb, ms, ...args);
  };
  window.qaCalls = [];
  window.qaResolve = (i, text) => {
    const c = window.qaCalls[i];
    c.resolve({version:1, network:c.args.network, stream:c.args.stream,
      configured:true, available:true, pid:123, text});
  };
  window.__TAURI__ = {core:{invoke:(command,args) => {
    if (command !== 'kgw_local_node_raw_log_v1') throw Error('unexpected IPC');
    return new Promise((resolve,reject) => window.qaCalls.push({args,resolve,reject}));
  }}};
}"""

def run():
    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), functools.partial(Handler, directory=str(FRONT))
    )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(executable_path=os.getenv("KGW_QA_CHROME") or None)
            try:
                page = browser.new_page()
                page.add_init_script("(" + INIT + ")()")
                page.goto(f"http://127.0.0.1:{server.server_port}/__v71_fixture__")
                page.wait_for_function("window.qaCalls.length === 1")
                page.evaluate("window.qaResolve(0,'initial stdout')")
                pre = page.locator("#kgw-local-raw-output-mainnet")
                select = page.locator("#kgw-local-raw-stream-mainnet")
                status = page.locator("#kgw-local-node-raw-mainnet [role=status]")
                copy = page.locator("#kgw-local-node-raw-mainnet button")
                expect(pre).to_have_text("initial stdout")
                expect(copy).to_be_enabled()
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 2")
                select.select_option("stderr")
                select.select_option("stdout")
                expect(pre).to_have_text("")
                page.evaluate("window.qaResolve(1,'OLD stdout')")
                page.wait_for_timeout(120)
                expect(pre).to_have_text("", timeout=600)
                expect(copy).to_be_disabled()
                print("RAW_STREAM_ABA_REJECTED", flush=True)
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 3")
                page.evaluate("window.qaResolve(2,'fresh stdout')")
                expect(pre).to_have_text("fresh stdout")
                expect(copy).to_be_enabled()
                page.evaluate("window.qaNow += 9000; window.dispatchEvent(new Event('kgw:language-applied'))")
                expect(pre).to_have_text("", timeout=600)
                expect(copy).to_be_disabled()
                print("RAW_LANGUAGE_DOES_NOT_RENEW_FRESHNESS", flush=True)
                page.evaluate("document.querySelector('[data-net=mainnet]').hidden=true; window.qaTick()")
                assert page.evaluate("window.qaCalls.length") == 3
                page.evaluate("document.querySelector('[data-net=mainnet]').hidden=false; window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 4")
                select.select_option("stderr")
                page.evaluate("window.qaCalls[3].reject(Error('late failure'))")
                page.wait_for_timeout(120)
                expect(status).to_contain_text("Reading local file", timeout=600)
                print("RAW_STALE_FAILURE_IGNORED", flush=True)
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 5")
                assert page.evaluate("window.qaCalls[4].args.stream") == "stderr"
                page.evaluate("document.querySelector('[data-net=mainnet]').hidden=true; window.qaResolve(4,'hidden response')")
                page.wait_for_timeout(120)
                expect(pre).to_have_text("", timeout=600)
                print("RAW_HIDDEN_RESPONSE_REJECTED", flush=True)
                assert page.evaluate("window.qaCalls.length") == 5
                # A36: same-panel hide/show within one event-loop turn must not
                # accept an old native observation after the ABA transition.
                page.evaluate("document.querySelector('[data-net=mainnet]').hidden=false")
                page.wait_for_timeout(50)
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 6")
                page.evaluate("""() => {
                    const panel=document.querySelector('[data-net=mainnet]');
                    panel.hidden=true;panel.hidden=false;
                }""")
                page.evaluate("window.qaResolve(5,'stale ABA response')")
                page.wait_for_timeout(100)
                expect(pre).to_have_text("")
                expect(copy).to_be_disabled()
                print("A36_RAW_PANEL_ABA_REJECTED", flush=True)
                # IPC can resolve before a delayed browser timer is dispatched.
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 7")
                page.evaluate("window.qaNow+=8000;window.qaResolve(6,'late response')")
                page.wait_for_timeout(100)
                expect(pre).to_have_text("")
                expect(copy).to_be_disabled()
                print("A36_RAW_MONOTONIC_DEADLINE_PASS", flush=True)
                # Freshness starts with the request, not the arrival of the reply.
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 8")
                page.evaluate("window.qaNow+=7900;window.qaResolve(7,'briefly fresh')")
                expect(pre).to_have_text("briefly fresh")
                expect(copy).to_be_enabled()
                page.evaluate("""() => {
                    window.qaNow+=100;
                    window.qaClipboardWrites=0;
                    Object.defineProperty(navigator,'clipboard',{configurable:true,value:{
                        writeText:async()=>{window.qaClipboardWrites++;}
                    }});
                    document.querySelector('#kgw-local-node-raw-mainnet button').click();
                }""")
                expect(pre).to_have_text("")
                expect(copy).to_be_disabled()
                assert page.evaluate("window.qaClipboardWrites")==0
                print("A36_RAW_EXPIRED_COPY_REFUSED", flush=True)
                page.evaluate("window.qaTick()")
                page.wait_for_function("window.qaCalls.length === 9")
                page.evaluate("window.qaResolve(8,'visible current log')")
                expect(pre).to_have_text("visible current log")
                page.evaluate("""() => {
                    Object.defineProperty(document,'visibilityState',{configurable:true,value:'hidden'});
                    document.dispatchEvent(new Event('visibilitychange'));
                }""")
                expect(pre).to_have_text("")
                expect(copy).to_be_disabled()
                print("A36_RAW_DOCUMENT_HIDE_CLEARS_EVIDENCE", flush=True)
                print("V71_RAW_LIFECYCLE_PASS", flush=True)
            finally:
                browser.close()
    finally:
        server.shutdown()
        server.server_close()

if __name__ == "__main__":
    run()
