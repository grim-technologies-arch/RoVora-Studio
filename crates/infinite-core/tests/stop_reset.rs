use infinite_core::engine;
use std::sync::{Arc, Mutex};

#[test]
fn stop_reset_latches_generation_purges_pending_and_suppresses_stale_status() {
    engine::clear_stop();
    let _ = engine::pending_take_all();

    let events = Arc::new(Mutex::new(Vec::<engine::StatusEvent>::new()));
    let sink = Arc::clone(&events);
    engine::set_status_hook(Arc::new(move |ev| {
        sink.lock().unwrap().push(ev);
    }));

    let before = engine::stop_generation();
    engine::pending_insert("ses_stop_reset_pending");
    assert!(engine::pending_contains("ses_stop_reset_pending"));
    assert!(!engine::is_stopped());

    engine::reset_for_stop();
    assert!(engine::is_stopped());
    let stopped_gen = engine::stop_generation();
    assert!(stopped_gen > before, "Stop bumps the generation");
    assert!(!engine::pending_contains("ses_stop_reset_pending"));
    assert!(engine::pending_is_empty());
    let cleared_event = events
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|ev| ev.recovering == Some(false) && !ev.rotating)
        .cloned();
    assert!(cleared_event.is_some(), "Stop clears the status slot even while latched");

    // A stale task cannot rewrite the status note after Stop.
    let _ = engine::auto_status("suppressed-after-stop".into(), None, None);
    let diag = engine::diagnostics_logs().unwrap_or(serde_json::Value::Null);
    let diag = diag.as_str().unwrap_or("");
    assert!(!diag.contains("suppressed-after-stop"));

    // A second Stop press keeps the latch and bumps the generation again.
    engine::reset_for_stop();
    assert!(engine::is_stopped());
    let second_gen = engine::stop_generation();
    assert!(second_gen > stopped_gen);

    // An explicit action clears only the latch; captured generations stay stale.
    engine::clear_stop();
    assert!(!engine::is_stopped());
    assert_eq!(engine::stop_generation(), second_gen);
    let _ = engine::auto_status("after-explicit-clear".into(), None, None);
    let diag = engine::diagnostics_logs().unwrap_or(serde_json::Value::Null);
    assert!(diag.as_str().unwrap_or("").contains("after-explicit-clear"));

    engine::pending_insert("ses_stop_reset_after_clear");
    assert!(engine::pending_contains("ses_stop_reset_after_clear"));
    let _ = engine::pending_take_all();
}
