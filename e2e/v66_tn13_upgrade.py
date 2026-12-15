"""TN13 native test, no public peers or proof of work.

cargo build --locked --release -p kaspa-gateway-rk-node --features official-kaspa-runtime-all,rkstratum_cpu_miner --example v66_tn13_upgrade
python e2e/v66_tn13_upgrade.py <new executable> [previous v66_four_owners executable]

Use the previous fixture only with a new ephemeral test directory. Do not point it to live data.
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

exe = Path(sys.argv[1]).resolve(strict=True)
root = Path(tempfile.mkdtemp(prefix="v66-loopback-")).resolve()
print("TEST_ROOT", root)
env = dict(os.environ, KGW_V66_TEST_ROOT=str(root), KGW_V66_ISOLATED_QA="TN13_PAIR_NO_MINING",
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


def guards():
    result = subprocess.run([str(exe), "guards"], env=env, cwd=root, capture_output=True, timeout=48)
    log = (result.stdout + result.stderr).decode(errors="replace")
    if result.returncode:
        raise RuntimeError(log[-920:])
    for line in log.splitlines():
        if line.startswith(("EXTERNAL_NODE_BRIDGE_OK", "MISMATCH_REJECTED", "UNSYNCED_CPU_DENIED")):
            print(line)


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
    if len(sys.argv) > 2:
        previous = Path(sys.argv[2]).resolve(strict=True)
        oldenv = dict(env, KGW_V66_ISOLATED_QA="FOUR_LOOPBACK_NO_MINING")
        with (root / "testnet13.log").open("wb") as log:
            workers["testnet13"] = subprocess.Popen([str(previous), "testnet13"], env=oldenv, cwd=root,
                                                     stdout=log, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 40
        while not (root / "testnet13" / "ready").exists():
            if workers["testnet13"].poll() is not None or time.monotonic() > deadline:
                raise RuntimeError("Previous fixture failed to initialize")
            time.sleep(0.2)
        stop("testnet13")
        if not list((root / "testnet13" / "node").rglob("CURRENT")):
            raise RuntimeError("Expected previous database")
        print("PREVIOUS_FIXTURE_READY")
    start("seed")
    if len(sys.argv) > 2 and not (root / "seed" / "node").is_dir():
        raise RuntimeError("Previous database not transferred")
    guards()
    start("peer")
    before = observe("observe", 28)
    stop("seed")
    if observe("single", 12) != before[1]:
        raise RuntimeError("client changed identity")
    start("restart")
    after = observe("observe", 90)
    if before[1] != after[1] or before[0] == after[0]:
        raise RuntimeError("unexpected identity after restart")
    observe("template", 12)
finally:
    for role, proc in workers.items():
        if (root / role).is_dir():
            (root / role / "stop").touch()
    for role, proc in workers.items():
        proc.wait(timeout=35)
        lines = (root / f"{role}.log").read_text(errors="replace").splitlines()
        for line in lines:
            if line.startswith(("REOPEN_PRIOR_FIXTURE", "ACTIVE ", "START_ERROR", "CLOSED ", "thread 'main'", "assertion failed")):
                print(line[:260])
        if proc.returncode:
            print(*lines[-4:], sep="\n")
if any(p.returncode != 0 for p in workers.values()):
    raise RuntimeError("Unclean shutdown")
shutil.rmtree(root)
print("TN13_UPGRADE_PASS")
