# KGW Windows WebView2 IPC boundary

R226 intentionally does not register the WebMessageReceived event. The active
Windows path is the custom-protocol request stream; a missing or misleading
Content-Length does not bypass its mandatory 40 MiB native body cap. Decimal
Content-Length overflow is rejected early. Allocation failures are returned
as errors, not treated as successful IPC. These checks apply to registered
custom-protocol request bodies, not memory allocated inside the renderer.

The retired R202 source-prefix predicate is not an active authorization
boundary and must not be represented as one. Tauri command authorization and
origin policy remain independent. Native integration, hostile-origin testing,
and release qualification are separate requirements.
