//! Manual benchmark against the developer's own local logs (read-only,
//! in-memory database). Run with:
//!   cargo test -p usage-maxxer-core --release --test real_history_bench -- --ignored --nocapture

use umcore::db::Db;
use umcore::history_import::{apply, claude_log_dirs, codex_log_dirs, scan_claude, scan_codex};

#[test]
#[ignore]
fn scan_real_local_history() {
    let t = std::time::Instant::now();
    let codex = scan_codex(&codex_log_dirs());
    let claude = scan_claude(&claude_log_dirs());
    let scan_ms = t.elapsed().as_millis();
    let mut db = Db::open_in_memory().unwrap();
    let t2 = std::time::Instant::now();
    let s = apply(
        &mut db,
        codex,
        claude,
        None,
        umcore::schedule::system_tz(),
        None,
    )
    .unwrap();
    println!(
        "files={} bytes={} scan={}ms write={}ms codex_readings={} rows={} codex_days={} claude_msgs={} claude_days={} claude_token_days={} range={:?}..{:?}",
        s.files_scanned, s.bytes_scanned, scan_ms, t2.elapsed().as_millis(), s.codex_readings, s.codex_rows_added,
        s.codex_active_days, s.claude_messages, s.claude_active_days, s.claude_token_days, s.earliest, s.latest
    );
}
