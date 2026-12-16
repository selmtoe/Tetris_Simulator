use pcfind::cases::{generate_cases, Case};
use pcfind::Finder;
use std::time::{Duration, Instant};

const STRIDE: usize = 12;

extern "C" {
    fn sfinder_find_pc(
        rows_bottom_up: *const u16,
        row_count: i32,
        pieces: *const u8,
        piece_count: i32,
        max_depth: i32,
        max_lines: i32,
        hold_empty: i32,
        out_operations: *mut i32,
        operation_capacity: i32,
    ) -> i32;

    fn sfinder_find_pc_reused(
        rows_bottom_up: *const u16,
        row_count: i32,
        pieces: *const u8,
        piece_count: i32,
        max_depth: i32,
        max_lines: i32,
        hold_empty: i32,
        out_operations: *mut i32,
        operation_capacity: i32,
    ) -> i32;
}

struct Stats {
    total: Duration,
    worst: Duration,
    found: usize,
}

impl Stats {
    fn positions_per_sec(&self, count: usize) -> f64 {
        count as f64 / self.total.as_secs_f64()
    }
}

fn bench_cpp(cases: &[Case], reused: bool) -> Stats {
    let mut out = vec![0i32; 16 * STRIDE];
    let mut total = Duration::ZERO;
    let mut worst = Duration::ZERO;
    let mut found = 0usize;
    for case in cases {
        let start = Instant::now();
        let ret = unsafe {
            let function: unsafe extern "C" fn(
                *const u16,
                i32,
                *const u8,
                i32,
                i32,
                i32,
                i32,
                *mut i32,
                i32,
            ) -> i32 = if reused {
                sfinder_find_pc_reused
            } else {
                sfinder_find_pc
            };
            function(
                case.rows_bottom_up.as_ptr(),
                case.rows_bottom_up.len() as i32,
                case.pieces.as_ptr(),
                case.pieces.len() as i32,
                case.max_depth as i32,
                case.max_lines as i32,
                case.hold_empty as i32,
                out.as_mut_ptr(),
                case.max_depth as i32,
            )
        };
        let elapsed = start.elapsed();
        total += elapsed;
        if elapsed > worst {
            worst = elapsed;
        }
        if ret > 0 {
            found += 1;
        }
    }
    Stats {
        total,
        worst,
        found,
    }
}

fn bench_rust_finder(cases: &[Case]) -> Stats {
    let finder = Finder::new();
    let mut total = Duration::ZERO;
    let mut worst = Duration::ZERO;
    let mut found = 0usize;
    for case in cases {
        let start = Instant::now();
        let result = finder.find_pc(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
        );
        let elapsed = start.elapsed();
        total += elapsed;
        if elapsed > worst {
            worst = elapsed;
        }
        if result.is_some() {
            found += 1;
        }
    }
    Stats {
        total,
        worst,
        found,
    }
}

fn warmup(cases: &[Case]) {
    let mut out = vec![0i32; 16 * STRIDE];
    let finder = Finder::new();
    for case in cases.iter().take(40) {
        unsafe {
            sfinder_find_pc(
                case.rows_bottom_up.as_ptr(),
                case.rows_bottom_up.len() as i32,
                case.pieces.as_ptr(),
                case.pieces.len() as i32,
                case.max_depth as i32,
                case.max_lines as i32,
                case.hold_empty as i32,
                out.as_mut_ptr(),
                case.max_depth as i32,
            );
            sfinder_find_pc_reused(
                case.rows_bottom_up.as_ptr(),
                case.rows_bottom_up.len() as i32,
                case.pieces.as_ptr(),
                case.pieces.len() as i32,
                case.max_depth as i32,
                case.max_lines as i32,
                case.hold_empty as i32,
                out.as_mut_ptr(),
                case.max_depth as i32,
            );
        }
        let _ = finder.find_pc(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
        );
    }
}

fn main() {
    let cases = generate_cases(3000);
    warmup(&cases);

    let cpp_per_call = bench_cpp(&cases, false);
    let cpp_reused = bench_cpp(&cases, true);
    let rust_finder = bench_rust_finder(&cases);

    let count = cases.len();
    println!("positions: {count}");
    println!(
        "C++ (factory per call): {:.1} pos/s, total {:.3} ms, worst {:.3} ms, found {}",
        cpp_per_call.positions_per_sec(count),
        cpp_per_call.total.as_secs_f64() * 1e3,
        cpp_per_call.worst.as_secs_f64() * 1e3,
        cpp_per_call.found
    );
    println!(
        "C++ (factory reused)  : {:.1} pos/s, total {:.3} ms, worst {:.3} ms, found {}",
        cpp_reused.positions_per_sec(count),
        cpp_reused.total.as_secs_f64() * 1e3,
        cpp_reused.worst.as_secs_f64() * 1e3,
        cpp_reused.found
    );
    println!(
        "Rust (Finder reused)  : {:.1} pos/s, total {:.3} ms, worst {:.3} ms, found {}",
        rust_finder.positions_per_sec(count),
        rust_finder.total.as_secs_f64() * 1e3,
        rust_finder.worst.as_secs_f64() * 1e3,
        rust_finder.found
    );
    println!(
        "speedup vs C++ per-call: {:.2}x, vs C++ reused: {:.2}x",
        cpp_per_call.total.as_secs_f64() / rust_finder.total.as_secs_f64(),
        cpp_reused.total.as_secs_f64() / rust_finder.total.as_secs_f64(),
    );
    println!(
        "worst-case speedup: vs C++ per-call {:.2}x, vs C++ reused {:.2}x",
        cpp_per_call.worst.as_secs_f64() / rust_finder.worst.as_secs_f64(),
        cpp_reused.worst.as_secs_f64() / rust_finder.worst.as_secs_f64(),
    );
    assert_eq!(cpp_per_call.found, cpp_reused.found);
    assert_eq!(cpp_per_call.found, rust_finder.found);
}
