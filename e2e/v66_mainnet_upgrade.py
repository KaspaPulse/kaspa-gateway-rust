"""Windows native Mainnet upgrade check. Pass two v66_four_owners test programs (old, new).
Only a newly created loopback fixture is permitted. No wallet, shares or public peers.
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor


def subscribe(i):
    request = {"id": i, "method": "mining.subscribe", "params": ["KGW-QA/1.0"]}
    with socket.create_connection(("127.0.0.1", 39110), timeout=6) as sock:
        sock.sendall((json.dumps(request) + "\n").encode("ascii"))
        with sock.makefile("rb") as response:
            r = json.loads(response.readline(65536))
        if r.get("id") != i or r.get("error") or not r.get("result"):
            raise RuntimeError("No valid subscription")
    return i


def start_stop(root, program, sequence):
    folder = root / "mainnet"
    if folder.exists():
        raise RuntimeError("fresh directory expected")
    env = dict(os.environ, KGW_V66_TEST_ROOT=str(root), KASPA_GATEWAY_DATA_DIR=str(root / "data"),
               KGW_V66_ISOLATED_QA="FOUR_LOOPBACK_NO_MINING", KGW_E2E_REQUIRE_LOOPBACK_BRIDGE="1",
               KGW_R129_NATIVE_TEST_ONLY="KGW_OP612R129_LOOPBACK_ONLY_ISOLATED",
               KGW_V66_REOPEN_LOCAL_MAINNET="TEST_GENESIS_ONLY" if sequence else "FRESH")
    log = root / f"run-{sequence}.log"
    with log.open("wb") as out:
        p = subprocess.Popen([str(program), "mainnet"], cwd=root, env=env,
                             stdout=out, stderr=subprocess.STDOUT)
    try:
        end = time.monotonic() + 40
        while not (folder / "ready").exists():
            if p.poll() is not None or time.monotonic() > end:
                raise RuntimeError("Mainnet start failed")
            time.sleep(0.1)
        with ThreadPoolExecutor(max_workers=4) as workers:
            n = 12 if sequence else 1
            if list(workers.map(subscribe, range(1, n+1))) != list(range(1, n+1)):
                raise RuntimeError("subscription count mismatch")
        (folder / "recheck").touch()
        end = time.monotonic() + 8
        while not (folder / "rechecked").is_file():
            if p.poll() is not None or time.monotonic() > end:
                raise RuntimeError("RPC did not recover")
            time.sleep(0.1)
        print("SUBSCRIPTIONS_OK", sequence, n, "RPC_ALIVE")
    finally:
        if folder.is_dir():
            (folder / "stop").touch()
        p.wait(timeout=38)
        lines = log.read_text(errors="replace").splitlines()
        for line in lines:
            if line.startswith(("ACTIVE ", "CLOSED ", "MAINNET_REOPEN_FIXTURE", "START_ERROR")):
                print(line[:200])
        if p.returncode:
            print(*lines[-6:], sep="\n")
    if p.returncode or not any("CLOSED mainnet clean=true ports_free=true" in s for s in lines):
        raise RuntimeError("shutdown incomplete")
    if not any("ATTEST mainnet Ok(" in s and "is_synced: false" in s for s in lines):
        raise RuntimeError("missing network attestation")
    if sequence and "MAINNET_REOPEN_FIXTURE" not in lines:
        raise RuntimeError("prior DB was not reused")
    db = folder / "node"
    if not list(db.rglob("CURRENT")):
        raise RuntimeError("missing RocksDB data")
    if not sequence:
        (root / "prior").mkdir()
    db.rename(root / "prior" / "node")
    folder.rename(root / f"done-{sequence}")
    saved = root / "prior" / "node"
    identity = {x.relative_to(saved): x.read_bytes() for x in saved.rglob("IDENTITY")}
    if not identity or any(not value for value in identity.values()):
        raise RuntimeError("no prior RocksDB identities")
    return identity


if __name__ == "__main__":
    previous, current = (Path(s).resolve(strict=True) for s in sys.argv[1:])
    if previous.samefile(current):
        raise ValueError("two distinct executables required")
    with tempfile.TemporaryDirectory(prefix="v66-loopback-") as tmp:
        root = Path(tmp).resolve()
        initial = start_stop(root, previous, 0)
        for seq in (1, 2):
            if start_stop(root, current, seq) != initial:
                raise RuntimeError("database was replaced instead of reopened")
            print("DB_IDENTITIES_UNCHANGED", seq, len(initial))
    print("MAINNET_UPGRADE_AND_RESTART_PASS")
