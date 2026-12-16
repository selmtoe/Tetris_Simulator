use pcfind::cases::{generate_cases, generate_medium_cases};
use pcfind::{find_pc, Finder, Op};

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

fn cpp_find(
    rows: &[u16],
    pieces: &[u8],
    max_depth: usize,
    max_lines: usize,
    hold_empty: bool,
    reused: bool,
) -> Option<Vec<Op>> {
    let mut out = vec![0i32; max_depth * STRIDE];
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
            rows.as_ptr(),
            rows.len() as i32,
            pieces.as_ptr(),
            pieces.len() as i32,
            max_depth as i32,
            max_lines as i32,
            hold_empty as i32,
            out.as_mut_ptr(),
            max_depth as i32,
        )
    };
    if ret <= 0 {
        return None;
    }
    assert_eq!(ret as usize, max_depth);
    let mut ops = Vec::with_capacity(ret as usize);
    for i in 0..ret as usize {
        let base = i * STRIDE;
        let mut cells = [(0, 0); 4];
        for cell in 0..4 {
            cells[cell] = (out[base + 4 + cell * 2], out[base + 5 + cell * 2]);
        }
        ops.push(Op {
            piece: out[base] as u8,
            rotation: out[base + 1] as u8,
            x: out[base + 2],
            y: out[base + 3],
            cells,
        });
    }
    Some(ops)
}

fn replay_explicit(rows_bottom_up: &[u16], ops: &[Op]) -> Result<(), String> {
    let mut rows: Vec<u16> = rows_bottom_up.to_vec();
    if rows.len() < 24 {
        rows.resize(24, 0);
    }
    for (step, op) in ops.iter().enumerate() {
        for &(x, y) in op.cells.iter() {
            if x < 0 || x >= 10 || y < 0 {
                return Err(format!("step {step}: out of bounds cell ({x},{y})"));
            }
            if y as usize >= rows.len() {
                rows.resize(y as usize + 1, 0);
            }
            let bit = 1u16 << x;
            if (rows[y as usize] & bit) != 0 {
                return Err(format!("step {step}: overlapping cell ({x},{y})"));
            }
            rows[y as usize] |= bit;
        }
        rows.retain(|&row| row != 0x3ff);
    }
    if rows.iter().any(|&row| row != 0) {
        return Err("field not empty after replay".to_string());
    }
    Ok(())
}

#[test]
fn differential_3000_positions() {
    let cases = generate_cases(3000);
    let finder = Finder::new();

    let mut found_both = 0usize;
    let mut not_found_both = 0usize;
    let mut exact_solution_diff = 0usize;
    let mut found_only_rust = 0usize;
    let mut found_only_cpp = 0usize;
    let mut replay_failures = 0usize;
    let mut reused_diff = 0usize;
    let mut mismatch_examples = Vec::new();
    let mut diff_examples = Vec::new();

    for (index, case) in cases.iter().enumerate() {
        let rust = finder.find_pc(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
        );
        let cpp = cpp_find(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
            false,
        );
        let reused = cpp_find(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
            true,
        );
        if cpp != reused {
            reused_diff += 1;
        }

        match (&rust, &cpp) {
            (None, None) => not_found_both += 1,
            (Some(ro), Some(co)) => {
                found_both += 1;
                if let Err(error) = replay_explicit(&case.rows_bottom_up, ro) {
                    replay_failures += 1;
                    mismatch_examples.push(format!(
                        "case {index}: rust replay failed: {error} rows={:?} pieces={:?} d={} L={} hold={}",
                        case.rows_bottom_up, case.pieces, case.max_depth, case.max_lines, case.hold_empty
                    ));
                }
                if let Err(error) = replay_explicit(&case.rows_bottom_up, co) {
                    replay_failures += 1;
                    mismatch_examples.push(format!(
                        "case {index}: cpp replay failed: {error} rows={:?} pieces={:?} d={} L={} hold={}",
                        case.rows_bottom_up, case.pieces, case.max_depth, case.max_lines, case.hold_empty
                    ));
                }
                if ro != co {
                    exact_solution_diff += 1;
                    if diff_examples.len() < 5 {
                        diff_examples.push(format!(
                            "case {index}: rows={:?} pieces={:?} d={} L={} hold={}\n  rust={ro:?}\n  cpp ={co:?}",
                            case.rows_bottom_up,
                            case.pieces,
                            case.max_depth,
                            case.max_lines,
                            case.hold_empty
                        ));
                    }
                }
            }
            (Some(_), None) => {
                found_only_rust += 1;
                if mismatch_examples.len() < 20 {
                    mismatch_examples.push(format!(
                        "case {index}: found only rust: rows={:?} pieces={:?} d={} L={} hold={}",
                        case.rows_bottom_up,
                        case.pieces,
                        case.max_depth,
                        case.max_lines,
                        case.hold_empty
                    ));
                }
            }
            (None, Some(_)) => {
                found_only_cpp += 1;
                if mismatch_examples.len() < 20 {
                    mismatch_examples.push(format!(
                        "case {index}: found only cpp: rows={:?} pieces={:?} d={} L={} hold={}",
                        case.rows_bottom_up,
                        case.pieces,
                        case.max_depth,
                        case.max_lines,
                        case.hold_empty
                    ));
                }
            }
        }
    }

    println!(
        "cases=3000 found_both={found_both} not_found_both={not_found_both} \
         found_only_rust={found_only_rust} found_only_cpp={found_only_cpp} \
         exact_solution_diff={exact_solution_diff} replay_failures={replay_failures} \
         reused_vs_per_call_diff={reused_diff}"
    );
    for example in mismatch_examples.iter().take(10) {
        println!("MISMATCH {example}");
    }
    for example in diff_examples.iter() {
        println!("SOLUTION DIFF {example}");
    }

    assert_eq!(mismatch_examples.len(), 0, "found/not-found or replay mismatch");
    assert_eq!(found_only_rust, 0);
    assert_eq!(found_only_cpp, 0);
    assert_eq!(replay_failures, 0);
    assert_eq!(reused_diff, 0);
    assert_eq!(exact_solution_diff, 0, "expected identical first solutions");
    assert_eq!(found_both + not_found_both, 3000);
}

#[test]
fn free_function_and_generic_fallback() {
    // Free function works identically to the reusable Finder.
    let cases = generate_cases(100);
    let finder = Finder::new();
    for case in cases.iter() {
        let a = find_pc(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
        );
        let b = finder.find_pc(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
        );
        assert_eq!(a, b);
    }

    // Generic fallback (>6 rows or max_lines > 6) against the original C++.
    // Pad 100 generated cases with an extra empty top row so they take the
    // generic 24-row path while keeping the same search difficulty.
    let mut mismatch = 0usize;
    let mut checked = 0usize;
    for case in cases.iter() {
        let mut rows = case.rows_bottom_up.clone();
        rows.push(0);
        let rust = finder.find_pc(&rows, &case.pieces, case.max_depth, case.max_lines, case.hold_empty);
        let cpp = cpp_find(&rows, &case.pieces, case.max_depth, case.max_lines, case.hold_empty, false);
        checked += 1;
        match (&rust, &cpp) {
            (None, None) => {}
            (Some(ro), Some(co)) => {
                if replay_explicit(&rows, ro).is_err()
                    || replay_explicit(&rows, co).is_err()
                    || ro != co
                {
                    mismatch += 1;
                    println!("generic padded mismatch rows={rows:?}");
                }
            }
            _ => {
                mismatch += 1;
                println!(
                    "generic padded found diff: rust={} cpp={} rows={rows:?}",
                    rust.is_some(),
                    cpp.is_some()
                );
            }
        }
    }

    // Hand-built cases that need rows 6/7 (second 64-bit board) and
    // max_lines 7/8.  Board is full except an O-shaped hole in the top two
    // rows; placing O fills all rows and clears them in one move.
    for height in [7usize, 8usize] {
        let mut rows = vec![0x3ffu16; height];
        for row in &mut rows[height - 2..] {
            *row &= !(0b11u16 << 4);
        }
        let pieces = vec![6u8]; // O
        for hold_empty in [true, false] {
            let rust = finder.find_pc(&rows, &pieces, 1, height, hold_empty);
            let cpp = cpp_find(&rows, &pieces, 1, height, hold_empty, false);
            checked += 1;
            match (&rust, &cpp) {
                (None, None) => {}
                (Some(ro), Some(co)) => {
                    if replay_explicit(&rows, ro).is_err()
                        || replay_explicit(&rows, co).is_err()
                        || ro != co
                    {
                        mismatch += 1;
                        println!("generic hand mismatch height={height}");
                    }
                }
                _ => {
                    mismatch += 1;
                    println!(
                        "generic hand found diff height={height} rust={} cpp={}",
                        rust.is_some(),
                        cpp.is_some()
                    );
                }
            }
        }
    }

    println!("generic_checked={checked} generic_mismatch={mismatch}");
    assert_eq!(mismatch, 0);
}

#[test]
fn memo_medium_cases_match_cpp() {
    // Positions whose search visits 5k..20k states: the failed-state memo
    // (activated above 4096 visited states) is exercised here.
    let cases = generate_medium_cases(25, 5_000, 20_000);
    let finder = Finder::new();
    let mut checked = 0usize;
    let mut mismatch = 0usize;
    for case in cases.iter() {
        let rust = finder.find_pc(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
        );
        let cpp = cpp_find(
            &case.rows_bottom_up,
            &case.pieces,
            case.max_depth,
            case.max_lines,
            case.hold_empty,
            false,
        );
        checked += 1;
        match (&rust, &cpp) {
            (None, None) => {}
            (Some(ro), Some(co)) => {
                if replay_explicit(&case.rows_bottom_up, ro).is_err()
                    || replay_explicit(&case.rows_bottom_up, co).is_err()
                    || ro != co
                {
                    mismatch += 1;
                    println!(
                        "memo mismatch rows={:?} pieces={:?} d={} L={} hold={}",
                        case.rows_bottom_up,
                        case.pieces,
                        case.max_depth,
                        case.max_lines,
                        case.hold_empty
                    );
                }
            }
            _ => {
                mismatch += 1;
                println!(
                    "memo found diff rust={} cpp={} rows={:?} pieces={:?} d={} L={} hold={}",
                    rust.is_some(),
                    cpp.is_some(),
                    case.rows_bottom_up,
                    case.pieces,
                    case.max_depth,
                    case.max_lines,
                    case.hold_empty
                );
            }
        }
    }
    println!("memo_checked={checked} memo_mismatch={mismatch}");
    assert_eq!(mismatch, 0);
    assert_eq!(checked, 25);
}

#[test]
fn early_solution_larger_depth_matches_cpp() {
    // A PC found before max_depth triggers the stale-tail path in the
    // original finder; compare the full ABI result (usually None).
    let finder = Finder::new();
    let mut checked = 0usize;
    let mut mismatch = 0usize;
    for height in [7usize, 8usize] {
        let mut rows = vec![0x3ffu16; height];
        for row in &mut rows[height - 2..] {
            *row &= !(0b11u16 << 4);
        }
        for pieces in [vec![6u8, 6u8], vec![6u8, 0u8, 6u8]] {
            let max_depth = pieces.len();
            for hold_empty in [true, false] {
                let rust = finder.find_pc(&rows, &pieces, max_depth, height, hold_empty);
                let cpp = cpp_find(&rows, &pieces, max_depth, height, hold_empty, false);
                checked += 1;
                if rust != cpp {
                    mismatch += 1;
                    println!(
                        "early mismatch height={height} pieces={pieces:?} hold={hold_empty} rust={rust:?} cpp={cpp:?}"
                    );
                }
            }
        }
    }
    println!("early_checked={checked} early_mismatch={mismatch}");
    assert_eq!(mismatch, 0);
}
