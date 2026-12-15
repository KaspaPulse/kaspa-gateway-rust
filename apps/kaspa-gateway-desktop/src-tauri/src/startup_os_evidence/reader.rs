//! Read-only Windows startup observations. The blocking job owns admission
//! until it actually exits, including when the awaiting IPC task is dropped.
use tokio::sync::Semaphore;

pub(super) async fn read_once<T: Send + 'static>(
    gate: &'static Semaphore,
    read: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = gate.try_acquire().map_err(|_| "Startup observation in progress")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read()
    })
    .await
    .map_err(|_| "Startup observation interrupted")?
}

// The owner API returns diagnostic strings including paths and endpoints.
// Only forward an unambiguous running flag for the exact requested scope.
pub(super) fn running(status: &str, network: &str, role: &str) -> Option<bool> {
    let mut result = None;
    for line in status.lines() {
        let mut fields = line.split(';');
        if fields.next()? != "parallel-owned-self-worker status" {
            return None;
        }
        let (mut seen_network, mut seen_role, mut flag) = (false, false, None);
        for field in fields {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "network" if !seen_network && value == network => seen_network = true,
                "role" if !seen_role && value == role => seen_role = true,
                "running" if flag.is_none() => flag = Some(value.parse::<bool>().ok()?),
                "network" | "role" | "running" => return None,
                _ => {}
            }
        }
        let value = flag?;
        if !seen_network || !seen_role || result.is_some_and(|old| old != value) {
            return None;
        }
        result = Some(value);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use tokio::sync::oneshot;

    #[tokio::test(flavor = "current_thread")]
    async fn runs_off_caller_thread_and_releases_after_error() {
        static GATE: Semaphore = Semaphore::const_new(1);
        let caller = std::thread::current().id();
        let worker = read_once(&GATE, || Ok(std::thread::current().id())).await.unwrap();
        assert_ne!(worker, caller);
        assert!(read_once(&GATE, || Err::<(), _>("failed".into())).await.is_err());
        assert_eq!(read_once(&GATE, || Ok(7)).await.unwrap(), 7);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_caller_cannot_overlap_a_live_observation() {
        static GATE: Semaphore = Semaphore::const_new(1);
        let (entered, started) = oneshot::channel();
        let (release, wait) = mpsc::channel();
        let first = tokio::spawn(read_once(&GATE, move || {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(())
        }));
        tokio::time::timeout(Duration::from_secs(3), started)
            .await
            .unwrap()
            .unwrap();
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        for _ in 0..128 {
            let result = read_once::<()>(&GATE, || panic!("unexpected parallel observation")).await;
            assert_eq!(result.unwrap_err(), "Startup observation in progress");
        }
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while GATE.available_permits() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        read_once(&GATE, || Ok(())).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn worker_failure_does_not_leak_details_or_stick_the_gate() {
        static GATE: Semaphore = Semaphore::const_new(1);
        let msg = read_once::<()>(&GATE, || panic!("private fixture")).await.unwrap_err();
        assert_eq!(msg, "Startup observation interrupted");
        read_once(&GATE, || Ok(())).await.unwrap();
    }

    const RUN: &str =
        "parallel-owned-self-worker status;role=node;network=testnet10;pid=17;running=true;appdir=private";
    const IDLE: &str =
        "parallel-owned-self-worker status;role=node;network=testnet10;running=false;message=no node worker status yet";

    #[test]
    fn exact_scope_survives_metadata_and_multiple_records() {
        for network in ["mainnet", "testnet10"] {
            for role in ["node", "bridge"] {
                for (text, expected) in [(RUN, true), (IDLE, false)] {
                    let record = text
                        .replace("testnet10", network)
                        .replace("role=node", &format!("role={role}"));
                    assert_eq!(running(&record, network, role), Some(expected));
                    assert_eq!(running(&format!("{record}\n{record}"), network, role), Some(expected));
                }
            }
        }
    }

    #[test]
    fn ambiguous_or_cross_scope_never_claims_liveness() {
        for line in [
            String::new(),
            RUN.replace("role=node", "role=bridge"),
            RUN.replace("testnet10", "mainnet"),
            RUN.replace("role=node;", ""),
            RUN.replace("network=testnet10;", ""),
            RUN.replace("running=true;", ""),
            RUN.replace("running=true", "running=unknown"),
            RUN.replace("running=true", "running=1"),
            RUN.replace("status;", "stopped;"),
            format!("{RUN};network=testnet10"),
            format!("{RUN};role=node"),
            format!("{RUN};running=false"),
            format!("{RUN};running=true"),
            format!("{RUN}\n{IDLE}"),
            format!("{IDLE}\n{RUN}"),
            format!("{RUN}\ninvalid"),
            "running=true".into(),
        ] {
            assert_eq!(running(&line, "testnet10", "node"), None);
        }
    }
}
