//! Longest stall ("wait") route under Puyo Puyo Tetris Extended Placement Lock Down.
//!
//! The search is a max-plus DP over the physically reachable piece states, ordered by the
//! monotone progress tuple `(lowest row reached, successful move/rotation counter, height)`.
//! A full frame-level simulator (`simulate`) is provided independently for checking routes.

use std::collections::BTreeMap;
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default)]
struct FxHasher { hash: u64 }
impl Hasher for FxHasher {
    #[inline] fn finish(&self) -> u64 { self.hash }
    #[inline] fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.hash = (self.hash.rotate_left(5) ^ b as u64).wrapping_mul(0x517cc1b727220a95);
        }
    }
    #[inline] fn write_u8(&mut self, x: u8) { self.hash = (self.hash.rotate_left(5) ^ x as u64).wrapping_mul(0x517cc1b727220a95); }
    #[inline] fn write_u16(&mut self, x: u16) { self.write_u64(x as u64); }
    #[inline] fn write_u32(&mut self, x: u32) { self.write_u64(x as u64); }
    #[inline] fn write_u64(&mut self, x: u64) { self.hash = (self.hash.rotate_left(5) ^ x).wrapping_mul(0x517cc1b727220a95); }
    #[inline] fn write_usize(&mut self, x: usize) { self.write_u64(x as u64); }
    #[inline] fn write_i8(&mut self, x: i8) { self.write_u64(x as i64 as u64); }
    #[inline] fn write_i16(&mut self, x: i16) { self.write_u64(x as i64 as u64); }
    #[inline] fn write_i32(&mut self, x: i32) { self.write_u64(x as i64 as u64); }
    #[inline] fn write_i64(&mut self, x: i64) { self.write_u64(x as u64); }
}
type FMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub use v3core::board::{Board, Placement};
pub use v3core::piece::{Piece, Spin};
use v3core::piece::{kicks, ALL_PIECES, CELLS};
use std::borrow::Borrow;

#[derive(Clone, Debug)]
pub struct StallRules {
    pub lock_ms: u32,
    pub max_resets: u32,
    pub gravity_ms: u32,
    pub soft_ms: u32,
    pub input_ms: u32,
    pub frame_ms: f64,
    pub margin_ms: u32,
}

impl Default for StallRules {
    fn default() -> StallRules {
        StallRules {
            lock_ms: 500,
            max_resets: 15,
            // Puyo Puyo Tetris 2 VS: 36-37 frames per row, constant through a match (runs/p64, 2026-12-17).
            gravity_ms: 600,
            soft_ms: 50,
            input_ms: 50,
            frame_ms: 16.67,
            margin_ms: 34,
        }
    }
}

impl StallRules {
    fn derived(&self) -> Derived {
        let dt = self.frame_ms.max(0.001);
        let ce = |x: f64| (x - 1e-9).ceil() as i64;
        let fl = |x: f64| (x + 1e-9).floor() as i64;
        let lock_frames = ce(self.lock_ms as f64 / dt).max(1) as u32;
        let margin_frames = fl((self.lock_ms as f64 - self.margin_ms as f64) / dt).max(0) as u32;
        let input_frames = ce(self.input_ms as f64 / dt).max(1) as u32;
        let gravity_frames = if self.gravity_ms == 0 {
            0
        } else {
            ce(self.gravity_ms as f64 / dt).max(1) as u32
        };
        Derived {
            dt,
            lock_frames,
            margin_frames: margin_frames.min(lock_frames.saturating_sub(1)),
            input_frames,
            gravity_frames,
        }
    }
    /// Convert a 1-based frame number to the legacy `Step::at_ms` representation.
    /// For frame >= 2 this equals `tau_s(frame)`; frame 1 is the legacy 0 marker.
    pub fn frame_to_ms(&self, frame: u32) -> u32 {
        if frame <= 1 {
            0
        } else {
            tau_s(self, frame)
        }
    }
    #[inline]
    pub fn tau_s(&self, frame: u32) -> u32 { tau_s(self, frame) }
    #[inline]
    pub fn tau_e(&self, frame: u32) -> u32 { tau_e(self, frame) }
    #[inline]
    pub fn frame_at(&self, t_ms: u32) -> u32 { frame_at(self, t_ms) }
}

/// End time of 1-based frame `frame`: `floor(frame * dt + 1e-9)` (spawn time is 0 inside the crate).
#[inline]
pub fn tau_e(rules: &StallRules, frame: u32) -> u32 {
    let dt = rules.frame_ms.max(0.001);
    (frame as f64 * dt + 1e-9).floor() as u32
}

/// Start time of 1-based frame `frame`: `tau_e(frame - 1) + 1`, so `tau_s(1) = 1` and `tau_s(0) = 0`.
#[inline]
pub fn tau_s(rules: &StallRules, frame: u32) -> u32 {
    if frame == 0 {
        0
    } else {
        tau_e(rules, frame - 1) + 1
    }
}

/// The frame `f` containing time `t`: `tau_s(f) <= t <= tau_e(f)`; `frame_at(0) = 0`.
pub fn frame_at(rules: &StallRules, t_ms: u32) -> u32 {
    if t_ms == 0 {
        return 0;
    }
    let dt = rules.frame_ms.max(0.001);
    // Start near the analytic answer, then correct so the result is exact by the definition.
    let mut f = (((t_ms as f64) / dt - 1e-9).ceil() as i64).max(1) as u32;
    while f > 1 && tau_s(rules, f) > t_ms {
        f -= 1;
    }
    while tau_e(rules, f) < t_ms {
        f += 1;
    }
    f
}

/// The frame that a `Step::at_ms` denotes. `at_ms = 0` is the legacy marker for frame 1;
/// every positive time is mapped by `frame_at`.
#[inline]
pub fn step_frame(rules: &StallRules, at_ms: u32) -> u32 {
    if at_ms == 0 { 1 } else { frame_at(rules, at_ms) }
}

#[derive(Clone, Copy, Debug)]
struct Derived {
    dt: f64,
    lock_frames: u32,
    margin_frames: u32,
    input_frames: u32,
    gravity_frames: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    L,
    R,
    CW,
    CCW,
    SOFT1,
    HOLD,
    HARD,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::L => "L",
            Action::R => "R",
            Action::CW => "CW",
            Action::CCW => "CCW",
            Action::SOFT1 => "SOFT1",
            Action::HOLD => "HOLD",
            Action::HARD => "HARD",
        }
    }
    pub fn idx(self) -> u8 {
        match self {
            Action::L => 0,
            Action::R => 1,
            Action::CW => 2,
            Action::CCW => 3,
            Action::SOFT1 => 4,
            Action::HOLD => 5,
            Action::HARD => 6,
        }
    }
    pub fn from_idx(i: u8) -> Action {
        match i {
            0 => Action::L,
            1 => Action::R,
            2 => Action::CW,
            3 => Action::CCW,
            4 => Action::SOFT1,
            5 => Action::HOLD,
            _ => Action::HARD,
        }
    }
    /// Parse the textual action names used by fixtures (`"L"`, `"SOFT1"`, ...).
    pub fn from_str(s: &str) -> Option<Action> {
        Some(match s {
            "L" => Action::L,
            "R" => Action::R,
            "CW" => Action::CW,
            "CCW" => Action::CCW,
            "SOFT1" => Action::SOFT1,
            "HOLD" => Action::HOLD,
            "HARD" => Action::HARD,
            _ => return None,
        })
    }
    /// Parse a `u8` input index (0..=6, same as `idx`).
    pub fn from_u8(i: u8) -> Option<Action> {
        if i <= 6 { Some(Action::from_idx(i)) } else { None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub at_ms: u32,
    pub action: Action,
}

#[derive(Clone, Debug)]
pub struct StallRoute {
    pub placement: Placement,
    pub used_hold: bool,
    pub lock_at_ms: u32,
    pub steps: Vec<Step>,
    /// Minimum-time route for comparison.
    pub min_lock_at_ms: u32,
    pub min_steps: Vec<Step>,
}

/// Convert `Step`s to `(frame, input index)` pairs. `input index` is `Action::idx` (0..=6).
pub fn steps_to_inputs(steps: &[Step], rules: &StallRules) -> Vec<(u32, u8)> {
    steps.iter().map(|s| (step_frame(rules, s.at_ms), s.action.idx())).collect()
}

/// Convert `(frame, input index)` pairs to `Step`s. Frame 1 uses the legacy `at_ms = 0`.
pub fn inputs_to_steps(inputs: &[(u32, u8)], rules: &StallRules) -> Result<Vec<Step>, String> {
    let mut out = Vec::with_capacity(inputs.len());
    for &(frame, input) in inputs {
        let action = Action::from_u8(input).ok_or_else(|| format!("invalid input index {input}"))?;
        if frame == 0 {
            return Err("input frame must be >= 1".into());
        }
        out.push(Step { at_ms: rules.frame_to_ms(frame), action });
    }
    Ok(out)
}

/// Input plan equivalent to `route.steps`: `Vec<(frame, input index)>`.
pub fn route_to_inputs(route: &StallRoute, rules: &StallRules) -> Vec<(u32, u8)> {
    steps_to_inputs(&route.steps, rules)
}

/// Clone `route` and replace its steps with the plan `inputs`, setting `used_hold` to
/// "the route has a HOLD step" (chapter 6).
pub fn route_from_inputs(route: &StallRoute, inputs: &[(u32, u8)], rules: &StallRules) -> Result<StallRoute, String> {
    let steps = inputs_to_steps(inputs, rules)?;
    let mut r = route.clone();
    r.used_hold = steps.iter().any(|s| s.action == Action::HOLD);
    r.steps = steps;
    Ok(r)
}

impl StallRoute {
    pub fn to_inputs(&self, rules: &StallRules) -> Vec<(u32, u8)> { route_to_inputs(self, rules) }
    pub fn from_inputs(&self, inputs: &[(u32, u8)], rules: &StallRules) -> Result<StallRoute, String> {
        route_from_inputs(self, inputs, rules)
    }
}

#[inline]
fn spawn_pos(board: &Board, p: Piece) -> Option<(i32, i32)> {
    if board.fits(p, 0, 4, 19) {
        Some((4, 19))
    } else if board.fits(p, 0, 4, 20) {
        Some((4, 20))
    } else {
        None
    }
}

#[inline]
fn bottom_row(p: Piece, rot: u8, y: i32) -> i32 {
    let mut m = i32::MAX;
    for &(_, dy) in CELLS.get(p, rot) {
        if (dy as i32) < m {
            m = dy as i32;
        }
    }
    y + m
}

#[inline]
fn grounded_at(board: &Board, p: Piece, rot: u8, x: i32, y: i32) -> bool {
    !board.fits(p, rot, x, y - 1)
}

#[inline]
pub fn place_key(pl: &Placement) -> u64 {
    // Same dedupe key as v3core::movegen: sorted final cells + piece + spin status.
    let mut cs = [0u64; 4];
    for (i, &(dx, dy)) in CELLS.get(pl.piece, pl.rot).iter().enumerate() {
        let cx = pl.x as i32 + dx as i32;
        let cy = pl.y as i32 + dy as i32;
        cs[i] = ((cy as u64) & 0x3F) * 16 + ((cx as u64) & 0x0F);
    }
    cs.sort_unstable();
    cs[0]
        | (cs[1] << 10)
        | (cs[2] << 20)
        | (cs[3] << 30)
        | ((pl.piece as u64) << 40)
        | ((pl.spin as u64) << 43)
}

#[inline]
fn place_exact_key(pl: &Placement) -> u64 {
    (pl.piece as u64)
        | ((pl.rot as u64) << 3)
        | (((pl.x as i64 + 4) as u64 & 31) << 5)
        | (((pl.y as i64 + 8) as u64 & 63) << 10)
        | ((pl.spin as u64) << 16)
    }

#[inline]
fn spin_of(board: &Board, p: Piece, rot: u8, x: i32, y: i32, last: u8) -> Spin {    if p != Piece::T || last == 0 {
        Spin::None
    } else {
        board.spin_status(p, rot, x, y, true, last == 2)
    }
}

// ---------------------------------------------------------------------------
// Independent route checker: frame by frame simulator
// ---------------------------------------------------------------------------

pub trait RouteRef {
    fn steps(&self) -> &[Step];
    fn hold_target_piece(&self) -> Option<Piece> {
        None
    }
}
impl RouteRef for [Step] {
    fn steps(&self) -> &[Step] {
        self
    }
}
impl RouteRef for Vec<Step> {
    fn steps(&self) -> &[Step] {
        self
    }
}
impl RouteRef for StallRoute {
    fn steps(&self) -> &[Step] {
        &self.steps
    }
    fn hold_target_piece(&self) -> Option<Piece> {
        Some(self.placement.piece)
    }
}
impl<T: RouteRef + ?Sized> RouteRef for &T {
    fn steps(&self) -> &[Step] {
        (**self).steps()
    }
    fn hold_target_piece(&self) -> Option<Piece> {
        (**self).hold_target_piece()
    }
}

struct Sim {
    board: Board,
    p: Piece,
    x: i32,
    y: i32,
    rot: u8,
    last: u8, // 0 none, 1 rotation, 2 fifth-kick rotation
    lock_timer: f64,
    resets: u32,
    lowest: i32,
    gravity_rem: u32,
    gravity_frames: u32,
}

impl Sim {
    fn apply_success(&mut self, rules: &StallRules, rotation: bool) {
        let b = bottom_row(self.p, self.rot, self.y);
        let reset_works = if b < self.lowest {
            self.lowest = b;
            self.resets = 0;
            true
        } else if self.resets < rules.max_resets {
            self.resets += 1;
            true
        } else {
            self.resets += 1;
            false
        };
        if rotation {
            // last/kick5 were already set by caller
        }
        if reset_works {
            self.lock_timer = 0.0;
        }
    }
    fn lock_placement(&self) -> Placement {
        let spin = spin_of(&self.board, self.p, self.rot, self.x, self.y, self.last);
        Placement {
            piece: self.p,
            rot: self.rot,
            x: self.x as i8,
            y: self.y as i8,
            spin,
        }
    }
}

/// Replay `route` frame by frame with the rules in `rules`.
/// Returns the locked placement and the lock time in milliseconds from spawn (rounded to u32).
pub fn simulate<R: RouteRef + ?Sized, RB: Borrow<StallRules>>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    route: &R,
    rules: RB,
) -> Result<(Placement, u32), String> {
    match sim_core(board, piece, hold, None, route, rules.borrow(), None, None)? {
        SimEnd::Locked(pl, t) => Ok((pl, t)),
        SimEnd::At(_) => Err("internal: stopped without a stop frame".into()),
    }
}

/// The falling piece after a route has run up to (and including) one frame: everything the frame simulator
/// keeps, so a different route can continue from here (`wake::state_at`, `wake::finish_from`).
#[derive(Clone, Debug)]
pub struct PieceNow {
    /// last frame processed (1-based, actions and physics of this frame done)
    pub frame: u32,
    pub piece: Piece,
    pub x: i32,
    pub y: i32,
    pub rot: u8,
    /// 0 none, 1 rotation, 2 fifth-kick rotation
    pub last: u8,
    pub lock_timer: f64,
    pub resets: u32,
    pub lowest: i32,
    pub gravity_rem: u32,
    /// frame of the last executed input (None before the first one)
    pub last_input_frame: Option<u32>,
    pub used_hold: bool,
}

pub(crate) enum SimEnd { Locked(Placement, u32), At(PieceNow) }

pub(crate) fn sim_core<R: RouteRef + ?Sized>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &R,
    rules: &StallRules,
    mut collect: Option<&mut Vec<PieceNow>>,
    stop_frame: Option<u32>,
) -> Result<SimEnd, String> {
    let der = rules.derived();
    let dt = der.dt;
    let steps = route.steps();
    // Convert steps to frames (`frame_at`; at_ms = 0 is the legacy frame-1 marker),
    // enforce input interval.
    let mut acts: Vec<(u32, Action)> = Vec::with_capacity(steps.len());
    let mut prev_frame = 0u32;
    for (i, s) in steps.iter().enumerate() {
        let f = step_frame(rules, s.at_ms);
        if i > 0 {
            if f <= prev_frame || ((f - prev_frame) as f64 * dt + 1e-6 < rules.input_ms as f64) {
                return Err(format!(
                    "input spacing violated at step {i}: frame {f} after frame {prev_frame}"
                ));
            }
        }
        acts.push((f, s.action));
        prev_frame = f;
    }
    let Some((sx, sy)) = spawn_pos(board, piece) else {
        return Err("spawn position blocked".into());
    };
    let mut sim = Sim {
        board: *board,
        p: piece,
        x: sx,
        y: sy,
        rot: 0,
        last: 0,
        lock_timer: 0.0,
        resets: 0,
        lowest: bottom_row(piece, 0, sy),
        gravity_rem: if rules.gravity_ms == 0 { 0 } else { der.gravity_frames },
        gravity_frames: if rules.gravity_ms == 0 { 0 } else { der.gravity_frames },
    };
    let mut hold_piece = hold;
    let mut can_hold = true;
    let mut used_hold = false;
    let mut ai = 0usize;
    let mut last_input: Option<u32> = None;
    let initial = PieceNow {
        frame: 0, piece: sim.p, x: sim.x, y: sim.y, rot: sim.rot, last: sim.last,
        lock_timer: sim.lock_timer, resets: sim.resets, lowest: sim.lowest,
        gravity_rem: sim.gravity_rem, last_input_frame: None, used_hold,
    };
    if let Some(v) = collect.as_deref_mut() {
        v.push(initial.clone());
    }
    if stop_frame == Some(0) {
        return Ok(SimEnd::At(initial));
    }
    let max_frames = 200_000u32;
    for frame in 1..=max_frames {
        // actions due at this frame
        while ai < acts.len() && acts[ai].0 == frame {
            let act = acts[ai].1;
            ai += 1;
            last_input = Some(frame);
            match act {
                Action::L => {
                    if board.fits(sim.p, sim.rot, sim.x - 1, sim.y) {
                        sim.x -= 1;
                        sim.last = 0;
                        sim.apply_success(rules, false);
                    }
                }
                Action::R => {
                    if board.fits(sim.p, sim.rot, sim.x + 1, sim.y) {
                        sim.x += 1;
                        sim.last = 0;
                        sim.apply_success(rules, false);
                    }
                }
                Action::CW | Action::CCW => {
                    if sim.p != Piece::O {
                        let dir = if act == Action::CW { 1u8 } else { 3u8 };
                        let to = (sim.rot + dir) % 4;
                        let (ks, nk) = kicks(sim.p, sim.rot, to);
                        for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                            let (nx, ny) = (sim.x + kx as i32, sim.y + ky as i32);
                            if board.fits(sim.p, to, nx, ny) {
                                sim.x = nx;
                                sim.y = ny;
                                sim.rot = to;
                                sim.last = if ki == 4 { 2 } else { 1 };
                                sim.apply_success(rules, true);
                                break;
                            }
                        }
                    }
                }
                Action::SOFT1 => {
                    if board.fits(sim.p, sim.rot, sim.x, sim.y - 1) {
                        sim.y -= 1;
                        sim.last = 0;
                        let b = bottom_row(sim.p, sim.rot, sim.y);
                        if b < sim.lowest {
                            sim.lowest = b;
                            sim.resets = 0;
                        }
                    }
                }
                Action::HARD => {
                    let gy = board.drop_y(sim.p, sim.rot, sim.x, sim.y);
                    if gy != sim.y {
                        sim.last = 0;
                    }
                    sim.y = gy;
                    let pl = sim.lock_placement();
                    return Ok(SimEnd::Locked(pl, tau_e(rules, frame)));
                }
                Action::HOLD => {
                    if !can_hold {
                        return Err("HOLD used twice".into());
                    }
                    let alt = if let Some(h) = hold_piece {
                        h
                    } else {
                        next.or_else(|| route.hold_target_piece())
                            .ok_or_else(|| "HOLD with empty hold needs the target piece".to_string())?
                    };
                    if alt == sim.p {
                        return Err("HOLD piece equals active piece".into());
                    }
                    let Some((nx, ny)) = spawn_pos(board, alt) else {
                        return Err("held piece spawn blocked".into());
                    };
                    hold_piece = Some(sim.p);
                    sim.p = alt;
                    sim.x = nx;
                    sim.y = ny;
                    sim.rot = 0;
                    sim.last = 0;
                    sim.lock_timer = 0.0;
                    sim.resets = 0;
                    sim.lowest = bottom_row(alt, 0, ny);
                    // HOLD gives the new piece a fresh gravity timer (measured in PPT2, runs/p64).
                    sim.gravity_rem = sim.gravity_frames;
                    can_hold = false;
                    used_hold = true;
                }
            }
            // Immediately grounded with exhausted reset budget: locks when the action finishes.
            let gnow = grounded_at(&board, sim.p, sim.rot, sim.x, sim.y);
            if gnow && sim.resets >= rules.max_resets {
                return Ok(SimEnd::Locked(sim.lock_placement(), tau_e(rules, frame)));
            }
        }
        if ai < acts.len() && acts[ai].0 < frame {
            return Err("internal action ordering error".into());
        }
        // physics for this frame
        let gnd = grounded_at(&board, sim.p, sim.rot, sim.x, sim.y);
        if gnd {
            if sim.resets >= rules.max_resets {
                return Ok(SimEnd::Locked(sim.lock_placement(), tau_e(rules, frame)));
            }
            sim.lock_timer += dt;
            if sim.lock_timer >= rules.lock_ms as f64 - 1e-9 {
                return Ok(SimEnd::Locked(sim.lock_placement(), tau_e(rules, frame)));
            }
        } else {
            sim.lock_timer = 0.0;
            if rules.gravity_ms == 0 {
                let gy = board.drop_y(sim.p, sim.rot, sim.x, sim.y);
                if gy != sim.y {
                    sim.y = gy;
                    sim.last = 0;
                    let b = bottom_row(sim.p, sim.rot, sim.y);
                    if b < sim.lowest {
                        sim.lowest = b;
                        sim.resets = 0;
                    }
                    if grounded_at(&board, sim.p, sim.rot, sim.x, sim.y)
                        && sim.resets >= rules.max_resets
                    {
                        return Ok(SimEnd::Locked(sim.lock_placement(), tau_e(rules, frame)));
                    }
                }
            } else {
                sim.gravity_rem = sim.gravity_rem.saturating_sub(1);
                if sim.gravity_rem == 0 {
                    if board.fits(sim.p, sim.rot, sim.x, sim.y - 1) {
                        sim.y -= 1;
                    }
                    sim.gravity_rem = sim.gravity_frames;
                    sim.last = 0;
                        let b = bottom_row(sim.p, sim.rot, sim.y);
                        if b < sim.lowest {
                            sim.lowest = b;
                            sim.resets = 0;
                        }
                        if grounded_at(&board, sim.p, sim.rot, sim.x, sim.y)
                            && sim.resets >= rules.max_resets
                        {
                            return Ok(SimEnd::Locked(sim.lock_placement(), tau_e(rules, frame)));
                        }
                    }
                }
            }
        if collect.is_some() || stop_frame == Some(frame) {
            let pn = PieceNow {
                frame, piece: sim.p, x: sim.x, y: sim.y, rot: sim.rot, last: sim.last, lock_timer: sim.lock_timer,
                resets: sim.resets, lowest: sim.lowest, gravity_rem: sim.gravity_rem, last_input_frame: last_input,
                used_hold,
            };
            if let Some(v) = collect.as_deref_mut() {
                v.push(pn.clone());
            }
            if stop_frame == Some(frame) {
                return Ok(SimEnd::At(pn));
            }
        }
    }
    let _ = used_hold;
    Err("route did not lock within frame limit".into())
}

/// Replay `route` and collect the state right after every alive frame (`states[0]` is frame 0).
/// States at/after the lock frame are absent.  Used by `wake::lock_by` to get `state_at(f)` for
/// many frames from one replay instead of replaying from spawn once per frame.
pub(crate) fn sim_states<R: RouteRef + ?Sized>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    next: Option<Piece>,
    route: &R,
    rules: &StallRules,
) -> Result<Vec<PieceNow>, String> {
    let mut out: Vec<PieceNow> = Vec::new();
    sim_core(board, piece, hold, next, route, rules, Some(&mut out), None)?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Max-time DP search
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct GState {
    x: i8,
    y: i8,
    rot: u8,
    lowest: i8,
    r: u16,
    last: u8,
    ticks: u8,
    grem: u16,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct AState {
    x: i8,
    y: i8,
    rot: u8,
    lowest: i8,
    r: u16,
    rem: u16,
    cd: u8,
}

const MODE_BIT: u64 = 1u64 << 63;

#[inline]
fn pack_g(s: &GState) -> u64 {
    let mut k = 0u64;
    k |= ((s.x as i32 + 4) as u64) & 31;
    k |= (((s.y as i32 + 8) as u64) & 63) << 5;
    k |= ((s.rot as u64) & 3) << 11;
    k |= ((s.lowest as u64) & 63) << 13;
    k |= ((s.r as u64) & 0xFFFF) << 19;
    k |= ((s.last as u64) & 3) << 35;
    k |= ((s.ticks as u64) & 1) << 37;
    k |= ((s.grem as u64) & 0xFFFF) << 38;
    k
}
#[inline]
fn unpack_g(k: u64) -> GState {
    GState {
        x: ((k & 31) as i32 - 4) as i8,
        y: (((k >> 5) & 63) as i32 - 8) as i8,
        rot: ((k >> 11) & 3) as u8,
        lowest: ((k >> 13) & 63) as i8,
        r: ((k >> 19) & 0xFFFF) as u16,
        last: ((k >> 35) & 3) as u8,
        ticks: ((k >> 37) & 1) as u8,
        grem: ((k >> 38) & 0xFFFF) as u16,
    }
}
#[inline]
fn pack_a(s: &AState) -> u64 {
    let mut k = MODE_BIT;
    k |= ((s.x as i32 + 4) as u64) & 31;
    k |= (((s.y as i32 + 8) as u64) & 63) << 5;
    k |= ((s.rot as u64) & 3) << 11;
    k |= ((s.lowest as u64) & 63) << 13;
    k |= ((s.r as u64) & 0xFFFF) << 19;
    k |= ((s.rem as u64) & 0xFFFF) << 35;
    k |= ((s.cd as u64) & 0xFF) << 51;
    k
}
#[inline]
fn unpack_a(k: u64) -> AState {
    AState {
        x: ((k & 31) as i32 - 4) as i8,
        y: (((k >> 5) & 63) as i32 - 8) as i8,
        rot: ((k >> 11) & 3) as u8,
        lowest: ((k >> 13) & 63) as i8,
        r: ((k >> 19) & 0xFFFF) as u16,
        rem: ((k >> 35) & 0xFFFF) as u16,
        cd: ((k >> 51) & 0xFF) as u8,
    }
}
#[inline]
fn is_air(k: u64) -> bool {
    k & MODE_BIT != 0
}
#[inline]
fn order_key(k: u64) -> (i32, u32, i32) {
    if is_air(k) {
        let s = unpack_a(k);
        (-(s.lowest as i32), s.r as u32, -(s.y as i32))
    } else {
        let s = unpack_g(k);
        (-(s.lowest as i32), s.r as u32, -(s.y as i32))
    }
}

#[derive(Clone, Copy)]
struct Parent {
    prev: u64,
    seq_start: u32,
    seq_len: u8,
}

#[derive(Clone, Copy)]
struct LockRec {
    frame: u32,
    state: u64,
    tail_start: u32,
    tail_len: u8,
}

struct PieceSearch {
    placements: Vec<(Placement, LockRec)>,
    hold_best: Option<(u32, u64)>,
    parents: FMap<u64, Parent>,
    pool: Vec<(u32, Action)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Local {
    x: i32,
    y: i32,
    rot: u8,
    lowest: i32,
    r: u16,
}

#[derive(Clone, Copy)]
enum AirOutKind {
    Lock(Placement),
    Ground {
        x: i8,
        y: i8,
        rot: u8,
        lowest: i8,
        r: u16,
        last: u8,
        ticks: u8,
        grem: u16,
    },
    Air {
        x: i8,
        y: i8,
        rot: u8,
        lowest: i8,
        r: u16,
        cd: u8,
    },
}

#[derive(Clone, Copy)]
struct AirOut {
    kind: AirOutKind,
    /// Packed actions (3 bits each), first at the low bits; frames are relative to fall frame F.
    path_code: u128,
    path_len: u8,
}

struct ActionTable {
    p: Piece,
    t: Vec<u32>,
    min_dy: [i32; 4],
}

impl ActionTable {
    fn new(p: Piece) -> ActionTable {
        let mut min_dy = [0i32; 4];
        for r in 0..4u8 {
            let mut m = i32::MAX;
            for &(_, dy) in CELLS.get(p, r) {
                if (dy as i32) < m { m = dy as i32; }
            }
            min_dy[r as usize] = m;
        }
        ActionTable { p, t: vec![u32::MAX; 16 * 64 * 4 * 5], min_dy }
    }
    #[inline]
    fn bottom(&self, rot: u8, y: i32) -> i32 {
        y + self.min_dy[rot as usize]
    }
    fn calc(&self, board: &Board, x: i32, y: i32, rot: u8, act: Action) -> Option<(i32, i32, u8, u8)> {
        let p = self.p;
        match act {
            Action::L => {
                if board.fits(p, rot, x - 1, y) { Some((x - 1, y, rot, 0)) } else { None }
            }
            Action::R => {
                if board.fits(p, rot, x + 1, y) { Some((x + 1, y, rot, 0)) } else { None }
            }
            Action::CW | Action::CCW => {
                if p == Piece::O { return None; }
                let dir = if act == Action::CW { 1u8 } else { 3u8 };
                let to = (rot + dir) % 4;
                let (ks, nk) = kicks(p, rot, to);
                for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                    let tx = x + kx as i32;
                    let ty = y + ky as i32;
                    if board.fits(p, to, tx, ty) {
                        let l = if p == Piece::T { if ki == 4 { 2 } else { 1 } } else { 0 };
                        return Some((tx, ty, to, l));
                    }
                }
                None
            }
            Action::SOFT1 => {
                if board.fits(p, rot, x, y - 1) { Some((x, y - 1, rot, 0)) } else { None }
            }
            _ => None,
        }
    }
    #[inline]
    fn get(&mut self, board: &Board, x: i32, y: i32, rot: u8, act: Action) -> Option<(i32, i32, u8, u8)> {
        let xi = x + 4;
        let yi = y + 8;
        if (0..16).contains(&xi) && (0..64).contains(&yi) {
            let idx = (((xi as usize * 64 + yi as usize) * 4 + rot as usize) * 5) + act.idx() as usize;
            let v = self.t[idx];
            if v == u32::MAX {
                let enc = match self.calc(board, x, y, rot, act) {
                    Some((nx, ny, nr, l)) => {
                        (1u32 << 30)
                            | (((nx + 4) as u32) & 31)
                            | ((((ny + 8) as u32) & 63) << 5)
                            | (((nr as u32) & 3) << 11)
                            | (((l as u32) & 3) << 13)
                    }
                    None => 1u32,
                };
                self.t[idx] = enc;
                if enc == 1 { return None; }
                return Some((
                    (enc & 31) as i32 - 4,
                    ((enc >> 5) & 63) as i32 - 8,
                    ((enc >> 11) & 3) as u8,
                    ((enc >> 13) & 3) as u8,
                ));
            }
            if v == 1 {
                None
            } else {
                Some((
                    (v & 31) as i32 - 4,
                    ((v >> 5) & 63) as i32 - 8,
                    ((v >> 11) & 3) as u8,
                    ((v >> 13) & 3) as u8,
                ))
            }
        } else {
            self.calc(board, x, y, rot, act)
        }
    }
}

/// Apply one successful action while airborne. Returns (x, y, rot, lowest, r, last_kind).
fn air_apply(
    board: &Board,
    tbl: &mut ActionTable,
    s: Local,
    act: Action,
    max_resets: u16,
) -> Option<(Local, u8)> {
    if s.r >= max_resets {
        return None;
    }
    let Some((nx, ny, nrot, last0)) = tbl.get(board, s.x, s.y, s.rot, act) else {
        return None;
    };
    let is_rot = matches!(act, Action::CW | Action::CCW);
    let bnew = tbl.bottom(nrot, ny);
    let (low2, r2) = if bnew < s.lowest {
        (bnew, 0u16)
    } else if is_rot || act != Action::SOFT1 {
        (s.lowest, (s.r + 1).min(max_resets))
    } else {
        (s.lowest, s.r)
    };
    Some((
        Local {
            x: nx,
            y: ny,
            rot: nrot,
            lowest: low2,
            r: r2,
        },
        last0,
    ))
}

/// Air phase closure between two gravity ticks: either wait for the fall, or pack up to
/// `nmax` actions ending at the fall frame F. All outcomes have next state frame F+1 and
/// lock frame F.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutKey {
    Lock(u64),
    Ground(i8, i8, u8, i8, u8, u8, u16),
    Air(i8, i8, u8, i8, u8),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LKey { x: i32, y: i32, rot: u8, lowest: i32 }

struct AirScratch {
    outs: Vec<AirOut>,
    out_keys: Vec<OutKey>,
    best: Vec<(LKey, u16, u128)>,
    frontier: Vec<(Local, u32, u128)>,
    next: Vec<(Local, u32, u128)>,
    gnd_best: Vec<((LKey, u8), u16)>,
    emitted_air: Vec<Local>,
}
impl AirScratch {
    fn new() -> AirScratch {
        AirScratch {
            outs: Vec::with_capacity(64),
            out_keys: Vec::with_capacity(64),
            best: Vec::with_capacity(64),
            frontier: Vec::with_capacity(64),
            next: Vec::with_capacity(64),
            gnd_best: Vec::with_capacity(16),
            emitted_air: Vec::with_capacity(64),
        }
    }
}

fn air_outcomes(
    board: &Board,
    p: Piece,
    rules: &StallRules,
    der: &Derived,
    tbl: &mut ActionTable,
    init: Local,
    nmax: u32,
    cd_after: u8,
    scr: &mut AirScratch,
) {
    let max_resets = rules.max_resets as u16;
    let inf = der.input_frames;
    let g = der.gravity_frames as u16;
    let AirScratch { outs, out_keys, best, frontier, next, gnd_best, emitted_air } = scr;
    outs.clear();
    out_keys.clear();
    best.clear();
    frontier.clear();
    next.clear();
    gnd_best.clear();
    emitted_air.clear();
    let push_out = |kind: AirOutKind, path_code: u128, path_len: u8, outs: &mut Vec<AirOut>, keys: &mut Vec<OutKey>| {
        let k = match &kind {
            AirOutKind::Lock(pl) => OutKey::Lock(place_key(pl)),
            AirOutKind::Ground { x, y, rot, lowest, last, ticks, grem, .. } => {
                OutKey::Ground(*x, *y, *rot, *lowest, *last, *ticks, *grem)
            }
            AirOutKind::Air { x, y, rot, lowest, cd, .. } => {
                OutKey::Air(*x, *y, *rot, *lowest, *cd)
            }
        };
        let new_r = match &kind {
            AirOutKind::Lock(_) => 0u16,
            AirOutKind::Ground { r, .. } => *r,
            AirOutKind::Air { r, .. } => *r,
        };
        if let Some(pos) = keys.iter().position(|&k2| k2 == k) {
            let old_r = match &outs[pos].kind {
                AirOutKind::Lock(_) => 0u16,
                AirOutKind::Ground { r, .. } => *r,
                AirOutKind::Air { r, .. } => *r,
            };
            if new_r < old_r {
                outs[pos] = AirOut { kind, path_code, path_len };
            }
        } else {
            keys.push(k);
            outs.push(AirOut { kind, path_code, path_len });
        }
    };
    // --- no action: wait for the gravity fall at F ---
    {
        let y2 = init.y - 1;
        let b2 = tbl.bottom(init.rot, y2);
        let (low2, r2) = if b2 < init.lowest { (b2, 0u16) } else { (init.lowest, init.r) };
        let gf = grounded_at(board, p, init.rot, init.x, y2);
        if gf && r2 >= max_resets {
            push_out(AirOutKind::Lock(Placement { piece: p, rot: init.rot, x: init.x as i8, y: y2 as i8, spin: Spin::None }), 0, 0, outs, out_keys);
        } else if gf {
            push_out(AirOutKind::Ground {
                x: init.x as i8, y: y2 as i8, rot: init.rot, lowest: low2 as i8,
                r: r2, last: 0, ticks: 0, grem: g,
            }, 0, 0, outs, out_keys);
        } else {
            push_out(AirOutKind::Air {
                x: init.x as i8, y: y2 as i8, rot: init.rot, lowest: low2 as i8,
                r: r2, cd: cd_after,
            }, 0, 0, outs, out_keys);
        }
    }
    // --- action sequences packed ending at F ---
    let lkey = |s: Local| LKey { x: s.x, y: s.y, rot: s.rot, lowest: s.lowest };
    best.push((lkey(init), init.r, 0));
    frontier.push((init, 0, 0));
    let acts_try = [Action::L, Action::R, Action::CW, Action::CCW];
    while !frontier.is_empty() {
        next.clear();
        for &(st, depth, code) in frontier.iter() {
            if depth >= nmax {
                break;
            }
            let d8 = (depth + 1) as u8;
            for &act in acts_try.iter() {
                let Some((st2, last_new)) = air_apply(board, tbl, st, act, max_resets) else { continue; };
                let code2 = code | ((act.idx() as u128) << (3 * depth));
                let gnow = grounded_at(board, p, st2.rot, st2.x, st2.y);
                if gnow {
                    let gk = (lkey(st2), last_new);
                    let mut imp = true;
                    let mut found = false;
                    for (k, r) in gnd_best.iter_mut() {
                        if *k == gk { found = true; if st2.r < *r { *r = st2.r; } else { imp = false; } break; }
                    }
                    if !imp { continue; }
                    if !found { gnd_best.push((gk, st2.r)); }
                    if st2.r >= max_resets {
                        let pl = Placement {
                            piece: p, rot: st2.rot, x: st2.x as i8, y: st2.y as i8,
                            spin: spin_of(board, p, st2.rot, st2.x, st2.y, last_new),
                        };
                        push_out(AirOutKind::Lock(pl), code2, d8, outs, out_keys);
                    } else {
                        push_out(AirOutKind::Ground {
                            x: st2.x as i8, y: st2.y as i8, rot: st2.rot, lowest: st2.lowest as i8,
                            r: st2.r, last: last_new, ticks: 1, grem: 1,
                        }, code2, d8, outs, out_keys);
                    }
                } else {
                    let k2 = lkey(st2);
                    let mut imp = true;
                    let mut found = false;
                    for (k, r, _) in best.iter_mut() {
                        if *k == k2 { found = true; if st2.r < *r { *r = st2.r; } else { imp = false; } break; }
                    }
                    if !imp { continue; }
                    if !found { best.push((k2, st2.r, code2)); }
                    if !emitted_air.contains(&st2) {
                        emitted_air.push(st2);
                        let y2 = st2.y - 1;
                        let b2 = tbl.bottom(st2.rot, y2);
                        let (low3, r3) = if b2 < st2.lowest { (b2, 0u16) } else { (st2.lowest, st2.r) };
                        let gf = grounded_at(board, p, st2.rot, st2.x, y2);
                        if gf && r3 >= max_resets {
                            let pl = Placement { piece: p, rot: st2.rot, x: st2.x as i8, y: y2 as i8, spin: Spin::None };
                            push_out(AirOutKind::Lock(pl), code2, d8, outs, out_keys);
                        } else if gf {
                            push_out(AirOutKind::Ground {
                                x: st2.x as i8, y: y2 as i8, rot: st2.rot, lowest: low3 as i8,
                                r: r3, last: 0, ticks: 0, grem: g,
                            }, code2, d8, outs, out_keys);
                        } else {
                            push_out(AirOutKind::Air {
                                x: st2.x as i8, y: y2 as i8, rot: st2.rot, lowest: low3 as i8,
                                r: r3, cd: (inf - 1) as u8,
                            }, code2, d8, outs, out_keys);
                        }
                    }
                    if (depth + 1) < nmax {
                        next.push((st2, depth + 1, code2));
                    }
                }
            }
        }
        std::mem::swap(frontier, next);
    }
}


type AirDomKey = (i8, i8, u8);

fn accept_air(
    dom: &mut FMap<AirDomKey, Vec<(u16, i8, u32)>>,
    target: u64,
    start_frame: u32,
    g: u32,
    maxr: usize,
) -> bool {
    let s = unpack_a(target);
    let r = s.r;
    let lowest = s.lowest;
    let fall = start_frame + g - 1;
    let list = dom.entry((s.x, s.y, s.rot)).or_default();
    for &(er, el, ef) in list.iter() {
        if er <= r && el >= lowest && ef >= fall {
            return false;
        }
    }
    list.retain(|&(er, el, ef)| !(r <= er && lowest >= el && fall >= ef));
    list.push((r, lowest, fall));
    let _ = maxr;
    true
}

type GroundDomKey = (i8, i8, u8, u8, u8);

fn accept_ground(
    dom: &mut FMap<GroundDomKey, Vec<(u16, u32, u16, i8)>>,
    target: u64,
    start_frame: u32,
    maxr: usize,
) -> bool {
    let s = unpack_g(target);
    let grem = s.grem;
    let r = s.r;
    let lowest = s.lowest;
    let list = dom
        .entry((s.x, s.y, s.rot, s.last, s.ticks))
        .or_default();
    for &(er, ef, eg, el) in list.iter() {
        if er <= r && ef >= start_frame && eg >= grem && el >= lowest {
            return false;
        }
    }
    list.retain(|&(er, ef, eg, el)| {
        !(r <= er && start_frame >= ef && grem >= eg && lowest >= el)
    });
    list.push((r, start_frame, grem, lowest));
    let _ = maxr;
    true
}

type AirCacheKey = (i32, i32, u8, i32, u16, u8, u32, u8);

#[derive(Clone, Copy)]
struct CachedOuts {
    start: u32,
    len: u16,
}

fn cached_air_outcomes(
    cache: &mut FMap<AirCacheKey, CachedOuts>,
    pool: &mut Vec<AirOut>,
    scr: &mut AirScratch,
    board: &Board,
    p: Piece,
    rules: &StallRules,
    der: &Derived,
    tbl: &mut ActionTable,
    init: Local,
    rem: u32,
    cd: u32,
) -> CachedOuts {
    let inf = der.input_frames;
    let nmax = if cd <= rem.saturating_sub(1) {
        ((rem - 1 - cd) / inf + 1).min(42)
    } else {
        0
    };
    let cd_after = cd.saturating_sub(rem) as u8;
    let key = (init.x, init.y, init.rot, init.lowest, init.r, cd as u8, nmax, cd_after);
    if let Some(&v) = cache.get(&key) {
        return v;
    }
    air_outcomes(board, p, rules, der, tbl, init, nmax, cd_after, scr);
    let start = pool.len() as u32;
    let len = scr.outs.len() as u16;
    pool.extend_from_slice(&scr.outs);
    let v = CachedOuts { start, len };
    cache.insert(key, v);
    v
}
fn search_max(
    board: &Board,
    piece: Piece,
    rules: &StallRules,
    seed_cd: u8,
    seed_rem_in: u16,
) -> Option<PieceSearch> {
    let der = rules.derived();
    let (sx, sy) = spawn_pos(board, piece)?;
    let max_resets = rules.max_resets;
    let lf = der.lock_frames;
    let mf = der.margin_frames;
    let inf = der.input_frames;
    let gf = der.gravity_frames;
    let instant = gf == 0;
    let g = if instant { 1u16 } else { gf as u16 };
    let seed_g = if seed_rem_in == 0 { g } else { seed_rem_in };
    let p = piece;
    let mut tbl = ActionTable::new(p);
    let spawn_bottom = bottom_row(p, 0, sy);
    let spawn_grounded = grounded_at(board, p, 0, sx, sy);
    let seed = if spawn_grounded {
        pack_g(&GState {
            x: sx as i8,
            y: sy as i8,
            rot: 0,
            lowest: spawn_bottom as i8,
            r: 0,
            last: 0,
            ticks: 0,
            grem: if instant { g } else { seed_g },
        })
    } else {
        pack_a(&AState {
            x: sx as i8,
            y: sy as i8,
            rot: 0,
            lowest: spawn_bottom as i8,
            r: 0,
            rem: if instant { 1 } else { seed_g },
            cd: seed_cd,
        })
    };

    let mut best: FMap<u64, u32> = FMap::with_capacity_and_hasher(4096, Default::default());
    let mut expanded: FMap<u64, u32> = FMap::with_capacity_and_hasher(4096, Default::default());
    let mut parents: FMap<u64, Parent> = FMap::with_capacity_and_hasher(4096, Default::default());
    let mut pool: Vec<(u32, Action)> = Vec::with_capacity(4096);
    let mut buckets: BTreeMap<(i32, u32, i32), Vec<u64>> = BTreeMap::new();
    best.insert(seed, 1);
    buckets.entry(order_key(seed)).or_default().push(seed);
    let mut lock_map: FMap<u64, (Placement, LockRec)> = FMap::default();
    let mut hold_best: Option<(u32, u64)> = None;
    let mut air_cache: FMap<AirCacheKey, CachedOuts> = FMap::default();
    let mut air_pool: Vec<AirOut> = Vec::with_capacity(4096);
    let mut air_scr = AirScratch::new();
    // Pareto frontier per (x, y, rot, lowest): max fall frame seen for each reset count.
    // A state with <= resets and >= next-fall frame dominates another air state.
    let maxr_tab = max_resets as usize + 1;
    let mut air_dom: FMap<AirDomKey, Vec<(u16, i8, u32)>> = FMap::default();
    let mut ground_dom: FMap<GroundDomKey, Vec<(u16, u32, u16, i8)>> = FMap::default();
    let mut scratch: Vec<(u32, Action)> = Vec::with_capacity(48);

    #[allow(clippy::too_many_arguments)]
    fn relax(
        target: u64,
        frame: u32,
        prev: u64,
        acts: &[(u32, Action)],
        best: &mut FMap<u64, u32>,
        expanded: &FMap<u64, u32>,
        parents: &mut FMap<u64, Parent>,
        pool: &mut Vec<(u32, Action)>,
        buckets: &mut BTreeMap<(i32, u32, i32), Vec<u64>>,
    ) {
        if expanded.contains_key(&target) {
            return;
        }
        let improve = match best.get(&target) {
            Some(&old) => frame > old,
            None => true,
        };
        if !improve {
            return;
        }
        let seq_start = pool.len() as u32;
        pool.extend_from_slice(acts);
        let seq_len = acts.len() as u8;
        best.insert(target, frame);
        parents.insert(
            target,
            Parent {
                prev,
                seq_start,
                seq_len,
            },
        );
        buckets.entry(order_key(target)).or_default().push(target);
    }
    if is_air(seed) {
        accept_air(&mut air_dom, seed, 1, seed_g as u32, maxr_tab);
    } else {
        accept_ground(&mut ground_dom, seed, 1, maxr_tab);
    }
    macro_rules! relax_g {
        ($tg:expr, $fr:expr, $key:expr, $acts:expr) => {{
            let tg = $tg;
            let fr = $fr;
            if accept_ground(&mut ground_dom, tg, fr, maxr_tab) {
                relax(tg, fr, $key, $acts, &mut best, &expanded, &mut parents, &mut pool, &mut buckets);
            }
        }};
    }
    macro_rules! relax_a {
        ($tg:expr, $fr:expr, $key:expr, $acts:expr) => {{
            let tg = $tg;
            let fr = $fr;
            if accept_air(&mut air_dom, tg, fr, g as u32, maxr_tab) {
                relax(tg, fr, $key, $acts, &mut best, &expanded, &mut parents, &mut pool, &mut buckets);
            }
        }};
    }
    while let Some((_, keys)) = buckets.pop_first() {
        for key in keys {
            let Some(&f) = best.get(&key) else { continue };
            if let Some(&ef) = expanded.get(&key) {
                if ef >= f {
                    continue;
                }
            }
            expanded.insert(key, f);
            if is_air(key) {
                let s = unpack_a(key);
                let x = s.x as i32;
                let y = s.y as i32;
                let rot = s.rot;
                let lowest = s.lowest as i32;
                let r = s.r;
                let cd = s.cd as u32;
                if instant {
                    // Spawn-time snap: gravity is instantaneous. Frame 1 may carry one input
                    // (unless a HOLD on the same frame consumed the input cooldown).
                    let gy = board.drop_y(p, rot, x, y);
                    let gb = tbl.bottom(rot, gy);
                    let (low2, r2) = if gb < lowest { (gb, 0u16) } else { (lowest, r) };
                    let tgt = pack_g(&GState {
                        x: x as i8, y: gy as i8, rot, lowest: low2 as i8,
                        r: r2, last: 0, ticks: 0, grem: 1,
                    });
                    relax_g!(tgt, 2, key, &[]);
                    if cd == 0 {
                        for act in [Action::L, Action::R, Action::CW, Action::CCW, Action::SOFT1] {
                            let st = Local { x, y, rot, lowest, r };
                            let Some((st2, last_new)) = air_apply(board, &mut tbl, st, act, max_resets as u16) else {
                                continue;
                            };
                            let prefix = [(1u32, act)];
                            if grounded_at(board, p, st2.rot, st2.x, st2.y) {
                                if st2.r >= max_resets as u16 {
                                    let pl = Placement {
                                        piece: p, rot: st2.rot, x: st2.x as i8, y: st2.y as i8,
                                        spin: spin_of(board, p, st2.rot, st2.x, st2.y, last_new),
                                    };
                                    let start = pool.len() as u32;
                                    pool.push((1, act));
                                    let k = place_key(&pl);
                                    if lock_map.get(&k).map_or(true, |(_, old)| 1 > old.frame) {
                                        lock_map.insert(k, (pl, LockRec { frame: 1, state: key, tail_start: start, tail_len: 1 }));
                                    }
                                } else {
                                    let tgt = pack_g(&GState {
                                        x: st2.x as i8, y: st2.y as i8, rot: st2.rot,
                                        lowest: st2.lowest as i8, r: st2.r, last: last_new,
                                        ticks: 1, grem: 1,
                                    });
                                    relax_g!(tgt, 2, key, &prefix);
                                }
                            } else {
                                let gy2 = board.drop_y(p, st2.rot, st2.x, st2.y);
                                let gb2 = tbl.bottom(st2.rot, gy2);
                                let (low3, r3) = if gb2 < st2.lowest { (gb2, 0u16) } else { (st2.lowest, st2.r) };
                                if r3 >= max_resets as u16 {
                                    let pl = Placement {
                                        piece: p, rot: st2.rot, x: st2.x as i8, y: gy2 as i8, spin: Spin::None,
                                    };
                                    let start = pool.len() as u32;
                                    pool.push((1, act));
                                    let k = place_key(&pl);
                                    if lock_map.get(&k).map_or(true, |(_, old)| 1 > old.frame) {
                                        lock_map.insert(k, (pl, LockRec { frame: 1, state: key, tail_start: start, tail_len: 1 }));
                                    }
                                } else {
                                    let tgt = pack_g(&GState {
                                        x: st2.x as i8, y: gy2 as i8, rot: st2.rot,
                                        lowest: low3 as i8, r: r3, last: 0, ticks: 0, grem: 1,
                                    });
                                    relax_g!(tgt, 2, key, &prefix);
                                }
                            }
                        }
                    }
                    continue;
                }
                // HOLD candidate: alive at the fall frame F if input cooldown allows it.
                let rem0 = s.rem as u32;
                let fall_frame = f + rem0 - 1;
                if cd <= rem0 - 1 && hold_best.map_or(true, |(hb, _)| fall_frame > hb) {
                    hold_best = Some((fall_frame, key));
                }
                let init = Local { x, y, rot, lowest, r };
                let range = cached_air_outcomes(
                    &mut air_cache, &mut air_pool, &mut air_scr,
                    board, p, rules, &der, &mut tbl, init, rem0, cd,
                );
                for idx in range.start as usize..range.start as usize + range.len as usize {
                    let out = air_pool[idx];
                    scratch.clear();
                    let n_act = out.path_len as usize;
                    for i in 0..n_act {
                        let ai = ((out.path_code >> (3 * i)) & 7) as u8;
                        let a = Action::from_idx(ai);
                        let off = -((n_act - 1 - i) as i32) * inf as i32;
                        scratch.push(((fall_frame as i32 + off) as u32, a));
                    }
                    match &out.kind {
                        AirOutKind::Lock(pl) => {
                            let start = pool.len() as u32;
                            pool.extend_from_slice(&scratch);
                            let k = place_key(pl);
                            let better = match lock_map.get(&k) {
                                Some((_, old)) => fall_frame > old.frame,
                                None => true,
                            };
                            if better {
                                lock_map.insert(
                                    k,
                                    (
                                        *pl,
                                        LockRec {
                                            frame: fall_frame,
                                            state: key,
                                            tail_start: start,
                                            tail_len: scratch.len() as u8,
                                        },
                                    ),
                                );
                            }
                        }
                        AirOutKind::Ground { x, y, rot, lowest, r, last, ticks, grem } => {
                            let tgt = pack_g(&GState {
                                x: *x,
                                y: *y,
                                rot: *rot,
                                lowest: *lowest,
                                r: *r,
                                last: *last,
                                ticks: *ticks,
                                grem: *grem,
                            });
                            relax_g!(tgt, fall_frame + 1, key, &scratch);
                        }
                        AirOutKind::Air { x, y, rot, lowest, r, cd } => {
                            let tgt = pack_a(&AState {
                                x: *x,
                                y: *y,
                                rot: *rot,
                                lowest: *lowest,
                                r: *r,
                                rem: g,
                                cd: *cd,
                            });
                            relax_a!(tgt, fall_frame + 1, key, &scratch);
                        }
                    }
                }
            } else {
                let s = unpack_g(key);
                let x = s.x as i32;
                let y = s.y as i32;
                let rot = s.rot;
                let lowest = s.lowest as i32;
                let r = s.r;
                let last = s.last;
                let ticks = s.ticks as u32;
                let grem = s.grem as u32;
                // natural timer lock
                let lock_frame = f + lf.saturating_sub(1).saturating_sub(ticks);
                let pl = Placement {
                    piece: p,
                    rot,
                    x: x as i8,
                    y: y as i8,
                    spin: spin_of(board, p, rot, x, y, last),
                };
                {
                    let k = place_key(&pl);
                    let better = match lock_map.get(&k) {
                        Some((_, old)) => lock_frame > old.frame,
                        None => true,
                    };
                    if better {
                        lock_map.insert(
                            k,
                            (
                                pl,
                                LockRec {
                                    frame: lock_frame,
                                    state: key,
                                    tail_start: 0,
                                    tail_len: 0,
                                },
                            ),
                        );
                    }
                }
                if hold_best.map_or(true, |(hb, _)| lock_frame > hb) {
                    hold_best = Some((lock_frame, key));
                }
                let d = if ticks <= mf { mf - ticks } else { 0 };
                let a_frame = f + d;
                for act in [Action::L, Action::R, Action::CW, Action::CCW] {
                    let Some((nx, ny, nrot, last_new)) = tbl.get(board, x, y, rot, act) else {
                        continue;
                    };
                    let bnew = tbl.bottom(nrot, ny);
                    let (low2, r2, _reset_works) = if bnew < lowest {
                        (bnew, 0u16, true)
                    } else if r < max_resets as u16 {
                        (lowest, (r + 1).min(max_resets as u16), true)
                    } else {
                        (lowest, r, false)
                    };
                    let gnow = grounded_at(board, p, nrot, nx, ny);
                    let prefix = [(a_frame, act)];
                    if gnow {
                        if r2 >= max_resets as u16 {
                            let pl = Placement {
                                piece: p,
                                rot: nrot,
                                x: nx as i8,
                                y: ny as i8,
                                spin: spin_of(board, p, nrot, nx, ny, last_new),
                            };
                            let start = pool.len() as u32;
                            pool.push((a_frame, act));
                            let k = place_key(&pl);
                            let better = match lock_map.get(&k) {
                                Some((_, old)) => a_frame > old.frame,
                                None => true,
                            };
                            if better {
                                lock_map.insert(
                                    k,
                                    (
                                        pl,
                                        LockRec {
                                            frame: a_frame,
                                            state: key,
                                            tail_start: start,
                                            tail_len: 1,
                                        },
                                    ),
                                );
                            }
                        } else {
                            let tgt = pack_g(&GState {
                                x: nx as i8,
                                y: ny as i8,
                                rot: nrot,
                                lowest: low2 as i8,
                                r: r2,
                                last: last_new,
                                ticks: 1,
                                grem: grem as u16,
                            });
                            relax_g!(tgt, a_frame + 1, key, &prefix);
                        }
                    } else if instant {
                        let gy = board.drop_y(p, nrot, nx, ny);
                        let gb = tbl.bottom(nrot, gy);
                        let (low3, r3) = if gb < low2 { (gb, 0u16) } else { (low2, r2) };
                        if r3 >= max_resets as u16 {
                            let pl = Placement {
                                piece: p, rot: nrot, x: nx as i8, y: gy as i8, spin: Spin::None,
                            };
                            let start = pool.len() as u32;
                            pool.push((a_frame, act));
                            let k = place_key(&pl);
                            if lock_map.get(&k).map_or(true, |(_, old)| a_frame > old.frame) {
                                lock_map.insert(k, (pl, LockRec { frame: a_frame, state: key, tail_start: start, tail_len: 1 }));
                            }
                        } else {
                            let tgt = pack_g(&GState {
                                x: nx as i8, y: gy as i8, rot: nrot, lowest: low3 as i8,
                                r: r3, last: 0, ticks: 0, grem: 1,
                            });
                            relax_g!(tgt, a_frame + 1, key, &prefix);
                        }
                    } else if grem == 1 {
                        let y2 = ny - 1;
                        let b2 = bottom_row(p, nrot, y2);
                        let (low3, r3) = if b2 < low2 { (b2, 0u16) } else { (low2, r2) };
                        let gf = grounded_at(board, p, nrot, nx, y2);
                        if gf && r3 >= max_resets as u16 {
                            let pl = Placement {
                                piece: p,
                                rot: nrot,
                                x: nx as i8,
                                y: y2 as i8,
                                spin: Spin::None,
                            };
                            let start = pool.len() as u32;
                            pool.push((a_frame, act));
                            let k = place_key(&pl);
                            let better = match lock_map.get(&k) {
                                Some((_, old)) => a_frame > old.frame,
                                None => true,
                            };
                            if better {
                                lock_map.insert(
                                    k,
                                    (
                                        pl,
                                        LockRec {
                                            frame: a_frame,
                                            state: key,
                                            tail_start: start,
                                            tail_len: 1,
                                        },
                                    ),
                                );
                            }
                        } else if gf {
                            let tgt = pack_g(&GState {
                                x: nx as i8,
                                y: y2 as i8,
                                rot: nrot,
                                lowest: low3 as i8,
                                r: r3,
                                last: 0,
                                ticks: 0,
                                grem: g,
                            });
                            relax_g!(tgt, a_frame + 1, key, &prefix);
                        } else {
                            let tgt = pack_a(&AState {
                                x: nx as i8,
                                y: y2 as i8,
                                rot: nrot,
                                lowest: low3 as i8,
                                r: r3,
                                rem: g,
                                cd: (inf - 1) as u8,
                            });
                            relax_a!(tgt, a_frame + 1, key, &prefix);
                        }
                    } else {
                        // leave ground: gravity residual grem-1 at frame A+1
                        let f0 = a_frame + 1;
                        let rem = grem - 1;
                        let fall_frame = f0 + rem - 1;
                        let cd = inf - 1;
                        let init = Local { x: nx, y: ny, rot: nrot, lowest: low2, r: r2 };
                        let range = cached_air_outcomes(
                            &mut air_cache, &mut air_pool, &mut air_scr,
                            board, p, rules, &der, &mut tbl, init, rem, cd,
                        );
                        for idx in range.start as usize..range.start as usize + range.len as usize {
                            let out = air_pool[idx];
                            scratch.clear();
                            scratch.push((a_frame, act));
                            let n_act = out.path_len as usize;
                            for i in 0..n_act {
                                let ai = ((out.path_code >> (3 * i)) & 7) as u8;
                                let a = Action::from_idx(ai);
                                let off = -((n_act - 1 - i) as i32) * inf as i32;
                                scratch.push(((fall_frame as i32 + off) as u32, a));
                            }
                            match &out.kind {
                                AirOutKind::Lock(pl) => {
                                    let start = pool.len() as u32;
                                    pool.extend_from_slice(&scratch);
                                    let k = place_key(pl);
                                    let better = match lock_map.get(&k) {
                                        Some((_, old)) => fall_frame > old.frame,
                                        None => true,
                                    };
                                    if better {
                                        lock_map.insert(
                                            k,
                                            (
                                                *pl,
                                                LockRec {
                                                    frame: fall_frame,
                                                    state: key,
                                                    tail_start: start,
                                                    tail_len: scratch.len() as u8,
                                                },
                                            ),
                                        );
                                    }
                                }
                                AirOutKind::Ground { x, y, rot, lowest, r, last, ticks, grem } => {
                                    let tgt = pack_g(&GState {
                                        x: *x,
                                        y: *y,
                                        rot: *rot,
                                        lowest: *lowest,
                                        r: *r,
                                        last: *last,
                                        ticks: *ticks,
                                        grem: *grem,
                                    });
                                    relax_g!(tgt, fall_frame + 1, key, &scratch);
                                }
                                AirOutKind::Air { x, y, rot, lowest, r, cd } => {
                                    let tgt = pack_a(&AState {
                                        x: *x,
                                        y: *y,
                                        rot: *rot,
                                        lowest: *lowest,
                                        r: *r,
                                        rem: g,
                                        cd: *cd,
                                    });
                                    relax_a!(tgt, fall_frame + 1, key, &scratch);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let _ = (air_cache.len(), air_pool.len());
    let mut placements: Vec<(Placement, LockRec)> = lock_map.into_values().collect();
    placements.sort_by_key(|(pl, _)| {
        (pl.piece as u8, pl.y as i32, pl.x as i32, pl.rot, pl.spin as u8)
    });
    Some(PieceSearch {
        placements,
        hold_best,
        parents,
        pool,
    })
}

fn trace_actions(
    ps: &PieceSearch,
    state: u64,
    tail_start: u32,
    tail_len: u8,
) -> Vec<(u32, Action)> {
    let mut v = Vec::new();
    let mut cur = state;
    while let Some(par) = ps.parents.get(&cur) {
        let s = par.seq_start as usize;
        let n = par.seq_len as usize;
        for i in (0..n).rev() {
            v.push(ps.pool[s + i]);
        }
        cur = par.prev;
    }
    v.reverse();
    let s = tail_start as usize;
    let n = tail_len as usize;
    for i in 0..n {
        v.push(ps.pool[s + i]);
    }
    v
}
fn to_steps(rules: &StallRules, acts: &[(u32, Action)]) -> Vec<Step> {
    let mut out: Vec<Step> = acts
        .iter()
        .map(|&(f, a)| Step {
            at_ms: rules.frame_to_ms(f),
            action: a,
        })
        .collect();
    out.sort_by_key(|s| s.at_ms);
    out
}

// ---------------------------------------------------------------------------
// Minimum-time route BFS
// ---------------------------------------------------------------------------

fn search_min(
    board: &Board,
    piece: Piece,
    rules: &StallRules,
    alt_after_hold: bool,
) -> Option<FMap<u64, (Placement, u32, Vec<(u32, Action)>)>> {
    let der = rules.derived();
    let (sx, sy) = spawn_pos(board, piece)?;
    let p = piece;
    let inf = der.input_frames;
    let base_frame = if alt_after_hold { 1 + inf } else { 1 };
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    struct S {
        x: i8,
        y: i8,
        rot: u8,
        last: u8,
    }
    let s0 = S { x: sx as i8, y: sy as i8, rot: 0, last: 0 };
    let mut dist: FMap<S, u32> = FMap::with_capacity_and_hasher(1024, Default::default());
    let mut prev: FMap<S, (S, u32, Action)> = FMap::with_capacity_and_hasher(1024, Default::default());
    let mut q: std::collections::VecDeque<S> = std::collections::VecDeque::with_capacity(1024);
    let mut out: FMap<u64, (Placement, u32, Vec<(u32, Action)>)> = FMap::default();
    dist.insert(s0, 0);
    q.push_back(s0);
    let try_record = |pl: Placement,
                          lock_frame: u32,
                          end_state: S,
                          final_action: Option<(u32, Action)>,
                          out: &mut FMap<u64, (Placement, u32, Vec<(u32, Action)>)>,
                          prev: &FMap<S, (S, u32, Action)>| {
        let key = place_exact_key(&pl);
        let better = match out.get(&key) {
            Some((_, f, _)) => lock_frame < *f,
            None => true,
        };
        if !better {
            return;
        }
        let mut acts = Vec::with_capacity(16);
        if let Some(a) = final_action {
            acts.push(a);
        }
        let mut cur = end_state;
        while let Some(&(pr, pf, pa)) = prev.get(&cur) {
            acts.push((pf, pa));
            cur = pr;
        }
        acts.reverse();
        out.insert(key, (pl, lock_frame, acts));
    };
    while let Some(s) = q.pop_front() {
        let k = *dist.get(&s).unwrap();
        let x = s.x as i32;
        let y = s.y as i32;
        let rot = s.rot;
        let next_frame = base_frame + k * inf;
        // HARD lock from this state
        {
            let gy = board.drop_y(p, rot, x, y);
            let last_after = if gy == y { s.last } else { 0 };
            let pl = Placement {
                piece: p,
                rot,
                x: x as i8,
                y: gy as i8,
                spin: spin_of(board, p, rot, x, gy, last_after),
            };
            try_record(pl, next_frame, s, Some((next_frame, Action::HARD)), &mut out, &prev);
        }
        for act in [Action::L, Action::R, Action::CW, Action::CCW, Action::SOFT1] {
            let mut nx = x;
            let mut ny = y;
            let mut nrot = rot;
            let mut nlast = 0u8;
            let mut success = false;
            match act {
                Action::L => {
                    if board.fits(p, rot, x - 1, y) {
                        nx = x - 1;
                        success = true;
                    }
                }
                Action::R => {
                    if board.fits(p, rot, x + 1, y) {
                        nx = x + 1;
                        success = true;
                    }
                }
                Action::CW | Action::CCW => {
                    if p != Piece::O {
                        let dir = if act == Action::CW { 1u8 } else { 3u8 };
                        let to = (rot + dir) % 4;
                        let (ks, nk) = kicks(p, rot, to);
                        for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                            let tx = x + kx as i32;
                            let ty = y + ky as i32;
                            if board.fits(p, to, tx, ty) {
                                nx = tx;
                                ny = ty;
                                nrot = to;
                                nlast = if ki == 4 { 2 } else { 1 };
                                success = true;
                                break;
                            }
                        }
                    }
                }
                Action::SOFT1 => {
                    if board.fits(p, rot, x, y - 1) {
                        ny = y - 1;
                        success = true;
                    }
                }
                _ => {}
            }
            if !success {
                continue;
            }
            if p != Piece::T { nlast = 0; }
            let ns = S { x: nx as i8, y: ny as i8, rot: nrot, last: nlast };
            let nk = k + 1;
            if dist.contains_key(&ns) {
                continue;
            }
            dist.insert(ns, nk);
            prev.insert(ns, (s, next_frame, act));
            q.push_back(ns);
        }
    }
    Some(out)
}


// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Compute maximum-time and minimum-time stall routes for every placement reachable by `piece`
/// (and, when allowed and different, the hold/next piece), with the placement set matching
/// `v3core::movegen::gen_moves`.
pub fn stall_routes<RB: Borrow<StallRules>>(
    board: &Board,
    piece: Piece,
    hold: Option<Piece>,
    queue_next: Option<Piece>,
    rules: RB,
) -> Vec<StallRoute> {
    let rules = rules.borrow();
    let der = rules.derived();
    let mut out: Vec<StallRoute> = Vec::new();
    // The task specifies the placement set of v3core::movegen::gen_moves exactly.
    let mut want_cur: FMap<u64, ()> = FMap::default();
    {
        let mut mvs = Vec::new();
        v3core::movegen::gen_piece(board, piece, false, &mut mvs);
        for m in &mvs { want_cur.insert(place_key(&m.pl), ()); }
    }
    let alt = match hold { Some(h) => Some(h), None => queue_next };
    let mut want_alt: FMap<u64, ()> = FMap::default();
    if let Some(altp) = alt {
        if altp != piece {
            let mut mvs = Vec::new();
            v3core::movegen::gen_piece(board, altp, true, &mut mvs);
            for m in &mvs { want_alt.insert(place_key(&m.pl), ()); }
        }
    }

    let cur_max = search_max(board, piece, rules, 0, 0);
    let cur_min = search_min(board, piece, rules, false);
    if let (Some(mx), Some(mn)) = (cur_max.as_ref(), cur_min.as_ref()) {
        // max route per placement
        let mut max_by_key: FMap<u64, (Placement, LockRec)> = FMap::default();
        for (pl, rec) in mx.placements.iter() {
            let k = place_key(pl);
            if !want_cur.contains_key(&k) { continue; }
            match max_by_key.get(&k) {
                Some((_, old)) if old.frame >= rec.frame => {}
                _ => {
                    max_by_key.insert(k, (*pl, *rec));
                }
            }
        }
        for (k, (pl, rec)) in max_by_key.into_iter() {
            let acts = trace_actions(&mx, rec.state, rec.tail_start, rec.tail_len);
            let steps = to_steps(rules, &acts);
            let max_lock = tau_e(rules, rec.frame);
            let (min_lock, min_acts) = match mn
                .get(&place_exact_key(&pl))
                .or_else(|| mn.values().find(|(mpl, _, _)| place_key(mpl) == k))
            {
                Some((_, f, a)) => (tau_e(rules, *f), a.clone()),
                None => (0, Vec::new()),
            };
            out.push(StallRoute {
                placement: pl,
                used_hold: false,
                lock_at_ms: max_lock,
                steps,
                min_lock_at_ms: min_lock,
                min_steps: to_steps(rules, &min_acts),
            });
        }
    }

    // Hold branches
    if let (Some(altp), Some(cur)) = (alt, cur_max.as_ref()) {
        if altp != piece && cur.hold_best.is_some() {
            let (h_frame, h_state) = cur.hold_best.unwrap();
            // The held piece starts with a fresh gravity countdown (0 = fresh), like a spawn: measured in
            // Puyo Puyo Tetris 2 (runs/p64, 2026-12-17), the piece that comes out of HOLD first falls a full
            // gravity interval after the HOLD.
            let h_seed_rem: u16 = 0;
            if let Some(alt_max) = search_max(board, altp, rules, der.input_frames as u8, h_seed_rem) {
                if let Some(alt_min) = search_min(board, altp, rules, true) {
                    // Old piece prefix: all actions leading to h_state (all happen before h_frame).
                    let mut old_acts = trace_actions(cur, h_state, 0, 0);
                    old_acts.retain(|&(f, _)| f < h_frame);
                    old_acts.push((h_frame, Action::HOLD));
                    // alt routes shifted by h_frame - 1
                    let mut alt_best: FMap<u64, (Placement, LockRec)> = FMap::default();
                    for (pl, rec) in alt_max.placements.iter() {
                        let k = place_key(pl);
                        if !want_alt.contains_key(&k) { continue; }
                        match alt_best.get(&k) {
                            Some((_, old)) if old.frame >= rec.frame => {}
                            _ => {
                                alt_best.insert(k, (*pl, *rec));
                            }
                        }
                    }
                    for (k, (pl, rec)) in alt_best.into_iter() {
                        let abs_lock_frame = h_frame + rec.frame - 1;
                        let mut acts = old_acts.clone();
                        let alt_acts = trace_actions(&alt_max, rec.state, rec.tail_start, rec.tail_len);
                        for (f, a) in alt_acts {
                            acts.push((h_frame + f - 1, a));
                        }
                        let steps = to_steps(rules, &acts);
                        let max_lock = tau_e(rules, abs_lock_frame);
                        let min_info = alt_min
                            .get(&place_exact_key(&pl))
                            .or_else(|| alt_min.values().find(|(mpl, _, _)| place_key(mpl) == k))
                            .map(|(_, f, a)| {
                            // HOLD as the first input at frame 1, alt relative frames unchanged
                            let mut all = vec![(1u32, Action::HOLD)];
                            all.extend(a.iter().copied());
                            (tau_e(rules, *f), all)
                        });
                        let (min_lock, min_acts) = match min_info {
                            Some((f, a)) => (f, a),
                            None => (0, Vec::new()),
                        };
                        out.push(StallRoute {
                            placement: pl,
                            used_hold: true,
                            lock_at_ms: max_lock,
                            steps,
                            min_lock_at_ms: min_lock,
                            min_steps: to_steps(rules, &min_acts),
                        });
                    }
                }
            }
        }
    }

    // De-duplicate by placement+used_hold keeping max lock.
    out.sort_by_key(|r| {
        (
            r.placement.piece as u8,
            r.placement.y as i32,
            r.placement.x as i32,
            r.placement.rot,
            r.placement.spin as u8,
            r.used_hold,
        )
    });
    out
}

pub mod wake;

pub fn all_pieces() -> [Piece; 7] {
    ALL_PIECES
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::movegen;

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

    fn board(rng: &mut Rng, h: u32) -> Board {
        let mut b = Board::default();
        for y in 0..h as usize {
            let mut row = (rng.next_u64() as u16) & v3core::board::FULL;
            if row == v3core::board::FULL { row &= !(1 << rng.below(10)); }
            if rng.below(2) == 0 {
                row = v3core::board::FULL;
                row &= !(1 << rng.below(10));
            }
            b.rows[y] = row;
        }
        b
    }

    fn want_keys(b: &Board, p: Piece, hold: Option<Piece>, next: Option<Piece>) -> Vec<(u64, bool)> {
        let mut mvs = Vec::new();
        movegen::gen_moves(b, p, hold, next, true, &mut mvs);
        let mut v: Vec<(u64, bool)> = mvs.iter().map(|m| (place_key(&m.pl), m.hold)).collect();
        v.sort();
        v.dedup();
        v
    }

    #[test]
    fn empty_board_all_pieces_routes_check() {
        let b = Board::default();
        let rules = StallRules::default();
        for &p in ALL_PIECES.iter() {
            let routes = stall_routes(&b, p, None, None, &rules);
            let mut got: Vec<(u64, bool)> = routes.iter().map(|r| (place_key(&r.placement), r.used_hold)).collect();
            got.sort(); got.dedup();
            assert_eq!(got, want_keys(&b, p, None, None), "{p:?}");
            for r in &routes {
                let (pl, t) = simulate(&b, p, None, r, &rules).expect("max route sim");
                assert_eq!(pl, r.placement);
                assert_eq!(t, r.lock_at_ms);
                let (mpl, mt) = simulate(&b, p, None, &r.min_steps, &rules).expect("min route sim");
                assert_eq!(mpl, r.placement);
                assert_eq!(mt, r.min_lock_at_ms);
                assert!(r.lock_at_ms >= r.min_lock_at_ms);
            }
        }
    }

    #[test]
    fn random_boards_match_movegen_and_simulate() {
        let rules = StallRules::default();
        let mut rng = Rng::new(0x1234_5678_9abc);
        for case in 0..6u32 {
            let h = rng.below(16);
            let b = board(&mut rng, h);
            for &p in ALL_PIECES.iter() {
                let hold = if case % 2 == 0 {
                    let mut h = ALL_PIECES[rng.below(7) as usize];
                    while h == p { h = ALL_PIECES[rng.below(7) as usize]; }
                    Some(h)
                } else { None };
                let routes = stall_routes(&b, p, hold, None, &rules);
                let mut got: Vec<(u64, bool)> = routes.iter().map(|r| (place_key(&r.placement), r.used_hold)).collect();
                got.sort(); got.dedup();
                assert_eq!(got, want_keys(&b, p, hold, None), "case {case} p {p:?} hold {hold:?}");
                for r in &routes {
                    let (pl, t) = simulate(&b, p, hold, r, &rules).expect("max sim");
                    assert_eq!(pl, r.placement, "case {case} p {p:?}");
                    assert_eq!(t, r.lock_at_ms);
                    let (mpl, mt) = simulate(&b, p, hold, &r.min_steps, &rules).expect("min sim");
                    assert_eq!(mpl, r.placement, "min case {case} p {p:?}");
                    assert_eq!(mt, r.min_lock_at_ms);
                    assert!(r.lock_at_ms >= r.min_lock_at_ms);
                }
            }
        }
    }

    #[test]
    fn hold_routes_are_checked() {
        let b = Board::default();
        let rules = StallRules::default();
        let routes = stall_routes(&b, Piece::T, Some(Piece::I), None, &rules);
        assert!(routes.iter().any(|r| r.used_hold));
        for r in &routes {
            let (pl, t) = simulate(&b, Piece::T, Some(Piece::I), r, &rules).unwrap();
            assert_eq!(pl, r.placement);
            assert_eq!(t, r.lock_at_ms);
            let min = simulate(&b, Piece::T, Some(Piece::I), &r.min_steps, &rules).unwrap();
            assert_eq!(min.0, r.placement);
            assert_eq!(min.1, r.min_lock_at_ms);
        }
    }

    #[test]
    fn tspin_setup_keeps_spin_status() {
        let b = Board::from_strings(&[
            "##........",
            "#...######",
            "##.#######",
        ]);
        let rules = StallRules::default();
        let routes = stall_routes(&b, Piece::T, None, None, &rules);
        let tsd = routes.iter().find(|r| r.placement.spin == Spin::Full && r.placement.y == 1 && r.placement.x == 2 && r.placement.rot == 2);
        assert!(tsd.is_some(), "TSD not found");
        for r in &routes {
            let (pl, t) = simulate(&b, Piece::T, None, r, &rules).unwrap();
            assert_eq!(pl, r.placement);
            assert_eq!(t, r.lock_at_ms);
        }
    }

    #[test]
    fn custom_rules_and_instant_gravity() {
        let b = Board::from_strings(&["##...###..", "#.##..#.#."]);
        let mut rules = StallRules::default();
        rules.lock_ms = 300;
        rules.max_resets = 5;
        rules.gravity_ms = 500;
        rules.margin_ms = 20;
        for &p in [Piece::T, Piece::I, Piece::O].iter() {
            for r in stall_routes(&b, p, None, None, &rules) {
                let (pl, t) = simulate(&b, p, None, &r, &rules).unwrap();
                assert_eq!(pl, r.placement);
                assert_eq!(t, r.lock_at_ms);
            }
        }
        let mut inst = StallRules::default();
        inst.gravity_ms = 0;
        let e = Board::default();
        for &p in [Piece::T, Piece::I, Piece::O].iter() {
            let routes = stall_routes(&e, p, None, None, &inst);
            assert!(!routes.is_empty());
            for r in &routes {
                let (pl, t) = simulate(&e, p, None, &r, &inst).unwrap();
                assert_eq!(pl, r.placement);
                assert_eq!(t, r.lock_at_ms);
            }
        }
    }
}