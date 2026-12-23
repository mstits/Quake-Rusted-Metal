//! A persistent worker-thread pool for the parallel-simulation primitives, so a
//! per-frame parallel pass doesn't pay thread-creation cost on every call (that
//! overhead was the gap between the entity bench's ~6x and the trace bench's
//! ~14x). std-only — no external deps. The pool is created lazily on first use
//! and lives for the process; workers park on a condvar between jobs.
//!
//! `for_each(start, end, f)` runs `f(i)` for every i in `[start, end)` across the
//! pool and blocks until all are done. Because the dispatching thread blocks for
//! the whole job, the type-erased pointer to `f` it hands the workers is valid
//! for exactly as long as the workers use it — the same guarantee a scoped
//! thread gives, done by hand.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::available_parallelism;

/// Batch-size clamp for the dynamic grab: the floor keeps every worker fed on
/// the engine's real per-frame passes (the parallel-safe set is at most
/// MAX_EDICTS = 2048 items, so a 256-grab would leave ~10 of 18 workers idle),
/// the ceiling amortizes the atomic cursor on huge batch jobs (100k-item
/// simulations measure fastest at ~1024, A/B-verified interleaved).
const BATCH_MIN: usize = 32;
const BATCH_MAX: usize = 1024;

struct Job {
    data: *const (),                         // points at the caller's `f`
    run: unsafe fn(*const (), usize, usize), // trampoline: calls f over [lo,hi)
    end: usize,
    batch: usize, // grab size, sized once per job from the job's total span
}
// SAFETY: a Job is only published while the dispatching thread blocks until every
// worker has finished it, so `data` outlives the workers' use of it.
unsafe impl Send for Job {}

struct Inner {
    job: Option<Job>,
    generation: u64, // bumped once per dispatch; workers act on each exactly once
    remaining: usize, // workers still draining the current job
}

struct Shared {
    workers: usize,
    inner: Mutex<Inner>,
    cursor: AtomicUsize, // dynamic work cursor for the current job
    ready: Condvar,      // dispatcher -> workers: a new job is published
    done: Condvar,       // workers -> dispatcher: remaining hit 0
    panicked: AtomicBool, // a worker caught a panic during the current job
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    // Poison-tolerant: the panic is handled at the dispatcher via `panicked`,
    // so a poisoned lock must not kill a worker (that would hang the pool).
    m.lock().unwrap_or_else(|e| e.into_inner())
}

static POOL: OnceLock<&'static Shared> = OnceLock::new();

fn shared() -> &'static Shared {
    POOL.get_or_init(|| {
        let workers = available_parallelism().map(|p| p.get()).unwrap_or(1);
        let s: &'static Shared = Box::leak(Box::new(Shared {
            workers,
            inner: Mutex::new(Inner { job: None, generation: 0, remaining: 0 }),
            cursor: AtomicUsize::new(0),
            ready: Condvar::new(),
            done: Condvar::new(),
            panicked: AtomicBool::new(false),
        }));
        for w in 0..workers {
            std::thread::Builder::new()
                .name(format!("mq-sim-{w}"))
                .spawn(move || worker(s, w))
                .expect("spawn sim-pool worker");
        }
        s
    })
}

fn worker(s: &'static Shared, _w: usize) {
    let mut last_gen = 0u64;
    loop {
        let (data, run, end, batch) = {
            let mut g = lock(&s.inner);
            while g.generation == last_gen {
                g = s.ready.wait(g).unwrap_or_else(|e| e.into_inner()); // predicate guards spurious/early wakeups
            }
            last_gen = g.generation;
            let job = g.job.as_ref().unwrap();
            (job.data, job.run, job.end, job.batch)
        };
        // dynamic load balancing: grab fixed-size batches until the work is
        // drained. A racing worker's overshoot is benign: hi clamps to `end`
        // and a base past `end` just exits the loop.
        loop {
            let base = s.cursor.fetch_add(batch, Ordering::Relaxed);
            if base >= end {
                break;
            }
            let hi = (base + batch).min(end);
            // D-WP-1: a panicking task used to kill the worker thread, which
            // then never decremented `remaining` — the dispatcher hung
            // forever. Catch, keep draining, and re-raise on the dispatcher
            // instead (D-WP-1 in DEVIATIONS.md).
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                run(data, base, hi)
            }))
            .is_err()
            {
                s.panicked.store(true, Ordering::Release);
            }
        }
        let mut g = lock(&s.inner);
        g.remaining -= 1;
        if g.remaining == 0 {
            s.done.notify_one();
        }
    }
}

/// Run `f(i)` for every `i` in `[start, end)` across the pool, blocking until all
/// complete. `f` must be safe to call concurrently for distinct `i` (`Sync`).
pub fn for_each<F: Fn(usize) + Sync>(start: usize, end: usize, f: F) {
    if end <= start {
        return;
    }
    let s = shared();

    unsafe fn trampoline<F: Fn(usize)>(data: *const (), lo: usize, hi: usize) {
        let f = &*(data as *const F);
        for i in lo..hi {
            f(i);
        }
    }

    let data = &f as *const F as *const ();
    let run: unsafe fn(*const (), usize, usize) = trampoline::<F>;

    // Grab size, fixed for the whole job: ~4 grabs per worker over the job's
    // span, clamped to [BATCH_MIN, BATCH_MAX]. Small jobs (the engine's real
    // per-frame passes are <= MAX_EDICTS = 2048 items) get small grabs so every
    // core gets work — a flat 256-grab idles ~10 of 18 workers there
    // (1.08 ms -> 0.59 ms per 2048-item job, A/B interleaved); 100k-item batch
    // jobs clamp to the ceiling, which the entity bench measures fastest
    // (258.8 M/s SoA vs 249.4 flat-256). Sizing once per job (not per grab)
    // keeps grabs uniform: a remaining-based grab shrinks geometrically
    // mid-job and measured 12% slower on the bench.
    let batch = ((end - start) / (s.workers * 4)).clamp(BATCH_MIN, BATCH_MAX);

    {
        let mut g = lock(&s.inner);
        s.cursor.store(start, Ordering::Relaxed); // visible to workers via the lock release
        s.panicked.store(false, Ordering::Release); // fresh job, fresh panic state
        g.job = Some(Job { data, run, end, batch });
        g.generation = g.generation.wrapping_add(1);
        g.remaining = s.workers;
    }
    s.ready.notify_all();

    let mut g = lock(&s.inner);
    while g.remaining != 0 {
        g = s.done.wait(g).unwrap_or_else(|e| e.into_inner());
    }
    g.job = None; // drop the now-dangling pointer to `f` before `f` is dropped
    if s.panicked.swap(false, Ordering::AcqRel) {
        // Re-raise on the caller thread so the panic is not swallowed (and
        // surfaces in panic=abort builds as a hard, honest crash).
        panic!("a sim-pool worker panicked during for_each");
    }
}

#[cfg(all(test, feature = "engine"))]
mod hostile_workpool_tests {
    use super::for_each;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// D-WP-1: a panicking task used to kill the worker thread, which never
    /// decremented `remaining` — the dispatcher hung forever. Now the panic
    /// is caught in the worker, the job drains, and the dispatcher re-raises
    /// it; the pool must stay usable afterwards.
    #[test]
    fn panicking_task_propagates_and_pool_survives() {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for_each(0, 4096, |i| {
                if i == 999 {
                    panic!("workpool panic probe");
                }
            });
        }));
        assert!(
            result.is_err(),
            "the dispatcher must re-raise the worker panic"
        );

        // The pool must still be fully usable: every worker drained, the
        // next job completes and produces the right sum.
        let sum = AtomicUsize::new(0);
        for_each(0, 1024, |i| {
            sum.fetch_add(i, Ordering::Relaxed);
        });
        assert_eq!(sum.load(Ordering::Relaxed), 1023 * 1024 / 2);
    }
}
