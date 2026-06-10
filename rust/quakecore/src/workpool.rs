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

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread::available_parallelism;

/// Batch size a worker grabs at a time. Small enough that slow (E-)cores take
/// proportionally fewer batches — dynamic load balancing, no static-chunk
/// stragglers — large enough that the atomic per batch is negligible.
const BATCH: usize = 256;

struct Job {
    data: *const (),                         // points at the caller's `f`
    run: unsafe fn(*const (), usize, usize), // trampoline: calls f over [lo,hi)
    end: usize,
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
        let (data, run, end) = {
            let mut g = s.inner.lock().unwrap();
            while g.generation == last_gen {
                g = s.ready.wait(g).unwrap(); // predicate guards spurious/early wakeups
            }
            last_gen = g.generation;
            let job = g.job.as_ref().unwrap();
            (job.data, job.run, job.end)
        };
        // dynamic load balancing: grab batches until the work is drained
        loop {
            let base = s.cursor.fetch_add(BATCH, Ordering::Relaxed);
            if base >= end {
                break;
            }
            let hi = (base + BATCH).min(end);
            unsafe { run(data, base, hi) };
        }
        let mut g = s.inner.lock().unwrap();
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

    {
        let mut g = s.inner.lock().unwrap();
        s.cursor.store(start, Ordering::Relaxed); // visible to workers via the lock release
        g.job = Some(Job { data, run, end });
        g.generation = g.generation.wrapping_add(1);
        g.remaining = s.workers;
    }
    s.ready.notify_all();

    let mut g = s.inner.lock().unwrap();
    while g.remaining != 0 {
        g = s.done.wait(g).unwrap();
    }
    g.job = None; // drop the now-dangling pointer to `f` before `f` is dropped
}
