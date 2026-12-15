//! Compile the actual vendored pure body reader on every xtask test run.
//! Static call-site checks complement, not replace, Windows integration.
#[path = "../../vendor/wry-0.55.1-kgw-ipc-origin/src/webview2/kgw_ipc_body.rs"]
mod kgw_ipc_body;

#[test]
fn windows_ipc_uses_bounded_stream_reader_not_postmessage() {
    let native = include_str!("../../vendor/wry-0.55.1-kgw-ipc-origin/src/webview2/mod.rs");
    assert_eq!(
        native
            .matches("kgw_bounded_native_ipc_append(&mut body_sent, chunk)?;")
            .count(),
        1
    );
    assert_eq!(
        native
            .matches("kgw_checked_native_ipc_chunk(&buffer, cb_read)?;")
            .count(),
        1
    );
    assert!(native.contains("kgw_claimed_request_body_over_limit(&value)"));
    assert!(native.contains("let _ = attributes.ipc_handler.take();"));
    assert!(!native.contains("add_WebMessageReceived("));
    assert!(!native.contains("TryGetWebMessageAsString("));
    assert!(native.contains("StatusCode::PAYLOAD_TOO_LARGE"));
}
