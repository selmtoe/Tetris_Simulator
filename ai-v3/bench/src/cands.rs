//! Candidate list for the chooser net (AZ-PREP-TASKS P2-3, V0 part: Normal moves).
//!
//! From a finished Normal search tree: the top `k` root moves by search value, plus diversity slots (the best move
//! of every (uses hold, places a T) group not yet in the list), each with what `encode::encode_cand` needs: the
//! board at the end of the move's best line over the visible pieces with the garbage of the CancelPlan rising in
//! as it falls due. Order is deterministic: value descending, ties by the move's placement key.
//! Mode candidates (start stacking / fire / abort) are added by the switch (they come from the other searches).
use v3core::ccsearch::{advance_board, root_from_view, CancelPlan, CcSearch, StackPlan};
use v3core::board::Board;
use v3core::encode::{CandInfo, CandMode, WaitKind};
use v3core::game::{Incoming, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::Piece;

/// Default candidate list size per search and the value scale used by the chooser net.
pub const CAND_K: usize = 8;
pub const CAND_SCALE: f32 = 600.0;
/// Mode-appropriate search-value scales for the chooser net (values stay roughly in [-5, 5]).
pub const CAND_STACK_SCALE: f32 = 1800.0;
pub const CAND_REN_SCALE: f32 = 10.0;

fn key(m: &Move) -> (u8, u8, i8, i8, u8, bool) { (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.hold) }

/// Replay a candidate line with absolute times (WAIT-THEORY 9): the first move locks at absolute time `lt`, later
/// moves at their own `time_ms` after the previous lock (+ clear delay). Known pending/incoming garbage confirms at
/// each lock (and at the end of a clearing lock's delay), the move's attack cancels pending first, then unconfirmed
/// incoming (earliest confirm first). Confirmed garbage rises right after its lock (after the clear delay if it
/// cleared) as rows with one open column (the top garbage row's hole, else column 0; full rows would be cleared
/// by the next `place`), and the later moves of the line are placed that many rows higher. The replay stops at the
/// first later move that no longer fits or locks out. Returns (board, moves placed, rows risen, dies), where dies =
/// the first move locks out or its rise tops out.
pub(crate) fn replay_line_waited(me: &PlayerState, moves: &[Move], lt: u32) -> (Board, u8, u8, bool) {
    let rules = v3core::rules::rules();
    let mut board = me.board;
    let (mut b2b, mut ren) = (me.b2b, me.ren);
    let mut pending = me.pending;
    let mut incoming: Vec<Incoming> = me.incoming.iter().copied().filter(|g| g.lines > 0).collect();
    incoming.sort_by_key(|g| g.confirm_at);
    let hole = {
        let top = (0..40).rev().find(|&y| (me.gmask >> y) & 1 == 1);
        top.and_then(|y| (0..10).find(|&x| (me.board.rows[y] >> x) & 1 == 0)).unwrap_or(0) as u8
    };
    let mut ready = me.ready_at;
    let (mut shift, mut rose_total, mut placed) = (0i32, 0u32, 0u8);
    for (i, mv) in moves.iter().enumerate() {
        let t_lock = if i == 0 { lt } else { ready.saturating_add(mv.time_ms) };
        let y = mv.pl.y as i32 + shift;
        let pl = v3core::board::Placement { y: y as i8, ..mv.pl };
        if i > 0 && (!board.fits(pl.piece, pl.rot, pl.x as i32, y) || v3core::rules::lock_out(&pl)) { break; }
        if i == 0 && v3core::rules::lock_out(&pl) { return (board, 0, 0, true); }
        let mut add = 0u32;
        incoming.retain(|g| if g.confirm_at <= t_lock { add += g.lines; false } else { true });
        pending = pending.saturating_add(add);
        let lines = board.place(pl.piece, pl.rot, pl.x as i32, y);
        placed += 1;
        let info = v3core::rules::score_lock(lines, pl.spin, &board, &mut b2b, &mut ren);
        let mut a = info.attack;
        let c = a.min(pending); pending -= c; a -= c;
        if a > 0 {
            for g in incoming.iter_mut() { if a == 0 { break; } let c = g.lines.min(a); g.lines -= c; a -= c; }
            incoming.retain(|g| g.lines > 0);
        }
        let t_rise = t_lock.saturating_add(if lines > 0 { rules.line_clear_ms } else { 0 });
        if lines > 0 {
            let mut add2 = 0u32;
            incoming.retain(|g| if g.confirm_at <= t_rise { add2 += g.lines; false } else { true });
            pending = pending.saturating_add(add2);
        }
        if pending > 0 {
            let n = pending.min(40) as usize;
            let alive = board.rise(&vec![hole; n]);
            rose_total += pending; shift += n as i32; pending = 0;
            if !alive { return (board, placed, rose_total.min(255) as u8, i == 0); }
        }
        ready = t_rise;
    }
    (board, placed, rose_total.min(255) as u8, false)
}

fn info_from_parts(s: &CcSearch, cp: Option<&CancelPlan>, mv: &Move, val: i32, atk: i32, after1: &v3core::board::Board, mode: CandMode, scale: f32) -> (Move, CandInfo) {
    // V3_CAND_EQ=1 (default ON; V3_CAND_EQ=0 disables, adversarial review note 6): extend every candidate's line to
    // the visible queue length with the rule eval's best placement per piece, so all candidate boards describe the
    // same number of placed pieces (otherwise lower-ranked candidates have much shorter lines).
    let line = if v3core::cfg::var("V3_CAND_EQ").map_or(true, |x| x != "0") {
        s.pv_line_filled(mv, cp, s.root().queue.len().min(u8::MAX as usize) as u8)
    } else { s.pv_line(mv, cp) };
    let (after, line_len, rose, alive) = line.unwrap_or((*after1, 1, 0, true));
    let lines = { let mut b = s.root().board; b.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32) as u8 };
    (*mv, CandInfo { mode, hold: mv.hold, time_ms: mv.time_ms, lines, attack: atk.max(0) as u32,
                     after, line_len, rose, dies: !alive, search_value: val as f32 / scale,
                     wait: WaitKind::None, tb_ms: 0, confirm_by_lock: 0, opp_wait_attack: 0.0, plan: None })
}

/// Root candidates of any search (Normal or Stack with its StackPlan), best value first, ties by the
/// placement key. `diversity` adds the best move of every (uses hold, places a T) group not yet present.
/// Mode is copied into every `CandInfo`.
pub fn search_cands(s: &CcSearch, cp: Option<&CancelPlan>, k: usize, scale: f32, mode: CandMode, diversity: bool) -> Vec<(Move, CandInfo)> {
    let mut all = s.candidates();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(key(&a.0).cmp(&key(&b.0))));
    let mut pick: Vec<usize> = (0..all.len().min(k)).collect();
    if diversity {
        let root_board = s.root().board;
        let group = |m: &Move| {
            let mut b = root_board;
            let clears = b.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) > 0;
            (m.hold, m.pl.piece == Piece::T, clears)
        };
        let mut seen: Vec<(bool, bool, bool)> = pick.iter().map(|&i| group(&all[i].0)).collect();
        for (i, c) in all.iter().enumerate().skip(k) {
            let g = group(&c.0);
            if !seen.contains(&g) { seen.push(g); pick.push(i); }
        }
    }
    let mut out = Vec::with_capacity(pick.len());
    for i in pick {
        let (mv, val, _spike, atk, after1) = &all[i];
        out.push(info_from_parts(s, cp, mv, *val, *atk, after1, mode, scale));
    }
    out
}

/// Normal candidates from a finished search rooted at `v` (`s.root()` = `v`). `elapsed_slots` is how many of
/// our locks after `v` the candidate evaluation starts (0 = the search root). When `cp` is None the garbage
/// schedule is built here with `switch::build_cancel_plan_at(v, elapsed_slots)`, so the candidate boards rise
/// and cancel garbage exactly like the search does.
/// `scale` divides the search values into roughly unit range for the net (e.g. the eval's k = 600).
pub fn normal_cands(v: &View, elapsed_slots: u8, s: &CcSearch, cp: Option<&CancelPlan>, k: usize, scale: f32) -> Vec<(Move, CandInfo)> {
    let owned = if cp.is_none() { Some(crate::switch::build_cancel_plan_at(v, elapsed_slots)) } else { None };
    let mut out = search_cands(s, cp.or(owned.as_ref()), k, scale, CandMode::Normal, true);
    out
}

/// Candidate info for one root move of a finished search (None when the move is not a live root edge).
pub fn cand_for_move(s: &CcSearch, cp: Option<&CancelPlan>, mv: &Move, mode: CandMode, scale: f32) -> Option<(Move, CandInfo)> {
    let all = s.candidates();
    let (_, val, _spike, atk, after1) = all.iter().find(|c| c.0 == *mv)?;
    Some(info_from_parts(s, cp, mv, *val, *atk, after1, mode, scale))
}

/// Candidate info for a move not taken from a search tree: one step from `v`'s root board with the
/// garbage schedule rising (a StackPlan, else a CancelPlan), line length 1, `search_value` as given.
pub fn move_cand(v: &View, mv: &Move, mode: CandMode, plan: Option<&StackPlan>, cp: Option<&CancelPlan>, search_value: f32) -> (Move, CandInfo) {
    let root = root_from_view(v);
    let (lines, atk, after, rose, alive) = advance_board(&root, mv, plan, cp);
    (*mv, CandInfo { mode, hold: mv.hold, time_ms: mv.time_ms, lines: lines.min(4) as u8, attack: atk.max(0) as u32,
                     after, line_len: 1, rose, dies: !alive, search_value,
                     wait: WaitKind::None, tb_ms: 0, confirm_by_lock: 0, opp_wait_attack: 0.0, plan: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switch::{make_switch, ForcedCandidates, Mode};
    use v3core::board::Board;
    use v3core::cceval::StdW;
    use v3core::game::{Bot, Incoming, PlayerState, View};
    use v3core::movegen::gen_moves;

    #[test]
    fn deterministic_and_diverse() {
        crate::test_theta();
        let me = PlayerState::new(11, 5);
        let op = PlayerState::new(12, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let run = || {
            let mut s = CcSearch::new(v3core::ccsearch::root_from_view(&v), StdW::default(), 3);
            for _ in 0..3000 { s.think_once(); }
            normal_cands(&v, 0, &s, None, 8, 600.0)
        };
        let a = run();
        let b = run();
        assert_eq!(a.iter().map(|c| key(&c.0)).collect::<Vec<_>>(), b.iter().map(|c| key(&c.0)).collect::<Vec<_>>());
        assert!(a.len() >= 8);
        // both hold and no-hold moves are present
        assert!(a.iter().any(|c| c.0.hold) && a.iter().any(|c| !c.0.hold));
        assert!(a.iter().all(|c| c.1.line_len >= 1));

        // clearing / non-clearing diversity: on a non-empty board where both kinds of placements exist, the
        // candidate list contains every (hold, T, clears) group present in the full root move set.
        let mut me = PlayerState::new(31, 5);
        me.board.rows[0] = 0b1111110000; // one horizontal I completes this row; most other placements do not clear
        me.current = Piece::I;
        me.queue = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J];
        let op = PlayerState::new(32, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let mut s = CcSearch::new(v3core::ccsearch::root_from_view(&v), StdW::default(), 3);
        for _ in 0..3000 { s.think_once(); }
        let out = normal_cands(&v, 0, &s, None, 8, 600.0);
        let group_of = |m: &Move| {
            let mut b = me.board;
            let clears = b.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) > 0;
            (m.hold, m.pl.piece == Piece::T, clears)
        };
        let mut all_groups: Vec<(bool, bool, bool)> = s.candidates().iter().map(|c| group_of(&c.0)).collect();
        all_groups.sort(); all_groups.dedup();
        let mut out_groups: Vec<(bool, bool, bool)> = out.iter().map(|c| group_of(&c.0)).collect();
        out_groups.sort(); out_groups.dedup();
        assert!(all_groups.iter().any(|g| g.2), "test board must have a clearing move");
        assert!(all_groups.iter().any(|g| !g.2), "test board must have a non-clearing move");
        assert_eq!(out_groups, all_groups, "every diversity group present in the root moves must be in the candidates");
        assert!(out.iter().any(|c| c.1.lines > 0) && out.iter().any(|c| c.1.lines == 0), "both clearing and non-clearing candidates present");
    }

    #[test]
    fn builds_the_cancel_plan_when_none_is_given() {
        crate::test_theta();
        let mut me = PlayerState::new(21, 5);
        me.pending = 2;
        me.incoming.push(v3core::game::Incoming { lines: 1, confirm_at: 500 });
        let op = PlayerState::new(22, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let mut s = CcSearch::new(v3core::ccsearch::root_from_view(&v), StdW::default(), 3);
        for _ in 0..3000 { s.think_once(); }
        let cp = crate::switch::build_cancel_plan(&v);
        let auto = normal_cands(&v, 0, &s, None, 8, 600.0);
        let explicit = normal_cands(&v, 0, &s, Some(&cp), 8, 600.0);
        assert_eq!(auto.len(), explicit.len());
        for (a, b) in auto.iter().zip(&explicit) {
            assert_eq!(key(&a.0), key(&b.0));
            assert_eq!(a.1.after, b.1.after);
            assert_eq!((a.1.line_len, a.1.rose, a.1.dies), (b.1.line_len, b.1.rose, b.1.dies));
        }
        // the plan rises into the candidate boards (pending 2 confirms at our next lock)
        assert!(auto.iter().all(|c| c.1.rose > 0));
    }

    fn view_of<'a>(me: &'a PlayerState, op: &'a PlayerState, now: u32) -> View<'a> { View { me, opp: op, now } }

    fn sample_players(i: usize) -> (PlayerState, PlayerState) {
        let mut me = PlayerState::new(100 + i as u64, 5);
        let op = PlayerState::new(200 + i as u64, 5);
        match i {
            1 => {
                me.board = Board::from_strings(&[
                    ".........#",
                    "#########.",
                    "#########.",
                    "#########.",
                ]);
            }
            2 => {
                me.board = Board::from_strings(&[
                    "....######",
                    "###.######",
                    "####.#####",
                ]);
                me.pending = 1;
                me.incoming.push(Incoming { lines: 2, confirm_at: 1_500 });
            }
            _ => {}
        }
        (me, op)
    }

    fn cand_eq(a: &(Move, CandInfo), b: &(Move, CandInfo)) -> bool {
        key(&a.0) == key(&b.0) && a.0.time_ms == b.0.time_ms
            && a.1.mode == b.1.mode && a.1.hold == b.1.hold && a.1.time_ms == b.1.time_ms
            && a.1.lines == b.1.lines && a.1.attack == b.1.attack && a.1.after.rows == b.1.after.rows
            && a.1.line_len == b.1.line_len && a.1.rose == b.1.rose && a.1.dies == b.1.dies
            && a.1.search_value.to_bits() == b.1.search_value.to_bits()
    }

    fn legal(me: &PlayerState, m: &Move) -> bool {
        let piece = if m.hold {
            match me.hold { Some(h) => h, None => match me.queue.first() { Some(&q) => q, None => return false } }
        } else { me.current };
        if m.pl.piece != piece { return false; }
        if !me.board.fits(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) { return false; }
        if me.board.drop_y(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) != m.pl.y as i32 { return false; }
        let mut moves = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut moves);
        moves.iter().any(|x| x.pl == m.pl && x.hold == m.hold)
    }

    #[test]
    fn switch_candidates_deterministic_legal_and_modes() {
        for i in 0..3 {
            let (me, op) = sample_players(i);
            let now = 1_000;
            let (mut sw, _) = make_switch("own1", 600, 99, None, 20);
            let a = sw.candidates(&view_of(&me, &op, now));
            let b = sw.candidates(&view_of(&me, &op, now));
            assert!(!a.is_empty());
            assert_eq!(a.len(), b.len());
            assert!(a.iter().zip(b.iter()).all(|(x, y)| cand_eq(x, y)), "deterministic order");
            // top Normal candidate is a Normal move, and the mode candidate list is present in Normal mode
            assert_eq!(a[0].1.mode, CandMode::Normal);
            assert!(a.iter().any(|c| c.1.mode == CandMode::StartStack));
            assert!(a.iter().all(|c| legal(&me, &c.0)), "legal moves from position {i}");
            assert!(a.iter().all(|c| c.1.line_len >= 1));
            // the Stack-mode candidates (keep stacking, fire, abort) exist and are legal too
            let (mut sw, _) = make_switch("own1", 600, 99, None, 20);
            sw.mode = Mode::Stack;
            sw.stack.w.st_well = 3;
            let sc = sw.candidates(&view_of(&me, &op, now));
            let sb = sw.candidates(&view_of(&me, &op, now));
            assert!(sc.iter().zip(sb.iter()).all(|(x, y)| cand_eq(x, y)), "deterministic in Stack mode");
            assert!(sc.iter().any(|c| c.1.mode == CandMode::Stack));
            assert!(sc.iter().any(|c| c.1.mode == CandMode::Fire));
            assert!(sc.iter().any(|c| c.1.mode == CandMode::Abort));
            assert!(sc.iter().all(|c| legal(&me, &c.0)), "legal Stack-mode moves from position {i}");
        }
    }

    #[test]
    fn top_normal_candidate_reproduces_production_move() {
        for i in 0..3 {
            let (me, op) = sample_players(i);
            let now = 1_000;
            let v = view_of(&me, &op, now);
            let (mut sw, _) = make_switch("own1", 600, 99, None, 20);
            let cands = sw.candidates(&v);
            let top = cands.iter().find(|c| c.1.mode == CandMode::Normal).expect("a Normal candidate");
            assert_eq!(cands[0].1.mode, CandMode::Normal);
            let prod = sw.choose(&v).expect("production move");
            assert_eq!(top.0, prod, "position {i}: top Normal candidate is the production move");
            assert_eq!(cands[0].0, prod);
        }
    }

    #[test]
    fn chooser_can_pick_candidate_index() {
        crate::test_theta();
        let (me, op) = sample_players(1);
        let now = 1_000;
        let v = view_of(&me, &op, now);
        let (mut sw, _) = make_switch("own1", 600, 99, None, 20);
        let cands = sw.candidates(&v);
        let idx = cands.iter().position(|c| c.1.mode == CandMode::StartStack).expect("StartStack candidate");
        sw.chooser = Some(Box::new(ForcedCandidates(vec![(0, idx)])));
        let m = sw.choose(&v).expect("chosen candidate move");
        assert_eq!(m, cands[idx].0);
        assert_eq!(sw.mode, Mode::Stack);
    }

    #[test]
    fn record_candidates_covers_all_modes_without_mutating() {
        crate::test_theta();
        let _g = crate::cfg_lock();
        let keys = ["V3_FC_THETA", "V3_VNET", "V3_PLAN", "V3_PRED", "V3_TRIG", "V3_SURV", "V3_REUSE"];
        let saved: Vec<(String, Option<String>)> = keys.iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect();
        v3core::cfg::set("V3_FC_THETA", Some(include_str!("../../runs/tune5/theta_snap_0850.json").trim()));
        for k in ["V3_VNET", "V3_PLAN", "V3_PRED", "V3_TRIG", "V3_SURV"] { v3core::cfg::set(k, None); }
        v3core::cfg::set("V3_REUSE", Some("1"));
        let now = 1000u32;
        // a 1-wide well col 3 with the I piece: REN-clearable, PC-able and a valid stacking position
        let mut me = PlayerState::new(201, 5);
        for y in 0..4 { me.board.rows[y] = 1023 ^ (1 << 3); }
        me.current = Piece::I;
        me.queue = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J];
        me.seen = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
        me.ready_at = now; me.last_lock = now;
        let op = PlayerState::new(202, 5);
        let v = view_of(&me, &op, now);
        let snap = |sw: &crate::switch::Switch| -> String {
            let (nseed, nkeep, nlast) = match sw.normal.as_any().and_then(|a| a.downcast_ref::<v3core::ccsearch::CcStyleBot>()) {
                Some(cc) => (cc.seed, cc.keep_node_count(), cc.last.is_some()),
                None => (0, 0, false),
            };
            let i = sw.info.lock().unwrap();
            let stack = (sw.stack.seed, sw.stack.keep_node_count(), sw.stack.w.st_well, sw.stack.w.st_h0, sw.stack.w.st_hc, sw.stack.w.st_g0,
                sw.stack.fire_now, sw.stack.pdiag, sw.stack.strict_fail, sw.stack.plan.is_some());
            format!("{:?}|{:?}|{:?}|{:?}|{:?}", sw.mode,
                (sw.n, sw.sp, sw.ren_started, sw.ren_wait, sw.restarts, sw.last_end, sw.e_max.to_bits()),
                stack,
                (nseed, nkeep, nlast),
                (i.starts, i.aborts, i.stack_pieces, i.cand.len(), i.sdec.len()))
        };
        let mut moves = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut moves);
        assert!(!moves.is_empty());
        let dummy = moves[0];
        // ---- Normal mode: Normal + StartStack + Pc candidates ----
        let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
        let s0 = snap(&sw);
        let (cands, idx) = sw.record_candidates(&v, Mode::Normal, 3, &dummy, CandMode::Normal, 8, false);
        assert!(!cands.is_empty());
        assert!((idx as usize) < cands.len());
        assert_eq!(cands[idx as usize].0, dummy);
        assert_eq!(cands[idx as usize].1.mode, CandMode::Normal);
        assert_eq!(snap(&sw), s0, "Normal record_candidates must not mutate the switch");
        assert!(cands.iter().any(|c| c.1.mode == CandMode::StartStack), "Normal list must include StartStack candidates");
        assert!(cands.iter().any(|c| c.1.mode == CandMode::Pc), "Normal list must include the Pc candidate on a PC-able board");
        assert!(cands.iter().all(|c| legal(&me, &c.0)), "all recorded candidates are legal");
        if let Some(c) = cands.iter().find(|c| c.1.mode == CandMode::StartStack) {
            let mv = c.0;
            let (cs, ix) = sw.record_candidates(&v, Mode::Normal, 3, &mv, CandMode::StartStack, 8, false);
            assert!((ix as usize) < cs.len());
            assert_eq!(cs[ix as usize].0, mv);
            assert_eq!(cs[ix as usize].1.mode, CandMode::StartStack);
            assert_eq!(snap(&sw), s0, "StartStack record_candidates must not mutate the switch");
        }
        // ---- Stack mode: Stack + Fire + Abort, never Normal ----
        sw.mode = Mode::Stack; sw.sp = 2; sw.stack.w.st_well = 3;
        let s1 = snap(&sw);
        let (sc, si) = sw.record_candidates(&v, Mode::Stack, 3, &dummy, CandMode::Stack, 8, false);
        assert!(!sc.is_empty());
        assert!((si as usize) < sc.len());
        assert_eq!(snap(&sw), s1, "Stack record_candidates must not mutate the switch");
        assert!(sc.iter().all(|c| c.1.mode != CandMode::Normal), "Stack mode list must NEVER contain CandMode::Normal");
        for m in [CandMode::Stack, CandMode::Fire, CandMode::Abort] {
            let Some(c) = sc.iter().find(|c| c.1.mode == m) else { continue };
            assert!(legal(&me, &c.0), "legal Stack-mode candidate {m:?}");
            let mv = c.0;
            let (cs, ix) = sw.record_candidates(&v, Mode::Stack, 3, &mv, m, 8, false);
            assert!((ix as usize) < cs.len(), "valid chosen index for {m:?}");
            assert_eq!(cs[ix as usize].0, mv);
            assert_eq!(cs[ix as usize].1.mode, m);
            assert_eq!(snap(&sw), s1, "Stack record_candidates must not mutate the switch ({m:?})");
        }
        assert!(sc.iter().any(|c| c.1.mode == CandMode::Stack));
        assert!(sc.iter().any(|c| c.1.mode == CandMode::Fire));
        assert!(sc.iter().any(|c| c.1.mode == CandMode::Abort));
        // ---- Ren mode: Ren + 1 Normal ----
        sw.mode = Mode::Ren; sw.ren_started = false; sw.ren_wait = 0; sw.stack.w.st_well = 3;
        let s2 = snap(&sw);
        let (rc, ri) = sw.record_candidates(&v, Mode::Ren, 3, &dummy, CandMode::Ren, 8, false);
        assert!(!rc.is_empty());
        assert!((ri as usize) < rc.len());
        assert_eq!(snap(&sw), s2, "Ren record_candidates must not mutate the switch");
        assert!(rc.iter().any(|c| c.1.mode == CandMode::Ren), "Ren list must include a Ren candidate: {:?}", rc.iter().map(|c| c.1.mode).collect::<Vec<_>>());
        assert_eq!(rc.iter().filter(|c| c.1.mode == CandMode::Normal).count(), 1, "Ren list must include exactly one Normal candidate");
        for m in [CandMode::Ren, CandMode::Normal] {
            if let Some(c) = rc.iter().find(|c| c.1.mode == m) {
                let mv = c.0;
                let (cs, ix) = sw.record_candidates(&v, Mode::Ren, 3, &mv, m, 8, false);
                assert!((ix as usize) < cs.len());
                assert_eq!(cs[ix as usize].0, mv);
                assert_eq!(cs[ix as usize].1.mode, m);
                assert_eq!(snap(&sw), s2, "Ren record_candidates must not mutate the switch ({m:?})");
            }
        }
        // ---- fallback: a chosen move not in the list is inserted and its index returned ----
        let missing = moves.iter().copied().find(|m| !sc.iter().any(|c| c.0 == *m)).unwrap_or(dummy);
        let (fc, fi) = sw.record_candidates(&v, Mode::Stack, 3, &missing, CandMode::Abort, 8, false);
        assert!((fi as usize) < fc.len());
        assert_eq!(fc[fi as usize].0, missing);
        assert_eq!(fc[fi as usize].1.mode, CandMode::Abort);
        assert_eq!(snap(&sw), s2, "fallback record_candidates must not mutate the switch");
        for (k, val) in saved { v3core::cfg::set(&k, val.as_deref()); }
    }

    /// Waiting candidates for the top Normal moves: both variants replay to the same placement at their stated
    /// time, never lock earlier than the plain move, and account for the known incoming garbage in `after`/`rose`.
    #[test]
    fn equalise_lines_to_visible_queue() {
        let _g = crate::cfg_lock();
        let me = PlayerState::new(11, 5);
        let op = PlayerState::new(12, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let mut s = CcSearch::new(v3core::ccsearch::root_from_view(&v), StdW::default(), 3);
        for _ in 0..3000 { s.think_once(); }
        let saved = v3core::cfg::var("V3_CAND_EQ").ok();
        v3core::cfg::set("V3_CAND_EQ", Some("0"));
        let base = search_cands(&s, None, 8, 600.0, CandMode::Normal, true);
        v3core::cfg::set("V3_CAND_EQ", Some("1"));
        let eq = search_cands(&s, None, 8, 600.0, CandMode::Normal, true);
        let eq2 = search_cands(&s, None, 8, 600.0, CandMode::Normal, true);
        v3core::cfg::set("V3_CAND_EQ", saved.as_deref());
        let target = s.root().queue.len() as u8;
        assert_eq!(base.iter().map(|c| key(&c.0)).collect::<Vec<_>>(), eq.iter().map(|c| key(&c.0)).collect::<Vec<_>>());
        assert!(eq.iter().all(|c| c.1.line_len == target || c.1.dies), "line lengths: {:?}", eq.iter().map(|c| c.1.line_len).collect::<Vec<_>>());
        assert!(eq.iter().zip(&base).all(|(e, b)| e.1.line_len >= b.1.line_len));
        assert!(eq.iter().zip(&eq2).all(|(a, b)| a.1.after == b.1.after));
    }
}
