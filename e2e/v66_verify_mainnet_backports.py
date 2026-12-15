"""Check the selected *merged* commits against a separate official Rusty Kaspa checkout.

Usage: python e2e/v66_verify_mainnet_backports.py <upstream-git-clone>
The checkout only supplies immutable Git objects. This check uses no network, writes no files and
does not authorize or dispatch any mining work.
"""
from pathlib import Path
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
VENDOR = Path("vendor/rusty-kaspa-mainline-hardened")
STABLE = "01b532e8b553523216471682649693af92f0fd16"
AUDITED = "eb30fc43b56c33662c45cd3d1ee69c35fc652690"
MEMPOOL = "bb738ee0d789344234666e4497864a2086f0f4a2"
BRIDGE = "f7d7877363fb97c2ec6871be0e8cbc351d44df10"
UPSTREAM = Path(sys.argv[1]).resolve(strict=True)


def git(*args, cwd=UPSTREAM, data=None):
    return subprocess.run(["git", *args], cwd=cwd, input=data, check=True, stdout=subprocess.PIPE).stdout


def pinned_chacha(lock):
    packages = tomllib.loads(lock.decode("utf-8"))["package"]
    return [(p["version"], p["checksum"]) for p in packages
            if p["name"] == "chacha20" and p["version"].startswith("0.10.")]


for rev in (STABLE, BRIDGE, MEMPOOL):
    git("merge-base", "--is-ancestor", rev, AUDITED)
if git("diff", "--name-only", BRIDGE, AUDITED, "--", "bridge"):
    raise RuntimeError("bridge changes after audited patch")
for rev, path in ((MEMPOOL, "mining"), (BRIDGE, "bridge")):
    diff = git("diff", "-U2", rev + "^", rev, "--", path)
    git("apply", "--check", "--reverse", "--ignore-space-change", "--directory=" + VENDOR.as_posix(),
        cwd=ROOT, data=diff)
    print("UPSTREAM_PATCH_PRESENT", rev, path)
expected = pinned_chacha(git("show", "5417ed03f4732459cdd594ee0d1bb868c3838bde:Cargo.lock"))
if len(expected) != 1 or expected[0][0] != "0.10.2":
    raise RuntimeError("unexpected upstream dependency")
for filename in (ROOT / "Cargo.lock", ROOT / VENDOR / "Cargo.lock"):
    if pinned_chacha(filename.read_bytes()) != expected:
        raise RuntimeError("chacha20 version/checksum mismatch")
print("LOCK_CHECKSUM_MATCH", expected[0][0])
print("MAINNET_BACKPORTS_PASS")
