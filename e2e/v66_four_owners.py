"""Offline native smoke test, using Python 3 stdlib only.

Build with cargo build --locked --release -p kaspa-gateway-rk-node
    --features official-kaspa-runtime-all,rkstratum_cpu_miner --example v66_four_owners
Run python e2e/v66_four_owners.py <absolute or relative path to the example binary>.
Never pass a desktop executable. No credentials, public peers or shares are used.
"""
import json
from pathlib import Path
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time

NETWORKS = ("mainnet", "testnet10", "testnet13", "testnet14")


def run(example):
    root = Path(tempfile.mkdtemp(prefix="v66-loopback-")).resolve()
    print("Isolated test directory", root, flush=True)
    env = dict(os.environ, KGW_V66_TEST_ROOT=str(root),
               KGW_V66_ISOLATED_QA="FOUR_LOOPBACK_NO_MINING",
               KASPA_GATEWAY_DATA_DIR=str(root / "data"),
               KGW_E2E_REQUIRE_LOOPBACK_BRIDGE="1",
               KGW_R129_NATIVE_TEST_ONLY="KGW_OP612R129_LOOPBACK_ONLY_ISOLATED")
    workers = {}

    def wait_for(names, flag, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if any(workers[n].poll() is not None for n in names):
                raise RuntimeError(f"Early exit while waiting for {flag}")
            if all((root / n / flag).is_file() for n in names):
                print(flag, names, flush=True)
                return
            time.sleep(0.25)
        raise TimeoutError(flag)

    def notify(names, flag):
        for name in names:
            if (root / name).is_dir():
                (root / name / flag).write_text(flag, encoding="ascii")

    try:
        for name in NETWORKS:
            with (root / f"{name}.log").open("wb") as log:
                workers[name] = subprocess.Popen(
                    [str(example), name], env=env, cwd=root,
                    stdout=log, stderr=subprocess.STDOUT,
                )
            time.sleep(0.7)
        wait_for(NETWORKS, "ready", 80)
        notify(NETWORKS, "verify")
        wait_for(NETWORKS, "verified", 25)
        for port in (39810, 39110):
            request = {"id": 41, "method": "mining.subscribe", "params": ["KGW-QA/1.0"]}
            with socket.create_connection(("127.0.0.1", port), timeout=7) as sock:
                sock.sendall((json.dumps(request) + "\n").encode())
                with sock.makefile("rb") as reader:
                    response = json.loads(reader.readline(65536))
                if response.get("id") != 41 or response.get("error") or not response.get("result"):
                    raise RuntimeError(f"Invalid subscription on {port}")
                print("SUBSCRIBE", port, "OK", flush=True)
        time.sleep(5)
        notify(["testnet14"], "stop")
        if workers["testnet14"].wait(timeout=35):
            raise RuntimeError("TN14 failed to stop cleanly")
        notify(NETWORKS[:3], "recheck")
        wait_for(NETWORKS[:3], "rechecked", 15)
    finally:
        notify(NETWORKS, "stop")
        for name, worker in workers.items():
            try:
                worker.wait(timeout=42)
            except subprocess.TimeoutExpired:
                print(name, "shutdown timed out", flush=True)
            for line in (root / f"{name}.log").read_text(errors="replace").splitlines():
                if line.startswith(("ACTIVE ", "CLOSED ", "ATTEST ", "WRONG_NETWORK", "START_ERROR")):
                    print(line[:240], flush=True)
    if any(worker.poll() != 0 for worker in workers.values()):
        raise RuntimeError(f"See logs at {root}")
    shutil.rmtree(root)
    print("ALL_FOUR_PASS")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    run(Path(sys.argv[1]).resolve(strict=True))
