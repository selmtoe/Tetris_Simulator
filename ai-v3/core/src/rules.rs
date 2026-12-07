//! Attack table and per-player lock bookkeeping (simulator rules, spec §0).
use crate::board::Board;
use crate::piece::Spin;

pub const LINE_CLEAR_MS: u32 = 750;
pub const GARBAGE_GRACE_MS: u32 = 1000;
pub const HOLE_CHANGE: f64 = 0.3;
pub const REN_BONUS: [u32; 14] = [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4, 5];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClearInfo { pub lines: u32, pub attack: u32, pub pc: bool, pub b2b_bonus: bool }

/// Apply a lock result to (b2b, ren). `board_after` is the board after clearing.
/// ren is -1 when no combo is running (simulator convention).
pub fn score_lock(lines: u32, spin: Spin, board_after: &Board, b2b: &mut bool, ren: &mut i32) -> ClearInfo {
    if lines == 0 {
        *ren = -1;
        if spin != Spin::None { *b2b = false; }
        return ClearInfo::default();
    }
    *ren += 1;
    let pc = board_after.is_empty();
    if pc {
        *b2b = lines == 4 || spin != Spin::None;
        return ClearInfo { lines, attack: 10, pc: true, b2b_bonus: false };
    }
    let mut attack = match spin {
        Spin::Full => [0, 2, 4, 6, 6][lines as usize],
        _ => [0, 0, 1, 2, 4][lines as usize],
    };
    let eligible = lines == 4 || spin != Spin::None;
    let mut bonus = false;
    if eligible {
        if *b2b { attack += 1; bonus = true; }
        *b2b = true;
    } else {
        *b2b = false;
    }
    attack += REN_BONUS[(*ren as usize).min(13)];
    ClearInfo { lines, attack, pc: false, b2b_bonus: bonus }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ren_and_b2b() {
        let b = Board::from_strings(&["#........."]);
        let (mut b2b, mut ren) = (false, -1);
        assert_eq!(score_lock(4, Spin::None, &b, &mut b2b, &mut ren).attack, 4);
        assert_eq!(score_lock(4, Spin::None, &b, &mut b2b, &mut ren).attack, 4 + 1 + 0); // ren 1 -> bonus 0
        assert_eq!(score_lock(1, Spin::None, &b, &mut b2b, &mut ren).attack, 0 + 1); // ren 2 -> 1
        assert!(!b2b);
        assert_eq!(score_lock(2, Spin::Full, &b, &mut b2b, &mut ren).attack, 4 + 1); // ren 3 -> 1
        assert_eq!(score_lock(0, Spin::None, &b, &mut b2b, &mut ren).attack, 0);
        assert_eq!(ren, -1);
    }
}

/// Lock out (PPT): every cell of the locked piece is at row 21 or above (y >= 20, rows counted from 0).
pub fn lock_out(pl: &crate::board::Placement) -> bool {
    crate::piece::CELLS.get(pl.piece, pl.rot).iter().all(|&(_, dy)| pl.y as i32 + dy as i32 >= 20)
}
