"""Native TN14 test, no public peers or mining.

cargo build --locked --release -p kaspa-gateway-rk-node --features official-kaspa-runtime-all,rkstratum_cpu_miner --example v66_tn14_pair
python e2e/v66_tn14_pair.py <path-to-example-executable>

Run separately from other TN14 tests. The second process owns a local node only.
The reconnect timer belongs to the native P2P implementation and can take a minute.
"""
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

exe = Path(sys.argv[1]).resolve(strict=True)
root = Path(tempfile.mkdtemp(prefix="v66-loopback-")).resolve()
print("TEST_ROOT", root)
env = dict(os.environ, KGW_V66_TEST_ROOT=str(root), KGW_V66_ISOLATED_QA="TN14_PAIR_NO_MINING",
           KASPA_GATEWAY_DATA_DIR=str(root / "data"), KGW_E2E_REQUIRE_LOOPBACK_BRIDGE="1",
           KGW_R129_NATIVE_TEST_ONLY="KGW_OP612R129_LOOPBACK_ONLY_ISOLATED")
workers = {}


def start(name):
    with (root / f"{name}.log").open("wb") as f:
        p = subprocess.Popen([str(exe), name], env=env, stdout=f, stderr=subprocess.STDOUT, cwd=root)
        workers[name] = p
    deadline = time.monotonic() + 36
    while not (root / name / "ready").exists():
        if p.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(f"start failed: {name}")
        time.sleep(0.2)


def stop(name):
    (root / name / "stop").touch()
    if workers[name].wait(timeout=30):
        raise RuntimeError(f"stop failed: {name}")


def subscribe():
    # Test a public zero-payload test vector only. Never calculate or submit a share.
    with socket.create_connection(("127.0.0.1", 37820), timeout=6) as sock:
        with sock.makefile("rb") as reader:
            def call(i, method, params):
                msg = {"id": i, "method": method, "params": params}
                sock.sendall((json.dumps(msg) + "\n").encode())
                reply = json.loads(reader.readline(65536))
                if reply.get("id") != i or reply.get("method") == "mining.notify":
                    raise RuntimeError("unexpected notification or request id")
                return reply

            subscribed = call(51, "mining.subscribe", ["KGW-QA/1.0"])
            if subscribed.get("error") or not subscribed.get("result"):
                raise RuntimeError("no subscription")
            user = "kaspatest:qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhqrxplya.audit"
            for i, method, params in [(52, "mining.authorize", [user, "x"]),
                                      (53, "mining.submit", []),
                                      (54, "mining.extranonce.subscribe", []),
                                      (55, "mining.authorize", [user, "x"])]:
                result = call(i, method, params)
                error = result.get("error")
                if result.get("result") or not error or error[0] != 24 or "TN14" not in error[1]:
                    raise RuntimeError(f"{method} was not explicitly refused")
            sock.settimeout(1.5)
            try:
                extra = reader.readline(65536)
            except socket.timeout:
                extra = None
            if extra is not None:
                raise RuntimeError("unexpected job or disconnection")
            print("SUBSCRIBE_OK AUTH_DENIED SUBMIT_DENIED NO_WORK")


def observe(cmd, timeout):
    started = time.monotonic()
    while time.monotonic() - started < timeout:
        result = subprocess.run([str(exe), cmd], env=env, cwd=root, capture_output=True, timeout=10)
        log = (result.stdout + result.stderr).decode(errors="replace")
        if result.returncode:
            raise RuntimeError(log[-950:])
        rows = [r.split() for r in log.splitlines() if r.startswith("STATUS ")]
        if cmd == "single":
            if len(rows) == 1 and rows[0][3] == "0":
                print("DISCONNECTED", round(time.monotonic()-started, 2))
                return rows[0][2]
        elif len(rows) == 2:
            a, b = rows
            if a[3] == b[3] == "1" and a[2] == b[4] and b[2] == a[4] and a[2] != b[2]:
                if a[5] != "false" or b[5] != "true":
                    raise RuntimeError("Unexpected direction")
                print("RECIPROCAL_IDS", round(time.monotonic()-started, 2), "synced", a[6], b[6])
                for line in log.splitlines():
                    if line.startswith("TEMPLATE "):
                        print(line)
                return (a[2], b[2])
        time.sleep(0.6)
    raise TimeoutError(f"{cmd}: {log[-400:]}")


try:
    start("seed")
    start("peer")
    before = observe("observe", 28)
    subscribe()
    stop("seed")
    if observe("single", 12) != before[1]:
        raise RuntimeError("client changed identity")
    subscribe()
    start("restart")
    after = observe("observe", 84)
    if before[1] != after[1] or before[0] == after[0]:
        raise RuntimeError("unexpected identity after restart")
    subscribe()
    observe("template", 12)
finally:
    for role, proc in workers.items():
        if (root / role).is_dir():
            (root / role / "stop").touch()
    for role, proc in workers.items():
        proc.wait(timeout=35)
        lines = (root / f"{role}.log").read_text(errors="replace").splitlines()
        for line in lines:
            if line.startswith(("ACTIVE ", "START_ERROR", "CLOSED ", "thread 'main'", "assertion failed")):
                print(line[:260])
        if proc.returncode:
            print(*lines[-4:], sep="\n")
if any(p.returncode != 0 for p in workers.values()):
    raise RuntimeError("Unclean shutdown")
shutil.rmtree(root)
print("PAIR_PASS")
