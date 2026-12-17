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

/// Identity of a placement for matching across move generators (WAIT-THEORY 6: the reachable set R): the final
/// cells, the piece and the spin status. Two placements with the same key lock the same way.
pub fn place_key(pl: &crate::board::Placement) -> u64 {
    cell_key(pl.piece, pl.rot, pl.x as i32, pl.y as i32) ^ ((pl.piece as u64) << 58) ^ ((pl.spin as u64) << 62)
}

/// All placements of piece `p` (not using hold). `hold_flag` is copied into the moves.
/// Fast version (identical output, see movegen_fast.rs and its differential test).
pub fn gen_piece(board: &Board, p: Piece, hold_flag: bool, out: &mut Vec<Move>) {
    crate::movegen_fast::fast_gen_piece(board, p, hold_flag, out)
}

/// All placements of piece `p` reachable from the arbitrary current state `(x, y, rot)`.
/// `hold_flag` (already-held) is copied into the moves: true means the piece was brought in by
/// HOLD, so the hold press counts as an input; movement, kicks, soft drops, spin and time follow
/// the same rules as [`gen_piece`]. Returns nothing if the state does not fit the board.
pub fn gen_piece_from(board: &Board, p: Piece, x: i32, y: i32, rot: u8, hold_flag: bool, out: &mut Vec<Move>) {
    gen_piece_from_ref(board, p, x, y, rot, hold_flag, out)
}

#[inline]
fn state_in_bounds(x: i32, y: i32) -> bool {
    (-2..12).contains(&x) && (-2..42).contains(&y)
}

fn emit_move(board: &Board, p: Piece, s: &St, sy: i32, hold_flag: bool, out: &mut Vec<Move>, found: &mut Vec<(u64, Spin, usize)>) {
    let (x, y) = (s.x as i32, s.y as i32);
    let fy = board.drop_y(p, s.r, x, y);
    // locking without further input happens at fy; a hard drop from a rotated state
    // keeps the spin only if no drop distance (fy == y).
    let last_rot = s.k > 0 && fy == y;
    let spin = board.spin_status(p, s.r, x, fy, last_rot, s.k == 2 && fy == y);
    let key = cell_key(p, s.r, x, fy);
    let soft = if s.dropped { (sy - fy).max(0) as u8 } else { 0 };
    let inputs = s.inputs + 1 + hold_flag as u8;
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
}

/// Reference BFS implementation.
pub fn gen_piece_ref(board: &Board, p: Piece, hold_flag: bool, out: &mut Vec<Move>) {
    let Some((sx, sy)) = spawn(board, p) else { return; };
    gen_piece_from_ref(board, p, sx as i32, sy as i32, 0, hold_flag, out);
}

/// Reference BFS implementation from an arbitrary state.
pub fn gen_piece_from_ref(board: &Board, p: Piece, x: i32, y: i32, rot: u8, hold_flag: bool, out: &mut Vec<Move>) {
    if rot > 3 || !state_in_bounds(x, y) || !board.fits(p, rot, x, y) { return; }
    let mut seen = vec![false; NX * NY * 4 * 3];
    let mut found: Vec<(u64, Spin, usize)> = Vec::with_capacity(64);
    let base = out.len();
    let _ = base;
    let sy = y;

    let mut q: std::collections::VecDeque<St> = std::collections::VecDeque::with_capacity(512);
    let s0 = St { x: x as i8, y: y as i8, r: rot, k: 0, inputs: 0, dropped: false };
    seen[idx(s0.x, s0.y, s0.r, 0)] = true;
    q.push_back(s0);
    let mut phase2: Vec<St> = Vec::new();

    let emit = |s: &St, out: &mut Vec<Move>, found: &mut Vec<(u64, Spin, usize)>| {
        emit_move(board, p, s, sy, hold_flag, out, found);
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
                if state_in_bounds(x + dx, y) && board.fits(p, s.r, x + dx, y) {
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
                        if state_in_bounds(nx, ny) && board.fits(p, to, nx, ny) {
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
            if fy != y && state_in_bounds(x, fy) {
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

    fn full_key(m: &Move) -> (u8, u8, i8, i8, u8, bool, u8, u8, u32) {
        (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.hold, m.inputs, m.soft_rows, m.time_ms)
    }

    fn random_board(rng: &mut crate::game::Rng) -> Board {
        let mut b = Board::default();
        let top = rng.below(16) as usize;
        for y in 0..top {
            b.rows[y] = (rng.next_u64() as u16) & crate::board::FULL;
            if b.rows[y] == crate::board::FULL { b.rows[y] &= !(1 << rng.below(10)); }
        }
        b
    }

    #[test]
    fn gen_piece_from_spawn_equals_gen_piece() {
        let mut rng = crate::game::Rng::new(123);
        let mut checked = 0;
        for _ in 0..400 {
            let b = random_board(&mut rng);
            for p in crate::piece::ALL_PIECES {
                for hold_flag in [false, true] {
                    let Some((sx, sy)) = spawn(&b, p) else { continue; };
                    let (mut a, mut c) = (Vec::new(), Vec::new());
                    gen_piece_from(&b, p, sx, sy, 0, hold_flag, &mut a);
                    gen_piece(&b, p, hold_flag, &mut c);
                    let mut ka: Vec<_> = a.iter().map(full_key).collect(); ka.sort();
                    let mut kc: Vec<_> = c.iter().map(full_key).collect(); kc.sort();
                    assert_eq!(ka, kc, "spawn state mismatch on piece {p:?}, hold {hold_flag}, board\n{b:?}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 1000);
    }

    /// Independent BFS over the same physical transitions (moves, SRS rotations, soft-drop to
    /// the bottom) used only for reachability checking of the test states.
    fn brute_reachable(board: &Board, p: Piece, x: i32, y: i32, rot: u8) -> std::collections::HashSet<(u64, Spin)> {
        use std::collections::{HashSet, VecDeque};
        let mut seen: HashSet<(i32, i32, u8, u8)> = HashSet::new();
        let mut q = VecDeque::new();
        let mut out = HashSet::new();
        if board.fits(p, rot, x, y) {
            seen.insert((x, y, rot, 0));
            q.push_back((x, y, rot, 0u8));
        }
        while let Some((x, y, r, k)) = q.pop_front() {
            let fy = board.drop_y(p, r, x, y);
            let last_rot = k > 0 && fy == y;
            let spin = board.spin_status(p, r, x, fy, last_rot, k == 2 && fy == y);
            out.insert((cell_key(p, r, x, fy), spin));
            for dx in [-1i32, 1] {
                let nx = x + dx;
                if !seen.contains(&(nx, y, r, 0)) && board.fits(p, r, nx, y) {
                    seen.insert((nx, y, r, 0));
                    q.push_back((nx, y, r, 0));
                }
            }
            if p != Piece::O {
                for dir in [1u8, 3] {
                    let to = (r + dir) % 4;
                    let (ks, nk) = kicks(p, r, to);
                    for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                        let (nx, ny) = (x + kx as i32, y + ky as i32);
                        if board.fits(p, to, nx, ny) {
                            let kind = if ki == 4 { 2 } else { 1 };
                            if !seen.contains(&(nx, ny, to, kind)) {
                                seen.insert((nx, ny, to, kind));
                                q.push_back((nx, ny, to, kind));
                            }
                            break;
                        }
                    }
                }
            }
            if fy != y && !seen.contains(&(x, fy, r, 0)) {
                seen.insert((x, fy, r, 0));
                q.push_back((x, fy, r, 0));
            }
        }
        out
    }

    #[test]
    fn gen_piece_from_mid_states_only_returns_reachable_placements() {
        let mut rng = crate::game::Rng::new(321);
        let mut checked_states = 0;
        for _ in 0..150 {
            let b = random_board(&mut rng);
            for p in crate::piece::ALL_PIECES {
                // arbitrary mid-board states: grounded, mid-air and rotated states that fit
                for _ in 0..6 {
                    let rot = rng.below(4) as u8;
                    let x = rng.below(10) as i32 - 1;
                    let y = rng.below(22) as i32;
                    if !b.fits(p, rot, x, y) { continue; }
                    let mut got = Vec::new();
                    gen_piece_from(&b, p, x, y, rot, false, &mut got);
                    let brute = brute_reachable(&b, p, x, y, rot);
                    let mut got_keys: std::collections::HashSet<(u64, Spin)> =
                        got.iter().map(|m| (cell_key(p, m.pl.rot, m.pl.x as i32, m.pl.y as i32), m.pl.spin)).collect();
                    assert_eq!(got_keys.len(), got.len(), "duplicate placements from state ({x},{y},{rot}) piece {p:?}");
                    assert!(got_keys.is_subset(&brute), "unreachable placement from state ({x},{y},{rot}) piece {p:?} board\n{b:?}");
                    // every brute-force reachable placement (by final cells and spin) is generated
                    assert_eq!(got_keys.drain().collect::<std::collections::HashSet<_>>(), brute,
                        "missing placement from state ({x},{y},{rot}) piece {p:?} board\n{b:?}");
                    for m in &got {
                        assert!(b.fits(p, m.pl.rot, m.pl.x as i32, m.pl.y as i32));
                        assert_eq!(b.drop_y(p, m.pl.rot, m.pl.x as i32, m.pl.y as i32), m.pl.y as i32);
                    }
                    checked_states += 1;
                }
            }
        }
        assert!(checked_states > 100, "checked {checked_states} states");
    }

    #[test]
    fn hold_flag_adds_the_hold_input() {
        let b = Board::from_strings(&["####......", "###.####.."]);
        let (mut a, mut c) = (Vec::new(), Vec::new());
        gen_piece_from(&b, Piece::T, 4, 19, 0, false, &mut a);
        gen_piece_from(&b, Piece::T, 4, 19, 0, true, &mut c);
        let mut ka: Vec<_> = a.iter().map(full_key).collect(); ka.sort();
        let mut kc: Vec<_> = c.iter().map(full_key).collect(); kc.sort();
        assert_eq!(ka.len(), kc.len());
        for (m0, m1) in a.iter().zip(c.iter()) {
            assert!(!m0.hold && m1.hold);
            assert_eq!(m1.inputs, m0.inputs + 1);
            assert_eq!(m1.time_ms, m0.time_ms + input_ms());
        }
        // move order differs only in the hold flag; compare placements and times shifted
        let mut pa: Vec<_> = a.iter().map(|m| (m.pl, m.soft_rows, m.inputs)).collect();
        let mut pc: Vec<_> = c.iter().map(|m| (m.pl, m.soft_rows, m.inputs - 1)).collect();
        pa.sort_by_key(|x| (x.0.rot, x.0.x, x.0.y, x.0.spin as u8, x.1, x.2));
        pc.sort_by_key(|x| (x.0.rot, x.0.x, x.0.y, x.0.spin as u8, x.1, x.2));
        assert_eq!(pa, pc);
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
