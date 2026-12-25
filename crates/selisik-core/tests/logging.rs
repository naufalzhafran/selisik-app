//! Alone in its file, because logging can start only once per process.

use selisik_core::logging;
use std::fs;

#[test]
fn logs_to_a_file_and_replaces_a_large_one() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("logs");
    fs::create_dir(&logs).unwrap();
    fs::write(logs.join("selisik.log"), vec![b'x'; 6 * 1024 * 1024]).unwrap();

    let path = logging::start(dir.path()).unwrap();
    tracing::warn!("a warning");
    let panicked = std::panic::catch_unwind(|| panic!("private details"));
    assert!(panicked.is_err());

    let log = fs::read_to_string(path).unwrap();
    assert!(log.contains("WARN") && log.contains("a warning"));
    assert!(log.contains("Panic at") && !log.contains("private details"));
    assert!(logs.join("selisik.old.log").exists());
}
