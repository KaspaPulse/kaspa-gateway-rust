## Windows TN14 manual isolation

Build the desktop with the official-kaspa-runtime-all feature after building the TN13 library. The operator must explicitly enable Testnet 14, select integrated-as-daemon, turn UTXO indexing and archival mode off, and use a free IPv4 loopback RPC endpoint (default 127.0.0.1:16810). Do not select an existing store. The isolated store is under %LOCALAPPDATA%\KaspaGateway\native-v72-pq\testnet14.

Place the approved windows-node-qualification-host.exe under kgw-v72 beside the desktop executable, and the PQ kaspad.exe under kgw-v72\PQ. The expected hashes and PQ revision are pinned in src-tauri/src/native_v72.rs. A rebuilt host must be independently verified and its reviewed hash updated before packaging. Never rely on PATH discovery or substitute a Mainline node. No executables are tracked in Git.

This mode uses local RPC and a private loopback P2P port. DNS discovery and inbound and outbound peers are disabled by the host. The node can be started and stopped manually for local verification. Public synchronization, bridge and mining are unavailable in this mode. Enabling public peers requires a separate reviewed host update. Neither TN13 nor TN14 is eligible for login restoration.
