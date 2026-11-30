//! The first connection in a process sets SQLCipher up, and threads that open stores at the
//! same moment used to fail with "PRAGMA key requires a key". It needs a fresh process each
//! time, so the test starts the test binary again. It catches the race reliably only on
//! machines with few CPUs (GitHub's runners); a pass on a many-core machine means little.

use std::process::Command;
use std::sync::{Arc, Barrier};

use lazymail_store::*;
use tempfile::TempDir;

const CHILD: &str = "LAZYMAIL_COLD_START_CHILD";

#[test]
#[ignore = "300 process starts; the core-servers job runs it"]
fn threads_opening_stores_in_a_new_process() {
    if std::env::var_os(CHILD).is_some() {
        let n = 32;
        let barrier = Arc::new(Barrier::new(n));
        let threads: Vec<_> = (0..n)
            .map(|_| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let dir = TempDir::new().unwrap();
                    barrier.wait();
                    Store::open(
                        dir.path(),
                        &StoreKey::generate(),
                        Arc::new(TestWrapper::new()),
                    )
                    .map(drop)
                    .map_err(|e| e.to_string())
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap().unwrap();
        }
        return;
    }
    let exe = std::env::current_exe().unwrap();
    for run in 0..300 {
        let out = Command::new(&exe)
            .args([
                "threads_opening_stores_in_a_new_process",
                "--exact",
                "--include-ignored",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "run {run}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // a renamed test would match nothing and still exit 0
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "run {run}: the child ran no test"
        );
    }
}
