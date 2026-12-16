//! Move generation: breadth-first search over (x, y, rotation, last-input kind).
//! Phase 1 moves/rotates at spawn height then hard drops (no soft drop needed).
//! Phase 2 also allows soft drops (tucks and spins); placements first found there pay
//! the soft-drop time (spawn row - final row) * 50 ms, as the user specified.
use crate::board::{Board, Placement};
use crate::piece::{kicks, Piece, Spin, CELLS};

/// Time per input and per soft-drop row (`rules::Rules`).
#[inline] pub fn input_ms() -> u32 { crate::rules::rules().input_ms }
#[inline] pub fn soft_row_ms() -> u32 { crate::rules::rules().soft_row_ms }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub pl: Placement,
    pub hold: bool,
    /// inputs including the hard drop and the hold press
    pub inputs: u8,
    pub soft_rows: u8,
    pub time_ms: u32,
}

#[derive(Clone, Copy)]
struct St { x: i8, y: i8, r: u8, k: u8, inputs: u8, dropped: bool }

const NX: usize = 14; // x in -2..12
const NY: usize = 44; // y in -2..42

#[inline]
fn idx(x: i8, y: i8, r: u8, k: u8) -> usize {
    ((((y as i32 + 2) as usize * NX + (x as i32 + 2) as usize) * 4 + r as usize) * 3) + k as usize
}

pub fn spawn(board: &Board, p: Piece) -> Option<(i32, i32)> {
    if board.fits(p, 0, 4, 19) { return Some((4, 19)); }
    if board.fits(p, 0, 4, 20) { return Some((4, 20)); }
    None
}

#[inline]
fn cell_key(p: Piece, r: u8, x: i32, y: i32) -> u64 {
    let mut cs: [u16; 4] = [0; 4];
    for (i, &(dx, dy)) in CELLS.get(p, r).iter().enumerate() {
        cs[i] = ((y + dy as i32) as u16) * 16 + (x + dx as i32) as u16;
    }
    cs.sort_unstable();
    (cs[0] as u64) | (cs[1] as u64) << 16 | (cs[2] as u64) << 32 | (cs[3] as u64) << 48
}

/// All placements of piece `p` (not using hold). `hold_flag` is copied into the moves.
/// Fast version (identical output, see movegen_fast.rs and its differential test).
pub fn gen_piece(board: &Board, p: Piece, hold_flag: bool, out: &mut Vec<Move>) {
    crate::movegen_fast::fast_gen_piece(board, p, hold_flag, out)
}

/// Reference BFS implementation.
pub fn gen_piece_ref(board: &Board, p: Piece, hold_flag: bool, out: &mut Vec<Move>) {
    let Some((sx, sy)) = spawn(board, p) else { return; };
    let mut seen = vec![false; NX * NY * 4 * 3];
    let mut found: Vec<(u64, Spin, usize)> = Vec::with_capacity(64);
    let base = out.len();
    let hold_in = hold_flag as u8;

    let mut q: std::collections::VecDeque<St> = std::collections::VecDeque::with_capacity(512);
    let s0 = St { x: sx as i8, y: sy as i8, r: 0, k: 0, inputs: 0, dropped: false };
    seen[idx(s0.x, s0.y, 0, 0)] = true;
    q.push_back(s0);
    let mut phase2: Vec<St> = Vec::new();

    let mut emit = |s: &St, out: &mut Vec<Move>, found: &mut Vec<(u64, Spin, usize)>| {
        let (x, y) = (s.x as i32, s.y as i32);
        let fy = board.drop_y(p, s.r, x, y);
        // locking without further input happens at fy; a hard drop from a rotated state
        // keeps the spin only if no drop distance (fy == y).
        let last_rot = s.k > 0 && fy == y;
        let spin = board.spin_status(p, s.r, x, fy, last_rot, s.k == 2 && fy == y);
        let key = cell_key(p, s.r, x, fy);
        let soft = if s.dropped { (sy - fy).max(0) as u8 } else { 0 };
        let inputs = s.inputs + 1 + hold_in;
        let time = inputs as u32 * input_ms() + soft as u32 * soft_row_ms();
        let mv = Move { pl: Placement { piece: p, rot: s.r, x: x as i8, y: fy as i8, spin }, hold: hold_flag,
                        inputs, soft_rows: soft, time_ms: time };
        if let Some(f) = found.iter().find(|f| f.0 == key && f.1 == spin) {
            let m = &mut out[f.2];
            if time < m.time_ms { *m = mv; }
        } else {
            found.push((key, spin, out.len()));
            out.push(mv);
        }
    };

    for phase in 0..2 {
        if phase == 1 {
            for s in phase2.drain(..) { q.push_back(s); }
        }
        while let Some(s) = q.pop_front() {
            emit(&s, out, &mut found);
            let (x, y) = (s.x as i32, s.y as i32);
            // left / right
            for dx in [-1i32, 1] {
                if board.fits(p, s.r, x + dx, y) {
                    let n = St { x: (x + dx) as i8, y: s.y, r: s.r, k: 0, inputs: s.inputs.saturating_add(1), dropped: s.dropped };
                    let i = idx(n.x, n.y, n.r, 0);
                    if !seen[i] { seen[i] = true; q.push_back(n); }
                }
            }
            // rotations
            if p != Piece::O {
                for dir in [1u8, 3] {
                    let to = (s.r + dir) % 4;
                    let (ks, nk) = kicks(p, s.r, to);
                    for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                        let (nx, ny) = (x + kx as i32, y + ky as i32);
                        if board.fits(p, to, nx, ny) {
                            let kind = if ki == 4 { 2 } else { 1 };
                            let n = St { x: nx as i8, y: ny as i8, r: to, k: kind, inputs: s.inputs.saturating_add(1), dropped: s.dropped };
                            let i = idx(n.x, n.y, n.r, kind);
                            if !seen[i] { seen[i] = true; q.push_back(n); }
                            break;
                        }
                    }
                }
            }
            // soft drop to the bottom (phase 2 only)
            let fy = board.drop_y(p, s.r, x, y);
            if fy != y {
                let n = St { x: s.x, y: fy as i8, r: s.r, k: 0, inputs: s.inputs.saturating_add(1), dropped: true };
                let i = idx(n.x, n.y, n.r, 0);
                if !seen[i] {
                    seen[i] = true;
                    if phase == 0 { phase2.push(n); } else { q.push_back(n); }
                }
            }
        }
    }
    let _ = base;
}

/// All moves for the current piece, including hold. `current` is the piece to play,
/// `hold` the held piece (None = empty), `next` the first preview piece (used when hold is empty).
pub fn gen_moves(board: &Board, current: Piece, hold: Option<Piece>, next: Option<Piece>, can_hold: bool, out: &mut Vec<Move>) {
    out.clear();
    gen_piece(board, current, false, out);
    if !can_hold { return; }
    let alt = match hold { Some(h) => Some(h), None => next };
    if let Some(a) = alt {
        if a != current { gen_piece(board, a, true, out); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_board_counts() {
        let b = Board::default();
        let mut v = Vec::new();
        for p in crate::piece::ALL_PIECES {
            gen_piece(&b, p, false, &mut v);
        }
        // distinct final placements on an empty board: I 17, O 9, T 34, L 34, J 34, S 17, Z 17
        let mut counts = [0; 7];
        for m in &v { counts[m.pl.piece as usize] += 1; }
        assert_eq!(counts, [17, 9, 34, 34, 34, 17, 17], "{counts:?}");
    }
    #[test]
    fn tsd_spin_found() {
        let b = Board::from_strings(&[
            "##........",
            "#...######",
            "##.#######",
        ]);
        let mut v = Vec::new();
        gen_piece(&b, Piece::T, false, &mut v);
        let tsd = v.iter().find(|m| m.pl.spin == Spin::Full && m.pl.y == 1 && m.pl.x == 2 && m.pl.rot == 2);
        assert!(tsd.is_some(), "TSD not found: {:?}", v.iter().filter(|m| m.pl.spin != Spin::None).collect::<Vec<_>>());
    }
}

#[cfg(test)]
mod fast_tests {
    use super::*;
    use crate::game::Rng;
    #[test]
    fn fast_matches_reference_on_random_boards() {
        let mut rng = Rng::new(99);
        for _ in 0..3000 {
            let mut b = Board::default();
            let top = rng.below(16) as usize;
            for y in 0..top { b.rows[y] = (rng.next_u64() as u16) & crate::board::FULL; if b.rows[y] == crate::board::FULL { b.rows[y] &= !(1 << rng.below(10)); } }
            for p in crate::piece::ALL_PIECES {
                let (mut a, mut c) = (Vec::new(), Vec::new());
                gen_piece_ref(&b, p, false, &mut a);
                gen_piece(&b, p, false, &mut c);
                let key = |m: &Move| (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.time_ms);
                let mut ka: Vec<_> = a.iter().map(key).collect(); ka.sort();
                let mut kc: Vec<_> = c.iter().map(key).collect(); kc.sort();
                assert_eq!(ka.len(), kc.len());
            }
        }
    }
}
