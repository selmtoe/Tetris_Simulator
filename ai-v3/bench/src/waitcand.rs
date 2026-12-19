//! Waiting as a candidate move (WAIT-THEORY v9, chapters 5, 8, 9): the deadlines of a wait, the rule-level safety
//! check, and (with `stall-algo`'s `wake` routes) the wait candidates at a normal turn and the candidates at a wake.
use v3core::encode::WaitKind;
use v3core::game::{Incoming, PlayerState, View};
use v3core::movegen::Move;

/// The time cap the match runs with (bots cannot see `MatchConfig`; the same setting `MatchConfig::default` reads).
pub fn time_cap_ms() -> u32 { v3core::cfg::var("V3_TIMECAP").ok().and_then(|x| x.parse().ok()).unwrap_or(180_000) }

/// How many of the own-confirm deadlines a wait gets (earliest first).
pub const CONFIRM_DEADLINES: usize = 3;

/// The deadlines δ of a wait for placement `mv` decided at `now` whose longest stall locks at `d_max` (absolute)
/// (WAIT-THEORY 5): D(p) itself, just before each of own garbage packets still to confirm (c - 1, c - ℓ - 1 when the
/// move clears lines; the first 3 valid ones), just before the opponent's clear delay ends (u0 - 1 / u0 - ℓ - 1),
/// and just before the time cap. Only now < δ <= D(p); one entry per distinct δ (the first kind in this order wins).
pub fn deadlines(v: &View, d_max: u32, clears: bool) -> Vec<(u32, WaitKind)> {
    let ell = v3core::rules::rules().line_clear_ms;
    let before = |t: u32| -> Option<u32> { t.checked_sub(if clears { ell + 1 } else { 1 }) };
    let ok = |d: u32| d > v.now && d <= d_max;
    let mut out: Vec<(u32, WaitKind)> = vec![(d_max, WaitKind::Max)];
    let mut cs: Vec<u32> = v.me.incoming.iter().filter(|g| g.lines > 0 && g.confirm_at > v.now).map(|g| g.confirm_at).collect();
    cs.sort_unstable();
    cs.dedup();
    let mut nc = 0;
    for c in cs {
        if nc >= CONFIRM_DEADLINES { break; }
        if let Some(d) = before(c) { if ok(d) { nc += 1; if !out.iter().any(|o| o.0 == d) { out.push((d, WaitKind::BeforeConfirm)); } } }
    }
    if let Some(u0) = v.opp.clear_end { if u0 > v.now {
        if let Some(d) = before(u0) { if ok(d) && !out.iter().any(|o| o.0 == d) { out.push((d, WaitKind::BeforeOppClear)); } }
    } }
    if let Some(d) = before(time_cap_ms()) { if ok(d) && !out.iter().any(|o| o.0 == d) { out.push((d, WaitKind::BeforeCap)); } }
    out
}

/// Own garbage lines that rise with the lock of `mv` at absolute time `lt` (WAIT-THEORY 9): confirmed + the known
/// packets confirming by the lock (by lock + ℓ when it clears), minus what the move's attack cancels (pending first,
/// then unconfirmed packets earliest first), at least 0. Returns (rows rising, lines confirming by the lock before
/// the cancel, board after the lock with lines cleared, lines cleared).
pub fn rise_at_lock(me: &PlayerState, mv: &Move, lt: u32) -> (u32, u32, v3core::board::Board, u32) {
    let ell = v3core::rules::rules().line_clear_ms;
    let mut b = me.board;
    let lines = b.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32);
    let (mut b2b, mut ren) = (me.b2b, me.ren);
    let atk = v3core::rules::score_lock(lines, mv.pl.spin, &b, &mut b2b, &mut ren).attack;
    let mut inc: Vec<Incoming> = me.incoming.iter().copied().filter(|g| g.lines > 0).collect();
    inc.sort_by_key(|g| g.confirm_at);
    let mut pend = me.pending;
    inc.retain(|g| if g.confirm_at <= lt { pend += g.lines; false } else { true });
    let mut by_lock = pend - me.pending;
    let mut a = atk;
    let c = a.min(pend); pend -= c; a -= c;
    for g in inc.iter_mut() { if a == 0 { break; } let c = g.lines.min(a); g.lines -= c; a -= c; }
    inc.retain(|g| g.lines > 0);
    if lines > 0 {
        let t = lt + ell;
        inc.retain(|g| if g.confirm_at <= t { pend += g.lines; by_lock += g.lines; false } else { true });
    }
    (pend, by_lock, b, lines)
}

/// Rule-level death of locking `mv` at `lt` (WAIT-THEORY 9, exact for the garbage known now): lock out, the rising
/// rows push the stack over the top, or the next piece's spawn is blocked after the rise. The holes do not matter
/// (one hole per row; every piece has two or more cells in its spawn row).
pub fn dies_at(me: &PlayerState, mv: &Move, lt: u32) -> bool {
    if v3core::rules::lock_out(&mv.pl) { return true; }
    let (n, _, mut b, _) = rise_at_lock(me, mv, lt);
    if n > 0 && !b.rise(&vec![0u8; n.min(40) as usize]) { return true; }
    let next = if mv.hold && me.hold.is_none() { me.queue.get(1) } else { me.queue.first() };
    match next { Some(&p) => v3core::movegen::spawn(&b, p).is_none(), None => false }
}

/// A wait locking at `lt` passes the safety check unless it dies by the rules while the plain lock at `l_lt` does not.
pub fn wait_safe(me: &PlayerState, mv: &Move, lt: u32, l_lt: u32) -> bool { !dies_at(me, mv, lt) || dies_at(me, mv, l_lt) }


// ---------------------------------------------------------------------------------------------------------------
// Wait candidates (WAIT-THEORY 5, 6, 9) and the woken turn (8)
// ---------------------------------------------------------------------------------------------------------------
use stall_algo::{simulate, stall_routes, wake, StallRoute, StallRules};
use v3core::ccsearch::CcSearch;
use v3core::encode::{CandInfo, CandMode};
use v3core::game::{Action, WaitPlan, WakeInfo};
use v3core::movegen::place_key;

/// Time spent (ns, calls, max ns) in `add_turn_waits` [0], `reachable` [1], `lock_by` [2] (speed measurement).
pub static TIMES: [[std::sync::atomic::AtomicU64; 3]; 3] = [const { [const { std::sync::atomic::AtomicU64::new(0) }; 3] }; 3];
fn note(i: usize, t: std::time::Instant) {
    use std::sync::atomic::Ordering::Relaxed;
    let ns = t.elapsed().as_nanos() as u64;
    TIMES[i][0].fetch_add(ns, Relaxed); TIMES[i][1].fetch_add(1, Relaxed); TIMES[i][2].fetch_max(ns, Relaxed);
}
/// WC_CMP: limited vs full lock_by: [same, limited gave up, different plan]
pub static CMP: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// "name: calls, mean ms, max ms" for the three timers.
pub fn times_report() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    ["turn_waits", "reachable", "lock_by"].iter().enumerate().map(|(i, n)| {
        let (t, c, m) = (TIMES[i][0].load(Relaxed), TIMES[i][1].load(Relaxed), TIMES[i][2].load(Relaxed));
        format!("{n}: {c} calls, mean {:.2} ms, max {:.1} ms", t as f64 / 1e6 / c.max(1) as f64, m as f64 / 1e6)
    }).collect::<Vec<_>>().join(" | ") + &format!(" | limited vs full lock_by [same, gave up, other] {:?}", CMP.iter().map(|x| x.load(Relaxed)).collect::<Vec<_>>())
}

/// `lock_by` limits (measured 2026-12-17 with waitplay, WC_CMP=1): frames tried back from the deadline (5 s) and
/// states per finish search. Giving up only drops that wait. Unlimited `lock_by` took up to 41 s per call (BeforeCap
/// deadlines on 100+ s stall routes); with these limits mean 1.2 ms, max 0.19 s, and 659/659 calls gave the same
/// plan as the unlimited one.
pub const LOCK_BY_BACK: u32 = 300;
pub const LOCK_BY_CAP: usize = 50_000;

/// Wait variants are made for this many top Normal candidates.
pub const WAIT_TOP: usize = 3;

pub fn stall_rules() -> StallRules { StallRules::default() }

/// The piece an empty HOLD brings out (the `next` of `stall-algo`).
fn next_of(me: &PlayerState) -> Option<v3core::piece::Piece> { me.queue.first().copied() }

/// The longest-stall route of exactly this move (cells, piece, spin, hold use).
pub fn route_for<'a>(routes: &'a [StallRoute], m: &Move) -> Option<&'a StallRoute> {
    let k = place_key(&m.pl);
    routes.iter().find(|r| r.used_hold == m.hold && place_key(&r.placement) == k)
}

/// The waits W(p, δ) of placement `mv` whose longest route `max_route` started at `spawn` (absolute), decided at
/// `v.now`, given the plain lock time `l_lt` (absolute) at this turn: one per deadline that `lock_by` can meet with a
/// lock later than `l_lt`, that passes the rule-level safety check; same (t_b, lt) only once.
pub fn make_waits(v: &View, spawn: u32, max_route: &StallRoute, mv: &Move, l_lt: u32, rules: &StallRules) -> Vec<(WaitPlan, WaitKind)> {
    let me = v.me;
    let d_max = spawn + max_route.lock_at_ms;
    let clears = { let mut b = me.board; b.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32) > 0 };
    let max_inputs = max_route.to_inputs(rules);
    let mut out: Vec<(WaitPlan, WaitKind)> = Vec::new();
    for (delta, kind) in deadlines(v, d_max, clears) {
        let t0 = std::time::Instant::now();
        let lb = wake::lock_by_limited(&me.board, me.current, me.hold, next_of(me), max_route, delta - spawn, v.now - spawn, rules, LOCK_BY_BACK, LOCK_BY_CAP);
        note(2, t0);
        if std::env::var("WC_CMP").is_ok() {
            use std::sync::atomic::Ordering::Relaxed;
            let full = wake::lock_by(&me.board, me.current, me.hold, next_of(me), max_route, delta - spawn, v.now - spawn, rules);
            let i = match (&lb, &full) { (Some(a), Some(b)) if a.0 == b.0 && a.1 == b.1 => 0, (None, None) => 0, (None, Some(_)) => 1, _ => 2 };
            CMP[i].fetch_add(1, Relaxed);
        }
        if t0.elapsed().as_millis() > 1000 && std::env::var("WC_SLOW").is_ok() {
            eprintln!("SLOW lock_by {} ms: piece {:?} hold {:?} next {:?} delta {} now {} D {} route steps {} kind {:?}\n{:?}",
                t0.elapsed().as_millis(), me.current, me.hold, next_of(me), delta - spawn, v.now - spawn, max_route.lock_at_ms, max_route.steps.len(), kind, me.board);
        }
        let Some((tb, lt, route)) = lb else { continue };
        let (t_b, lt) = (spawn + tb, spawn + lt);
        if t_b <= v.now || lt <= l_lt || lt > delta || t_b > lt { continue; }
        if out.iter().any(|(p, _)| p.t_b == t_b && p.lt == lt) { continue; }
        if !wait_safe(me, mv, lt, l_lt) { continue; }
        let inputs = route.to_inputs(rules);
        let finish = if inputs == max_inputs { None } else { Some(inputs) };
        out.push((WaitPlan { mv: *mv, deadline: delta, t_b, lt, base_time_ms: mv.time_ms, max_route: max_inputs.clone(), finish }, kind));
    }
    out
}

/// The candidate info of a wait from the plain candidate `base` of the same move: the line replayed with the first
/// lock at `lt` (`moves` = the plain candidate's search line), times from now, own garbage confirming by the lock,
/// the opponent's forecast attack until the lock.
fn wait_info(v: &View, base: &CandInfo, moves: &[Move], plan: &WaitPlan, kind: WaitKind, fc: &[(u32, u32)]) -> CandInfo {
    let me = v.me;
    let (after, placed, rose, dies) = super::cands::replay_line_waited(me, moves, plan.lt);
    let (_, by_lock, _, _) = rise_at_lock(me, &plan.mv, plan.lt);
    let opp: f32 = fc.iter().filter(|&&(t, _)| t > v.now && t <= plan.lt).map(|&(_, l)| l as f32).sum();
    CandInfo { mode: CandMode::Normal, hold: plan.mv.hold, time_ms: plan.lt - v.now, lines: base.lines, attack: base.attack,
               after, line_len: placed.max(1), rose, dies, search_value: base.search_value,
               wait: kind, tb_ms: plan.t_b - v.now, confirm_by_lock: by_lock, opp_wait_attack: opp, plan: Some(plan.clone()) }
}

/// Fill the plain candidates' "garbage confirming by the lock" and "opponent attack until the lock" (lock = now +
/// time_ms) so plain and wait candidates carry the same fields.
pub fn fill_plain(v: &View, out: &mut [(Move, CandInfo)], fc: &[(u32, u32)]) {
    for (mv, ci) in out.iter_mut() {
        if ci.plan.is_some() { continue; }
        let lt = v.now + ci.time_ms;
        ci.confirm_by_lock = rise_at_lock(v.me, mv, lt).1;
        ci.opp_wait_attack = fc.iter().filter(|&&(t, _)| t > v.now && t <= lt).map(|&(_, l)| l as f32).sum();
    }
}

/// Fill every plain candidate (no wait plan) with its "garbage confirming by the lock" and "opponent forecast
/// attack until the lock", using one gross forecast over the longest plain lock time from now (at least 1000 ms).
/// Call AFTER all candidates (including mode and PC candidates) have been added.
pub fn fill_all_plain(v: &View, out: &mut [(Move, CandInfo)]) {
    let horizon = out.iter().map(|c| c.1.time_ms).max().unwrap_or(0).max(1000);
    let fc = crate::switch::forecast_gross_cached(v, horizon);
    fill_plain(v, out, &fc);
}

fn line_of(s: Option<&CcSearch>, mv: &Move) -> Vec<Move> { s.and_then(|s| s.pv_line_moves(mv)).unwrap_or_else(|| vec![*mv]) }

/// Normal turn (`v.now` = the piece's spawn): the waits of the top `WAIT_TOP` plain Normal candidates, appended.
pub fn add_turn_waits(v: &View, s: Option<&CcSearch>, out: &mut Vec<(Move, CandInfo)>) {
    let t0 = std::time::Instant::now();
    add_turn_waits_impl(v, s, out);
    note(0, t0);
}
fn add_turn_waits_impl(v: &View, s: Option<&CcSearch>, out: &mut Vec<(Move, CandInfo)>) {
    let me = v.me;
    let rules = stall_rules();
    let tops: Vec<usize> = (0..out.len()).filter(|&i| out[i].1.mode == CandMode::Normal && out[i].1.plan.is_none()).take(WAIT_TOP).collect();
    if tops.is_empty() { return; }
    let routes = stall_routes(&me.board, me.current, me.hold, next_of(me), &rules);
    let mut made: Vec<(usize, WaitPlan, WaitKind)> = Vec::new();
    for j in tops {
        let mv = out[j].0;
        let Some(r) = route_for(&routes, &mv) else { continue };
        for (p, k) in make_waits(v, v.now, r, &mv, v.now + mv.time_ms, &rules) { made.push((j, p, k)); }
    }
    let max_plain_ms = out.iter().map(|c| c.1.time_ms).max().unwrap_or(0);
    let horizon = made.iter().map(|m| m.1.lt).max().unwrap_or(v.now).saturating_sub(v.now).max(max_plain_ms).max(1000);
    let fc = crate::switch::forecast_gross_cached(v, horizon);
    fill_plain(v, out, &fc);
    for (j, plan, kind) in made {
        let moves = line_of(s, &out[j].0);
        let info = wait_info(v, &out[j].1, &moves, &plan, kind, &fc);
        out.push((plan.mv, info));
    }
}

/// The original route of a wait as a `StallRoute` (placement, hold use and lock time from replaying it).
pub fn plan_route(me: &PlayerState, plan: &WaitPlan, rules: &StallRules) -> Option<StallRoute> {
    let steps = stall_algo::inputs_to_steps(&plan.max_route, rules).ok()?;
    let used_hold = steps.iter().any(|s| s.action == stall_algo::Action::HOLD);
    let mut r = StallRoute { placement: plan.mv.pl, used_hold, lock_at_ms: 0, steps, min_lock_at_ms: 0, min_steps: Vec::new() };
    let (pl, t) = simulate(&me.board, me.current, me.hold, &r, rules).ok()?;
    if place_key(&pl) != place_key(&plan.mv.pl) { return None; }
    r.lock_at_ms = t;
    Some(r)
}

/// The reachable set R at a wake: every placement of the current piece (and the hold piece, if HOLD is still
/// unused) that the piece can still lock from its state on the original route at `v.now`, with its earliest
/// absolute lock time. Keyed by (`movegen::place_key`, hold). Always contains the original placement.
pub fn reachable(v: &View, w: &WakeInfo, rules: &StallRules) -> Vec<((u64, bool), u32)> {
    let t0 = std::time::Instant::now();
    let r = reachable_impl(v, w, rules);
    note(1, t0);
    r
}
fn reachable_impl(v: &View, w: &WakeInfo, rules: &StallRules) -> Vec<((u64, bool), u32)> {
    let me = v.me;
    let spawn = w.started_at;
    let Some(route) = plan_route(me, &w.plan, rules) else { return Vec::new() };
    let Ok(Some(now)) = wake::state_at(&me.board, me.current, me.hold, next_of(me), &route, v.now - spawn, rules) else { return Vec::new() };
    let mut ms = Vec::new();
    v3core::movegen::gen_moves(&me.board, me.current, me.hold, next_of(me), true, &mut ms);
    let targets: Vec<(v3core::board::Placement, bool)> = ms.iter().map(|m| (m.pl, m.hold)).collect();
    let res = wake::finish_from(&me.board, me.current, me.hold, next_of(me), &route, &now, &targets, None, rules);
    let mut out: Vec<((u64, bool), u32)> = Vec::new();
    for (_, (r, lt)) in res.iter() {
        let k = (place_key(&r.placement), r.used_hold);
        let t = spawn + *lt;
        if t <= v.now { continue; }
        match out.iter_mut().find(|e| e.0 == k) { Some(e) => e.1 = e.1.min(t), None => out.push((k, t)) }
    }
    out
}

/// The woken-turn input block (`encode::WakeFeat`): why the piece was woken and its state on the original route.
pub fn wake_feat(v: &View, w: &WakeInfo, rules: &StallRules) -> v3core::encode::WakeFeat {
    let me = v.me;
    let mut f = v3core::encode::WakeFeat { woken: true, opp_locked: w.opp_locked, opp_rose: w.opp_rose, confirmed: w.confirmed > 0, ..Default::default() };
    let Some(route) = plan_route(me, &w.plan, rules) else { return f };
    let Ok(Some(n)) = wake::state_at(&me.board, me.current, me.hold, next_of(me), &route, v.now - w.started_at, rules) else { return f };
    let dt = rules.frame_ms.max(0.001);
    let input_frames = ((rules.input_ms as f64 / dt) - 1e-9).ceil().max(1.0) as u32;
    f.x = n.x as i8; f.y = n.y as i8; f.rot = n.rot; f.last = n.last;
    f.lock_timer_ms = n.lock_timer as f32; f.resets = n.resets.min(255) as u8; f.lowest = n.lowest as i8;
    f.gravity_left_frames = n.gravity_rem.min(u16::MAX as u32) as u16;
    f.input_wait_frames = n.last_input_frame.map_or(0, |l| (l + input_frames).saturating_sub(n.frame + 1)).min(255) as u8;
    f.used_hold = n.used_hold;
    f
}

/// Woken turn, step 1: restrict `out` (candidates made with the searches' roots restricted to R) to R and set each
/// one's time to its earliest lock from now. Candidates whose placement is not in R are dropped.
pub fn restrict_to_r(v: &View, r: &[((u64, bool), u32)], out: &mut Vec<(Move, CandInfo)>) {
    out.retain_mut(|(mv, ci)| {
        if ci.plan.is_some() { return true; }
        match r.iter().find(|e| e.0 == (place_key(&mv.pl), mv.hold)) {
            Some(e) => { ci.time_ms = e.1 - v.now; true }
            None => false,
        }
    });
}

/// Woken turn, step 2: "keep waiting" candidates W(p, δ') for the original placement p from the original route
/// (deadlines rebuilt from now), appended; `s` = the restricted Normal search (for p's line), if p is in it.
pub fn add_wake_waits(v: &View, w: &WakeInfo, r: &[((u64, bool), u32)], s: Option<&CcSearch>, out: &mut Vec<(Move, CandInfo)>) {
    let rules = stall_rules();
    let me = v.me;
    let p = w.plan.mv;
    let Some(&(_, l_lt)) = r.iter().find(|e| e.0 == (place_key(&p.pl), p.hold)) else { return };
    let Some(route) = plan_route(me, &w.plan, &rules) else { return };
    // p's plain candidate (it is always in R: the original route's remainder reaches it)
    let base = match out.iter().find(|c| c.1.plan.is_none() && c.1.mode == CandMode::Normal && c.0 == p) {
        Some(c) => c.1.clone(),
        None => {
            let c = match s.and_then(|s| super::cands::cand_for_move(s, None, &p, CandMode::Normal, super::cands::CAND_SCALE)) {
                Some(c) => c,
                None => super::cands::move_cand(v, &p, CandMode::Normal, None, None, 0.0),
            };
            let mut c = c;
            c.1.time_ms = l_lt - v.now;
            out.push(c.clone());
            c.1
        }
    };
    let waits = make_waits(v, w.started_at, &route, &p, l_lt, &rules);
    let max_plain_ms = out.iter().map(|c| c.1.time_ms).max().unwrap_or(0);
    let horizon = waits.iter().map(|m| m.0.lt).max().unwrap_or(v.now).saturating_sub(v.now).max(max_plain_ms).max(1000);
    let fc = crate::switch::forecast_gross_cached(v, horizon);
    fill_plain(v, out, &fc);
    let moves = line_of(s, &p);
    for (plan, kind) in waits {
        let info = wait_info(v, &base, &moves, &plan, kind, &fc);
        out.push((plan.mv, info));
    }
}

/// The action of playing candidate `c` at `v.now`: its wait plan, or a lock at now + its time.
pub fn action_of(v: &View, c: &(Move, CandInfo)) -> Action {
    match &c.1.plan {
        Some(p) => Action::Wait(p.clone()),
        None => Action::Lock { mv: c.0, lt: v.now + c.1.time_ms.max(1), base_time_ms: c.0.time_ms },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::board::Board;
    use v3core::movegen::gen_moves;

    fn view<'a>(me: &'a PlayerState, op: &'a PlayerState, now: u32) -> View<'a> { View { me, opp: op, now } }

    #[test]
    fn deadline_kinds() {
        let _g = crate::cfg_lock();
        let mut me = PlayerState::new(1, 5);
        let mut op = PlayerState::new(2, 5);
        me.incoming = vec![Incoming { lines: 2, confirm_at: 1500 }, Incoming { lines: 1, confirm_at: 900 }, Incoming { lines: 1, confirm_at: 2500 },
                           Incoming { lines: 1, confirm_at: 1800 }, Incoming { lines: 1, confirm_at: 2000 }, Incoming { lines: 3, confirm_at: 400 }];
        op.clear_end = Some(1200);
        let v = view(&me, &op, 500);
        let d = deadlines(&v, 3000, false);
        assert_eq!(d[0], (3000, WaitKind::Max));
        let c: Vec<u32> = d.iter().filter(|x| x.1 == WaitKind::BeforeConfirm).map(|x| x.0).collect();
        assert_eq!(c, vec![899, 1499, 1799]); // the 3 earliest after now (400 is already due)
        assert!(d.contains(&(1199, WaitKind::BeforeOppClear)));
        assert!(!d.iter().any(|x| x.1 == WaitKind::BeforeCap)); // the cap is far
        // a clearing move: the rows rise ℓ after the lock
        let ell = v3core::rules::rules().line_clear_ms;
        let d2 = deadlines(&v, 3000, true);
        assert!(d2.iter().all(|x| x.0 > 500 && x.0 <= 3000));
        assert!(d2.contains(&(1500 - ell - 1, WaitKind::BeforeConfirm)));
        assert!(!d2.iter().any(|x| x.0 == 900 - ell - 1)); // before now
    }

    #[test]
    fn fill_plain_runs_without_waits() {
        crate::test_theta();
        let _g = crate::cfg_lock();
        let now = 12_000;
        // the opponent has a 1-wide well with the I piece available: its forecast sends garbage
        let me = PlayerState::new(11, 5);
        let mut op = PlayerState::new(12, 5);
        for y in 0..4 { op.board.rows[y] = 1023 ^ (1 << 3); }
        op.current = v3core::piece::Piece::I;
        op.queue = vec![v3core::piece::Piece::O, v3core::piece::Piece::T, v3core::piece::Piece::L, v3core::piece::Piece::J, v3core::piece::Piece::S];
        op.seen = vec![v3core::piece::Piece::I, v3core::piece::Piece::O, v3core::piece::Piece::T, v3core::piece::Piece::L, v3core::piece::Piece::J, v3core::piece::Piece::S, v3core::piece::Piece::Z];
        op.hold = None; op.b2b = false; op.ren = -1; op.pieces = 20; op.ready_at = now; op.last_lock = now;
        let v = view(&me, &op, now);
        // plain Normal candidates only: no wait candidate is generated (the old add_turn_waits horizon=1 path)
        let mut ms = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
        let mut out: Vec<(Move, CandInfo)> = ms.iter().take(4).enumerate()
            .map(|(i, m)| crate::cands::move_cand(&v, m, CandMode::Normal, None, None, i as f32 * 0.1)).collect();
        assert!(!out.is_empty());
        assert!(out.iter().all(|c| c.1.plan.is_none()));
        for c in out.iter_mut() { c.1.time_ms = 1500; }
        fill_all_plain(&v, &mut out);
        assert!(out.iter().all(|c| c.1.plan.is_none()), "no wait candidates are generated");
        assert!(out.iter().any(|c| c.1.opp_wait_attack > 0.0), "plain Normal candidates get the opponent forecast attack: {:?}",
            out.iter().map(|c| c.1.opp_wait_attack).collect::<Vec<_>>());
        assert!(out.iter().all(|c| c.1.opp_wait_attack > 0.0));
    }

    #[test]
    fn rise_and_safety() {
        let mut me = PlayerState::new(3, 5);
        me.board = Board::from_strings(&vec!["#########."; 14]);
        me.incoming = vec![Incoming { lines: 8, confirm_at: 2000 }];
        me.ready_at = 1000;
        let mut ms = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
        let mut n = 0;
        for m in ms.iter().filter(|m| { let mut b = me.board; b.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) == 0 }) {
            // before the packet confirms nothing rises; after, 8 rows rise (no attack without a clear)
            assert_eq!(rise_at_lock(&me, m, 1999).0, 0);
            assert_eq!(rise_at_lock(&me, m, 2000).0, 8);
            assert!(!dies_at(&me, m, 1999));
            assert!(dies_at(&me, m, 2000), "8 rows on a 14-row stack block the spawn");
            assert!(wait_safe(&me, m, 1999, 1100));
            assert!(!wait_safe(&me, m, 2000, 1100));
            n += 1;
        }
        assert!(n > 5);
    }
}
