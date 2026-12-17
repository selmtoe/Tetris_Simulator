//! Conditional waits: a piece follows its longest-stall route; when something happens on the opponent's side
//! (its next lock, its attack arriving) the piece is woken mid-route and either keeps stalling or finishes now.
//!
//! - `state_at`: the frame simulator's full state of the piece at a time on its route.
//! - `finish_from`: the fastest continuation from that state to a given placement, checked by replaying the
//!   joined route (prefix + continuation) from spawn with `simulate`.
//! - `lock_by`: the same placement locked as late as possible but no later than a deadline (for "just before the
//!   garbage confirms"), from a wake time on.
//!
//! Every returned route is a whole route from spawn (prefix kept), so the independent replayer can check it.

use super::*;

#[inline]
fn frame_of(rules: &StallRules, at_ms: u32) -> u32 {
    let dt = rules.frame_ms.max(0.001);
    ((((at_ms as f64) / dt - 1e-9).ceil() as i64).max(1)) as u32
}

/// The last frame fully done by `t_ms` (frame k ends at k * dt).
#[inline]
fn frame_done_by(rules: &StallRules, t_ms: u32) -> u32 {
    let dt = rules.frame_ms.max(0.001);
    (((t_ms as f64) / dt + 1e-9).floor() as u32).max(1)
}

#[inline]
fn hold_for(route: &StallRoute, hold: Option<Piece>) -> Option<Piece> { if route.used_hold { hold } else { hold } }

/// State of the piece on `route` after the frames done by `t_ms` (time from the moment the piece is
/// controllable). None when the route has already locked by then.
pub fn state_at(board: &Board, piece: Piece, hold: Option<Piece>, route: &StallRoute, t_ms: u32, rules: &StallRules)
    -> Result<Option<PieceNow>, String> {
    let f = frame_done_by(rules, t_ms);
    match sim_core(board, piece, hold_for(route, hold), route, rules, Some(f))? {
        SimEnd::Locked(..) => Ok(None),
        SimEnd::At(n) => Ok(Some(n)),
    }
}

/// The steps of `route` executed up to and including `frame`.
pub fn prefix_steps(route: &StallRoute, frame: u32, rules: &StallRules) -> Vec<Step> {
    route.steps.iter().copied().filter(|s| frame_of(rules, s.at_ms) <= frame).collect()
}

/// A whole route: `route`'s steps up to `now.frame`, then `suffix`.
fn joined(route: &StallRoute, now: &PieceNow, suffix: &[Step], target: &Placement, rules: &StallRules) -> StallRoute {
    let mut r = route.clone();
    r.placement = *target;
    r.steps = prefix_steps(route, now.frame, rules);
    r.steps.extend_from_slice(suffix);
    r
}

fn same_lock(a: &Placement, b: &Placement) -> bool { place_key(a) == place_key(b) }

/// The fastest continuation from `now` that locks exactly `target` (same cells, piece and spin), found by a
/// breadth-first search over inputs at the earliest allowed frames and then checked by replaying the whole joined
/// route from spawn. Returns the whole route (prefix + continuation) and its lock time (ms from controllable).
pub fn finish_from(board: &Board, piece: Piece, hold: Option<Piece>, route: &StallRoute, now: &PieceNow,
                   target: &Placement, rules: &StallRules) -> Option<(StallRoute, u32)> {
    if now.piece != target.piece { return None; }
    let der = rules.derived();
    let inf = der.input_frames;
    let f0 = match now.last_input_frame { Some(l) => (now.frame + 1).max(l + inf), None => now.frame + 1 };
    let p = now.piece;
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct S { x: i8, y: i8, rot: u8, last: u8 }
    let s0 = S { x: now.x as i8, y: now.y as i8, rot: now.rot, last: now.last };
    let mut seen: FMap<S, ()> = FMap::default();
    let mut layer: Vec<(S, Vec<Action>)> = vec![(s0, Vec::new())];
    seen.insert(s0, ());
    let check = |acts: &[Action], k: usize| -> Option<(StallRoute, u32)> {
        let mut suffix: Vec<Step> = acts.iter().enumerate()
            .map(|(i, &a)| Step { at_ms: rules.frame_to_ms(f0 + i as u32 * inf), action: a }).collect();
        suffix.push(Step { at_ms: rules.frame_to_ms(f0 + k as u32 * inf), action: Action::HARD });
        let r = joined(route, now, &suffix, target, rules);
        match simulate(board, piece, hold, &r, rules) {
            Ok((pl, t)) if same_lock(&pl, target) => { let mut r = r; r.lock_at_ms = t; Some((r, t)) }
            _ => None,
        }
    };
    for depth in 0..=12usize {
        let mut next: Vec<(S, Vec<Action>)> = Vec::new();
        for (s, acts) in layer.iter() {
            let (x, y, rot) = (s.x as i32, s.y as i32, s.rot);
            // hard drop from here
            let gy = board.drop_y(p, rot, x, y);
            let last_after = if gy == y { s.last } else { 0 };
            let pl = Placement { piece: p, rot, x: x as i8, y: gy as i8, spin: spin_of(board, p, rot, x, gy, last_after) };
            if same_lock(&pl, target) {
                if let Some(ok) = check(acts, depth) { return Some(ok); }
            }
            for act in [Action::L, Action::R, Action::CW, Action::CCW, Action::SOFT1] {
                let n = match act {
                    Action::L if board.fits(p, rot, x - 1, y) => Some(S { x: s.x - 1, last: 0, ..*s }),
                    Action::R if board.fits(p, rot, x + 1, y) => Some(S { x: s.x + 1, last: 0, ..*s }),
                    Action::SOFT1 if board.fits(p, rot, x, y - 1) => Some(S { y: s.y - 1, last: 0, ..*s }),
                    Action::CW | Action::CCW if p != Piece::O => {
                        let to = (rot + if act == Action::CW { 1 } else { 3 }) % 4;
                        let (ks, nk) = kicks(p, rot, to);
                        let mut r = None;
                        for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                            let (nx, ny) = (x + kx as i32, y + ky as i32);
                            if board.fits(p, to, nx, ny) {
                                r = Some(S { x: nx as i8, y: ny as i8, rot: to, last: if ki == 4 { 2 } else { 1 } });
                                break;
                            }
                        }
                        r
                    }
                    _ => None,
                };
                if let Some(n) = n {
                    if seen.insert(n, ()).is_none() {
                        let mut a2 = acts.clone();
                        a2.push(act);
                        next.push((n, a2));
                    }
                }
            }
        }
        if next.is_empty() { break; }
        layer = next;
    }
    None
}

/// `target` locked as late as possible but no later than `deadline_ms`, waking at `wake_ms` on `route` (the
/// piece keeps following `route` until it has to finish). None when even finishing at the wake misses the
/// deadline or `target` cannot be reached from the route.
pub fn lock_by(board: &Board, piece: Piece, hold: Option<Piece>, route: &StallRoute, wake_ms: u32, target: &Placement,
               deadline_ms: u32, rules: &StallRules) -> Option<(StallRoute, u32)> {
    if same_lock(&route.placement, target) && route.lock_at_ms <= deadline_ms && route.lock_at_ms >= wake_ms {
        return Some((route.clone(), route.lock_at_ms));
    }
    let now = state_at(board, piece, hold, route, wake_ms, rules).ok()??;
    let (r0, t0) = finish_from(board, piece, hold, route, &now, target, rules)?;
    if t0 > deadline_ms { return None; }
    // latest wake whose fastest finish still makes the deadline: step back from (deadline - finish length)
    let len = t0.saturating_sub(wake_ms);
    let fms = rules.frame_ms.max(0.001);
    let mut t = deadline_ms.saturating_sub(len);
    let mut best = (r0, t0);
    for _ in 0..12 {
        if t <= wake_ms { break; }
        if let Ok(Some(n)) = state_at(board, piece, hold, route, t, rules) {
            if let Some((r, lt)) = finish_from(board, piece, hold, route, &n, target, rules) {
                if lt <= deadline_ms { if lt > best.1 { best = (r, lt); } break; }
            }
        }
        t = t.saturating_sub(fms.ceil() as u32 * 2);
    }
    Some(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Board { Board::default() }

    /// Split every longest-stall route at several times and finish to the same placement from there: the joined
    /// route replays (from spawn) to the same placement, no later than the route's own lock.
    #[test]
    fn finish_from_every_split_reaches_the_placement() {
        let rules = StallRules::default();
        let mut board = empty();
        board.rows[0] = 0x3FF & !(1 << 4);
        for &(b, piece) in &[(empty(), Piece::T), (board, Piece::L), (empty(), Piece::I), (board, Piece::S)] {
            let routes = stall_routes(&b, piece, None, Some(Piece::O), &rules);
            assert!(!routes.is_empty());
            let mut tried = 0;
            let mut ok = 0;
            for r in routes.iter().filter(|r| !r.used_hold).take(12) {
                for frac in [0.1f64, 0.3, 0.5, 0.7, 0.9] {
                    let t = (r.lock_at_ms as f64 * frac) as u32;
                    let Some(now) = state_at(&b, piece, None, r, t, &rules).unwrap() else { continue };
                    tried += 1;
                    if let Some((jr, lt)) = finish_from(&b, piece, None, r, &now, &r.placement, &rules) {
                        let (pl, t2) = simulate(&b, piece, None, &jr, &rules).unwrap();
                        assert!(same_lock(&pl, &r.placement));
                        assert_eq!(t2, lt);
                        assert!(lt <= r.lock_at_ms + 1, "finish {lt} later than the route's own lock {}", r.lock_at_ms);
                        assert!(lt as f64 >= t as f64 - rules.frame_ms);
                        ok += 1;
                    }
                }
            }
            assert!(tried > 0);
            eprintln!("{piece:?}: finished {ok} of {tried} splits");
            assert!(ok * 10 >= tried * 9, "{piece:?}: finished {ok} of {tried} splits");
        }
    }

    #[test]
    fn lock_by_meets_the_deadline() {
        let rules = StallRules::default();
        let b = empty();
        let routes = stall_routes(&b, Piece::T, None, None, &rules);
        let r = routes.iter().max_by_key(|r| r.lock_at_ms).unwrap();
        let dl = r.lock_at_ms / 2;
        let (jr, lt) = lock_by(&b, Piece::T, None, r, 1000, &r.placement, dl, &rules).unwrap();
        assert!(lt <= dl && lt + 400 >= dl, "lock {lt} deadline {dl}");
        let (pl, t2) = simulate(&b, Piece::T, None, &jr, &rules).unwrap();
        assert!(same_lock(&pl, &r.placement) && t2 == lt);
    }
}
