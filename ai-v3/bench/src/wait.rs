//! Waiting (stalling) at the root: the same placement locked as late as the lock-down rules allow.
//!
//! Uses `stall-algo` (Extended Placement Lock Down: 0.5 s lock delay, 15 move/rotate resets, the count restarts
//! when the piece reaches a new lowest row, gravity 1 row/s). The waited move keeps the placement and hold of the
//! move it delays; only its lock time (`time_ms`, from the moment the piece is controllable) and the input route
//! change. Which move to delay, and when, is not decided here.

use stall_algo::{stall_routes, StallRoute, StallRules};
use v3core::game::PlayerState;
use v3core::movegen::Move;
use v3core::piece::CELLS;

fn key(m: &v3core::board::Placement) -> ([(i32, i32); 4], u8, u8) {
    let mut c = [(0, 0); 4];
    for (o, &(dx, dy)) in c.iter_mut().zip(CELLS.get(m.piece, m.rot)) { *o = (m.x as i32 + dx as i32, m.y as i32 + dy as i32); }
    c.sort();
    (c, m.piece as u8, m.spin as u8)
}

/// The longest-stall route for exactly this move (same cells, piece, spin and hold use), or None.
pub fn stall_route(me: &PlayerState, m: &Move, rules: &StallRules) -> Option<StallRoute> {
    let routes = stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), rules);
    let k = key(&m.pl);
    routes.into_iter().find(|r| r.used_hold == m.hold && key(&r.placement) == k)
}

/// `m` delayed to the latest lock: the move with `time_ms` = the route's lock time, and the route.
pub fn wait_max(me: &PlayerState, m: &Move, rules: &StallRules) -> Option<(Move, StallRoute)> {
    let r = stall_route(me, m, rules)?;
    if r.lock_at_ms <= m.time_ms { return None; }
    let mut w = *m;
    w.time_ms = r.lock_at_ms;
    Some((w, r))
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
}
