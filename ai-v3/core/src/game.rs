//! Event-driven two-player match simulator (spec §0 rules, simplified time: think time 0,
//! inputs 50 ms, soft drop 50 ms per row, line clear 650 ms, garbage confirms 950 ms after the sender's lock; PPT2-measured 2026-12-17, ai-v3/runs/p64).
use crate::board::Board;
use crate::movegen::{self, Move};
use crate::piece::{Piece, ALL_PIECES};
use crate::rules::{self, rules as game_rules, ClearInfo};

#[derive(Clone)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng { Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03) }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u32) -> u32 { (self.next_u64() % n as u64) as u32 }
    pub fn chance(&mut self, p: f64) -> bool { (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 <= p - 1e-12 && p > 0.0 }
}

pub mod save;
#[cfg(test)]
mod wait_tests;
#[cfg(test)]
mod boundary_tests;

/// 7-bag piece stream.
#[derive(Clone)]
pub struct Bag { pub rng: Rng, buf: Vec<Piece>, /// pieces given out before `buf` (popped from the end; chance-branch follower)
    pre: Vec<Piece> }
impl Bag {
    pub fn new(seed: u64) -> Bag { Bag { rng: Rng::new(seed), buf: Vec::new(), pre: Vec::new() } }
    /// The bag right after the drawn history `seen` (bag-aligned from its start): the current bag's leftover pieces
    /// (fixed order), then fresh bags from `seed`. For a position known only from what was drawn (the browser).
    pub fn from_seen(seen: &[Piece], seed: u64) -> Bag {
        let k = seen.len() % 7;
        let mut left: Vec<Piece> = if k == 0 { Vec::new() } else { ALL_PIECES.iter().copied().filter(|p| !seen[seen.len() - k..].contains(p)).collect() };
        left.reverse(); // `next` pops from the end: give them out in ALL_PIECES order
        Bag { rng: Rng::new(seed), buf: left, pre: Vec::new() }
    }
    /// Forget the real future: new RNG, and the rest of the current bag (its composition is public) reshuffled.
    pub fn hide_future(&mut self, seed: u64) {
        self.rng = Rng::new(seed);
        for i in (1..self.buf.len()).rev() { let j = self.rng.below(i as u32 + 1) as usize; self.buf.swap(i, j); }
    }
    /// Chance-branch redraw (match `reseed`): the rest of the current bag is reshuffled with `shuffle_seed` and the
    /// bags after it come from `future_seed`. Players given the same `future_seed` get the same later bags (the
    /// shuffle of the leftover does not touch that stream).
    pub fn redraw(&mut self, shuffle_seed: u64, future_seed: u64) {
        let mut r = Rng::new(shuffle_seed);
        for i in (1..self.buf.len()).rev() { let j = r.below(i as u32 + 1) as usize; self.buf.swap(i, j); }
        self.rng = Rng::new(future_seed);
    }
    /// Copy of the leader's bag for a follower that has drawn fewer pieces: `pre_drawn` holds the pieces the leader
    /// already drew beyond the follower in the internal draw order (reversed, as `Bag::pre` stores them). Used by the
    /// synchronized chance redraw (`match_run` and `modefork::redraw_now`) so both players draw from one sequence.
    pub fn follower_of(leader: &Bag, pre_drawn: Vec<Piece>) -> Bag {
        let mut b = leader.clone();
        b.pre = pre_drawn;
        b
    }
    pub fn next(&mut self) -> Piece {
        if let Some(p) = self.pre.pop() { return p; }
        if self.buf.is_empty() {
            let mut b = ALL_PIECES.to_vec();
            for i in (1..7).rev() { let j = self.rng.below(i as u32 + 1) as usize; b.swap(i, j); }
            b.reverse();
            self.buf = b;
        }
        self.buf.pop().unwrap()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Incoming { pub lines: u32, pub confirm_at: u32 }

#[derive(Clone)]
pub struct PlayerState {
    pub board: Board,
    pub current: Piece,
    pub queue: Vec<Piece>,   // visible preview (front = next)
    pub hold: Option<Piece>,
    pub b2b: bool,
    pub ren: i32,
    pub pending: u32,        // confirmed garbage (rises at the next lock)
    pub incoming: Vec<Incoming>, // unconfirmed, oldest first
    pub ready_at: u32,       // time the current piece becomes controllable
    pub last_lock: u32,      // time of the last lock (public: both boards are visible)
    pub alive: bool,
    pub pieces: u32,
    pub sent: u32,
    pub received: u32,
    pub cleared: u32,
    pub attack_total: u32,
    pub prev_ren: i32, pub max_ren: i32, pub tspins: u32, pub tetrises: u32, pub ren_hist: [u32; 16],
    pub last_pieces_ms: Vec<u32>, // time per piece (recent): operation time + line clear delay when it cleared
    /// operation time per piece (recent, same pieces as `last_pieces_ms`): the move's fastest input time from spawn,
    /// no clear delay and no waiting (WAIT-THEORY 4.3)
    pub last_base_ms: Vec<u32>,
    pub seen: Vec<Piece>,    // every piece drawn so far, in order (public information)
    pub gmask: u64,          // bit y = board row y is a garbage row that rose (kept through line clears)
    /// measurement only: own attack lines spent cancelling own confirmed (pending) / unconfirmed (incoming) garbage
    pub cx_pend: u32, pub cx_inc: u32,
    /// end of this player's line-clear delay (when its garbage rises), None when not clearing. Public (the clear
    /// animation is visible). Mirrored from `MatchState::rise_at` by `match_run` before every bot call (WAIT-THEORY 4.1)
    pub clear_end: Option<u32>,
    pub bag: Bag,
}

/// Which pieces are still due from the current 7-bag after the visible queue, as a bit set over `Piece as u8`
/// (0 = a new bag starts). Derived from the drawn pieces only (public information; the same as the search root's).
pub fn bag_left_kinds(p: &PlayerState) -> u8 {
    let k = p.seen.len() % 7;
    if k == 0 { return 0; }
    p.seen[p.seen.len() - k..].iter().fold(127u8, |m, &x| m & !(1 << x as u8))
}

impl PlayerState {
    pub fn new(seed: u64, preview: usize) -> PlayerState {
        let mut bag = Bag::new(seed);
        let current = bag.next();
        let queue: Vec<Piece> = (0..preview).map(|_| bag.next()).collect();
        let mut seen = vec![current];
        seen.extend_from_slice(&queue);
        PlayerState { board: Board::default(), current, queue, hold: None, b2b: false, ren: -1, pending: 0,
                      incoming: Vec::new(), ready_at: 0, last_lock: 0, alive: true, pieces: 0, sent: 0, received: 0, cleared: 0, attack_total: 0, prev_ren: -1, max_ren: -1, tspins: 0, tetrises: 0, ren_hist: [0; 16],
                      last_pieces_ms: Vec::new(), last_base_ms: Vec::new(), seen, gmask: 0, cx_pend: 0, cx_inc: 0, clear_end: None, bag }
    }
    pub fn total_incoming(&self) -> u32 { self.pending + self.incoming.iter().map(|g| g.lines).sum::<u32>() }
    fn confirm(&mut self, t: u32) {
        let mut add = 0;
        self.incoming.retain(|g| if g.confirm_at <= t { add += g.lines; false } else { true });
        self.pending += add;
    }
    /// Cancel with attack a; returns what remains to send.
    fn cancel(&mut self, mut a: u32) -> u32 {
        let c = self.pending.min(a); self.pending -= c; a -= c; self.cx_pend += c;
        for g in self.incoming.iter_mut() { if a == 0 { break; } let c = g.lines.min(a); g.lines -= c; a -= c; self.cx_inc += c; }
        self.incoming.retain(|g| g.lines > 0);
        a
    }
    fn rise(&mut self, rng: &mut Rng) {
        let n = self.pending;
        if n == 0 { return; }
        let mut holes = Vec::with_capacity(n as usize);
        let mut h = rng.below(10) as u8;
        for k in 0..n { if k > 0 && rng.chance(game_rules().hole_change) { h = rng.below(10) as u8; } holes.push(h); }
        self.received += n;
        self.pending = 0;
        let n64 = (n as u64).min(40);
        self.gmask = ((self.gmask << n64) | ((1u64 << n64) - 1)) & ((1u64 << 40) - 1);
        if !self.board.rise(&holes) { self.alive = false; }
    }
    fn advance_piece(&mut self) {
        self.current = self.queue.remove(0);
        let p = self.bag.next();
        self.queue.push(p);
        self.seen.push(p);
    }
}

/// What a bot sees. Opponent state is fully visible (PPT shows both boards, holds and previews).
/// Bots must not read `PlayerState::bag` (it is the real future); use `bag_left_kinds` / `seen`.
pub struct View<'a> { pub me: &'a PlayerState, pub opp: &'a PlayerState, pub now: u32 }

pub trait Bot: Send {
    fn name(&self) -> String;
    /// Choose a move for me.current (hold allowed). Return None to give up (no legal move).
    fn choose(&mut self, v: &View) -> Option<Move>;
    fn reset(&mut self) {}
    /// Per-game seed so that repeated runs give the same games (side = 0 or 1).
    fn seed_game(&mut self, _seed: u64) {}
    /// A copy of this bot in its current state (for forking a match mid-game). Bots that cannot be copied panic.
    fn box_clone(&self) -> Box<dyn Bot> { panic!("{} cannot be cloned", self.name()) }
    /// Downcast hook (e.g. to reach a forked bot's settings).
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> { None }
    /// Shared downcast hook (inspection without mutating the bot).
    fn as_any(&self) -> Option<&dyn std::any::Any> { None }
    /// The move for me.current as an action: lock at a fixed time, or wait (WAIT-THEORY 7). None = give up (death).
    /// Default: `choose` locked as fast as possible.
    fn choose_action(&mut self, v: &View) -> Option<Action> {
        self.choose(v).map(|mv| Action::Lock { mv, lt: v.now + mv.time_ms, base_time_ms: mv.time_ms })
    }
    /// A waiting piece was woken at `v.now` (opponent locked / opponent's clear delay ended / own garbage confirmed).
    /// Default: keep the plan (only bots that return `Action::Wait` are ever woken).
    fn on_wake(&mut self, _v: &View, w: &WakeInfo) -> Action { Action::Wait(w.plan.clone()) }
}

/// Inputs of a piece route: (frame from the piece's spawn, input code). The frame simulator that executes and checks
/// routes lives in `stall-algo`; the match only stores them (WAIT-THEORY 6, 7).
pub type Route = Vec<(u32, u8)>;

/// A wait (WAIT-THEORY 7): the piece follows `max_route` (the longest stall to `mv`'s placement) and is woken by events
/// before `t_b`; from `t_b` on it can no longer be woken and locks `mv` at `lt` (on `finish` from `t_b`, if Some).
/// All times are absolute match times: now < t_b <= lt <= deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitPlan {
    /// the placement (and hold); `mv.time_ms` stays movegen's fastest time
    pub mv: Move,
    pub deadline: u32,
    pub t_b: u32,
    pub lt: u32,
    /// the move's fastest input time from spawn (bookkeeping: `last_pieces_ms`)
    pub base_time_ms: u32,
    pub max_route: Route,
    pub finish: Option<Route>,
}

/// A bot's answer for its current piece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// lock `mv` at absolute time `lt` (> now); `base_time_ms` = the move's fastest input time from spawn
    Lock { mv: Move, lt: u32, base_time_ms: u32 },
    Wait(WaitPlan),
}

/// Why a waiting piece was woken (several can happen at one time).
#[derive(Clone, Debug)]
pub struct WakeInfo {
    pub plan: WaitPlan,
    /// when the wait started (the piece's spawn time = its `ready_at`)
    pub started_at: u32,
    pub opp_locked: bool,
    /// the opponent's line-clear delay ended at this time (also when no garbage rose)
    pub opp_rose: bool,
    /// own garbage lines that confirmed since the last wake (confirm_at in (last_wake_at, now])
    pub confirmed: u32,
}

/// A waiting player (kept by `match_run`, saved with the match).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitState { pub plan: WaitPlan, pub started_at: u32, pub last_wake_at: u32 }

#[derive(Clone, Debug, Default)]
pub struct MatchResult { pub winner: Option<usize>, pub time_ms: u32, pub pieces: [u32; 2], pub sent: [u32; 2], pub received: [u32; 2], pub attack: [u32; 2], pub max_ren: [i32; 2], pub tspins: [u32; 2], pub tetrises: [u32; 2], pub ren_hist: [[u32; 16]; 2],
    /// measurement: own attack spent cancelling own confirmed / unconfirmed garbage; garbage still waiting at the end
    pub cancel_pend: [u32; 2], pub cancel_inc: [u32; 2], pub left_end: [u32; 2] }

/// `start`: optional start board given to both players (e.g. a prepared 4-wide REN setup).
/// `reseed = Some((t, s))`: at time t both players' future pieces (after the visible queue and the rest of the
/// current bag) and the garbage holes are redrawn from seed s (many futures from one position).
pub struct MatchConfig { pub preview: usize, pub time_cap_ms: u32, pub seed: u64, pub start: Option<Board>, pub reseed: Option<(u32, u64)> }
impl Default for MatchConfig { fn default() -> Self { MatchConfig { preview: 5, time_cap_ms: crate::cfg::var("V3_TIMECAP").ok().and_then(|x| x.parse().ok()).unwrap_or(180_000), seed: 1, start: None, reseed: None } } }

/// Applies a chosen move to player `p` at time t. Returns (clear info, lock time).
pub fn apply_move(st: &mut PlayerState, mv: &Move, t_start: u32) -> (ClearInfo, u32) {
    apply_move_at(st, mv, t_start + mv.time_ms, mv.time_ms)
}

/// Applies `mv` locked at absolute time `t_lock`; `base_time_ms` (the move's fastest input time, waiting excluded)
/// is what `last_pieces_ms` records (WAIT-THEORY 4.2).
pub fn apply_move_at(st: &mut PlayerState, mv: &Move, t_lock: u32, base_time_ms: u32) -> (ClearInfo, u32) {
    if mv.hold {
        let cur = st.current;
        match st.hold {
            Some(h) => { st.current = h; st.hold = Some(cur); }
            None => { st.hold = Some(cur); st.advance_piece(); }
        }
    }
    debug_assert_eq!(st.current, mv.pl.piece);
    st.last_lock = t_lock;
    let pl = mv.pl;
    // lock out (PPT): a piece that locks with every cell at row 21 or above (y >= 20) ends the game
    if crate::rules::lock_out(&pl) {
        if crate::cfg::var("V3_DEATH").is_ok() { eprintln!("DEATH lock out {:?}", pl); }
        st.alive = false;
    }
    let full = st.board.full_rows_after(pl.piece, pl.rot, pl.x as i32, pl.y as i32);
    let lines = st.board.place(pl.piece, pl.rot, pl.x as i32, pl.y as i32);
    if full != 0 { st.gmask = crate::board::compact_mask(st.gmask, full); }
    let info = rules::score_lock(lines, pl.spin, &st.board, &mut st.b2b, &mut st.ren);
    st.pieces += 1;
    st.cleared += lines;
    st.attack_total += info.attack;
    if lines > 0 { st.max_ren = st.max_ren.max(st.ren); }
    if lines > 0 && pl.spin == crate::piece::Spin::Full { st.tspins += 1; }
    if lines == 4 { st.tetrises += 1; }
    if lines == 0 && st.prev_ren >= 0 { st.ren_hist[(st.prev_ren as usize).min(15)] += 1; }
    st.prev_ren = st.ren;
    st.last_pieces_ms.push(base_time_ms + if lines > 0 { game_rules().line_clear_ms } else { 0 });
    if st.last_pieces_ms.len() > 8 { st.last_pieces_ms.remove(0); }
    st.last_base_ms.push(base_time_ms);
    if st.last_base_ms.len() > 8 { st.last_base_ms.remove(0); }
    st.advance_piece();
    (info, t_lock)
}

/// Everything a running match holds besides the bots (clone it together with the bots to fork the game).
#[derive(Clone)]
pub struct MatchState { pub ps: [PlayerState; 2], pub rng: Rng, /// planned lock: (absolute lock time, move, base_time_ms)
    pub planned: [Option<(u32, Move, u32)>; 2], pub rise_at: [Option<u32>; 2], pub reseed: Option<(u32, u64)>,
    /// Some = record both players every TICK_MS of match time (training labels, AZ-PREP-TASKS P0-7); None = off
    pub tl: Option<Vec<[Tick; 2]>>,
    /// waiting players (WAIT-THEORY 7)
    pub wait: [Option<WaitState>; 2] }

/// Timeline period of `MatchState::tl`.
pub const TICK_MS: u32 = 1000;

/// One player at one timeline tick (the state at that time: events at exactly the tick time are not in it yet).
/// `tick_max_ren` is the lock-level peak REN reached during the preceding tick interval (it may be higher than
/// `ren`, e.g. when a short REN started and broke between two ticks).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick { pub attack: u32, pub sent: u32, pub received: u32, pub max_ren: i32, pub ren: i32, pub incoming: u32, pub height: u8, pub alive: bool, pub tick_max_ren: i32 }

impl Tick {
    pub fn of(p: &PlayerState) -> Tick {
        Tick { attack: p.attack_total, sent: p.sent, received: p.received, max_ren: p.max_ren, ren: p.ren, incoming: p.total_incoming(),
               height: p.board.height_max() as u8, alive: p.alive, tick_max_ren: p.ren }
    }
}

/// Push the ticks of all timeline times < `t` (state before the events at `t`). `ren_peak[k]` is the highest REN
/// reached by player k since the previous tick; it is reported in `tick_max_ren` and reset to the current REN.
fn tick_until(tl: &mut Option<Vec<[Tick; 2]>>, ps: &[PlayerState; 2], ren_peak: &mut [i32; 2], t: u32, inclusive: bool) {
    if let Some(v) = tl.as_mut() {
        while { let b = v.len() as u32 * TICK_MS; if inclusive { b <= t } else { b < t } } {
            let mut row = [Tick::of(&ps[0]), Tick::of(&ps[1])];
            for k in 0..2 { row[k].tick_max_ren = ren_peak[k].max(ps[k].ren); ren_peak[k] = ps[k].ren; }
            v.push(row);
        }
    }
}

pub fn run_match(bots: &mut [Box<dyn Bot>; 2], cfg: &MatchConfig) -> MatchResult {
    let mut st = match_start(bots, cfg);
    match match_run(bots, cfg, &mut st, None) { Some(r) => r, None => unreachable!() }
}

/// New match state; resets and seeds the bots.
pub fn match_start(bots: &mut [Box<dyn Bot>; 2], cfg: &MatchConfig) -> MatchState {
    let mut ps = [PlayerState::new(cfg.seed, cfg.preview), PlayerState::new(cfg.seed, cfg.preview)];
    if let Some(b) = cfg.start { for p in ps.iter_mut() { p.board = b; } }
    let rng = Rng::new(cfg.seed ^ 0xABCDEF);
    for (i, b) in bots.iter_mut().enumerate() { b.reset(); b.seed_game(cfg.seed.wrapping_mul(2654435761).wrapping_add(i as u64 * 7919)); }
    MatchState { ps, rng, planned: [None, None], rise_at: [None, None], reseed: cfg.reseed, tl: None, wait: [None, None] }
}

/// Plays the match on. With `pause = Some(t)` it stops (returns None) right before any bot is asked for a move at
/// time >= t; the state and bots can then be cloned and each copy continued (same result as an unbroken run).
pub fn match_run(bots: &mut [Box<dyn Bot>; 2], cfg: &MatchConfig, s: &mut MatchState, pause: Option<u32>) -> Option<MatchResult> {
    let MatchState { ps, rng, planned, rise_at, reseed, tl, wait } = s;
    let mut t_death: Option<u32> = None;
    let ell = game_rules().line_clear_ms;
    // lock-level REN peak since the last timeline tick (used only when the timeline is on)
    let mut ren_peak = [ps[0].ren, ps[1].ren];
    loop {
        for i in 0..2 { ps[i].clear_end = rise_at[i]; }
        // plan moves for players who are ready and have nothing planned
        for i in 0..2 {
            if planned[i].is_none() && rise_at[i].is_none() && wait[i].is_none() && ps[i].alive {
                let t = ps[i].ready_at;
                if pause.map_or(false, |p| t >= p) { return None; }
                if let Some((rt, rs)) = *reseed {
                    if t >= rt {
                        // Both players draw from ONE piece sequence. The player ahead (more pieces drawn) has its
                        // undrawn rest of the bag reshuffled and new later bags; the player behind first gets the
                        // pieces the leader has already drawn (fixed, public), then exactly the leader's new stream.
                        // (Before 2026-12-17 the rest of the current bag kept its real order.)
                        let lead = if ps[0].seen.len() >= ps[1].seen.len() { 0 } else { 1 };
                        ps[lead].bag.redraw(rs ^ 0x51AF_F1E0, rs ^ 0x9E37_79B9);
                        let (pl, pf) = (ps[lead].seen.len(), ps[1 - lead].seen.len());
                        let mut b = ps[lead].bag.clone();
                        b.pre = ps[lead].seen[pf..pl].iter().rev().copied().collect();
                        ps[1 - lead].bag = b;
                        *rng = Rng::new(rs ^ 0x5EED_6A5B);
                        *reseed = None;
                    }
                }
                if movegen::spawn(&ps[i].board, ps[i].current).is_none() {
                    if crate::cfg::var("V3_DEATH").is_ok() { eprintln!("DEATH side{i} spawn blocked t{t} piece {:?}\n{:?}", ps[i].current, ps[i].board); }
                    ps[i].alive = false; t_death.get_or_insert(t); continue;
                }
                let (a, b) = if i == 0 { let (x, y) = ps.split_at(1); (&x[0], &y[0]) } else { let (x, y) = ps.split_at(1); (&y[0], &x[0]) };
                match bots[i].choose_action(&View { me: a, opp: b, now: t }) {
                    Some(Action::Lock { mv, lt, base_time_ms }) => {
                        assert!(lt >= t, "side{i}: lock time {lt} before the decision time {t}");
                        planned[i] = Some((lt, mv, base_time_ms));
                    }
                    Some(Action::Wait(plan)) => {
                        check_plan(&plan, t, i);
                        wait[i] = Some(WaitState { plan, started_at: t, last_wake_at: t });
                    }
                    None => {
                        if crate::cfg::var("V3_DEATH").is_ok() { eprintln!("DEATH side{i} no move t{t}\n{:?}", ps[i].board); }
                        ps[i].alive = false; t_death.get_or_insert(t);
                    }
                }
            }
        }
        if !ps[0].alive || !ps[1].alive { break; }
        // next event: earliest lock, rise, end of a wake window (t_b), or a confirm that wakes a waiting player
        let mut t_next = u32::MAX;
        for i in 0..2 {
            if let Some((t, _, _)) = planned[i] { t_next = t_next.min(t); }
            if let Some(t) = rise_at[i] { t_next = t_next.min(t); }
            if let Some(w) = &wait[i] {
                t_next = t_next.min(w.plan.t_b);
                for g in &ps[i].incoming { if g.confirm_at > w.last_wake_at { t_next = t_next.min(g.confirm_at); } }
            }
        }
        tick_until(tl, ps, &mut ren_peak, t_next.min(cfg.time_cap_ms), false);
        // (1) time cap
        if t_next >= cfg.time_cap_ms { t_death.get_or_insert(cfg.time_cap_ms); break; }
        // (2) waits whose wake window ends now become planned locks (not woken)
        for i in 0..2 {
            if wait[i].as_ref().map_or(false, |w| w.plan.t_b == t_next) {
                let w = wait[i].take().unwrap();
                planned[i] = Some((w.plan.lt, w.plan.mv, w.plan.base_time_ms));
            }
        }
        // (3) rises first (end of line-clear delay)
        let mut rose = [false; 2];
        for i in 0..2 {
            if rise_at[i] == Some(t_next) {
                ps[i].confirm(t_next);
                ps[i].rise(rng);
                rise_at[i] = None;
                ps[i].ready_at = t_next;
                rose[i] = true;
            }
        }
        // (4) locks at t_next (same-time locks are batched: cancel first, then deliver)
        let mut sends = [0u32; 2];
        let mut locked = [false; 2];
        for i in 0..2 {
            if let Some((t, mv, base)) = planned[i] {
                if t == t_next {
                    let st = &mut ps[i];
                    let (info, _) = apply_move_at(st, &mv, t, base);
                    ren_peak[i] = ren_peak[i].max(st.ren);
                    st.confirm(t_next);
                    if info.attack > 0 { sends[i] = st.cancel(info.attack); st.sent += sends[i]; }
                    planned[i] = None;
                    locked[i] = true;
                    if info.lines > 0 { rise_at[i] = Some(t_next + ell); }
                    else { st.rise(rng); st.ready_at = t_next; }
                }
            }
        }
        for i in 0..2 {
            if sends[i] > 0 { ps[1 - i].incoming.push(Incoming { lines: sends[i], confirm_at: t_next + game_rules().garbage_grace_ms }); }
        }
        // (5) deaths from (3)/(4); then spawn blocks of the players whose next piece comes out now
        if !ps[0].alive || !ps[1].alive { t_death.get_or_insert(t_next); break; }
        // (only when someone waits: without waits the next decision round finds the same deaths at the same time)
        if wait.iter().any(|w| w.is_some()) { for i in 0..2 {
            if planned[i].is_none() && rise_at[i].is_none() && wait[i].is_none() && ps[i].ready_at == t_next
                && movegen::spawn(&ps[i].board, ps[i].current).is_none() {
                if crate::cfg::var("V3_DEATH").is_ok() { eprintln!("DEATH side{i} spawn blocked t{t_next} piece {:?}\n{:?}", ps[i].current, ps[i].board); }
                ps[i].alive = false;
            }
        } }
        if !ps[0].alive || !ps[1].alive { t_death.get_or_insert(t_next); break; }
        // (6) wake the waiting players that saw an event now (0 then 1)
        for i in 0..2 { ps[i].clear_end = rise_at[i]; }
        for i in 0..2 {
            let Some(w) = &wait[i] else { continue };
            let confirmed: u32 = ps[i].incoming.iter().filter(|g| g.confirm_at > w.last_wake_at && g.confirm_at <= t_next).map(|g| g.lines).sum();
            let has_confirm = ps[i].incoming.iter().any(|g| g.confirm_at > w.last_wake_at && g.confirm_at <= t_next);
            if !(locked[1 - i] || rose[1 - i] || has_confirm) { continue; }
            let info = WakeInfo { plan: w.plan.clone(), started_at: w.started_at, opp_locked: locked[1 - i], opp_rose: rose[1 - i], confirmed };
            let started_at = w.started_at;
            let (a, b) = if i == 0 { let (x, y) = ps.split_at(1); (&x[0], &y[0]) } else { let (x, y) = ps.split_at(1); (&y[0], &x[0]) };
            match bots[i].on_wake(&View { me: a, opp: b, now: t_next }, &info) {
                Action::Wait(plan) => {
                    check_plan(&plan, t_next, i);
                    wait[i] = Some(WaitState { plan, started_at, last_wake_at: t_next });
                }
                Action::Lock { mv, lt, base_time_ms } => {
                    assert!(lt > t_next, "side{i}: woken at {t_next}, lock time {lt} not later");
                    wait[i] = None;
                    planned[i] = Some((lt, mv, base_time_ms));
                }
            }
        }
    }
    // the match ends at the death (or the time cap). Before 2026-12-17 the end was the earliest next planned lock /
    // ready time, but a player in its clear delay has a stale ready_at: time_ms went back before the death and the
    // timeline missed it (adversarial review 2)
    let t_end = t_death.unwrap_or_else(|| (0..2).map(|i| planned[i].map(|p| p.0).or(wait[i].as_ref().map(|w| w.plan.lt)).unwrap_or(ps[i].ready_at)).min().unwrap_or(0));
    // the final state at the ticks up to the end (a dead player shows alive = false from its death on)
    tick_until(tl, ps, &mut ren_peak, t_end.min(cfg.time_cap_ms), true);
    let winner = match (ps[0].alive, ps[1].alive) { (true, false) => Some(0), (false, true) => Some(1), _ => None };
    Some(MatchResult { winner, time_ms: t_end.min(cfg.time_cap_ms), pieces: [ps[0].pieces, ps[1].pieces],
                  sent: [ps[0].sent, ps[1].sent], received: [ps[0].received, ps[1].received], attack: [ps[0].attack_total, ps[1].attack_total],
                  max_ren: [ps[0].max_ren, ps[1].max_ren], tspins: [ps[0].tspins, ps[1].tspins], tetrises: [ps[0].tetrises, ps[1].tetrises], ren_hist: [ps[0].ren_hist, ps[1].ren_hist],
                  cancel_pend: [ps[0].cx_pend, ps[1].cx_pend], cancel_inc: [ps[0].cx_inc, ps[1].cx_inc], left_end: [ps[0].total_incoming(), ps[1].total_incoming()] })
}

fn check_plan(p: &WaitPlan, now: u32, side: usize) {
    assert!(now < p.t_b && p.t_b <= p.lt && p.lt <= p.deadline,
            "side{side}: bad wait plan at {now}: t_b {} lt {} deadline {}", p.t_b, p.lt, p.deadline);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Board, Placement};
    use crate::piece::Spin;

    /// A fixed-schedule bot for the tick_max_ren test: side 0 clears a fuel row with an I piece at 1100 ms
    /// (REN 0), then breaks the REN with a non-clearing lock at 1800 ms, both strictly between the 1000 and
    /// 2000 ms ticks.
    struct ScriptBot { side: usize, locks: u32 }
    impl Bot for ScriptBot {
        fn name(&self) -> String { "script".into() }
        fn choose(&mut self, _v: &View) -> Option<Move> { None }
        fn choose_action(&mut self, v: &View) -> Option<Action> {
            let (lt, piece, x, y) = if self.side == 0 {
                match self.locks {
                    0 => (1100, Piece::I, 4, 0),
                    1 => (1800, Piece::I, 4, 10), // non-clearing: breaks the REN before the 2000 ms tick
                    _ => (v.now + 500, Piece::I, 4, 10),
                }
            } else {
                (v.now + 300, Piece::O, 1, 0)
            };
            self.locks += 1;
            let mv = Move { pl: Placement { piece, rot: 0, x, y, spin: Spin::None }, hold: false, inputs: 1, soft_rows: 0, time_ms: 50 };
            Some(Action::Lock { mv, lt, base_time_ms: 50 })
        }
    }

    #[test]
    fn tick_max_ren_captures_ren_inside_a_tick_interval() {
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(ScriptBot { side: 0, locks: 0 }), Box::new(ScriptBot { side: 1, locks: 0 })];
        let cfg = MatchConfig { seed: 7, time_cap_ms: 2100, ..Default::default() };
        let mut st = match_start(&mut bots, &cfg);
        // side 0: a 4-wide well with one fuel row and I pieces only
        st.ps[0].board = Board::from_strings(&["###....###"]);
        st.ps[0].current = Piece::I;
        st.ps[0].queue = vec![Piece::I; 5];
        st.ps[0].seen = vec![Piece::I; 6];
        // side 1: empty board with O pieces, never clears
        st.ps[1].board = Board::default();
        st.ps[1].current = Piece::O;
        st.ps[1].queue = vec![Piece::O; 5];
        st.ps[1].seen = vec![Piece::O; 6];
        st.tl = Some(Vec::new());
        let r = match_run(&mut bots, &cfg, &mut st, None).unwrap();
        assert_eq!(r.time_ms, 2100);
        let tl = st.tl.as_ref().unwrap();
        assert_eq!(tl.len(), 3, "ticks at 0, 1000 and 2000 ms");
        // at 1000 ms nothing has cleared yet; at 2000 ms the REN already broke (ren = -1) but reached 0 in between
        assert_eq!(tl[1][0].ren, -1);
        assert_eq!(tl[1][0].tick_max_ren, -1);
        assert_eq!(tl[2][0].ren, -1);
        assert_eq!(tl[2][0].tick_max_ren, 0);
        assert!(tl[2][0].tick_max_ren > tl[2][0].ren);
        // the opponent never cleared: no REN either way
        for t in tl { assert_eq!(t[1].ren, -1); assert_eq!(t[1].tick_max_ren, -1); }
    }
}
