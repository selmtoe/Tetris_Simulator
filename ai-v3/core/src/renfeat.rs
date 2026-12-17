//! Max-REN features for the chooser net (AZ-PREP-TASKS P1-3).
//!
//! For one player's public position (board, current, hold, visible queue and the kinds left in the current
//! 7-bag, never the hidden bag):
//! - `vis_len` / `vis_attack`: the longest REN (consecutive line-clearing locks) the visible pieces
//!   (current + up to `PREVIEWS` queue pieces + hold) can continue, from a small search over placements
//!   that each clear a line (hold allowed);
//! - `exp_len` / `exp_attack`: the expected REN length / attack when the unseen pieces are drawn from the
//!   current bag's remaining kinds and then from fresh bags (deterministic rollouts seeded by the position);
//! - `table_attack`: the attack of the visible REN using the Rules REN table (single-line plain clears).
//!
//! The search and attack rules are the same as `ren.rs` / `rules.rs` (`score_lock`), so changing `V3_RULES`
//! changes the values.
use std::cell::RefCell;

use crate::board::Board;
use crate::game::{bag_left_kinds, PlayerState};
use crate::piece::Piece;
use crate::ren::{ren_expect_det, RenSearch};

/// Visible previews used by the visible search and the expected-value rollouts (same window as `ren.rs`).
pub const PREVIEWS: usize = 5;
/// Rollout samples for the expected value (fixed count, deterministic from the position).
pub const EXP_SAMPLES: usize = 8;

/// All max-REN numbers of one position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenInfo {
    /// Longest REN (consecutive clearing locks) the visible pieces can continue.
    pub vis_len: u8,
    /// Attack of that longest visible REN line (`rules::score_lock`, so B2B / PC / T-spin included).
    pub vis_attack: u32,
    /// Expected REN length over unseen pieces drawn deterministically from the bag's remaining kinds.
    pub exp_len: f32,
    /// Expected attack over the same rollouts (`rules::score_lock`).
    pub exp_attack: f32,
    /// Attack of the visible REN from the Rules REN table (plain single-line clears, no B2B / PC).
    pub table_attack: u32,
}

thread_local! {
    static VIS_SEARCH: RefCell<RenSearch> = RefCell::new(RenSearch::new());
}

/// Attack of `len` consecutive plain single-line clears starting at the current combo counter `ren`
/// (`ren` = combo before the next lock, -1 = none), from the Rules attack / REN table.
pub fn ren_table_attack(ren: i32, len: u32) -> u32 {
    if len == 0 { return 0; }
    let r = crate::rules::rules();
    let base = r.attack_plain[1];
    let start = (ren + 1).max(0) as usize;
    (0..len as usize).fold(0u32, |a, k| a.saturating_add(base).saturating_add(r.ren_bonus_at(start + k)))
}

/// Longest REN the visible pieces can continue, and the attack of that best line.
/// Visible pieces are `cur` followed by the first `PREVIEWS` pieces of `queue`; `hold` may be used.
pub fn visible_ren(board: &Board, cur: Piece, queue: &[Piece], hold: Option<Piece>, b2b: bool, ren: i32) -> (u8, u32) {
    let n = 1 + queue.len().min(PREVIEWS);
    let mut seq = [Piece::I; 1 + PREVIEWS];
    seq[0] = cur;
    for (i, p) in queue.iter().take(PREVIEWS).enumerate() { seq[i + 1] = *p; }
    VIS_SEARCH.with(|s| {
        let mut s = s.borrow_mut();
        s.clear();
        let (clears, attack) = s.window_value(board, &seq[..n], hold, b2b, ren);
        (clears, attack as u32)
    })
}

/// All max-REN numbers for one position.
///
/// * `bag_left` = bitmask (bit = `Piece as u8`) of the kinds still in the current 7-bag after the visible
///   queue; 0 = the next unseen piece starts a fresh bag. Never reads the hidden bag.
/// * `samples` = deterministic rollout count for the expected value (0 -> (0, 0)).
pub fn ren_feat(board: &Board, cur: Piece, queue: &[Piece], hold: Option<Piece>, ren: i32, b2b: bool,
                bag_left: u8, samples: usize) -> RenInfo {
    let (vis_len, vis_attack) = visible_ren(board, cur, queue, hold, b2b, ren);
    let q = &queue[..queue.len().min(PREVIEWS)];
    let (exp_len, exp_attack) = ren_expect_det(board, cur, q, hold, ren, b2b, bag_left, samples);
    RenInfo { vis_len, vis_attack, exp_len, exp_attack, table_attack: ren_table_attack(ren, vis_len as u32) }
}

/// Max-REN numbers of a player position. Uses only public information: `bag_left_kinds(p)` (the kinds left
/// in the current bag), never `p.bag`.
pub fn ren_feat_player(p: &PlayerState) -> RenInfo {
    ren_feat(&p.board, p.current, &p.queue, p.hold, p.ren, p.b2b, bag_left_kinds(p), EXP_SAMPLES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::piece::Piece;

    fn four_wide_six() -> Board { Board::from_strings(&["###....###"; 6]) }
    fn three_wide_one() -> Board { Board::from_strings(&["###...####"]) }

    #[test]
    fn four_wide_well_six_fuel() {
        let b = four_wide_six();
        // current + 5 previews are all I: six horizontal I placements clear the six fuel rows
        let info = ren_feat(&b, Piece::I, &[Piece::I; 5], None, -1, false, 0, EXP_SAMPLES);
        assert_eq!(info.vis_len, 6);
        // last clear empties the board (PC attack 10): 0+0+1+1+2 + 10 = 14
        assert_eq!(info.vis_attack, 14);
        // Rules REN table alone for six single clears from no combo: 0+0+1+1+2+2 = 6
        assert_eq!(ren_table_attack(-1, 6), 6);
        assert_eq!(info.table_attack, 6);
        // after the six clears the board is empty, so no further clear is possible in any rollout
        assert!((info.exp_len - 6.0).abs() < 1e-6);
        assert!((info.exp_attack - 14.0).abs() < 1e-6);
        // non-I pieces cannot clear a 4-wide well
        let none = ren_feat(&b, Piece::T, &[Piece::T; 5], None, -1, false, 0, EXP_SAMPLES);
        assert_eq!(none.vis_len, 0);
        assert_eq!(none.exp_len, 0.0);
        // but the hold slot makes the first I reachable from a T current piece (consumes the T and one queue I)
        let held = ren_feat(&b, Piece::T, &[Piece::I; 5], None, -1, false, 0, EXP_SAMPLES);
        assert_eq!(held.vis_len, 5);
    }

    #[test]
    fn empty_board() {
        let b = Board::default();
        let info = ren_feat(&b, Piece::T, &[Piece::I, Piece::L, Piece::J, Piece::S, Piece::Z], None, -1, false, 0, EXP_SAMPLES);
        assert_eq!(info.vis_len, 0);
        assert_eq!(info.vis_attack, 0);
        assert_eq!(info.exp_len, 0.0);
        assert_eq!(info.exp_attack, 0.0);
        assert_eq!(info.table_attack, 0);
    }

    #[test]
    fn three_wide_well() {
        let b = three_wide_one();
        // T horizontal fills the 3 empty cells of the row: one clear (it leaves its top cell above)
        let t = ren_feat(&b, Piece::T, &[Piece::T; 5], None, -1, false, 0, EXP_SAMPLES);
        assert_eq!(t.vis_len, 1);
        assert!(t.exp_len >= 1.0);
        assert_eq!(t.vis_attack, 0); // first single clear, no REN bonus yet
        // L and J also clear the 3-wide well; in a 4-wide well only I can
        for p in [Piece::L, Piece::J] {
            let info = ren_feat(&b, p, &[], None, -1, false, 0, EXP_SAMPLES);
            assert_eq!(info.vis_len, 1, "{p:?}");
            let wide = ren_feat(&four_wide_six(), p, &[], None, -1, false, 0, EXP_SAMPLES);
            assert_eq!(wide.vis_len, 0, "{p:?}");
        }
    }

    #[test]
    fn deterministic_and_bag_kinds() {
        let b = three_wide_one();
        let a = ren_feat(&b, Piece::T, &[Piece::L, Piece::J, Piece::I, Piece::T, Piece::S], None, -1, false, 0b101_0101, EXP_SAMPLES);
        let c = ren_feat(&b, Piece::T, &[Piece::L, Piece::J, Piece::I, Piece::T, Piece::S], None, -1, false, 0b101_0101, EXP_SAMPLES);
        assert_eq!(a, c);
        // the helper takes the bag kinds from PlayerState::seen (public), not the hidden bag
        let mut p = PlayerState::new(7, 5);
        p.board = b;
        p.current = Piece::T;
        p.queue = vec![Piece::L, Piece::J, Piece::I, Piece::T, Piece::S];
        p.hold = None;
        p.ren = -1;
        p.b2b = false;
        let got = ren_feat_player(&p);
        let want = ren_feat(&p.board, p.current, &p.queue, p.hold, p.ren, p.b2b, bag_left_kinds(&p), EXP_SAMPLES);
        assert_eq!(got, want);
    }

    #[test]
    fn rules_table_attack() {
        // default table: [0,0,1,1,2,2,3,3,4,4,4,4,4,5], plain single base 0
        assert_eq!(ren_table_attack(-1, 0), 0);
        assert_eq!(ren_table_attack(-1, 1), 0);
        assert_eq!(ren_table_attack(-1, 2), 0);
        assert_eq!(ren_table_attack(-1, 3), 1);
        assert_eq!(ren_table_attack(-1, 6), 6);
        // starting with a running combo of 2: next clears are ren 3, 4, 5 -> 1 + 2 + 2
        assert_eq!(ren_table_attack(2, 3), 5);
    }
}
