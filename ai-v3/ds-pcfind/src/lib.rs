//! Rust port of knewjade's sfinder-cpp perfect clear finder.
//!
//! The original sfinder-cpp is Copyright (c) 2019 knewjade and licensed under
//! the MIT License; see LICENSE-sfinder-cpp in this crate.  The ported files
//! carry a notice at the top.

pub mod cases;
mod fast;
mod generic;
pub mod tables;

use tables::{Tables, MAX_FIELD_HEIGHT};

/// One placed piece in the solver's bottom-up coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Op {
    pub piece: u8,
    pub rotation: u8,
    pub x: i32,
    pub y: i32,
    pub cells: [(i32, i32); 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OpCore {
    pub piece: u8,
    pub rotation: u8,
    pub x: i32,
    pub y: i32,
}

/// Reusable perfect-clear finder.  Builds the piece/rotation tables once;
/// every `find_pc` call reuses them (the C ABI rebuilds them per call).
pub struct Finder {
    tables: Tables,
    memo: std::cell::RefCell<fast::Memo>,
}

impl Default for Finder {
    fn default() -> Self {
        Self::new()
    }
}

impl Finder {
    pub fn new() -> Self {
        Finder {
            tables: Tables::create(),
            memo: std::cell::RefCell::new(fast::Memo::new()),
        }
    }

    /// Same semantics as `sfinder_find_pc` in
    /// `simulator/pc-solver/pc_solver_api.cpp`.
    ///
    /// `rows_bottom_up` are 10-bit occupancy masks, floor first.
    /// `pieces` uses sfinder numbering T=0 I=1 L=2 J=3 S=4 Z=5 O=6.
    /// Returns `None` for invalid input or when no perfect clear exists.
    pub fn find_pc(
        &self,
        rows_bottom_up: &[u16],
        pieces: &[u8],
        max_depth: usize,
        max_lines: usize,
        hold_empty: bool,
    ) -> Option<Vec<Op>> {
        self.find_pc_inner(rows_bottom_up, pieces, max_depth, max_lines, hold_empty, u64::MAX).0
    }

    /// `find_pc` with a cap on visited search states (for a bot: a position without a PC can take seconds).
    /// Returns (solution, gave_up). Only the fast path (<= 6 rows, <= 6 lines) is capped; taller inputs return
    /// (None, true).
    pub fn find_pc_capped(
        &self,
        rows_bottom_up: &[u16],
        pieces: &[u8],
        max_depth: usize,
        max_lines: usize,
        hold_empty: bool,
        node_limit: u64,
    ) -> (Option<Vec<Op>>, bool) {
        if rows_bottom_up.len() > 6 || max_lines > 6 { return (None, true); }
        self.find_pc_inner(rows_bottom_up, pieces, max_depth, max_lines, hold_empty, node_limit)
    }

    fn find_pc_inner(
        &self,
        rows_bottom_up: &[u16],
        pieces: &[u8],
        max_depth: usize,
        max_lines: usize,
        hold_empty: bool,
        node_limit: u64,
    ) -> (Option<Vec<Op>>, bool) {
        if rows_bottom_up.is_empty()
            || rows_bottom_up.len() > MAX_FIELD_HEIGHT as usize
            || pieces.is_empty()
            || max_depth < 1
            || max_depth > pieces.len()
            || max_lines < 1
            || max_lines > MAX_FIELD_HEIGHT as usize
            || rows_bottom_up.iter().any(|&row| (row & !0x03ff) != 0)
            || pieces.iter().any(|&piece| piece > 6)
        {
            return (None, false);
        }

        let raw = if rows_bottom_up.len() <= 6 && max_lines <= 6 {
            let board = fast::build_initial(rows_bottom_up);
            let mut memo = self.memo.borrow_mut();
            let (solution, aborted, _) = fast::find_limited(
                &self.tables,
                board,
                pieces,
                max_depth,
                max_lines,
                hold_empty,
                &mut memo,
                node_limit,
            );
            if aborted { return (None, true); }
            let Some(solution) = solution else { return (None, false) };
            // Replay exactly like pc_solver_api.cpp.
            let mut replay = board;
            let mut ops = Vec::new();
            let mut count = 0usize;
            for op in solution.iter() {
                if op.x < 0 || op.y < 0 {
                    break;
                }
                if count >= max_depth {
                    return (None, false);
                }
                let blocks = self.tables.blocks(op.piece as usize, op.rotation);
                let mut cells = [(0, 0); 4];
                for (cell, point) in cells.iter_mut().zip(blocks.points.iter()) {
                    *cell = (op.x + point.x, op.y + point.y);
                }
                ops.push(Op {
                    piece: op.piece,
                    rotation: op.rotation,
                    x: op.x,
                    y: op.y,
                    cells,
                });
                replay = fast::replay_put_clear(&self.tables, replay, op);
                count += 1;
            }
            if count != max_depth || replay != 0 {
                return (None, false);
            }
            ops
        } else {
            let field = generic::Field4::from_rows(rows_bottom_up);
            let solution = generic::find(
                &self.tables,
                field,
                pieces,
                max_depth,
                max_lines,
                hold_empty,
            );
            let Some(solution) = solution else { return (None, false) };
            let mut replay = field;
            let mut ops = Vec::new();
            let mut count = 0usize;
            for op in solution.iter() {
                if op.x < 0 || op.y < 0 {
                    break;
                }
                if count >= max_depth {
                    return (None, false);
                }
                let blocks = self.tables.blocks(op.piece as usize, op.rotation);
                let mut cells = [(0, 0); 4];
                for (cell, point) in cells.iter_mut().zip(blocks.points.iter()) {
                    *cell = (op.x + point.x, op.y + point.y);
                }
                ops.push(Op {
                    piece: op.piece,
                    rotation: op.rotation,
                    x: op.x,
                    y: op.y,
                    cells,
                });
                replay = generic::replay_put_clear(&self.tables, replay, op);
                count += 1;
            }
            if count != max_depth || !replay.is_empty_field() {
                return (None, false);
            }
            ops
        };
        (Some(raw), false)
    }
}

/// Convenience entry point (builds the tables on every call, like the C ABI).
pub fn find_pc(
    rows_bottom_up: &[u16],
    pieces: &[u8],
    max_depth: usize,
    max_lines: usize,
    hold_empty: bool,
) -> Option<Vec<Op>> {
    Finder::new().find_pc(
        rows_bottom_up,
        pieces,
        max_depth,
        max_lines,
        hold_empty,
    )
}
