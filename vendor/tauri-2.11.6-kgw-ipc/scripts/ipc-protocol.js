// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

;(function () {
  /**
   * A runtime generated key to ensure an IPC call comes from an initialized frame.
   *
   * This is declared outside the `window.__TAURI_INVOKE__` definition to prevent
   * the key from being leaked by `window.__TAURI_INVOKE__.toString()`.
   */
  const __TAURI_INVOKE_KEY__ = __TEMPLATE_invoke_key__

  const processIpcMessage = __RAW_process_ipc_message_fn__
  const osName = __TEMPLATE_os_name__
  const fetchChannelDataCommand = __TEMPLATE_fetch_channel_data_command__
  let customProtocolIpcFailed = false

  // on Android we never use it because Android does not have support to reading the request body
  const canUseCustomProtocol = osName !== 'android'

  // KGW R226: fail closed on Windows if fetch/custom protocol IPC fails.
  // Do NOT return to postMessage: WebView2's COM string getter cannot enforce
  // any native memory limit before converting an oversized text message.
  const KGW_WINDOWS_IPC_BODY_LIMIT = 40 * 1024 * 1024
  function kgwIpcPayloadExceedsNativeBudget(data) {
    if (typeof data === 'string') {
      let bytes = 0
      for (let i = 0; i < data.length; i++) {
        const point = data.charCodeAt(i)
        if (point < 0x80) bytes++
        else if (point < 0x800) bytes += 2
        else if (point >= 0xD800 && point <= 0xDBFF
          && i + 1 < data.length
          && data.charCodeAt(i + 1) >= 0xDC00
          && data.charCodeAt(i + 1) <= 0xDFFF) {
          bytes += 4
          i++
        } else bytes += 3
        if (bytes > KGW_WINDOWS_IPC_BODY_LIMIT) return true
      }
      return false
    }
    if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
      return data.byteLength > KGW_WINDOWS_IPC_BODY_LIMIT
    }
    if (typeof Blob !== 'undefined' && data instanceof Blob) {
      return data.size > KGW_WINDOWS_IPC_BODY_LIMIT
    }
    return false
  }

  function sendIpcMessage(message) {
    const { cmd, callback, error, payload, options } = message

    if (
      !customProtocolIpcFailed
      && (canUseCustomProtocol || cmd === fetchChannelDataCommand)
    ) {
      const { contentType, data } = processIpcMessage(payload)
      if (osName === 'windows' && kgwIpcPayloadExceedsNativeBudget(data)) {
        window.__TAURI_INTERNALS__.runCallback(error, 'KGW_WEBVIEW2_IPC_BODY_TOO_LARGE')
        return
      }

      const headers = new Headers((options && options.headers) || {})
      headers.set('Content-Type', contentType)
      headers.set('Tauri-Callback', callback)
      headers.set('Tauri-Error', error)
      headers.set('Tauri-Invoke-Key', __TAURI_INVOKE_KEY__)

      fetch(window.__TAURI_INTERNALS__.convertFileSrc(cmd, 'ipc'), {
        method: 'POST',
        body: data,
        headers
      })
        .then((response) => {
          const callbackId =
            response.headers.get('Tauri-Response') === 'ok' ? callback : error
          // we need to split here because on Android the content-type gets duplicated
          switch ((response.headers.get('content-type') || '').split(',')[0]) {
            case 'application/json':
              return response.json().then((r) => [callbackId, r])
            case 'text/plain':
              return response.text().then((r) => [callbackId, r])
            default:
              return response.arrayBuffer().then((r) => [callbackId, r])
          }
        })
        .then(
          ([callbackId, data]) => {
            window.__TAURI_INTERNALS__.runCallback(callbackId, data)
          },
          (e) => {
            if (osName === 'windows') {
              console.error('KGW_WINDOWS_FETCH_ONLY_IPC_FAILED_NO_POSTMESSAGE_FALLBACK')
              window.__TAURI_INTERNALS__.runCallback(error, 'KGW_WINDOWS_FETCH_ONLY_IPC_FAILED')
              return
            }
            console.warn(
              'IPC custom protocol failed, Tauri will now use the postMessage interface instead',
              e
            )
            // failed to use the custom protocol IPC (either the webview blocked a custom protocol or it was a CSP error)
            // so we need to fallback to the postMessage interface
            customProtocolIpcFailed = true
            sendIpcMessage(message)
          }
        )
    } else {
      if (osName === 'windows') {
        window.__TAURI_INTERNALS__.runCallback(error, 'KGW_WINDOWS_POSTMESSAGE_TRANSPORT_DISABLED')
        return
      }
      // otherwise use the postMessage interface
      const { data } = processIpcMessage({
        cmd,
        callback,
        error,
        options: {
          ...options,
          customProtocolIpcBlocked: customProtocolIpcFailed
        },
        payload,
        __TAURI_INVOKE_KEY__
      })
      // `window.ipc.postMessage` came from `tauri-runtime-wry` > `wry` [`with_ipc_handler`](https://github.com/tauri-apps/wry/blob/a0403b9e2f1ff9d73be7dce1184f058afcaa1d82/src/lib.rs#L1130)
      window.ipc.postMessage(data)
    }
  }

  Object.defineProperty(window.__TAURI_INTERNALS__, 'postMessage', {
    value: sendIpcMessage
  })
})()
