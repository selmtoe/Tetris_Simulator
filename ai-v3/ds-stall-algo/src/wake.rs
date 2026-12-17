//! Conditional waits: a piece follows its longest-stall route; when something happens on the opponent's side
//! (its next lock, its attack arriving) the piece is woken mid-route and either keeps stalling or finishes now.
//!
//! Frame/time model (chapter 6 of WAIT-THEORY.md; spawn time `s = 0` inside this crate):
//! frame `f >= 1` covers `[tau_s(f), tau_e(f)]` with `tau_e(f) = floor(f * dt + 1e-9)` and
//! `tau_s(f) = tau_e(f - 1) + 1` (`tau_s(1) = 1`); `frame_at(0) = 0`.  A lock in frame `k` happens at `tau_e(k)`.
//!
//! - `state_at`: the frame simulator's full state after the frames done by `t` (`frame_at(t)`), `None` once locked.
//! - `finish_from`: one frame-ordered breadth-first search over inputs from that state to a set of targets,
//!   advancing gravity, lock timer and reset counters exactly like `sim_core`, merging only exactly identical
//!   states at the same frame, and replaying every returned whole route (prefix + continuation) with `simulate`.
//! - `lock_by`: the same placement locked as late as possible but no later than a deadline, from a wake time on.
//!
//! Every returned route is a whole route from spawn (prefix kept), so the independent replayer can check it.

use super::*;
use std::collections::BTreeMap;

pub use super::{frame_at, step_frame, tau_e, tau_s};

/// Cap on the number of distinct states (including the initial state) created by one `finish_from` call.
/// When it is reached, targets not found yet are treated as unreachable (safe side: candidates only shrink).
/// Chosen from the speed measurements in results.md.
pub const FINISH_STATE_CAP: usize = 50_000;

/// Result set R of `finish_from`: `(placement key, used_hold) -> (fastest whole route, lock time)`.
pub type FinishResults = BTreeMap<(u64, bool), (StallRoute, u32)>;

/// Targets of `finish_from`.  The canonical form is `(Placement, used_hold)`; a plain `Placement`
/// target matches either HOLD status.  Both slices and `Vec`s (and arrays) are accepted.
pub trait FinishTargets {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)>;
}
impl FinishTargets for [Placement] {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> {
        self.iter().map(|p| (place_key(p), None)).collect()
    }
}
impl FinishTargets for [(Placement, bool)] {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> {
        self.iter().map(|&(p, h)| (place_key(&p), Some(h))).collect()
    }
}
impl FinishTargets for Vec<Placement> {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> { self.as_slice().finish_targets() }
}
impl FinishTargets for Vec<(Placement, bool)> {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> { self.as_slice().finish_targets() }
}
impl<const N: usize> FinishTargets for [Placement; N] {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> { self.as_slice().finish_targets() }
}
impl<const N: usize> FinishTargets for [(Placement, bool); N] {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> { self.as_slice().finish_targets() }
}
impl<T: FinishTargets + ?Sized> FinishTargets for &T {
    fn finish_targets(&self) -> Vec<(u64, Option<bool>)> { (**self).finish_targets() }
}

/// State of the piece on `route` after the frames done by `t_ms`: `frame_at(t_ms)`.
/// `frame_at(0) = 0` is the state right after spawn (before frame 1).  `None` when the route has already
/// locked by then.  The original state (`piece`, `hold`, and `next` = the piece an empty HOLD brings out)
/// must be passed; `hold_for` is gone.
pub fn state_at(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    t_ms: u32,
    rules: &StallRules,
) -> Result<Option<PieceNow>, String> {
    state_at_frame(board, piece, hold, next, route, frame_at(rules, t_ms), rules)
}

/// `state_at` directly in frame units (after `frame`, where frame 0 is right after spawn).
pub fn state_at_frame(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    frame: u32,
    rules: &StallRules,
) -> Result<Option<PieceNow>, String> {
    match sim_core(board, piece, hold, next, route, rules, None, Some(frame))? {
        SimEnd::Locked(..) => Ok(None),
        SimEnd::At(n) => Ok(Some(n)),
    }
}

/// The steps of `route` executed up to and including `frame` (frame 1 is the legacy `at_ms = 0` step).
pub fn prefix_steps(route: &StallRoute, frame: u32, rules: &StallRules) -> Vec<Step> {
    route.steps.iter().copied().filter(|s| step_frame(rules, s.at_ms) <= frame).collect()
}

#[inline]
#[allow(dead_code)]
fn same_lock(a: &Placement, b: &Placement) -> bool { place_key(a) == place_key(b) }

// ---------------------------------------------------------------------------
// finish_from: exact frame-by-frame state and search
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct BState {
    p: Piece,
    x: i32,
    y: i32,
    rot: u8,
    last: u8,
    lock_timer: f64,
    resets: u32,
    lowest: i32,
    gravity_rem: u32,
    used_hold: bool,
    /// how many frames after the next frame an input first becomes allowed (0 = next frame)
    cd: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BKey {
    lock_timer_bits: u64,
    a: u64,
    b: u64,
}

impl BState {
    fn from_now(now: &PieceNow, inf: u32) -> BState {
        let cd = match now.last_input_frame {
            Some(l) => l.saturating_add(inf).saturating_sub(now.frame + 1),
            None => 0,
        };
        let cd = cd.min(inf.saturating_sub(1));
        BState {
            p: now.piece,
            x: now.x,
            y: now.y,
            rot: now.rot,
            last: now.last,
            lock_timer: now.lock_timer,
            resets: now.resets,
            lowest: now.lowest,
            gravity_rem: now.gravity_rem,
            used_hold: now.used_hold,
            cd,
        }
    }
    #[inline]
    fn key(&self) -> BKey {
        // Same exactness as comparing every field: board coordinates are in small ranges
        // (x in [-16, 47], y/lowest in [-8, 55]), resets/gravity/cd are stored without truncation.
        let a = (self.p as u64 & 7)
            | ((((self.x as i64 + 16) as u64) & 0x3F) << 3)
            | ((((self.y as i64 + 8) as u64) & 0x3F) << 9)
            | (((self.rot as u64) & 3) << 15)
            | (((self.last as u64) & 3) << 17)
            | ((((self.lowest as i64 + 8) as u64) & 0x3F) << 19)
            | ((self.used_hold as u64) << 25)
            | (((self.cd as u64) & 0xFFFF_FFFF) << 26);
        let b = (self.resets as u64) | ((self.gravity_rem as u64) << 32);
        BKey { lock_timer_bits: self.lock_timer.to_bits(), a, b }
    }
}

#[derive(Clone, Copy)]
struct Node {
    st: BState,
    parent: u32,
    action: Option<Action>,
    frame: u32,
}

#[inline]
fn lock_now(st: &BState, board: &Board) -> Placement {
    let spin = spin_of(board, st.p, st.rot, st.x, st.y, st.last);
    Placement { piece: st.p, rot: st.rot, x: st.x as i8, y: st.y as i8, spin }
}

/// Mirrors `Sim::apply_success` in `sim_core`.
#[inline]
fn apply_success(st: &mut BState, rules: &StallRules) {
    let b = bottom_row(st.p, st.rot, st.y);
    let reset_works = if b < st.lowest {
        st.lowest = b;
        st.resets = 0;
        true
    } else if st.resets < rules.max_resets {
        st.resets += 1;
        true
    } else {
        st.resets += 1;
        false
    };
    if reset_works {
        st.lock_timer = 0.0;
    }
}

enum ActionOut {
    /// The action locked the piece immediately (HARD, or grounded with exhausted resets).
    Locked,
    /// The action finished; physics of the same frame still has to run.
    Continue,
}

/// Apply one input at the start of a frame, exactly like `sim_core`.
/// `None` means the input would be a no-op/illegal branch (blocked move/rotation, invalid HOLD):
/// such an input never helps (it changes nothing except consuming the input cooldown), so it is pruned.
fn apply_action_to(
    st: &mut BState,
    act: Action,
    board: &Board,
    hold: Option<Piece>,
    next: Option<Piece>,
    rules: &StallRules,
    der: &Derived,
) -> Option<ActionOut> {
    match act {
        Action::L => {
            if !board.fits(st.p, st.rot, st.x - 1, st.y) { return None; }
            st.x -= 1;
            st.last = 0;
            apply_success(st, rules);
        }
        Action::R => {
            if !board.fits(st.p, st.rot, st.x + 1, st.y) { return None; }
            st.x += 1;
            st.last = 0;
            apply_success(st, rules);
        }
        Action::CW | Action::CCW => {
            if st.p == Piece::O { return None; }
            let dir = if act == Action::CW { 1u8 } else { 3u8 };
            let to = (st.rot + dir) % 4;
            let (ks, nk) = kicks(st.p, st.rot, to);
            let mut done = false;
            for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                let (nx, ny) = (st.x + kx as i32, st.y + ky as i32);
                if board.fits(st.p, to, nx, ny) {
                    st.x = nx;
                    st.y = ny;
                    st.rot = to;
                    st.last = if ki == 4 { 2 } else { 1 };
                    apply_success(st, rules);
                    done = true;
                    break;
                }
            }
            if !done { return None; }
        }
        Action::SOFT1 => {
            if !board.fits(st.p, st.rot, st.x, st.y - 1) { return None; }
            st.y -= 1;
            st.last = 0;
            let b = bottom_row(st.p, st.rot, st.y);
            if b < st.lowest {
                st.lowest = b;
                st.resets = 0;
            }
        }
        Action::HARD => {
            let gy = board.drop_y(st.p, st.rot, st.x, st.y);
            if gy != st.y { st.last = 0; }
            st.y = gy;
            return Some(ActionOut::Locked);
        }
        Action::HOLD => {
            if st.used_hold { return None; }
            let alt = match hold {
                Some(h) => h,
                None => next?,
            };
            if alt == st.p { return None; }
            let (nx, ny) = spawn_pos(board, alt)?;
            st.p = alt;
            st.x = nx;
            st.y = ny;
            st.rot = 0;
            st.last = 0;
            st.lock_timer = 0.0;
            st.resets = 0;
            st.lowest = bottom_row(alt, 0, ny);
            // HOLD gives the new piece a fresh gravity timer, as in `sim_core`.
            st.gravity_rem = if rules.gravity_ms == 0 { 0 } else { der.gravity_frames };
            st.used_hold = true;
        }
    }
    // Immediately grounded with exhausted reset budget: locks when the action finishes.
    if grounded_at(board, st.p, st.rot, st.x, st.y) && st.resets >= rules.max_resets {
        return Some(ActionOut::Locked);
    }
    Some(ActionOut::Continue)
}

/// Physics of one frame after the optional input, exactly like `sim_core`.
/// Returns `Some(placement)` when the piece locks in this frame.
fn physics(st: &mut BState, board: &Board, rules: &StallRules, der: &Derived) -> Option<Placement> {
    let dt = der.dt;
    let gnd = grounded_at(board, st.p, st.rot, st.x, st.y);
    if gnd {
        if st.resets >= rules.max_resets {
            return Some(lock_now(st, board));
        }
        st.lock_timer += dt;
        if st.lock_timer >= rules.lock_ms as f64 - 1e-9 {
            return Some(lock_now(st, board));
        }
    } else {
        st.lock_timer = 0.0;
        if rules.gravity_ms == 0 {
            let gy = board.drop_y(st.p, st.rot, st.x, st.y);
            if gy != st.y {
                st.y = gy;
                st.last = 0;
                let b = bottom_row(st.p, st.rot, st.y);
                if b < st.lowest {
                    st.lowest = b;
                    st.resets = 0;
                }
                if grounded_at(board, st.p, st.rot, st.x, st.y) && st.resets >= rules.max_resets {
                    return Some(lock_now(st, board));
                }
            }
        } else {
            st.gravity_rem = st.gravity_rem.saturating_sub(1);
            if st.gravity_rem == 0 {
                if board.fits(st.p, st.rot, st.x, st.y - 1) {
                    st.y -= 1;
                }
                st.gravity_rem = der.gravity_frames;
                st.last = 0;
                let b = bottom_row(st.p, st.rot, st.y);
                if b < st.lowest {
                    st.lowest = b;
                    st.resets = 0;
                }
                if grounded_at(board, st.p, st.rot, st.x, st.y) && st.resets >= rules.max_resets {
                    return Some(lock_now(st, board));
                }
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn push_child(
    nodes: &mut Vec<Node>,
    seen: &mut FMap<BKey, ()>,
    next_layer: &mut Vec<u32>,
    st: BState,
    parent: u32,
    action: Option<Action>,
    frame: u32,
    cap: usize,
    capped: &mut bool,
) {
    if nodes.len() >= cap {
        *capped = true;
        return;
    }
    let key = st.key();
    if seen.contains_key(&key) {
        return;
    }
    seen.insert(key, ());
    let idx = nodes.len() as u32;
    nodes.push(Node { st, parent, action, frame });
    next_layer.push(idx);
}

/// Try to record a lock outcome against the targets.  The route is joined (prefix from spawn + continuation),
/// replayed from spawn with `simulate`, and only accepted when the replay agrees with the placement key and
/// the predicted lock time.  Returns true when this key was newly inserted.
#[allow(clippy::too_many_arguments)]
fn try_record_lock(
    nodes: &[Node],
    cur: u32,
    frame: u32,
    final_action: Option<Action>,
    pl: Placement,
    used_hold: bool,
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    now: &PieceNow,
    rules: &StallRules,
    specs: &[(u64, Option<bool>)],
    found: &mut [bool],
    results: &mut FinishResults,
) -> bool {
    let pk = place_key(&pl);
    let key = (pk, used_hold);
    let matches = specs.iter().any(|&(tpk, opt)| tpk == pk && opt.map_or(true, |b| b == used_hold));
    if !matches {
        return false;
    }
    let mark_found = |found: &mut [bool]| {
        for (i, &(tpk, opt)) in specs.iter().enumerate() {
            if tpk == pk && opt.map_or(true, |b| b == used_hold) {
                found[i] = true;
            }
        }
    };
    if results.contains_key(&key) {
        // Already verified earlier (which is at the same or an earlier frame).
        mark_found(found);
        return false;
    }
    // Continuation inputs from the root node to `cur`, then the final action of this frame.
    let mut acts: Vec<(u32, Action)> = Vec::new();
    let mut idx = cur;
    while idx != u32::MAX {
        let n = &nodes[idx as usize];
        if let Some(a) = n.action {
            acts.push((n.frame, a));
        }
        idx = n.parent;
    }
    acts.reverse();
    if let Some(a) = final_action {
        acts.push((frame, a));
    }
    let mut steps = prefix_steps(route, now.frame, rules);
    steps.extend(acts.iter().map(|&(f, a)| Step { at_ms: rules.frame_to_ms(f), action: a }));
    let predicted = tau_e(rules, frame);
    let mut r = route.clone();
    r.placement = pl;
    r.used_hold = used_hold;
    r.lock_at_ms = predicted;
    r.steps = steps;
    r.min_lock_at_ms = predicted;
    r.min_steps = r.steps.clone();
    // Reuse the same explicit next as the search (public simulate gets it from route.placement.piece when
    // the hold is empty, which equals `next` for every HOLD branch generated above).
    match simulate(board, piece, hold, &r, rules) {
        Ok((spl, t)) if place_key(&spl) == pk && t == predicted => {
            r.placement = spl;
            r.lock_at_ms = t;
            r.min_lock_at_ms = t;
            r.min_steps = r.steps.clone();
            let _ = next;
            results.insert(key, (r, t));
            mark_found(found);
            true
        }
        _ => false,
    }
}

/// From `now` (the state after `now.frame` on `route`), find the fastest lock for every target by ONE
/// frame-ordered breadth-first search over inputs, including continuation without HARD (gravity / lock delay).
///
/// - `targets`: `(Placement, used_hold)` pairs (or plain placements; see `FinishTargets`).
/// - `frame_limit`: optional last frame to search (do not search frames after it).
/// - `rules`: rules; the original route's remainder is always added as a result for its own placement, so the
///   result set R is never empty.  Every returned whole route is checked by replaying it from spawn with
///   `simulate`.
#[allow(clippy::too_many_arguments)]
pub fn finish_from<T: FinishTargets + ?Sized>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    now: &PieceNow,
    targets: &T,
    frame_limit: Option<u32>,
    rules: &StallRules,
) -> FinishResults {
    finish_from_stats(board, piece, hold, next, route, now, targets, frame_limit, rules, FINISH_STATE_CAP).0
}

/// Same as `finish_from`, with an explicit state cap (for measuring / cap experiments) and returning
/// `(results, states_created, cap_reached)`.
#[allow(clippy::too_many_arguments)]
pub fn finish_from_stats<T: FinishTargets + ?Sized>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    now: &PieceNow,
    targets: &T,
    frame_limit: Option<u32>,
    rules: &StallRules,
    cap: usize,
) -> (FinishResults, usize, bool) {
    finish_from_inner(board, piece, hold, next, route, now, targets, frame_limit, rules, cap, true)
}

/// Internal search. `include_original = false` is used by `lock_by`'s trial calls: there the original
/// route's remainder locks at D(p) > delta and is rejected anyway, and skipping its replay avoids
/// replaying the whole original route once per tried frame.
#[allow(clippy::too_many_arguments)]
fn finish_from_inner<T: FinishTargets + ?Sized>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    now: &PieceNow,
    targets: &T,
    frame_limit: Option<u32>,
    rules: &StallRules,
    cap: usize,
    include_original: bool,
) -> (FinishResults, usize, bool) {
    let der = rules.derived();
    let inf = der.input_frames;
    let mut specs: Vec<(u64, Option<bool>)> = Vec::new();
    for spec in targets.finish_targets() {
        if !specs.contains(&spec) {
            specs.push(spec);
        }
    }
    let mut found = vec![false; specs.len()];
    let mut results: FinishResults = BTreeMap::new();

    let root_state = BState::from_now(now, inf);
    let mut nodes: Vec<Node> = Vec::with_capacity(4096);
    nodes.push(Node { st: root_state, parent: u32::MAX, action: None, frame: now.frame });
    let mut layer: Vec<u32> = vec![0];
    let mut frame = now.frame;
    let mut capped = false;
    let mut seen_next: FMap<BKey, ()> = FMap::with_capacity_and_hasher(1024, Default::default());

    'search: loop {
        if specs.iter().enumerate().all(|(i, _)| found[i]) {
            break;
        }
        let next_frame = frame + 1;
        if let Some(lim) = frame_limit {
            if next_frame > lim {
                break;
            }
        }
        seen_next.clear();
        let mut next_layer: Vec<u32> = Vec::new();
        for &cur in layer.iter() {
            if specs.iter().enumerate().all(|(i, _)| found[i]) {
                break 'search;
            }
            let base = nodes[cur as usize].st;
            // --- no input ---
            {
                let mut st = base;
                if let Some(pl) = physics(&mut st, board, rules, &der) {
                    try_record_lock(
                        &nodes, cur, next_frame, None, pl, st.used_hold, board, piece, hold, next,
                        route, now, rules, &specs, &mut found, &mut results,
                    );
                } else {
                    st.cd = base.cd.saturating_sub(1);
                    push_child(
                        &mut nodes, &mut seen_next, &mut next_layer, st, cur, None, next_frame, cap, &mut capped,
                    );
                }
            }
            // --- inputs (only when the input interval allows one in this frame) ---
            if base.cd == 0 {
                for &act in &[
                    Action::L, Action::R, Action::CW, Action::CCW, Action::SOFT1, Action::HARD, Action::HOLD,
                ] {
                    let mut st = base;
                    match apply_action_to(&mut st, act, board, hold, next, rules, &der) {
                        None => continue,
                        Some(ActionOut::Locked) => {
                            let pl = lock_now(&st, board);
                            try_record_lock(
                                &nodes, cur, next_frame, Some(act), pl, st.used_hold, board, piece, hold,
                                next, route, now, rules, &specs, &mut found, &mut results,
                            );
                        }
                        Some(ActionOut::Continue) => {
                            if let Some(pl) = physics(&mut st, board, rules, &der) {
                                try_record_lock(
                                    &nodes, cur, next_frame, Some(act), pl, st.used_hold, board, piece,
                                    hold, next, route, now, rules, &specs, &mut found, &mut results,
                                );
                            } else {
                                st.cd = inf.saturating_sub(1);
                                push_child(
                                    &mut nodes, &mut seen_next, &mut next_layer, st, cur, Some(act),
                                    next_frame, cap, &mut capped,
                                );
                            }
                        }
                    }
                }
            }
        }
        if specs.iter().enumerate().all(|(i, _)| found[i]) {
            break;
        }
        if capped || next_layer.is_empty() {
            break;
        }
        frame = next_frame;
        layer = next_layer;
    }

    // The original route's remainder is always a candidate for its own placement (so R is never empty).
    if include_original {
        let orig_key = (place_key(&route.placement), route.used_hold);
        if let Ok((pl, t)) = simulate(board, piece, hold, route, rules) {
            if place_key(&pl) == orig_key.0 {
                let replace = match results.get(&orig_key) {
                    Some((_, old_t)) => t < *old_t,
                    None => true,
                };
                if replace {
                    let mut r = route.clone();
                    r.placement = pl;
                    r.lock_at_ms = t;
                    results.insert(orig_key, (r, t));
                }
            }
        }
    }
    let states = nodes.len();
    (results, states, capped)
}

// ---------------------------------------------------------------------------
// lock_by
// ---------------------------------------------------------------------------

/// `target` locked as late as possible but no later than `delta_ms`, on `route` (the original longest-stall
/// route to its own placement `p`), from a wake time `now_ms` on.
///
/// Returns `(t_b, lt, route)` where:
/// - `t_b` is the first time from which this plan cannot be woken (`t < t_b` can wake),
/// - `lt` is the lock time (`lt <= delta_ms`, `t_b <= lt`),
/// - `route` is a whole route from spawn: the original route up to frame `f` + a finish from `state_at(f)`.
///
/// `delta_ms >= D(p)` gives the original route with `t_b = tau_s(K)`, `lt = tau_e(K)` for its lock frame K.
/// Otherwise frames are tried one by one from `f(delta) - 1` down to `f(now) + 1` (no skipping/binary search,
/// because `lt(f)` is not monotone); the first (latest) `f` whose fastest lock of `p` is `<= delta_ms` wins.
/// `None` when no such frame exists (then no W is made; no silent fallback).
pub fn lock_by(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    delta_ms: u32,
    now_ms: u32,
    rules: &StallRules,
) -> Option<(u32, u32, StallRoute)> {
    lock_by_limited(board, piece, hold, next, route, delta_ms, now_ms, rules, u32::MAX, FINISH_STATE_CAP)
}

/// `lock_by` that tries at most `max_back` frames (from `f(delta) - 1` down) and caps each finish search at `cap`
/// states. Giving up only drops this wait (None): the limits never make a wrong plan (WAIT-THEORY 6, speed).
#[allow(clippy::too_many_arguments)]
pub fn lock_by_limited(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &StallRoute,
    delta_ms: u32,
    now_ms: u32,
    rules: &StallRules,
    max_back: u32,
    cap: usize,
) -> Option<(u32, u32, StallRoute)> {
    let d_p = route.lock_at_ms;
    let orig_key = (place_key(&route.placement), route.used_hold);
    if delta_ms >= d_p {
        let k = frame_at(rules, d_p);
        let t_b = tau_s(rules, k);
        let lt = tau_e(rules, k);
        // Waking at or after t_b is too late (the lock frame is already running / done).
        if now_ms >= t_b {
            return None;
        }
        return Some((t_b, lt, route.clone()));
    }
    let f_delta = frame_at(rules, delta_ms);
    let f_now = frame_at(rules, now_ms);
    if f_delta == 0 {
        return None;
    }
    // Any lock time <= delta_ms must be in a frame k with tau_e(k) <= delta_ms.
    let k_max = if tau_e(rules, f_delta) <= delta_ms { f_delta } else { f_delta - 1 };
    // One replay of the original route gives the exact state after every alive frame; states at or
    // after the lock frame are absent (same as `state_at_frame` returning None).
    let states = match sim_states(board, piece, hold, next, route, rules) {
        Ok(v) => v,
        Err(_) => return None,
    };
    let mut f = f_delta - 1;
    let f_stop = f_now.max(f.saturating_sub(max_back));
    let targets = [(route.placement, route.used_hold)];
    while f > f_stop {
        if let Some(now_state) = states.get(f as usize) {
            let (res, _, _) = finish_from_inner(
                board, piece, hold, next, route, now_state, &targets, Some(k_max), rules,
                cap, false,
            );
            if let Some((r, lt)) = res.get(&orig_key) {
                if *lt <= delta_ms {
                    return Some((tau_s(rules, f + 1), *lt, r.clone()));
                }
            }
        }
        if f == 0 {
            break;
        }
        f -= 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Board { Board::default() }

    fn all_frames(rules: &StallRules, max_f: u32) {
        for f in 1..=max_f {
            let ts = tau_s(rules, f);
            let te = tau_e(rules, f);
            assert!(f == 1 || ts > tau_e(rules, f - 1), "tau_s({f})={ts} <= tau_e({})", tau_e(rules, f - 1));
            assert_eq!(frame_at(rules, te), f, "f(tau_e({f})) != {f}");
            assert_eq!(frame_at(rules, ts), f);
            if te > ts {
                assert_eq!(frame_at(rules, ts + 1), f);
            }
        }
        assert_eq!(frame_at(rules, 0), 0);
    }

    #[test]
    fn frame_time_model() {
        let rules = StallRules::default();
        all_frames(&rules, 5000);
        assert_eq!(tau_s(&rules, 1), 1);
        assert_eq!(tau_e(&rules, 0), 0);
        // tau_s(f) equals frame_to_ms(f) for f >= 2.
        for f in 2..=5000u32 {
            assert_eq!(tau_s(&rules, f), rules.frame_to_ms(f));
        }
        // tau_e(k) is the lock time in sim_core: a HARD on frame 1 locks at tau_e(1).
        let e = empty();
        let r: StallRoute = stall_routes(&e, Piece::T, None, None, &rules).into_iter().next().unwrap();
        let hard = StallRoute {
            placement: r.placement,
            used_hold: false,
            lock_at_ms: 0,
            steps: vec![Step { at_ms: 0, action: Action::HARD }],
            min_lock_at_ms: 0,
            min_steps: vec![],
        };
        let (_, t) = simulate(&e, Piece::T, None, &hard, &rules).unwrap();
        assert_eq!(t, tau_e(&rules, 1));
    }

    #[test]
    fn conversion_helpers_roundtrip() {
        let rules = StallRules::default();
        let b = Board::default();
        let routes = stall_routes(&b, Piece::T, None, None, &rules);
        let r = routes.iter().max_by_key(|r| r.lock_at_ms).unwrap();
        let inputs = route_to_inputs(r, &rules);
        let steps = inputs_to_steps(&inputs, &rules).unwrap();
        assert_eq!(route_to_inputs(&StallRoute { steps: steps.clone(), ..r.clone() }, &rules), inputs);
        let r2 = route_from_inputs(r, &inputs, &rules).unwrap();
        assert_eq!(r2.steps, steps);
        assert_eq!(r2.used_hold, r.used_hold);
        let (pl, t) = simulate(&b, Piece::T, None, &r2, &rules).unwrap();
        assert!(same_lock(&pl, &r.placement));
        assert_eq!(t, r.lock_at_ms);
        // Every input index parses back to itself.
        for i in 0..=6u8 {
            assert_eq!(Action::from_u8(i).unwrap().idx(), i);
        }
    }

    #[test]
    fn state_at_t0_and_many_times() {
        let rules = StallRules::default();
        let b = empty();
        let routes = stall_routes(&b, Piece::T, None, None, &rules);
        let r = routes.iter().max_by_key(|r| r.lock_at_ms).unwrap();
        let (sx, sy) = spawn_pos(&b, Piece::T).unwrap();
        let k = frame_at(&rules, r.lock_at_ms);
        let lock_frame_start = tau_s(&rules, k);
        for &t in &[0u32, 1, 2, 16, 17, 33, 34, 50, 100, 1000, r.lock_at_ms / 2, lock_frame_start - 1] {
            if t >= lock_frame_start { continue; }
            let st = state_at(&b, Piece::T, None, None, r, t, &rules).unwrap().unwrap();
            assert_eq!(st.frame, frame_at(&rules, t));
            if t == 0 {
                assert_eq!(st.frame, 0);
                assert_eq!((st.piece, st.x, st.y, st.rot, st.last), (Piece::T, sx, sy, 0, 0));
                assert_eq!(st.lock_timer, 0.0);
                assert_eq!(st.resets, 0);
                assert_eq!(st.lowest, bottom_row(Piece::T, 0, sy));
                assert_eq!(st.last_input_frame, None);
                assert!(!st.used_hold);
            }
        }
        // None at and after the start of the route's lock frame (the lock frame is already done by f(t)).
        assert!(state_at(&b, Piece::T, None, None, r, lock_frame_start, &rules).unwrap().is_none());
        assert!(state_at(&b, Piece::T, None, None, r, r.lock_at_ms, &rules).unwrap().is_none());
        assert!(state_at(&b, Piece::T, None, None, r, r.lock_at_ms + 1, &rules).unwrap().is_none());
        // State at tau_e(f) agrees with the frame the route has done, for many frames.
        for f in [1u32, 2, 5, k / 2, k - 1] {
            if f == 0 || f >= k { continue; }
            let st = state_at(&b, Piece::T, None, None, r, tau_e(&rules, f), &rules).unwrap().unwrap();
            assert_eq!(st.frame, f);
        }
    }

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
                    let Some(now) = state_at(&b, piece, None, Some(Piece::O), r, t, &rules).unwrap() else { continue };
                    tried += 1;
                    let targets = [(r.placement, r.used_hold)];
                    let res = finish_from(&b, piece, None, Some(Piece::O), r, &now, &targets, None, &rules);
                    if let Some((jr, lt)) = res.get(&(place_key(&r.placement), r.used_hold)) {
                        let (pl, t2) = simulate(&b, piece, None, jr, &rules).unwrap();
                        assert!(same_lock(&pl, &r.placement));
                        assert_eq!(t2, *lt);
                        assert!(*lt <= r.lock_at_ms + 1, "finish {lt} later than the route's own lock {}", r.lock_at_ms);
                        assert!(*lt as f64 >= t as f64 - rules.frame_ms);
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
        for &dl in &[r.lock_at_ms / 2, r.lock_at_ms * 3 / 4, r.lock_at_ms - 1] {
            let (t_b, lt, jr) = lock_by(&b, Piece::T, None, None, r, dl, 0, &rules).unwrap();
            assert!(lt <= dl, "lock {lt} deadline {dl}");
            assert!(t_b <= lt, "t_b {t_b} lock {lt}");
            assert!(t_b > 0);
            let (pl, t2) = simulate(&b, Piece::T, None, &jr, &rules).unwrap();
            assert!(same_lock(&pl, &r.placement) && t2 == lt);
        }
        // δ >= D(p): the original route, t_b = tau_s(K), lt = tau_e(K).
        let (t_b, lt, jr) = lock_by(&b, Piece::T, None, None, r, r.lock_at_ms, 0, &rules).unwrap();
        let k = frame_at(&rules, r.lock_at_ms);
        assert_eq!((t_b, lt), (tau_s(&rules, k), tau_e(&rules, k)));
        assert_eq!(jr.lock_at_ms, r.lock_at_ms);
        assert!(lt > r.min_lock_at_ms, "W must be later than the fastest L");
        // Impossible deadline: none.
        assert!(lock_by(&b, Piece::T, None, None, r, 0, 0, &rules).is_none());
    }

    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Rng { Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03) }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: u32) -> u32 { (self.next_u64() % n as u64) as u32 }
    }

    /// Random board: heights 0..=15, holes, garbage rows and overhangs (column stacks with gaps).
    fn random_board(rng: &mut Rng) -> Board {
        let mut b = Board::default();
        let h = rng.below(16) as usize;
        match rng.below(3) {
            0 => {
                for y in 0..h {
                    let mut row = (rng.next_u64() as u16) & v3core::board::FULL;
                    if row == v3core::board::FULL { row &= !(1 << rng.below(10)); }
                    if rng.below(2) == 0 {
                        row = v3core::board::FULL;
                        for _ in 0..1 + rng.below(2) { row &= !(1 << rng.below(10)); }
                    }
                    b.rows[y] = row;
                }
            }
            1 => {
                for y in 0..h {
                    let mut row = v3core::board::FULL;
                    for _ in 0..1 + rng.below(2) { row &= !(1 << rng.below(10)); }
                    b.rows[y] = row;
                }
            }
            _ => {
                // Overhangs: each column gets a random stack whose top cell sticks out over a gap.
                for x in 0..10 {
                    let ch = rng.below(h as u32 + 1) as usize;
                    for y in 0..ch {
                        b.rows[y] |= 1 << x;
                    }
                    if ch >= 2 && rng.below(2) == 0 {
                        b.rows[(rng.below(ch as u32 - 1)) as usize] &= !(1 << x);
                    }
                }
            }
        }
        b
    }

    fn check_results(
        b: &Board,
        piece: Piece,
        hold: Option<Piece>,
        results: &FinishResults,
        expected_orig: (u64, bool),
        context: &str,
    ) {
        assert!(results.contains_key(&expected_orig), "{context}: original remainder missing");
        for (&(pk, uh), (r, lt)) in results.iter() {
            let (pl, t) = simulate(b, piece, hold, r, &StallRules::default())
                .unwrap_or_else(|e| panic!("{context}: replay failed: {e}"));
            assert_eq!(place_key(&pl), pk, "{context}: placement key");
            assert_eq!(t, *lt, "{context}: lock time");
            assert_eq!(r.lock_at_ms, *lt, "{context}: route lock_at_ms");
            assert_eq!(
                r.used_hold,
                r.steps.iter().any(|s| s.action == Action::HOLD),
                "{context}: used_hold flag vs HOLD step"
            );
            assert_eq!(r.used_hold, uh, "{context}: result key used_hold");
        }
    }

    #[test]
    fn hold_cases_empty_nonempty_and_middle() {
        let rules = StallRules::default();
        // (1) empty hold: next J comes out (HOLD uses `next`), route with HOLD in the middle.
        let b = empty();
        let routes = stall_routes(&b, Piece::I, None, Some(Piece::J), &rules);
        assert!(routes.iter().any(|r| r.used_hold));
        for r in routes.iter().filter(|r| r.used_hold) {
            let (pl, t) = simulate(&b, Piece::I, None, r, &rules).unwrap();
            assert!(same_lock(&pl, &r.placement));
            assert_eq!(t, r.lock_at_ms);
            assert_eq!(r.used_hold, r.steps.iter().any(|s| s.action == Action::HOLD));
        }
        let r = routes.iter().filter(|r| r.used_hold && r.placement.piece == Piece::J)
            .max_by_key(|r| r.lock_at_ms).unwrap();
        // state_at at t = 0 is the pristine initial state with used_hold = false.
        let st0 = state_at(&b, Piece::I, None, Some(Piece::J), r, 0, &rules).unwrap().unwrap();
        assert_eq!(st0.frame, 0);
        assert_eq!(st0.piece, Piece::I);
        assert!(!st0.used_hold);
        assert_eq!(st0.last_input_frame, None);
        let hold_pos = r.steps.iter().position(|s| s.action == Action::HOLD).unwrap();
        let hold_frame = step_frame(&rules, r.steps[hold_pos].at_ms);
        if hold_frame > 1 {
            let before = state_at(&b, Piece::I, None, Some(Piece::J), r, tau_e(&rules, hold_frame - 1), &rules)
                .unwrap().unwrap();
            assert!(!before.used_hold);
            assert_eq!(before.piece, Piece::I);
            let after = state_at(&b, Piece::I, None, Some(Piece::J), r, tau_e(&rules, hold_frame), &rules)
                .unwrap().unwrap();
            assert!(after.used_hold);
            assert_eq!(after.piece, Piece::J);
        }
        // A route starting with HOLD carries a HOLD step first (the hold branch's min route does).
        {
            let mut start = r.clone();
            start.steps = r.min_steps.clone();
            start.lock_at_ms = r.min_lock_at_ms;
            start.used_hold = true;
            assert_eq!(start.steps.first().map(|s| s.action), Some(Action::HOLD));
            assert_eq!(step_frame(&rules, start.steps[0].at_ms), 1);
            let (spl, st) = simulate(&b, Piece::I, None, &start, &rules).unwrap();
            assert!(same_lock(&spl, &start.placement));
            assert_eq!(st, start.lock_at_ms);
            let s0 = state_at(&b, Piece::I, None, Some(Piece::J), &start, 0, &rules).unwrap().unwrap();
            assert!(!s0.used_hold);
            let s1 = state_at(&b, Piece::I, None, Some(Piece::J), &start, tau_e(&rules, 1), &rules)
                .unwrap().unwrap();
            assert!(s1.used_hold);
            assert_eq!(s1.piece, Piece::J);
            let now0 = s0;
            let targets = [(start.placement, true)];
            let res = finish_from(&b, Piece::I, None, Some(Piece::J), &start, &now0, &targets, None, &rules);
            check_results(&b, Piece::I, None, &res, (place_key(&start.placement), true), "start HOLD");
            let (rr, _) = res.get(&(place_key(&start.placement), true)).unwrap();
            let (pl2, t2) = simulate(&b, Piece::I, None, rr, &rules).unwrap();
            assert_eq!(place_key(&pl2), place_key(&start.placement));
            assert!(t2 <= start.lock_at_ms);
        }
        // finish_from from a split before and after the HOLD of the middle-HOLD route.
        for frac in [0.2f64, 0.5, 0.8, 0.95] {
            let f = ((frame_at(&rules, r.lock_at_ms) as f64) * frac).floor() as u32;
            let t = tau_e(&rules, f.max(1).min(frame_at(&rules, r.lock_at_ms).saturating_sub(1)));
            let Some(now) = state_at(&b, Piece::I, None, Some(Piece::J), r, t, &rules).unwrap() else { continue };
            let targets = [(r.placement, r.used_hold)];
            let res = finish_from(&b, Piece::I, None, Some(Piece::J), r, &now, &targets, None, &rules);
            check_results(&b, Piece::I, None, &res, (place_key(&r.placement), r.used_hold), "empty hold split");
            let (rr, lt) = res.get(&(place_key(&r.placement), r.used_hold)).unwrap();
            assert!(*lt > t, "new inputs start at f(t)+1, so lock time > t");
            assert!(*lt <= r.lock_at_ms);
            let (pl2, _) = simulate(&b, Piece::I, None, rr, &rules).unwrap();
            assert!(same_lock(&pl2, &r.placement));
        }

        // (2) non-empty hold: hold Some(I), current T -> HOLD brings out I.
        let routes = stall_routes(&b, Piece::T, Some(Piece::I), None, &rules);
        assert!(routes.iter().any(|r| r.used_hold));
        for r in routes.iter().filter(|r| r.used_hold) {
            let (pl, t) = simulate(&b, Piece::T, Some(Piece::I), r, &rules).unwrap();
            assert!(same_lock(&pl, &r.placement));
            assert_eq!(t, r.lock_at_ms);
            assert_eq!(r.placement.piece, Piece::I);
        }
        let r = routes.iter().filter(|r| r.used_hold)
            .max_by_key(|r| r.lock_at_ms).unwrap();
        let hold_pos = r.steps.iter().position(|s| s.action == Action::HOLD).unwrap();
        let hold_frame = step_frame(&rules, r.steps[hold_pos].at_ms);
        if hold_frame > 1 {
            let before = state_at(&b, Piece::T, Some(Piece::I), None, r, tau_e(&rules, hold_frame - 1), &rules)
                .unwrap().unwrap();
            assert!(!before.used_hold);
            assert_eq!(before.piece, Piece::T);
        }
        let after = state_at(&b, Piece::T, Some(Piece::I), None, r, tau_e(&rules, hold_frame), &rules)
            .unwrap().unwrap();
        assert!(after.used_hold);
        assert_eq!(after.piece, Piece::I);
        let fk = frame_at(&rules, r.lock_at_ms);
        let t = tau_e(&rules, (fk * 2 / 3).max(1).min(fk.saturating_sub(1)));
        let now = state_at(&b, Piece::T, Some(Piece::I), None, r, t, &rules).unwrap().unwrap();
        let targets = [(r.placement, true)];
        let res = finish_from(&b, Piece::T, Some(Piece::I), None, r, &now, &targets, None, &rules);
        check_results(&b, Piece::T, Some(Piece::I), &res, (place_key(&r.placement), true), "nonempty hold");
        // A target with used_hold = false for the same placement key must not be satisfied by a HOLD route.
        let targets_false = [(r.placement, false)];
        let res_f = finish_from(&b, Piece::T, Some(Piece::I), None, r, &now, &targets_false, Some(now.frame + 40), &rules);
        for (&(pk, _uh), (rr, lt)) in res_f.iter() {
            assert_eq!(place_key(&rr.placement), pk);
            let (_, t2) = simulate(&b, Piece::T, Some(Piece::I), rr, &rules).unwrap();
            assert_eq!(t2, *lt);
        }
    }

    #[test]
    fn lock_by_random_invariants() {
        let rules = StallRules::default();
        let mut rng = Rng::new(0x10c_b7);
        let mut cases = 0;
        let mut some = 0;
        for case in 0..80u32 {
            let b = random_board(&mut rng);
            let p = all_pieces()[(case as usize) % 7];
            let (hold, next) = match case % 3 {
                0 => (None, None),
                1 => {
                    let mut h = all_pieces()[rng.below(7) as usize];
                    while h == p { h = all_pieces()[rng.below(7) as usize]; }
                    (Some(h), None)
                }
                _ => {
                    let mut nx = all_pieces()[rng.below(7) as usize];
                    while nx == p { nx = all_pieces()[rng.below(7) as usize]; }
                    (None, Some(nx))
                }
            };
            let routes = stall_routes(&b, p, hold, next, &rules);
            let Some(r) = routes.iter().max_by_key(|r| r.lock_at_ms) else { continue };
            let d = r.lock_at_ms;
            // δ >= D(p): original route with t_b = tau_s(K), lt = tau_e(K).
            let k = frame_at(&rules, d);
            let (t_b, lt, jr) = lock_by(&b, p, hold, next, r, d, 0, &rules).unwrap();
            assert_eq!((t_b, lt), (tau_s(&rules, k), tau_e(&rules, k)));
            assert!(t_b <= lt && lt <= d);
            let (pl, t2) = simulate(&b, p, hold, &jr, &rules).unwrap();
            assert_eq!(place_key(&pl), place_key(&r.placement));
            assert_eq!(t2, lt);
            // Deadlines before D(p): invariants and replay; δ = 0 is impossible.
            assert!(lock_by(&b, p, hold, next, r, 0, 0, &rules).is_none());
            for &frac in &[0.1f64, 0.35, 0.7, 0.97] {
                let df = ((k as f64) * frac).floor() as u32;
                let delta = tau_e(&rules, df.max(1));
                if delta >= d { continue; }
                let now_ms = tau_e(&rules, (df / 4).max(0));
                if now_ms >= delta { continue; }
                cases += 1;
                if let Some((t_b, lt, jr)) = lock_by(&b, p, hold, next, r, delta, now_ms, &rules) {
                    some += 1;
                    assert!(lt <= delta, "lt {lt} > delta {delta}");
                    assert!(t_b <= lt, "t_b {t_b} > lt {lt}");
                    assert!(t_b > now_ms, "t_b {t_b} <= now {now_ms}");
                    assert!(lt > now_ms, "lt {lt} <= now {now_ms}");
                    assert!(lt > r.min_lock_at_ms, "W lt {lt} not later than fastest L {}", r.min_lock_at_ms);
                    let (pl, t2) = simulate(&b, p, hold, &jr, &rules).unwrap();
                    assert_eq!(place_key(&pl), place_key(&r.placement));
                    assert_eq!(t2, lt);
                    assert_eq!(jr.lock_at_ms, lt);
                }
            }
        }
        eprintln!("lock_by random: {some} Some of {cases} deadline cases");
        assert!(cases > 150 && some > 30);
        // A deadline shorter than any possible route (0) can never be met.
        let b = empty();
        let r = stall_routes(&b, Piece::T, None, None, &rules).into_iter().max_by_key(|r| r.lock_at_ms).unwrap();
        assert!(lock_by(&b, Piece::T, None, None, &r, 1, 0, &rules).is_none());
        assert!(lock_by(&b, Piece::T, None, None, &r, r.lock_at_ms, r.lock_at_ms, &rules).is_none());
    }

    /// One frame transition of `finish_from`'s private state machine must equal `sim_core` exactly,
    /// including gravity, lock timer/resets and natural locks (also with instant gravity / custom rules).
    #[test]
    fn frame_transition_matches_sim_core() {
        let mut configs = vec![StallRules::default()];
        let mut inst = StallRules::default();
        inst.gravity_ms = 0;
        configs.push(inst);
        let mut custom = StallRules::default();
        custom.lock_ms = 300;
        custom.max_resets = 5;
        custom.gravity_ms = 500;
        custom.margin_ms = 20;
        configs.push(custom);

        let mut rng = Rng::new(0x5eed_1234);
        let acts = [Action::L, Action::R, Action::CW, Action::CCW, Action::SOFT1, Action::HARD, Action::HOLD];
        for rules in configs.iter() {
            let der = rules.derived();
            let inf = der.input_frames;
            let mut checked = 0usize;
            for case in 0..40u32 {
                let b = random_board(&mut rng);
                let p = all_pieces()[(case as usize) % 7];
                let (hold, next) = match case % 2 {
                    0 => (None, None),
                    _ => (Some(all_pieces()[rng.below(7) as usize]), None),
                };
                let routes = stall_routes(&b, p, hold, next, rules);
                for r in routes.iter().take(3) {
                    let k = frame_at(rules, r.lock_at_ms);
                    if k == 0 { continue; }
                    for &fr in &[0u32, 1, k / 3, k / 2, k.saturating_sub(1)] {
                        let f = fr.min(k.saturating_sub(1));
                        let t = if f == 0 { 0 } else { tau_e(rules, f) };
                        let Some(now) = state_at(&b, p, hold, next, r, t, rules).unwrap() else { continue };
                        let base = BState::from_now(&now, inf);
                        let next_frame = now.frame + 1;
                        let prefix = prefix_steps(r, now.frame, rules);
                        // no-input transition
                        {
                            let mut st = base;
                            let pred_lock = physics(&mut st, &b, rules, &der);
                            let mut rr = r.clone();
                            rr.steps = prefix.clone();
                            match sim_core(&b, p, hold, next, &rr, rules, None, Some(next_frame)).unwrap() {
                                SimEnd::Locked(pl, lock_ms) => {
                                    let pl2 = pred_lock.expect("sim_core locked, finish_from did not");
                                    assert_eq!(place_key(&pl), place_key(&pl2), "case {case} no input");
                                    assert_eq!(lock_ms, tau_e(rules, next_frame));
                                    assert_eq!(place_key(&pl), place_key(&lock_now(&st, &b)));
                                }
                                SimEnd::At(pn) => {
                                    assert!(pred_lock.is_none(), "finish_from locked, sim_core did not");
                                    st.cd = base.cd.saturating_sub(1);
                                    let pcd = match pn.last_input_frame {
                                        Some(l) => l.saturating_add(inf).saturating_sub(pn.frame + 1),
                                        None => 0,
                                    }.min(inf.saturating_sub(1));
                                    assert_eq!((st.p, st.x, st.y, st.rot, st.last), (pn.piece, pn.x, pn.y, pn.rot, pn.last), "case {case}");
                                    assert_eq!(st.lock_timer.to_bits(), pn.lock_timer.to_bits());
                                    assert_eq!((st.resets, st.lowest, st.gravity_rem), (pn.resets, pn.lowest, pn.gravity_rem));
                                    assert_eq!(st.used_hold, pn.used_hold);
                                    assert_eq!(st.cd, pcd);
                                }
                            }
                        }
                        if base.cd != 0 { continue; }
                        for &act in &acts {
                            let mut st = base;
                            let out = apply_action_to(&mut st, act, &b, hold, next, rules, &der);
                            let Some(out) = out else { continue };
                            let pred_lock = match out {
                                ActionOut::Locked => Some(lock_now(&st, &b)),
                                ActionOut::Continue => physics(&mut st, &b, rules, &der),
                            };
                            let mut rr = r.clone();
                            rr.steps = prefix.clone();
                            rr.steps.push(Step { at_ms: rules.frame_to_ms(next_frame), action: act });
                            match sim_core(&b, p, hold, next, &rr, rules, None, Some(next_frame)).unwrap() {
                                SimEnd::Locked(pl, lock_ms) => {
                                    let pl2 = pred_lock.expect("sim_core locked, finish_from did not");
                                    assert_eq!(place_key(&pl), place_key(&pl2), "case {case} act {act:?}");
                                    assert_eq!(lock_ms, tau_e(rules, next_frame));
                                }
                                SimEnd::At(pn) => {
                                    assert!(pred_lock.is_none(), "finish_from locked, sim_core did not ({act:?})");
                                    st.cd = inf.saturating_sub(1);
                                    let pcd = match pn.last_input_frame {
                                        Some(l) => l.saturating_add(inf).saturating_sub(pn.frame + 1),
                                        None => 0,
                                    }.min(inf.saturating_sub(1));
                                    assert_eq!((st.p, st.x, st.y, st.rot, st.last), (pn.piece, pn.x, pn.y, pn.rot, pn.last), "case {case} act {act:?}");
                                    assert_eq!(st.lock_timer.to_bits(), pn.lock_timer.to_bits());
                                    assert_eq!((st.resets, st.lowest, st.gravity_rem), (pn.resets, pn.lowest, pn.gravity_rem));
                                    assert_eq!(st.used_hold, pn.used_hold);
                                    assert_eq!(st.cd, pcd);
                                }
                            }
                            checked += 1;
                        }
                    }
                }
            }
            assert!(checked > 100, "rules {:?}: only {checked} action transitions checked", rules);
        }
    }

    #[test]
    fn finish_from_random_2000_cases_replay_agreement() {
        let rules = StallRules::default();
        let mut rng = Rng::new(0x2000_cafe);
        let mut attempted = 0usize;
        let mut returned = 0usize;
        let mut with_hold_step = 0usize;
        for case in 0..2000u32 {
            let b = random_board(&mut rng);
            let p = all_pieces()[(case as usize) % 7];
            let (hold, next) = match case % 3 {
                0 => (None, None),
                1 => {
                    let mut h = all_pieces()[rng.below(7) as usize];
                    while h == p { h = all_pieces()[rng.below(7) as usize]; }
                    (Some(h), None)
                }
                _ => {
                    let mut nx = all_pieces()[rng.below(7) as usize];
                    while nx == p { nx = all_pieces()[rng.below(7) as usize]; }
                    (None, Some(nx))
                }
            };
            let routes = stall_routes(&b, p, hold, next, &rules);
            if routes.is_empty() { continue; }
            // Pick a random route (to cover non-longest ones too) and a random split frame.
            let r = &routes[rng.below(routes.len() as u32) as usize];
            let k = frame_at(&rules, r.lock_at_ms);
            if k <= 1 { continue; }
            let f = rng.below(k); // 0 ..= k-1
            let t = if f == 0 { 0 } else { tau_e(&rules, f) };
            let Some(now) = state_at(&b, p, hold, next, r, t, &rules).unwrap() else { continue };
            assert_eq!(now.frame, f);
            // Original route (or a HOLD route) as target; every returned route must replay exactly.
            let mut targets: Vec<(Placement, bool)> = vec![(r.placement, r.used_hold)];
            // Most cases also ask for one more target (possibly reachable with the other HOLD status).
            if case % 5 == 0 && routes.len() > 1 {
                let r2 = &routes[rng.below(routes.len() as u32) as usize];
                targets.push((r2.placement, r2.used_hold));
            }
            if r.used_hold || routes.iter().any(|x| x.used_hold) { with_hold_step += 1; }
            attempted += 1;
            let res = finish_from(&b, p, hold, next, r, &now, &targets, None, &rules);
            check_results(&b, p, hold, &res, (place_key(&r.placement), r.used_hold), "random 2000");
            for (&(pk, uh), (rr, lt)) in res.iter() {
                returned += 1;
                // New inputs from the wake start at frame f+1, so every result (including the original
                // remainder) locks strictly after t? The original remainder locks at D(p) > t since f<k.
                assert!(*lt > t, "case {case}: lock {lt} <= wake time {t}");
                assert_eq!(place_key(&rr.placement), pk);
                assert_eq!(rr.used_hold, uh);
                // Replayed again independently here.
                let (pl, t2) = simulate(&b, p, hold, rr, &rules).unwrap();
                assert_eq!(place_key(&pl), pk, "case {case}");
                assert_eq!(t2, *lt, "case {case}");
            }
        }
        eprintln!("random replay agreement: {attempted} cases, {returned} returned routes, {with_hold_step} cases with hold routes");
        assert!(attempted >= 2000, "only {attempted} cases");
        assert!(with_hold_step > 200);
    }
}
