//! Admission and presentation for actual startup preferences. No registry or service writes here.
use std::sync::Mutex;
use tokio::sync::Semaphore;

pub(super) struct Gate {
    capacity: Semaphore,
    // Keep the original poison-on-panic guarantee for interrupted transactions.
    state: Mutex<()>,
}

impl Gate {
    pub(super) const fn new() -> Self {
        Self {
            capacity: Semaphore::const_new(1),
            state: Mutex::new(()),
        }
    }

    pub(super) async fn run<T: Send + 'static>(
        &'static self,
        op: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        // Acquire before scheduling. A cancelled IPC future must never release an in-progress write.
        let ticket = self.capacity.try_acquire().map_err(|_| "Startup request busy")?;
        tokio::task::spawn_blocking(move || {
            let _ticket = ticket;
            let _guard = self.state.lock().map_err(|_| "Startup state unavailable".to_owned())?;
            op().map_err(|_| "Startup request could not be verified".to_owned())
        })
        .await
        .map_err(|_| "Startup request interrupted")?
    }
}

// The browser echoes the resolved draft only for an enable. It never supplies a
// connection target. Runtime selection remains entirely native.
pub(super) fn check_rpc(enabling_bridge: bool, supplied: Option<&str>, qualified: Option<&str>) -> Result<(), String> {
    if enabling_bridge {
        if let (Some(a), Some(b)) = (supplied, qualified) {
            if !b.is_empty() && a == b {
                return Ok(());
            }
        }
        Err("Bridge startup selection changed".into())
    } else if supplied.is_none() {
        Ok(())
    } else {
        Err("Unexpected bridge selection".into())
    }
}

// Only stable categories may cross the preference IPC boundary.
pub(super) fn reason_code(reason: &str) -> &'static str {
    match reason {
        "Login activation requires the qualified installed GUI" => "install",
        "Restoring selected components after sign-in" => "restoring",
        "Existing startup registration or receipt requires review" => "registration",
        "Testnet 13 requires separate runtime qualification" => "tn13",
        "Boot qualification unavailable" => "qualification",
        "Enable application startup at Windows sign-in first" => "login",
        "Enable the matching local node startup first"
        | "Node dependency: Enable the matching automatic node first" => "node",
        "Approve the existing local database first" => "database",
        "Start and verify this component manually first" | "Current component owner is not running" => "manual",
        "Matching node has not reported full synchronization" => "sync",
        "Idle/configuration check: Disable and stop the dependent automatic bridge first" => "dependent",
        "Idle/configuration check: Stop the isolated component before changing its boot setting" => "active",
        _ => "review",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn exact_endpoint_and_profile_are_required() {
        let endpoints = [
            "127.0.0.1:16110",
            "127.0.0.1:16210",
            "127.0.0.1:36110",
            "127.0.0.1:36210",
        ];
        for target in endpoints {
            for candidate in endpoints {
                assert_eq!(
                    check_rpc(true, Some(candidate), Some(target)).is_ok(),
                    target == candidate
                );
            }
            for bad in [
                "",
                "localhost:16110",
                "[::1]:16110",
                "127.0.0.1:0",
                "127.0.0.1:99999",
                "127.0.0.1:16110 ",
                "127.0.0.1:16110/path",
            ] {
                assert!(check_rpc(true, Some(bad), Some(target)).is_err());
            }
            assert!(check_rpc(true, None, Some(target)).is_err());
            assert!(check_rpc(true, Some(target), None).is_err());
        }
        assert!(check_rpc(true, None, None).is_err());
        assert!(check_rpc(true, Some(""), Some("")).is_err());
    }

    #[test]
    fn removal_and_unrelated_choices_require_no_draft() {
        assert!(check_rpc(false, None, None).is_ok());
        assert!(check_rpc(false, None, Some("127.0.0.1:16110")).is_ok());
        assert!(check_rpc(false, Some("127.0.0.1:16110"), None).is_err());
    }

    #[test]
    fn diagnostics_never_pass_through() {
        assert_eq!(
            reason_code("Enable application startup at Windows sign-in first"),
            "login"
        );
        assert_eq!(
            reason_code("Node dependency: Enable the matching automatic node first"),
            "node"
        );
        for raw in [
            "",
            "Boot qualification unavailable: private",
            r"C:\private\path",
            "reason\nlogin",
            "rpc=private",
        ] {
            assert_eq!(reason_code(raw), "review");
        }
    }

    #[tokio::test]
    async fn cancelled_waiter_cannot_queue_another_mutation() {
        static GATE: Gate = Gate::new();
        let (sent, received) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let first = tokio::spawn(GATE.run(move || {
            sent.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(())
        }));
        tokio::time::timeout(Duration::from_secs(4), received)
            .await
            .unwrap()
            .unwrap();
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        for _ in 0..128 {
            assert_eq!(
                GATE.run::<()>(|| panic!("must not run")).await.unwrap_err(),
                "Startup request busy"
            );
        }
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(4), async {
            while GATE.capacity.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(GATE.run(|| Ok(7)).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn operational_failure_is_redacted_and_recoverable() {
        static GATE: Gate = Gate::new();
        assert_eq!(
            GATE.run::<()>(|| Err("private marker".into())).await.unwrap_err(),
            "Startup request could not be verified"
        );
        let caller = std::thread::current().id();
        assert_ne!(GATE.run(|| Ok(std::thread::current().id())).await.unwrap(), caller);
    }

    #[tokio::test]
    async fn panicked_transaction_stays_unavailable_until_restart() {
        static GATE: Gate = Gate::new();
        assert_eq!(
            GATE.run::<()>(|| panic!("fixture")).await.unwrap_err(),
            "Startup request interrupted"
        );
        assert_eq!(GATE.run(|| Ok(1)).await.unwrap_err(), "Startup state unavailable");
    }
}
