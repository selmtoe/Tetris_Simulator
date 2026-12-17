//! Waiting (stalling) at the root: the same placement locked as late as the lock-down rules allow.
//!
//! Uses `stall-algo` (Extended Placement Lock Down: 0.5 s lock delay, 15 move/rotate resets, the count restarts
//! when the piece reaches a new lowest row, gravity 1 row/s). The waited move keeps the placement and hold of the
//! move it delays; only its lock time (`time_ms`, from the moment the piece is controllable) and the input route
//! change. Which move to delay, and when, is not decided here; `wait_options` gives the two root candidate
//! variants for one move: `Max` (the longest-stall route) and `BeforeGarbage` (latest lock before the next incoming
//! garbage packet confirms). While we wait the opponent keeps playing: its forecast attack over the waited time is
//! reported by the candidate list (`encode::CandInfo::opp_wait_attack`) so the net can price the wait.

use stall_algo::{simulate, stall_routes, Action, StallRoute, StallRules, Step};
use v3core::encode::WaitKind;
use v3core::game::PlayerState;
use v3core::movegen::Move;
use v3core::piece::CELLS;

fn key(m: &v3core::board::Placement) -> ([(i32, i32); 4], u8, u8) {
    let mut c = [(0, 0); 4];
    for (o, &(dx, dy)) in c.iter_mut().zip(CELLS.get(m.piece, m.rot)) { *o = (m.x as i32 + dx as i32, m.y as i32 + dy as i32); }
    c.sort();
    (c, m.piece as u8, m.spin as u8)
}

/// The longest-stall route for exactly this move (same cells, piece, spin and hold use) in `routes`, or None.
pub fn route_for<'a>(routes: &'a [StallRoute], m: &Move) -> Option<&'a StallRoute> {
    let k = key(&m.pl);
    routes.iter().find(|r| r.used_hold == m.hold && key(&r.placement) == k)
}

/// The longest-stall route for exactly this move (same cells, piece, spin and hold use), or None.
pub fn stall_route(me: &PlayerState, m: &Move, rules: &StallRules) -> Option<StallRoute> {
    let routes = stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), rules);
    route_for(&routes, m).cloned()
}

/// `m` delayed to the latest lock: the move with `time_ms` = the route's lock time, and the route.
pub fn wait_max(me: &PlayerState, m: &Move, rules: &StallRules) -> Option<(Move, StallRoute)> {
    let r = stall_route(me, m, rules)?;
    if r.lock_at_ms <= m.time_ms { return None; }
    let mut w = *m;
    w.time_ms = r.lock_at_ms;
    Some((w, r))
}

/// One waiting variant of a Normal move: the delayed move, its route and which wait it is.
#[derive(Clone, Debug)]
pub struct WaitOption { pub kind: WaitKind, pub mv: Move, pub route: StallRoute }

/// Frame -> step time, the same conversion `stall-algo` uses (`StallRules::frame_to_ms`).
fn frame_to_ms(rules: &StallRules, frame: u32) -> u32 {
    let dt = rules.frame_ms.max(0.001);
    if frame <= 1 { 0 } else { (((frame - 1) as f64 * dt) + 1e-6).floor() as u32 + 1 }
}

/// A route for `m.pl` that locks no later than `target_ms` (time after ready), made by taking the minimum-time
/// route (hold + move inputs done early) and issuing the final HARD at the latest frame <= `target_ms`. The piece
/// is still in the air (or within its lock delay) at that time; if it locks naturally earlier at the same
/// placement, the unexecuted HARD is dropped and that earlier lock is returned. None when this construction does
/// not produce the same placement before `target_ms`.
fn route_hard_at(me: &PlayerState, m: &Move, base: &StallRoute, target_ms: u32, rules: &StallRules) -> Option<StallRoute> {
    let hi = base.min_steps.iter().rposition(|s| s.action == Action::HARD)?;
    let steps: Vec<Step> = base.min_steps[..hi].to_vec();
    let dt = rules.frame_ms.max(0.001);
    // latest frame whose simulated lock time round(frame * dt) is <= target_ms
    let mut f = (target_ms as f64 / dt).floor() as i64 + 1;
    while f > 1 && (f as f64 * dt).round() > target_ms as f64 { f -= 1; }
    if f < 1 { return None; }
    let at = frame_to_ms(rules, f as u32);
    if let Some(last) = steps.last() { if at < last.at_ms.saturating_add(rules.input_ms) { return None; } }
    let hard_t = (f as f64 * dt).round() as u32;
    let hold_piece = if m.hold { me.hold.or(me.queue.first().copied()) } else { None };
    let mut r = base.clone();
    r.steps = steps.clone();
    r.steps.push(Step { at_ms: at, action: Action::HARD });
    match simulate(&me.board, me.current, hold_piece, &r, rules) {
        Ok((pl, t)) => {
            if key(&pl) != key(&m.pl) || t > target_ms { return None; }
            if t + 2 < hard_t {
                // natural lock before the HARD: drop the unexecuted input and check it still locks the same way
                r.steps = steps;
                let (pl2, t2) = simulate(&me.board, me.current, hold_piece, &r, rules).ok()?;
                if key(&pl2) != key(&m.pl) || t2 > target_ms { return None; }
                r.lock_at_ms = t2;
            } else {
                r.lock_at_ms = t;
            }
            Some(r)
        }
        Err(_) => None,
    }
}

/// Fallback for a target earlier than the long route reaches: the latest prefix of the maximum route that
/// locks `m.pl` by itself (natural lock) no later than `target_ms`.
fn route_prefix_before(me: &PlayerState, m: &Move, max: &StallRoute, target_ms: u32, rules: &StallRules) -> Option<StallRoute> {
    let hold_piece = if m.hold { me.hold.or(me.queue.first().copied()) } else { None };
    let k = key(&m.pl);
    let mut best: Option<(u32, Vec<Step>)> = None;
    for n in 0..max.steps.len() {
        let mut r = max.clone();
        r.steps = max.steps[..n].to_vec();
        if let Ok((pl, t)) = simulate(&me.board, me.current, hold_piece, &r, rules) {
            if key(&pl) == k && t <= target_ms && best.as_ref().map_or(true, |b| t > b.0) {
                best = Some((t, r.steps));
            }
        }
    }
    best.map(|(t, steps)| { let mut r = max.clone(); r.steps = steps; r.lock_at_ms = t; r })
}

/// The waiting variants of one move `m` using `routes` (already computed for this position): `Max` when the
/// longest route locks later than the plain move, and `BeforeGarbage` when `me` has a pending-confirming incoming
/// packet: the latest lock strictly before its `confirm_at` (time_ms is after `ready_at`). The caller accounts
/// for the garbage that confirms/rises and the opponent's forecast attack over the waited time.
pub fn wait_options(me: &PlayerState, m: &Move, routes: &[StallRoute], rules: &StallRules) -> Vec<WaitOption> {
    let mut out = Vec::new();
    let Some(rmax) = route_for(routes, m) else { return out };
    if rmax.lock_at_ms > m.time_ms {
        let mut w = *m; w.time_ms = rmax.lock_at_ms;
        out.push(WaitOption { kind: WaitKind::Max, mv: w, route: rmax.clone() });
    }
    let next_confirm = me.incoming.iter().filter(|g| g.lines > 0).map(|g| g.confirm_at).min();
    if let Some(confirm_at) = next_confirm {
        // lock absolute time = ready_at + time_ms; must be strictly before confirm_at
        let target = confirm_at.saturating_sub(me.ready_at).saturating_sub(1);
        if target > m.time_ms {
            let route = if rmax.lock_at_ms <= target {
                if rmax.lock_at_ms > m.time_ms { Some(rmax.clone()) } else { None }
            } else {
                route_hard_at(me, m, rmax, target, rules)
                    .or_else(|| route_prefix_before(me, m, rmax, target, rules))
            };
            if let Some(r) = route {
                if r.lock_at_ms > m.time_ms && r.lock_at_ms <= target {
                    let mut w = *m; w.time_ms = r.lock_at_ms;
                    out.push(WaitOption { kind: WaitKind::BeforeGarbage, mv: w, route: r });
                }
            }
        }
    }
    out
}

thread_local! { static LAST: std::cell::RefCell<Option<StallRoute>> = const { std::cell::RefCell::new(None) }; }

/// The route of the last move `apply_debug_wait` delayed on this thread (taken: the browser bridge sends it once).
pub fn take_last_route() -> Option<StallRoute> { LAST.with(|c| c.borrow_mut().take()) }

/// V3_WAIT=max (debug, for checking execution in the bench and the simulator): every chosen move is delayed to
/// its latest lock. Off by default; nothing decides to wait in normal play yet.
pub fn apply_debug_wait(me: &PlayerState, m: Option<Move>) -> Option<Move> {
    LAST.with(|c| *c.borrow_mut() = None);
    let m = m?;
    if v3core::cfg::var("V3_WAIT").map_or(true, |x| x != "max") { return Some(m); }
    match wait_max(me, &m, &StallRules::default()) {
        Some((w, r)) => { LAST.with(|c| *c.borrow_mut() = Some(r)); Some(w) }
        None => Some(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::game::Incoming;
    use v3core::movegen::gen_moves;

    /// Every move of random positions: its longest-stall route replays (independent frame simulator) to the same
    /// placement at the stated time, and is never shorter than the move's own time.
    #[test]
    fn waited_moves_replay_to_the_same_placement() {
        let rules = StallRules::default();
        let (mut checked, mut none) = (0, 0);
        for seed in 0..12u64 {
            let mut me = PlayerState::new(seed, 5);
            let mut ms = Vec::new();
            for i in 0..(seed as usize % 6) * 2 {
                gen_moves(&me.board, me.current, None, None, false, &mut ms);
                let m = ms[(seed as usize * 31 + i * 7) % ms.len()];
                me.board.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
                me.current = me.queue.remove(0); me.queue.push(me.bag.next());
            }
            gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
            for m in ms.iter().step_by(5) {
                let Some((w, r)) = wait_max(&me, m, &rules) else { none += 1; continue };
                let (pl, t) = stall_algo::simulate(&me.board, me.current, if m.hold { me.hold.or(me.queue.first().copied()) } else { None }, &r, &rules).unwrap();
                assert_eq!(key(&pl), key(&m.pl), "seed {seed}");
                assert!(t.abs_diff(w.time_ms) <= 1, "seed {seed}: lock {t} vs {}", w.time_ms);
                assert!(w.time_ms > m.time_ms);
                checked += 1;
            }
        }
        eprintln!("waited moves checked {checked}, no longer route {none}");
        assert!(checked > 100);
    }

    /// Both wait variants replay to the plain move's placement and never lock earlier than it; the
    /// BeforeGarbage variant locks strictly before the next incoming packet's confirm time and waits as late as
    /// the generated route allows.
    #[test]
    fn wait_options_replay_to_the_same_placement_and_time() {
        let rules = StallRules::default();
        let (mut max_seen, mut before_seen) = (0, 0);
        for seed in 0..8u64 {
            let mut me = PlayerState::new(seed + 40, 5);
            let mut ms = Vec::new();
            for i in 0..(seed as usize % 5) * 2 {
                gen_moves(&me.board, me.current, None, None, false, &mut ms);
                let m = ms[(seed as usize * 17 + i * 5) % ms.len()];
                me.board.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
                me.current = me.queue.remove(0); me.queue.push(me.bag.next());
            }
            me.ready_at = 1000;
            me.incoming.push(Incoming { lines: 1, confirm_at: 2400 });
            gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
            let routes = stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), &rules);
            for m in ms.iter().step_by(9) {
                let opts = wait_options(&me, m, &routes, &rules);
                for o in &opts {
                    let (pl, t) = simulate(&me.board, me.current,
                        if o.mv.hold { me.hold.or(me.queue.first().copied()) } else { None }, &o.route, &rules).unwrap();
                    assert_eq!(key(&pl), key(&m.pl), "seed {seed} kind {:?}", o.kind);
                    assert!(t.abs_diff(o.mv.time_ms) <= 1, "seed {seed}: lock {t} vs {}", o.mv.time_ms);
                    assert!(o.mv.time_ms >= m.time_ms);
                    match o.kind {
                        WaitKind::Max => { assert!(o.mv.time_ms > m.time_ms); max_seen += 1; }
                        WaitKind::BeforeGarbage => {
                            assert!(me.ready_at + o.mv.time_ms < 2400, "not before confirm: {}", o.mv.time_ms);
                            assert!(o.mv.time_ms >= m.time_ms);
                            before_seen += 1;
                        }
                        WaitKind::None => panic!("plain kind in wait_options"),
                    }
                }
            }
        }
        eprintln!("max {max_seen}, before-garbage {before_seen}");
        assert!(max_seen > 50);
        assert!(before_seen > 10);
    }
}
