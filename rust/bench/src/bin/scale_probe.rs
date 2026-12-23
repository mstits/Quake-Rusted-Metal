//! In-game-scale workpool probe: 2048-item jobs (the engine's real per-frame
//! parallel-set ceiling, MAX_EDICTS), repeated back-to-back like server frames.
//! Times N jobs of the same shape as the entity bench's per-entity step so the
//! flat-256-grab vs adaptive-grab difference at GAME scale is visible (the
//! 100k-item entity bench hides it: every worker gets ~27 grabs either way).

use std::hint::black_box;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let jobs: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(40);
    // one warmup job (pool spawn + page-in), then timed jobs
    quakecore::workpool::for_each(0, 2048, |i| {
        black_box(i as f64);
    });
    let t0 = Instant::now();
    for _ in 0..jobs {
        quakecore::workpool::for_each(0, 2048, |i| {
            // per-item cost shaped like a real per-entity physics step
            // (~4us): a deterministic float chain that can't fold away
            let mut x = (i as f64) * 0.5 + 1.0;
            for _ in 0..1000 {
                x = (x * 1.0000001 + 0.5).sqrt();
            }
            black_box(x);
        });
    }
    let total = t0.elapsed();
    println!(
        "{jobs} jobs x 2048 items: {:?} total, {:?}/job",
        total,
        total / jobs as u32
    );
}
