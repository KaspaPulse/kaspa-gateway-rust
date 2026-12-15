//! Bounded native WebView2 custom-protocol request body accumulation.
//! The caller converts std::io::Error to Wry's Error::Io. No IPC dispatch here.
use std::io::{self, ErrorKind};

pub(super) const KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES: usize = 40 * 1024 * 1024;
pub(super) const KGW_WEBVIEW2_REQUEST_TOO_LARGE: &str = "KGW_WEBVIEW2_IPC_BODY_TOO_LARGE";
const ALLOCATION_FAILED: &str = "KGW_WEBVIEW2_IPC_ALLOC_FAILED";

fn too_large() -> io::Error {
  io::Error::new(ErrorKind::InvalidData, KGW_WEBVIEW2_REQUEST_TOO_LARGE)
}

pub(super) fn kgw_bounded_native_ipc_append(body: &mut Vec<u8>, chunk: &[u8]) -> io::Result<()> {
  let wanted = body.len().checked_add(chunk.len()).ok_or_else(too_large)?;
  if wanted > KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES {
    return Err(too_large());
  }
  if body.capacity() < wanted {
    let target = body
      .capacity()
      .max(32 * 1024)
      .saturating_mul(2)
      .min(KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES)
      .max(wanted);
    body
      .try_reserve_exact(target - body.len())
      .map_err(|_| io::Error::new(ErrorKind::OutOfMemory, ALLOCATION_FAILED))?;
  }
  body.extend_from_slice(chunk);
  Ok(())
}

/// Validate the count reported by the native stream before slicing.
pub(super) fn kgw_checked_native_ipc_chunk(buffer: &[u8], read: u32) -> io::Result<&[u8]> {
  buffer
    .get(..read as usize)
    .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "KGW_WEBVIEW2_INVALID_READ_COUNT"))
}

pub(super) fn kgw_claimed_request_body_over_limit(claimed: &str) -> bool {
  let claimed = claimed.trim();
  // An overflowing, otherwise valid decimal length is also over-limit.
  // Invalid/missing headers never replace the mandatory stream cap.
  !claimed.is_empty()
    && claimed.bytes().all(|b| b.is_ascii_digit())
    && claimed
      .parse::<u64>()
      .map_or(true, |n| n > KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES as u64)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn declared_length_is_only_an_early_reject() {
    for value in ["0", "41943040", " 00041943040 ", "", "not-a-number", "-1"] {
      assert!(!kgw_claimed_request_body_over_limit(value), "{value}");
    }
    for value in [
      "41943041",
      "9999999999999999999",
      "18446744073709551616",
      "999999999999999999999999999999999999",
    ] {
      assert!(kgw_claimed_request_body_over_limit(value), "{value}");
    }
  }

  #[test]
  fn native_read_count_must_fit_the_buffer() {
    let buffer = [1, 2, 3, 4];
    assert!(kgw_checked_native_ipc_chunk(&buffer, 0).unwrap().is_empty());
    assert_eq!(
      kgw_checked_native_ipc_chunk(&buffer, 3).unwrap(),
      &[1, 2, 3]
    );
    assert_eq!(kgw_checked_native_ipc_chunk(&buffer, 4).unwrap(), &buffer);
    for invalid in [5, u32::MAX] {
      assert_eq!(
        kgw_checked_native_ipc_chunk(&buffer, invalid)
          .unwrap_err()
          .kind(),
        ErrorKind::InvalidData
      );
    }
  }

  #[test]
  fn chunked_stream_preserves_every_byte() {
    let mut data = Vec::new();
    for chunk in [b"hello".as_slice(), b"\0\xff", b"\r\n", b""] {
      kgw_bounded_native_ipc_append(&mut data, chunk).unwrap();
    }
    assert_eq!(data, b"hello\0\xff\r\n");
  }

  #[test]
  fn exact_limit_is_accepted_and_one_more_byte_is_refused_without_mutation() {
    let mut data = Vec::new();
    let chunk = [9_u8; 1024];
    for _ in 0..40 * 1024 {
      kgw_bounded_native_ipc_append(&mut data, &chunk).unwrap();
    }
    assert_eq!(data.len(), KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES);
    let capacity = data.capacity();
    let error = kgw_bounded_native_ipc_append(&mut data, b"x").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), KGW_WEBVIEW2_REQUEST_TOO_LARGE);
    assert_eq!(data.len(), KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES);
    assert_eq!(data.capacity(), capacity);
    assert!(data.iter().all(|&b| b == 9));
  }

  #[test]
  fn oversized_chunk_does_not_allocate_or_modify_destination() {
    let mut data = b"prefix".to_vec();
    let capacity = data.capacity();
    let chunk = vec![7_u8; KGW_MAX_WEBVIEW2_REQUEST_BODY_BYTES + 1];
    assert!(kgw_bounded_native_ipc_append(&mut data, &chunk).is_err());
    assert_eq!(data, b"prefix");
    assert_eq!(data.capacity(), capacity);
  }
}
