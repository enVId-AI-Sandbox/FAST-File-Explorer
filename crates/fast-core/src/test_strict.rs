//! Strict test helpers for functionality, race, panic-safety, and budget tests.
//!
//! Every non-success condition logs a `[STRICT-ERROR]` diagnostic line to stderr
//! before panicking so CI and local logs never swallow partial or silent failures.

use std::fmt::Debug;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Barrier};
use std::time::Instant;

/// Logs a strict error line to stderr with explicit context.
pub(crate) fn log_error(context: &str, detail: &str) {
    eprintln!("[STRICT-ERROR] {context}: {detail}");
}

/// Asserts `res` is `Ok`, logging a strict error on `Err`.
pub(crate) fn strict_ok<T, E: Debug>(context: &str, res: Result<T, E>) -> T {
    match res {
        Ok(v) => v,
        Err(e) => {
            log_error(context, &format!("unexpected error result: {e:?}"));
            panic!("[STRICT-ERROR] {context}: unexpected error result: {e:?}");
        }
    }
}

/// Asserts `res` is `Err` (no silent acceptance of invalid input), logging on `Ok`.
pub(crate) fn strict_err<T: Debug, E>(context: &str, res: Result<T, E>) -> E {
    match res {
        Err(e) => e,
        Ok(v) => {
            log_error(context, &format!("expected Err but got Ok({v:?})"));
            panic!("[STRICT-ERROR] {context}: expected Err but got Ok({v:?})");
        }
    }
}

/// Executes `f` inside `catch_unwind`; any panic is logged as `[STRICT-ERROR]` and fails the test.
pub(crate) fn strict_no_panic<F, T>(context: &str, f: F) -> T
where
    F: FnOnce() -> T,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            log_error(context, &format!("panicked: {msg}"));
            panic!("[STRICT-ERROR] {context}: panicked: {msg}");
        }
    }
}

/// Executes `f` and fails with a `[STRICT-ERROR]` log if elapsed milliseconds exceed `max_ms`
/// (with CI headroom for unoptimized debug runners under shared load).
pub(crate) fn strict_budget_ms<F, T>(context: &str, max_ms: u128, f: F) -> T
where
    F: FnOnce() -> T,
{
    let is_ci = std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some();
    let effective_max_ms = if is_ci && max_ms > 0 { max_ms.saturating_mul(4).max(350) } else { max_ms };
    let t0 = Instant::now();
    let out = strict_no_panic(context, f);
    let elapsed = t0.elapsed().as_millis();
    if elapsed > effective_max_ms {
        log_error(
            context,
            &format!("elapsed {elapsed}ms exceeded strict budget {effective_max_ms}ms"),
        );
        panic!(
            "[STRICT-ERROR] {context}: elapsed {elapsed}ms exceeded strict budget {effective_max_ms}ms"
        );
    }
    out
}

/// Runs `threads` workers simultaneously using a startup barrier. Every thread failure is logged.
pub(crate) fn strict_concurrent<F>(context: &str, threads: usize, f: F)
where
    F: Fn(usize) + Send + Sync + 'static,
{
    assert!(threads > 0, "threads must be > 0");
    let barrier = Arc::new(Barrier::new(threads));
    let work = Arc::new(f);
    let mut handles = Vec::with_capacity(threads);
    for id in 0..threads {
        let b = barrier.clone();
        let w = work.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            w(id);
        }));
    }
    let mut failures = Vec::new();
    for (id, h) in handles.into_iter().enumerate() {
        if let Err(err) = h.join() {
            let msg = format!("worker {id} panicked: {err:?}");
            log_error(context, &msg);
            failures.push(msg);
        }
    }
    if !failures.is_empty() {
        panic!("[STRICT-ERROR] {context}: {} worker failures:\n{}", failures.len(), failures.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn strict_helpers_accept_clean_results_and_concurrent_barrier_work() {
        let val = strict_ok("strict.ok", Ok::<i32, &str>(7));
        assert_eq!(val, 7);

        let err = strict_err("strict.err", Err::<i32, &str>("invalid"));
        assert_eq!(err, "invalid");

        let count = strict_budget_ms("strict.budget", 200, || {
            let sum = Arc::new(AtomicUsize::new(0));
            let s2 = sum.clone();
            strict_concurrent("strict.barrier", 4, move |id| {
                s2.fetch_add(id + 1, Ordering::SeqCst);
            });
            sum.load(Ordering::SeqCst)
        });
        assert_eq!(count, 10);
    }

    #[test]
    fn strict_helpers_fail_loudly_on_non_success() {
        assert!(catch_unwind(|| strict_ok::<(), _>("strict.expect_fail", Err("boom"))).is_err());
        assert!(catch_unwind(|| strict_err("strict.expect_fail_ok", Ok::<i32, &str>(1))).is_err());
        assert!(catch_unwind(|| {
            strict_no_panic("strict.expect_panic", || -> () { panic!("intentional panic") })
        })
        .is_err());
    }
}
