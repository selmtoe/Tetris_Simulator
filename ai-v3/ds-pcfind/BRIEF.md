# Task: port the sfinder-cpp perfect-clear finder to Rust, faster than the original, identical answers

The simulator uses knewjade's sfinder-cpp (MIT licence, `../../third_party/sfinder-cpp-master/`, licence file there)
through `../../simulator/pc-solver/pc_solver_api.cpp` (`sfinder_find_pc`). Our engine (`../core`, crate `v3core`) is
Rust and needs the same finder natively. You MAY read and port the sfinder-cpp sources (MIT): keep its copyright and
licence text in your crate (`LICENSE-sfinder-cpp` + a comment at the top of the ported files).

Build a crate here (`Cargo.toml`, `[workspace]` empty table at the end so it builds standalone; it may depend on
`v3core = { path = "../core" }` only for board/piece types if useful) with:

1. `pub fn find_pc(rows_bottom_up: &[u16], pieces: &[u8], max_depth: usize, max_lines: usize, hold_empty: bool) -> Option<Vec<Op>>`
   with exactly the semantics of `sfinder_find_pc` (same piece numbering T=0 I=1 L=2 J=3 S=4 Z=5 O=6 as sfinder,
   `Op { piece, rotation, x, y, cells: [(x,y);4] }` in the solver's bottom-up coordinates). Port only what is needed
   (field, bits, piece/factory, SRS move generation, the perfect finder). Make a `Finder` struct that builds the
   factory/tables ONCE and is reused across calls (the C ABI rebuilds them per call).
2. Speed: it must be faster than the C++ original. Ideas: u64 bitboards for up to 6 rows, precomputed piece masks,
   no allocation in the search loop, memo/transposition of visited (field, depth, hold) states if the C++ lacks it
   (only if answers stay identical).
3. A differential test against the ORIGINAL C++: compile `pc_solver_api.cpp` + the sfinder-cpp `src/core/*.cpp`,
   `src/finder/*.cpp` with the `cc` crate in a build.rs (MSVC; C++17: `.flag_if_supported("/std:c++17")`), call it
   through FFI, and compare on at least 3,000 random positions: empty boards and random partial boards of height
   2/4/6 with cell counts that make a PC possible (cells % 4 == 0 after the pieces), random 7-bag sequences of
   5..11 pieces, hold empty/not, max_depth = pieces needed, max_lines 4/6. "Identical" = same found/not-found, and
   when both find one, BOTH solutions must replay to an empty field (the exact solution may differ only if you can
   show the C++ also may return any of several; prefer identical solutions). Report any mismatch case.
4. A benchmark (`cargo run --release --bin bench`): positions per second, C++ (same build, factory per call AND
   factory reused) vs Rust, on the same 3,000 positions, plus the worst-case time.
5. `results.md` in Japanese, short: what you did, mismatch count, speed numbers, how to run.

## Rules for you
- Work ONLY inside this folder. Everything outside is read-only for you. No git commands. No GPU. No servers, no PPT Lab.
- Rust: `%USERPROFILE%\.cargo\bin\cargo.exe` (stable, msvc). Python: `py -3.11` if you need it.
- Do not stop early: when the test passes and it is faster, write results.md.
