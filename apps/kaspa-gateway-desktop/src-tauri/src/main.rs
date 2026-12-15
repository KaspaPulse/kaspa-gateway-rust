#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() {
    #[cfg(windows)]
    if let Err(error) = kaspa_gateway_desktop_lib::rc21_prepare_startup_entry() {
        eprintln!("RC21 startup entry refused: {error}");
        std::process::exit(2);
    }
    // Before ANY CLI child, miner, node, Tauri, database or network initialization.
    #[cfg(feature = "e2e-local-transaction-api")]
    kaspa_gateway_desktop_lib::assert_op612r13_test_fixture_or_exit();
    #[cfg(windows)]
    if kaspa_gateway_desktop_lib::try_run_kgw_native_enrollment_from_args() {
        return;
    }
    #[cfg(windows)]
    if kaspa_gateway_desktop_lib::try_run_kgw_scoped_preflight_from_args() {
        return;
    }
    #[cfg(windows)]
    if kaspa_gateway_desktop_lib::rc21_run_service_or_observation() {
        return;
    }
    if kaspa_gateway_desktop_lib::try_run_kgw_r26_private_bridge_parent_from_args()
        || kaspa_gateway_desktop_lib::try_run_kgw_persistent_mainnet_service_parent_from_args()
        || kaspa_gateway_desktop_lib::try_run_kgw_live_smoke_parent_from_args()
        || kaspa_gateway_desktop_lib::try_run_kgw_one_asic_private_path_check_from_args()
        || kaspa_gateway_desktop_lib::try_run_kgw_self_worker_from_args()
    {
        return;
    }

    #[cfg(windows)]
    kaspa_gateway_desktop_lib::rc21_guarded_gui_run();
    #[cfg(not(windows))]
    kaspa_gateway_desktop_lib::run();
}
