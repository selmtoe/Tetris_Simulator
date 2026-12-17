//! Net inputs for the AlphaZero-style chooser (AZ-PREP-TASKS P3-1, AZ-DESIGN.md).
//!
//! Two parts, so the net can compute the position once and every candidate cheaply:
//! - `encode_state`: both players (board planes, column summary, pieces, B2B/REN, garbage by time to confirm, speed),
//!   the match clock and the values the rule tools computed (`Tools`). Same layout for "me" and "opponent" blocks.
//! - `encode_cand`: one candidate (mode, the move's time / lines / attack, the board after the visible queue is placed,
//!   forecast rise included, as planes + column summary; wait kind / waited time / the opponent's forecast attack while
//!   waiting at the end).
//!
//! The layout is versioned (`ENCODE_VERSION`); the net's weight file stores the version and the sizes and refuses to
//! load on a mismatch. Fields of later tools (perfect-clear finder, 10 s forecast) exist from v1 on and are zero until
//! those tools run, so adding them does not change the layout.
use crate::board::Board;
use crate::game::{bag_left_kinds, PlayerState};
use crate::piece::Piece;

/// 5 (2026-12-17, P1): `CandMode::Pc` (perfect-clear candidates), `Tools.ren_filled` (skip the max-REN tool when
/// the caller already filled it), and `opp_burst` filled from `ren_feat_player(opp).exp_attack` when left zero.
pub const ENCODE_VERSION: u32 = 5;

/// Board rows given to the net (rows above are empty in any live position; the spawn zone is row 20..21).
pub const ROWS: usize = 24;
pub const COLS: usize = 10;
pub const PLANE: usize = ROWS * COLS;
/// Column summary per column: height, holes under the top, depth below both neighbours (well depth).
pub const COL_FEATS: usize = 3;
pub const COLSUM: usize = COLS * COL_FEATS;
/// Garbage buckets by time until it confirms: confirmed (pending), <250 ms, <500 ms, <1000 ms, later.
pub const GARBAGE_BUCKETS: usize = 5;
/// Seconds of the coarse attack forecast (V1 tool; zero until it runs): mean and top-10 % per second.
pub const FC10_SECS: usize = 10;

/// One player's block after its board plane and column summary.
/// The first incoming packets one by one: (lines, ms to confirm / 1000).
pub const PACKETS: usize = 3;
pub const SIDE_SCALARS: usize = 7 /* current */ + 8 /* hold, incl. none */ + 5 * 7 /* queue */ + 7 /* bag left */
    + 1 /* b2b */ + 1 /* ren */ + GARBAGE_BUCKETS + 2 * PACKETS + 1 /* piece time */ + 1 /* height max */ + 1 /* hollows */
    + 11 /* hole column of the top garbage row, incl. none */ + 1 /* garbage rows standing */
    + 1 /* ms until it can lock again (clear delay) */ + 1 /* in its clear delay */ + 1 /* ms since its last lock */;
pub const SIDE: usize = PLANE + COLSUM + SIDE_SCALARS;

/// Values the rule tools computed for this position (all optional tools default to zero).
#[derive(Clone, Debug, Default)]
pub struct Tools {
    /// precise forecast: lines the opponent is expected to land on us within 2.5 s (after cancels), and how many
    /// of them confirm before our next lock could cancel them
    pub fc_lines: f32, pub fc_early: f32,
    /// coarse 10 s forecast (V1): per second, mean and top-10 % of the opponent's sent lines
    pub fc10_mean: [f32; FC10_SECS], pub fc10_top: [f32; FC10_SECS],
    /// opponent's largest immediate REN burst (lines it could send at once from its board)
    pub opp_burst: f32,
    /// max-REN tool, both sides: REN length reachable with the visible pieces, and its expectation over the bag
    /// (zero arrays are filled by `encode_state` from `renfeat`; a caller may precompute and pass them)
    pub ren_vis: [f32; 2], pub ren_exp: [f32; 2],
    /// perfect-clear finder (V1): a PC finishing before the forecast garbage lands exists, and its pieces needed
    pub pc_ok: bool, pub pc_pieces: f32,
    /// current switch mode one-hot (Normal, Stack, Ren) and pieces stacked so far
    pub mode: u8, pub stacked: f32,
    /// the REN well column of the current / last stack, plus one (0 = none)
    pub well1: u8,
    /// woken-turn block (WAIT-THEORY 8, 9): all zero at a normal turn
    pub wake: WakeFeat,
    /// true when the caller already populated ren_vis / ren_exp / opp_burst (not encoded)
    pub ren_filled: bool,
}

/// A turn at which a waiting piece was woken: why, and the falling piece's state on its route (`stall-algo` PieceNow).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WakeFeat {
    pub woken: bool, pub opp_locked: bool, pub opp_rose: bool, pub confirmed: bool,
    pub x: i8, pub y: i8, pub rot: u8,
    /// last successful input: 0 none / move, 1 rotation, 2 fifth-kick rotation
    pub last: u8,
    pub lock_timer_ms: f32, pub resets: u8, pub lowest: i8, pub gravity_left_frames: u16,
    /// frames until the next input is allowed
    pub input_wait_frames: u8,
    pub used_hold: bool,
}
pub const WAKE: usize = 4 /* flags */ + 2 /* x, y */ + 4 /* rot */ + 2 /* last */ + 6 /* lock timer, resets, lowest, gravity, input wait, used hold */;

pub const TOOLS: usize = 2 + 2 * FC10_SECS + 1 + 4 + 2 + 3 + 1 + 11 + WAKE;
pub const GLOBAL: usize = 1 /* match time */ + 1 /* speed ratio */;
pub const STATE: usize = 2 * SIDE + TOOLS + GLOBAL;

/// Candidate modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandMode { Normal = 0, StartStack = 1, Stack = 2, Fire = 3, Ren = 4, Abort = 5, Pc = 6 }
pub const CAND_MODES: usize = 7;

/// Wait candidates by deadline (WAIT-THEORY 5): the plain move, the longest stall, just before one of own garbage
/// packets confirms, just before the opponent's clear delay ends, just before the time cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitKind { None = 0, Max = 1, BeforeConfirm = 2, BeforeOppClear = 3, BeforeCap = 4 }
pub const WAIT_KINDS: usize = 5;

/// What the candidate generator knows about one candidate.
#[derive(Clone, Debug)]
pub struct CandInfo {
    pub mode: CandMode,
    pub hold: bool,
    /// time from the decision to the lock (a plain move: inputs + soft drop; a wait: lt - now), lines cleared,
    /// attack sent (before cancels)
    pub time_ms: u32, pub lines: u8, pub attack: u32,
    /// the board after the visible queue is placed by the candidate's line, forecast rise included
    /// (for a wait candidate the known garbage that confirms/rises until each wait lock is included)
    pub after: Board,
    /// pieces of that line, and the garbage rows that rose into `after`
    pub line_len: u8, pub rose: u8,
    /// the line tops out (the rising garbage pushes the stack out)
    pub dies: bool,
    /// the line's search value (rule eval, for the net to use or ignore), scaled to roughly unit range by the caller
    pub search_value: f32,
    /// wait deadline kind (None = plain move); ms from the decision to t_b (from then on the wait can no longer be
    /// woken; 0 for a plain move); own garbage lines confirming by the lock (lock + clear delay if it clears; plain
    /// moves too); the opponent's forecast gross attack (lines) locking in (now, lock]
    pub wait: WaitKind, pub tb_ms: u32, pub confirm_by_lock: u32, pub opp_wait_attack: f32,
    /// what playing this candidate does when it is a wait (not encoded): the plan given to `match_run`
    pub plan: Option<crate::game::WaitPlan>,
}

pub const CAND: usize = CAND_MODES + 1 /* hold */ + 1 /* time */ + 5 /* lines one-hot */ + 1 /* attack */
    + PLANE + COLSUM + 4 /* line len, rose, dies, search value */ + 2 /* height max, hollows */
    + WAIT_KINDS + 3 /* t_b ms, own garbage confirming by the lock, opponent forecast attack until the lock */;

fn plane(b: &Board, out: &mut Vec<f32>) {
    for y in 0..ROWS as i32 { for x in 0..COLS as i32 { out.push(if b.occupied(x, y) { 1.0 } else { 0.0 }); } }
}

fn colsum(b: &Board, out: &mut Vec<f32>) {
    let h = b.heights();
    for x in 0..COLS {
        let holes = (0..h[x]).filter(|&y| !b.occupied(x as i32, y)).count();
        let l = if x == 0 { 40 } else { h[x - 1] };
        let r = if x == COLS - 1 { 40 } else { h[x + 1] };
        let well = (l.min(r) - h[x]).max(0);
        out.push(h[x] as f32 / 20.0); out.push(holes as f32 / 10.0); out.push(well.min(20) as f32 / 10.0);
    }
}

fn onehot(i: Option<usize>, n: usize, out: &mut Vec<f32>) { for k in 0..n { out.push(if Some(k) == i { 1.0 } else { 0.0 }); } }

/// Average operation time per piece (no line-clear delay, so a running REN does not look like slow play).
fn avg_piece_ms(p: &PlayerState) -> f32 {
    if p.last_base_ms.is_empty() { return 250.0; }
    p.last_base_ms.iter().map(|&x| x.max(50)).sum::<u32>() as f32 / p.last_base_ms.len() as f32
}

/// Hole column of the highest risen garbage row still on the board (None = no garbage row).
fn top_garbage_hole(p: &PlayerState) -> Option<usize> {
    let y = (0..40).rev().find(|&y| (p.gmask >> y) & 1 == 1)?;
    let row = p.board.rows[y];
    (0..COLS).find(|&x| (row >> x) & 1 == 0)
}

fn side(p: &PlayerState, now: u32, out: &mut Vec<f32>) {
    plane(&p.board, out);
    colsum(&p.board, out);
    onehot(Some(p.current as usize), 7, out);
    onehot(Some(p.hold.map_or(7, |h| h as usize)), 8, out);
    for i in 0..5 { onehot(p.queue.get(i).map(|&q: &Piece| q as usize), 7, out); }
    let bag = bag_left_kinds(p);
    for k in 0..7 { out.push(((bag >> k) & 1) as f32); }
    out.push(p.b2b as u8 as f32);
    out.push((p.ren + 1).clamp(0, 20) as f32 / 10.0);
    // garbage already due (confirm_at <= now) counts as confirmed (it confirms at the next lock; WAIT-THEORY 8)
    let mut g = [0f32; GARBAGE_BUCKETS];
    g[0] = p.pending as f32;
    for inc in &p.incoming {
        if inc.confirm_at <= now { g[0] += inc.lines as f32; continue; }
        let dt = inc.confirm_at - now;
        let b = if dt < 250 { 1 } else if dt < 500 { 2 } else if dt < 1000 { 3 } else { 4 };
        g[b] += inc.lines as f32;
    }
    for x in g { out.push(x / 10.0); }
    let mut inc: Vec<_> = p.incoming.iter().filter(|g| g.confirm_at > now).collect();
    inc.sort_by_key(|g| g.confirm_at);
    for k in 0..PACKETS {
        match inc.get(k) {
            Some(g) => { out.push(g.lines as f32 / 10.0); out.push(g.confirm_at.saturating_sub(now) as f32 / 1000.0); }
            None => { out.push(0.0); out.push(0.0); }
        }
    }
    out.push(avg_piece_ms(p) / 500.0);
    out.push(p.board.height_max() as f32 / 20.0);
    out.push(crate::features::hollows(&p.board) as f32 / 10.0);
    onehot(Some(top_garbage_hole(p).unwrap_or(10)), 11, out);
    out.push((p.gmask & ((1u64 << 40) - 1)).count_ones() as f32 / 10.0);
    let can_lock_at = p.clear_end.unwrap_or(p.ready_at);
    out.push(can_lock_at.saturating_sub(now).min(2000) as f32 / 1000.0);
    out.push(p.clear_end.map_or(0.0, |c| (c > now) as u8 as f32));
    out.push(now.saturating_sub(p.last_lock).min(5000) as f32 / 1000.0);
}

/// Max-REN tool slots for both players (`renfeat`): ([visible REN lengths], [expected REN lengths]), plus the
/// opponent's expected REN burst attack (the same numbers, computed with exactly one `ren_feat_player` call per side).
pub fn ren_tools_full(me: &PlayerState, opp: &PlayerState) -> ([f32; 2], [f32; 2], f32) {
    let a = crate::renfeat::ren_feat_player(me);
    let b = crate::renfeat::ren_feat_player(opp);
    ([a.vis_len as f32, b.vis_len as f32], [a.exp_len, b.exp_len], b.exp_attack)
}

/// Max-REN tool slots for both players (`renfeat`): ([visible REN lengths], [expected REN lengths]).
pub fn ren_tools(me: &PlayerState, opp: &PlayerState) -> ([f32; 2], [f32; 2]) {
    let (v, e, _) = ren_tools_full(me, opp);
    (v, e)
}

/// The position from `me`'s side. Appends exactly `STATE` values.
pub fn encode_state(me: &PlayerState, opp: &PlayerState, now: u32, t: &Tools, out: &mut Vec<f32>) {
    let n0 = out.len();
    side(me, now, out);
    side(opp, now, out);
    out.push(t.fc_lines / 10.0); out.push(t.fc_early / 10.0);
    for x in t.fc10_mean { out.push(x / 10.0); }
    for x in t.fc10_top { out.push(x / 10.0); }
    // max-REN tool: compute both sides from the positions once unless the caller already filled the slots;
    // `opp_burst` falls back to the opponent's expected REN burst attack from the same `renfeat` call
    let mut opp_burst = t.opp_burst;
    let (ren_vis, ren_exp) = if !t.ren_filled && t.ren_vis == [0.0; 2] && t.ren_exp == [0.0; 2] {
        let (cv, ce, burst) = ren_tools_full(me, opp);
        if opp_burst == 0.0 { opp_burst = burst; }
        (cv, ce)
    } else { (t.ren_vis, t.ren_exp) };
    out.push(opp_burst / 10.0);
    for x in ren_vis { out.push(x / 10.0); }
    for x in ren_exp { out.push(x / 10.0); }
    out.push(t.pc_ok as u8 as f32); out.push(t.pc_pieces / 10.0);
    onehot(Some(t.mode.min(2) as usize), 3, out);
    out.push(t.stacked / 20.0);
    onehot(Some(if (1..=10).contains(&t.well1) { t.well1 as usize - 1 } else { 10 }), 11, out);
    let w = &t.wake;
    for b in [w.woken, w.opp_locked, w.opp_rose, w.confirmed] { out.push(b as u8 as f32); }
    out.push(w.x as f32 / 10.0); out.push(w.y as f32 / 20.0);
    onehot(if w.woken { Some(w.rot as usize & 3) } else { None }, 4, out);
    onehot(if w.woken && w.last > 0 { Some(w.last.min(2) as usize - 1) } else { None }, 2, out);
    out.push(w.lock_timer_ms / 500.0);
    out.push(w.resets as f32 / 15.0); out.push(w.lowest as f32 / 20.0);
    out.push(w.gravity_left_frames as f32 / 36.0); out.push(w.input_wait_frames as f32 / 3.0);
    out.push(w.used_hold as u8 as f32);
    out.push(now as f32 / 180_000.0);
    out.push((avg_piece_ms(opp) / avg_piece_ms(me).max(1.0)).clamp(0.25, 4.0));
    debug_assert_eq!(out.len() - n0, STATE);
}

/// One candidate. Appends exactly `CAND` values.
pub fn encode_cand(c: &CandInfo, out: &mut Vec<f32>) {
    let n0 = out.len();
    onehot(Some(c.mode as usize), CAND_MODES, out);
    out.push(c.hold as u8 as f32);
    out.push(c.time_ms as f32 / 1000.0);
    onehot(Some(c.lines.min(4) as usize), 5, out);
    out.push(c.attack as f32 / 10.0);
    plane(&c.after, out);
    colsum(&c.after, out);
    out.push(c.line_len as f32 / 10.0); out.push(c.rose as f32 / 10.0); out.push(c.dies as u8 as f32); out.push(c.search_value.clamp(-5.0, 5.0));
    out.push(c.after.height_max() as f32 / 20.0);
    out.push(crate::features::hollows(&c.after) as f32 / 10.0);
    onehot(Some(c.wait as usize), WAIT_KINDS, out);
    out.push(c.tb_ms.min(5000) as f32 / 1000.0);
    out.push(c.confirm_by_lock as f32 / 10.0);
    out.push(c.opp_wait_attack / 10.0);
    debug_assert_eq!(out.len() - n0, CAND);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Incoming;

    #[test]
    fn sizes_and_content() {
        let mut me = PlayerState::new(5, 5);
        let opp = PlayerState::new(6, 5);
        me.board = Board::from_strings(&["....######", "#.########"]);
        me.pending = 3;
        me.incoming.push(Incoming { lines: 4, confirm_at: 1300 });
        me.incoming.push(Incoming { lines: 2, confirm_at: 1100 });
        me.gmask = 0b1; // row 0 is a garbage row: hole at x = 1
        let mut v = Vec::new();
        encode_state(&me, &opp, 1000, &Tools::default(), &mut v);
        assert_eq!(v.len(), STATE);
        // the board plane: row 0 = "#.########" (x = 1 empty), row 1 = "....######"
        assert_eq!(&v[0..10], &[1., 0., 1., 1., 1., 1., 1., 1., 1., 1.]);
        assert_eq!(&v[10..20], &[0., 0., 0., 0., 1., 1., 1., 1., 1., 1.]);
        // garbage buckets: pending 3, <250 ms 2 (1100), <500 ms 4 (1300)
        let g0 = PLANE + COLSUM + 7 + 8 + 35 + 7 + 2;
        assert_eq!(&v[g0..g0 + GARBAGE_BUCKETS], &[0.3, 0.2, 0.4, 0.0, 0.0]);
        // packets in confirm order: (2 lines, 0.1 s), (4 lines, 0.3 s)
        let p0 = g0 + GARBAGE_BUCKETS;
        assert!((v[p0] - 0.2).abs() < 1e-6 && (v[p0 + 1] - 0.1).abs() < 1e-6 && (v[p0 + 2] - 0.4).abs() < 1e-6);
        // top garbage hole one-hot at x = 1
        let h0 = p0 + 2 * PACKETS + 3;
        assert_eq!(v[h0 + 1], 1.0);
        assert_eq!(v[h0..h0 + 11].iter().sum::<f32>(), 1.0);
        // determinism
        let mut w = Vec::new();
        encode_state(&me, &opp, 1000, &Tools::default(), &mut w);
        assert_eq!(v, w);
        let c = CandInfo { mode: CandMode::Fire, hold: true, time_ms: 300, lines: 1, attack: 2, after: me.board, line_len: 6, rose: 0, dies: false, search_value: 0.5,
                           wait: WaitKind::Max, tb_ms: 1200, confirm_by_lock: 0, opp_wait_attack: 3.0, plan: None };
        let mut cv = Vec::new();
        encode_cand(&c, &mut cv);
        assert_eq!(cv.len(), CAND);
        assert_eq!(cv[CandMode::Fire as usize], 1.0);
        let w0 = CAND - (WAIT_KINDS + 3);
        assert_eq!(&cv[w0..w0 + WAIT_KINDS], &[0.0, 1.0, 0.0, 0.0, 0.0]);
        assert!((cv[w0 + WAIT_KINDS] - 1.2).abs() < 1e-6);
        assert!((cv[w0 + WAIT_KINDS + 2] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn layout_sizes_and_pc_mode() {
        assert_eq!((ROWS, COLS, PLANE, COL_FEATS, COLSUM), (24, 10, 240, 3, 30));
        assert_eq!((SIDE_SCALARS, SIDE, WAKE, TOOLS, GLOBAL), (88, 358, 18, 62, 2));
        assert_eq!((STATE, CAND_MODES, WAIT_KINDS, CAND), (780, 7, 5, 299));
        assert_eq!(CandMode::Pc as usize, 6);
        let c = CandInfo { mode: CandMode::Pc, hold: false, time_ms: 50, lines: 0, attack: 0, after: Board::default(), line_len: 1, rose: 0, dies: false, search_value: 0.0,
                           wait: WaitKind::None, tb_ms: 0, confirm_by_lock: 0, opp_wait_attack: 0.0, plan: None };
        let mut cv = Vec::new();
        encode_cand(&c, &mut cv);
        assert_eq!(cv.len(), CAND);
        assert_eq!(&cv[..CAND_MODES], &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn ren_filled_skips_recomputation_and_opp_burst_is_filled() {
        // a 4-wide well with six I pieces: visible REN 6, expected REN 6, expected attack 14 (PC on the last clear)
        let me = PlayerState::new(5, 5);
        let mut opp = PlayerState::new(6, 5);
        opp.board = Board::from_strings(&["###....###"; 6]);
        opp.current = Piece::I;
        opp.queue = vec![Piece::I; 5];
        opp.seen = vec![Piece::I; 6];
        let burst_off = 2 * SIDE + 2 + 2 * FC10_SECS;
        let ren_off = burst_off + 1;
        let want = crate::renfeat::ren_feat_player(&opp);
        assert_eq!(want.vis_len, 6);
        assert!((want.exp_attack - 14.0).abs() < 1e-6);
        let mut v = Vec::new();
        encode_state(&me, &opp, 1000, &Tools::default(), &mut v);
        assert_eq!(v.len(), STATE);
        assert!((v[burst_off] - 1.4).abs() < 1e-6, "opp_burst {}", v[burst_off]);
        assert!((v[ren_off + 1] - 0.6).abs() < 1e-6, "opp vis {}", v[ren_off + 1]);
        // ren_filled: caller-provided slots are used verbatim and nothing is recomputed (opp_burst stays 0)
        let t = Tools { ren_vis: [1.0, 0.0], ren_exp: [2.0, 0.0], ren_filled: true, ..Default::default() };
        let mut w = Vec::new();
        encode_state(&me, &opp, 1000, &t, &mut w);
        assert_eq!(w.len(), STATE);
        assert_eq!(w[burst_off], 0.0);
        assert_eq!(&w[ren_off..ren_off + 4], &[0.1, 0.0, 0.2, 0.0]);
        // an explicit opp_burst is kept even when the REN slots are computed
        let t2 = Tools { opp_burst: 7.0, ..Default::default() };
        let mut u = Vec::new();
        encode_state(&me, &opp, 1000, &t2, &mut u);
        assert!((u[burst_off] - 0.7).abs() < 1e-6);
        assert!((u[ren_off + 1] - 0.6).abs() < 1e-6);
    }

    #[test]
    fn ren_slots_filled_for_both_players() {
        let mut me = PlayerState::new(5, 5);
        me.board = Board::from_strings(&["###....###"; 6]);
        me.current = Piece::I;
        me.queue = vec![Piece::I; 5];
        me.seen = vec![Piece::I; 6];
        let opp = PlayerState::new(6, 5); // empty board: no REN
        let mut v = Vec::new();
        encode_state(&me, &opp, 1000, &Tools::default(), &mut v);
        let off = 2 * SIDE + 2 + 2 * FC10_SECS + 1;
        // me: visible 6, expected 6; opp: 0, 0 (all scaled by /10)
        assert!((v[off] - 0.6).abs() < 1e-6, "me vis {}", v[off]);
        assert!((v[off + 1] - 0.0).abs() < 1e-6, "opp vis {}", v[off + 1]);
        assert!((v[off + 2] - 0.6).abs() < 1e-6, "me exp {}", v[off + 2]);
        assert!((v[off + 3] - 0.0).abs() < 1e-6, "opp exp {}", v[off + 3]);
    }
}
