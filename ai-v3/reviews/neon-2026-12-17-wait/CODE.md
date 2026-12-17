# Code excerpts (read-only copies, 2026-12-17)

## core/src/game.rs
```rust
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
    pub last_pieces_ms: Vec<u32>, // time per piece (recent)
    pub seen: Vec<Piece>,    // every piece drawn so far, in order (public information)
    pub gmask: u64,          // bit y = board row y is a garbage row that rose (kept through line clears)
    /// measurement only: own attack lines spent cancelling own confirmed (pending) / unconfirmed (incoming) garbage
    pub cx_pend: u32, pub cx_inc: u32,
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
                      last_pieces_ms: Vec::new(), seen, gmask: 0, cx_pend: 0, cx_inc: 0, bag }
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
}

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
    if mv.hold {
        let cur = st.current;
        match st.hold {
            Some(h) => { st.current = h; st.hold = Some(cur); }
            None => { st.hold = Some(cur); st.advance_piece(); }
        }
    }
    debug_assert_eq!(st.current, mv.pl.piece);
    let t_lock = t_start + mv.time_ms;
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
    st.last_pieces_ms.push(mv.time_ms + if lines > 0 { game_rules().line_clear_ms } else { 0 });
    if st.last_pieces_ms.len() > 8 { st.last_pieces_ms.remove(0); }
    st.advance_piece();
    (info, t_lock)
}

/// Everything a running match holds besides the bots (clone it together with the bots to fork the game).
#[derive(Clone)]
pub struct MatchState { pub ps: [PlayerState; 2], pub rng: Rng, pub planned: [Option<(u32, Move)>; 2], pub rise_at: [Option<u32>; 2], pub reseed: Option<(u32, u64)>,
    /// Some = record both players every TICK_MS of match time (training labels, AZ-PREP-TASKS P0-7); None = off
    pub tl: Option<Vec<[Tick; 2]>> }

/// Timeline period of `MatchState::tl`.
pub const TICK_MS: u32 = 1000;

/// One player at one timeline tick (the state at that time: events at exactly the tick time are not in it yet).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tick { pub attack: u32, pub sent: u32, pub received: u32, pub max_ren: i32, pub ren: i32, pub incoming: u32, pub height: u8, pub alive: bool }

impl Tick {
    pub fn of(p: &PlayerState) -> Tick {
        Tick { attack: p.attack_total, sent: p.sent, received: p.received, max_ren: p.max_ren, ren: p.ren, incoming: p.total_incoming(),
               height: p.board.height_max() as u8, alive: p.alive }
    }
}

/// Push the ticks of all timeline times < `t` (state before the events at `t`).
fn tick_until(tl: &mut Option<Vec<[Tick; 2]>>, ps: &[PlayerState; 2], t: u32, inclusive: bool) {
    if let Some(v) = tl.as_mut() {
        while { let b = v.len() as u32 * TICK_MS; if inclusive { b <= t } else { b < t } } { v.push([Tick::of(&ps[0]), Tick::of(&ps[1])]); }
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
    MatchState { ps, rng, planned: [None, None], rise_at: [None, None], reseed: cfg.reseed, tl: None }
}

/// Plays the match on. With `pause = Some(t)` it stops (returns None) right before any bot is asked for a move at
/// time >= t; the state and bots can then be cloned and each copy continued (same result as an unbroken run).
pub fn match_run(bots: &mut [Box<dyn Bot>; 2], cfg: &MatchConfig, s: &mut MatchState, pause: Option<u32>) -> Option<MatchResult> {
    let MatchState { ps, rng, planned, rise_at, reseed, tl } = s;
    let mut t_death: Option<u32> = None;
    loop {
        // plan moves for players who are ready and have nothing planned
        for i in 0..2 {
            if planned[i].is_none() && rise_at[i].is_none() && ps[i].alive {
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
                    if crate::cfg::var("V3_DEATH").is_ok() { eprintln!("DEATH side{i} spawn blocked t{t} piece {:?}
{:?}", ps[i].current, ps[i].board); }
                    ps[i].alive = false; t_death.get_or_insert(t); continue;
                }
                let (a, b) = if i == 0 { let (x, y) = ps.split_at(1); (&x[0], &y[0]) } else { let (x, y) = ps.split_at(1); (&y[0], &x[0]) };
                let mv = bots[i].choose(&View { me: a, opp: b, now: t });
                match mv { Some(m) => planned[i] = Some((t + m.time_ms, m)), None => {
                    if crate::cfg::var("V3_DEATH").is_ok() { eprintln!("DEATH side{i} no move t{t}
{:?}", ps[i].board); }
                    ps[i].alive = false; t_death.get_or_insert(t); } }
            }
        }
        if !ps[0].alive || !ps[1].alive { break; }
        // next event: earliest lock or rise
        let mut t_next = u32::MAX;
        for i in 0..2 {
            if let Some((t, _)) = planned[i] { t_next = t_next.min(t); }
            if let Some(t) = rise_at[i] { t_next = t_next.min(t); }
        }
        tick_until(tl, ps, t_next.min(cfg.time_cap_ms), false);
        if t_next >= cfg.time_cap_ms { t_death.get_or_insert(cfg.time_cap_ms); break; }
        // rises first (end of line-clear delay)
        for i in 0..2 {
            if rise_at[i] == Some(t_next) {
                ps[i].confirm(t_next);
                ps[i].rise(rng);
                rise_at[i] = None;
                ps[i].ready_at = t_next;
            }
        }
        // locks at t_next (same-time locks are batched: cancel first, then deliver)
        let mut sends = [0u32; 2];
        let mut locked = [false; 2];
        for i in 0..2 {
            if let Some((t, mv)) = planned[i] {
                if t == t_next {
                    let st = &mut ps[i];
                    let t_start = t - mv.time_ms;
                    let (info, _) = apply_move(st, &mv, t_start);
                    st.confirm(t_next);
                    if info.attack > 0 { sends[i] = st.cancel(info.attack); st.sent += sends[i]; }
                    planned[i] = None;
                    locked[i] = true;
                    if info.lines > 0 { rise_at[i] = Some(t_next + game_rules().line_clear_ms); }
                    else { st.rise(rng); st.ready_at = t_next; }
                }
            }
        }
        for i in 0..2 {
            if sends[i] > 0 { ps[1 - i].incoming.push(Incoming { lines: sends[i], confirm_at: t_next + game_rules().garbage_grace_ms }); }
        }
        let _ = locked;
        if !ps[0].alive || !ps[1].alive { t_death.get_or_insert(t_next); break; }
    }
    // the match ends at the death (or the time cap). Before 2026-12-17 the end was the earliest next planned lock /
    // ready time, but a player in its clear delay has a stale ready_at: time_ms went back before the death and the
    // timeline missed it (adversarial review 2)
    let t_end = t_death.unwrap_or_else(|| (0..2).map(|i| planned[i].map(|p| p.0).unwrap_or(ps[i].ready_at)).min().unwrap_or(0));
    // the final state at the ticks up to the end (a dead player shows alive = false from its death on)
    tick_until(tl, ps, t_end.min(cfg.time_cap_ms), true);
    let winner = match (ps[0].alive, ps[1].alive) { (true, false) => Some(0), (false, true) => Some(1), _ => None };
    Some(MatchResult { winner, time_ms: t_end.min(cfg.time_cap_ms), pieces: [ps[0].pieces, ps[1].pieces],
                  sent: [ps[0].sent, ps[1].sent], received: [ps[0].received, ps[1].received], attack: [ps[0].attack_total, ps[1].attack_total],
                  max_ren: [ps[0].max_ren, ps[1].max_ren], tspins: [ps[0].tspins, ps[1].tspins], tetrises: [ps[0].tetrises, ps[1].tetrises], ren_hist: [ps[0].ren_hist, ps[1].ren_hist],
                  cancel_pend: [ps[0].cx_pend, ps[1].cx_pend], cancel_inc: [ps[0].cx_inc, ps[1].cx_inc], left_end: [ps[0].total_incoming(), ps[1].total_incoming()] })
}
```

## core/src/rules.rs
```rust
//! Attack table and per-player lock bookkeeping (simulator rules, spec §0).
use crate::board::Board;
use crate::piece::Spin;


/// The game constants the engine uses, in one place (AZ-PREP-TASKS P0-1). Only values the code actually reads are
/// here; rules the simulation does not model yet (per-line clear delays, ARE, ...) are added together with their code.
///
/// One rule set per process: `rules()` builds it on first use from the `V3_RULES` setting (a JSON file path, or
/// inline JSON starting with `{`; missing keys keep the defaults below = the simulator rules) and it never changes
/// afterwards (`set_rules` after first use panics unless the value is the same). Rule comparisons run in separate
/// processes.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    /// line-clear delay: after a clearing lock the next piece (and the garbage rise) waits this long
    pub line_clear_ms: u32,
    /// garbage confirms (can rise) this long after the sender's lock
    pub garbage_grace_ms: u32,
    /// time per input (move / rotate / hold / hard drop)
    pub input_ms: u32,
    /// soft drop time per row
    pub soft_row_ms: u32,
    /// chance the hole column changes between two rows of one garbage batch
    pub hole_change: f64,
    /// REN bonus by ren index (0 = first clear); the last entry is used for longer RENs
    pub ren_bonus: Vec<u32>,
    /// attack by lines cleared (index 0..=4), plain clears and full T-spins
    pub attack_plain: [u32; 5],
    pub attack_tspin: [u32; 5],
    /// back-to-back bonus
    pub b2b_bonus: u32,
    /// perfect clear attack (replaces the normal attack; no REN / B2B bonus)
    pub pc_attack: u32,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules { line_clear_ms: 650, garbage_grace_ms: 950, input_ms: 50, soft_row_ms: 50, hole_change: 0.3,
                ren_bonus: vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4, 5],
                attack_plain: [0, 0, 1, 2, 4], attack_tspin: [0, 2, 4, 6, 6], b2b_bonus: 1, pc_attack: 10 }
    }
}

impl Rules {
    /// REN bonus for ren index `ren` (>= 0), saturating at the last entry.
    #[inline]
    pub fn ren_bonus_at(&self, ren: usize) -> u32 { self.ren_bonus[ren.min(self.ren_bonus.len() - 1)] }
    /// Highest ren index with its own bonus entry (search states cap the ren counter here).
    #[inline]
    pub fn ren_cap(&self) -> usize { self.ren_bonus.len() - 1 }

    /// Parse a flat JSON object of numbers / number arrays; missing keys keep the defaults, unknown keys are errors.
    pub fn from_json(s: &str) -> Result<Rules, String> {
        let mut r = Rules::default();
        for (k, v) in parse_flat_json(s)? {
            let one = |v: &[f64]| -> Result<f64, String> { if v.len() == 1 { Ok(v[0]) } else { Err(format!("{k}: expected a number")) } };
            let int = |x: f64| -> Result<u32, String> { if x >= 0.0 && x.fract() == 0.0 && x <= u32::MAX as f64 { Ok(x as u32) } else { Err(format!("{k}: {x} is not a non-negative integer")) } };
            let arr5 = |v: &[f64]| -> Result<[u32; 5], String> {
                if v.len() != 5 { return Err(format!("{k}: expected 5 numbers")); }
                let mut a = [0u32; 5]; for i in 0..5 { a[i] = int(v[i])?; } Ok(a)
            };
            match k.as_str() {
                "line_clear_ms" => r.line_clear_ms = int(one(&v)?)?,
                "garbage_grace_ms" => r.garbage_grace_ms = int(one(&v)?)?,
                "input_ms" => r.input_ms = int(one(&v)?)?,
                "soft_row_ms" => r.soft_row_ms = int(one(&v)?)?,
                "hole_change" => { let x = one(&v)?; if !(0.0..=1.0).contains(&x) { return Err(format!("hole_change: {x} not in 0..1")); } r.hole_change = x }
                "ren_bonus" => { if v.is_empty() { return Err("ren_bonus: empty".into()); } r.ren_bonus = v.iter().map(|&x| int(x)).collect::<Result<_, _>>()? }
                "attack_plain" => r.attack_plain = arr5(&v)?,
                "attack_tspin" => r.attack_tspin = arr5(&v)?,
                "b2b_bonus" => r.b2b_bonus = int(one(&v)?)?,
                "pc_attack" => r.pc_attack = int(one(&v)?)?,
                _ => return Err(format!("unknown rules key {k}")),
            }
        }
        Ok(r)
    }

    pub fn to_json(&self) -> String {
        let a = |v: &[u32]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ");
        format!("{{\"line_clear_ms\": {}, \"garbage_grace_ms\": {}, \"input_ms\": {}, \"soft_row_ms\": {}, \"hole_change\": {}, \"ren_bonus\": [{}], \"attack_plain\": [{}], \"attack_tspin\": [{}], \"b2b_bonus\": {}, \"pc_attack\": {}}}",
                self.line_clear_ms, self.garbage_grace_ms, self.input_ms, self.soft_row_ms, self.hole_change,
                a(&self.ren_bonus), a(&self.attack_plain), a(&self.attack_tspin), self.b2b_bonus, self.pc_attack)
    }
}

/// `{"k": 1, "a": [1, 2]}` -> [(k, [1]), (a, [1, 2])]. Enough for the rules file (no nesting, no strings as values).
fn parse_flat_json(s: &str) -> Result<Vec<(String, Vec<f64>)>, String> {
    let b = s.trim();
    let b = b.strip_prefix('{').and_then(|x| x.strip_suffix('}')).ok_or("rules: expected a JSON object")?;
    let mut out = Vec::new();
    let mut rest = b.trim();
    while !rest.is_empty() {
        let r = rest.strip_prefix('"').ok_or_else(|| format!("rules: expected a key at {rest:.20}"))?;
        let e = r.find('"').ok_or("rules: unterminated key")?;
        let key = r[..e].to_string();
        let r = r[e + 1..].trim_start().strip_prefix(':').ok_or_else(|| format!("rules: expected ':' after {key}"))?.trim_start();
        let (vals, r) = if let Some(r) = r.strip_prefix('[') {
            let e = r.find(']').ok_or("rules: unterminated array")?;
            let v = r[..e].split(',').map(str::trim).filter(|x| !x.is_empty())
                .map(|x| x.parse::<f64>().map_err(|_| format!("rules: {key}: bad number {x}"))).collect::<Result<Vec<_>, _>>()?;
            (v, &r[e + 1..])
        } else {
            let e = r.find(',').unwrap_or(r.len());
            let x = r[..e].trim();
            (vec![x.parse::<f64>().map_err(|_| format!("rules: {key}: bad number {x}"))?], &r[e..])
        };
        out.push((key, vals));
        let r = r.trim_start();
        rest = match r.strip_prefix(',') { Some(x) => x.trim_start(), None if r.is_empty() => r, None => return Err(format!("rules: expected ',' at {r:.20}")) };
    }
    Ok(out)
}

static RULES: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();

/// The process's rule set (see `Rules`).
#[inline]
pub fn rules() -> &'static Rules {
    RULES.get_or_init(|| match crate::cfg::var("V3_RULES") {
        Ok(v) if !v.trim().is_empty() => {
            let txt = if v.trim_start().starts_with('{') { v } else { std::fs::read_to_string(&v).unwrap_or_else(|e| panic!("V3_RULES {v}: {e}")) };
            Rules::from_json(&txt).unwrap_or_else(|e| panic!("V3_RULES: {e}"))
        }
        _ => Rules::default(),
    })
}

/// True once the rule set is fixed (first use or `set_rules`); a later `V3_RULES` setting has no effect.
pub fn rules_in_use() -> bool { RULES.get().is_some() }

/// Fix the rule set before first use. Panics if a different rule set is already in use.
pub fn set_rules(r: Rules) {
    if let Err(r) = RULES.set(r) { assert!(rules() == &r, "rules already in use; one rule set per process"); }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClearInfo { pub lines: u32, pub attack: u32, pub pc: bool, pub b2b_bonus: bool }

/// Apply a lock result to (b2b, ren). `board_after` is the board after clearing.
/// ren is -1 when no combo is running (simulator convention).
pub fn score_lock(lines: u32, spin: Spin, board_after: &Board, b2b: &mut bool, ren: &mut i32) -> ClearInfo {
    if lines == 0 {
        *ren = -1;
        if spin != Spin::None { *b2b = false; }
        return ClearInfo::default();
    }
    *ren += 1;
    let pc = board_after.is_empty();
    let r = rules();
    if pc {
        *b2b = lines == 4 || spin != Spin::None;
        return ClearInfo { lines, attack: r.pc_attack, pc: true, b2b_bonus: false };
    }
    let mut attack = match spin {
        Spin::Full => r.attack_tspin[lines as usize],
        _ => r.attack_plain[lines as usize],
    };
    let eligible = lines == 4 || spin != Spin::None;
    let mut bonus = false;
    if eligible {
        if *b2b { attack += r.b2b_bonus; bonus = true; }
        *b2b = true;
    } else {
        *b2b = false;
    }
    attack += r.ren_bonus_at(*ren as usize);
    ClearInfo { lines, attack, pc: false, b2b_bonus: bonus }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_json_roundtrip() {
        let d = Rules::default();
        assert_eq!(Rules::from_json(&d.to_json()).unwrap(), d);
        assert_eq!(Rules::from_json("{}").unwrap(), d);
        let r = Rules::from_json(r#"{ "line_clear_ms": 600, "ren_bonus": [0, 1, 2], "attack_tspin": [0,2,4,6,8] }"#).unwrap();
        assert_eq!(r.line_clear_ms, 600);
        assert_eq!(r.ren_bonus_at(10), 2);
        assert_eq!(r.attack_tspin[4], 8);
        assert_eq!(r.input_ms, 50);
        assert!(Rules::from_json(r#"{"nope": 1}"#).is_err());
        assert!(Rules::from_json(r#"{"input_ms": -1}"#).is_err());
        assert!(Rules::from_json(r#"{"attack_plain": [1,2]}"#).is_err());
    }
    #[test]
    fn ren_and_b2b() {
        let b = Board::from_strings(&["#........."]);
        let (mut b2b, mut ren) = (false, -1);
        assert_eq!(score_lock(4, Spin::None, &b, &mut b2b, &mut ren).attack, 4);
        assert_eq!(score_lock(4, Spin::None, &b, &mut b2b, &mut ren).attack, 4 + 1 + 0); // ren 1 -> bonus 0
        assert_eq!(score_lock(1, Spin::None, &b, &mut b2b, &mut ren).attack, 0 + 1); // ren 2 -> 1
        assert!(!b2b);
        assert_eq!(score_lock(2, Spin::Full, &b, &mut b2b, &mut ren).attack, 4 + 1); // ren 3 -> 1
        assert_eq!(score_lock(0, Spin::None, &b, &mut b2b, &mut ren).attack, 0);
        assert_eq!(ren, -1);
    }
}

/// Lock out (PPT): every cell of the locked piece is at row 21 or above (y >= 20, rows counted from 0).
pub fn lock_out(pl: &crate::board::Placement) -> bool {
    crate::piece::CELLS.get(pl.piece, pl.rot).iter().all(|&(_, dy)| pl.y as i32 + dy as i32 >= 20)
}
```

## ds-stall-algo/src/wake.rs
```rust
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
```

## bench/src/wait.rs
```rust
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
```

## bench/src/cands.rs (wait candidates, lines 1-170)
```rust
//! Candidate list for the chooser net (AZ-PREP-TASKS P2-3, V0 part: Normal moves).
//!
//! From a finished Normal search tree: the top `k` root moves by search value, plus diversity slots (the best move
//! of every (uses hold, places a T) group not yet in the list), each with what `encode::encode_cand` needs: the
//! board at the end of the move's best line over the visible pieces with the garbage of the CancelPlan rising in
//! as it falls due. Order is deterministic: value descending, ties by the move's placement key.
//! Mode candidates (start stacking / fire / abort) are added by the switch (they come from the other searches).
use v3core::ccsearch::{advance_board, root_from_view, CancelPlan, CcSearch, StackPlan};
use stall_algo::StallRules;
use v3core::board::Board;
use v3core::encode::{CandInfo, CandMode, WaitKind};
use v3core::game::{Incoming, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::Piece;

/// Default candidate list size per search and the value scale used by the chooser net.
pub const CAND_K: usize = 8;
pub const CAND_SCALE: f32 = 600.0;

fn key(m: &Move) -> (u8, u8, i8, i8, u8, bool) { (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.hold) }

/// Replay a candidate line with absolute times: the first move locks at `me.ready_at + first_lock_ms`, later moves
/// at their own `time_ms` after the previous lock/clear delay. Known pending/incoming garbage confirms at each lock
/// (and after a clearing lock's clear delay, before the next piece), the move's attack cancels pending first then
/// unconfirmed incoming (earliest confirm first), and the rows that would rise are deferred to the end (solid rows,
/// like `pv_line` without `cx_rise`) so the moves of the search line still fit. Returns (after board, rows risen,
/// alive).
fn replay_line_waited(me: &PlayerState, moves: &[Move], first_lock_ms: u32) -> (Board, u8, bool) {
    let rules = v3core::rules::rules();
    let mut board = me.board;
    let (mut b2b, mut ren) = (me.b2b, me.ren);
    let mut pending = me.pending;
    let mut incoming: Vec<Incoming> = me.incoming.iter().copied().filter(|g| g.lines > 0).collect();
    incoming.sort_by_key(|g| g.confirm_at);
    let mut ready = me.ready_at;
    let mut late = 0u32;
    for (i, mv) in moves.iter().enumerate() {
        let t_lock = ready.saturating_add(if i == 0 { first_lock_ms } else { mv.time_ms });
        let mut add = 0u32;
        incoming.retain(|g| if g.confirm_at <= t_lock { add += g.lines; false } else { true });
        pending = pending.saturating_add(add);
        let lines = board.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32);
        let info = v3core::rules::score_lock(lines, mv.pl.spin, &board, &mut b2b, &mut ren);
        let mut a = info.attack;
        let c = a.min(pending); pending -= c; a -= c;
        if a > 0 {
            for g in incoming.iter_mut() { if a == 0 { break; } let c = g.lines.min(a); g.lines -= c; a -= c; }
            incoming.retain(|g| g.lines > 0);
        }
        let t_rise = t_lock.saturating_add(if lines > 0 { rules.line_clear_ms } else { 0 });
        if t_rise > t_lock {
            let mut add2 = 0u32;
            incoming.retain(|g| if g.confirm_at <= t_rise { add2 += g.lines; false } else { true });
            pending = pending.saturating_add(add2);
        }
        late = late.saturating_add(pending);
        pending = 0;
        ready = t_rise;
    }
    let alive = board.shift_up_solid(late as usize);
    (board, late.min(255) as u8, alive)
}

fn info_from_parts(s: &CcSearch, cp: Option<&CancelPlan>, mv: &Move, val: i32, atk: i32, after1: &v3core::board::Board, mode: CandMode, scale: f32) -> (Move, CandInfo) {
    // V3_CAND_EQ=1 (adversarial review note 6): extend every candidate's line to the visible queue length with the
    // rule eval's best placement per piece, so all candidate boards describe the same number of placed pieces
    // (otherwise lower-ranked candidates have much shorter lines). Off by default.
    let line = if v3core::cfg::var("V3_CAND_EQ").map_or(false, |x| x == "1") {
        s.pv_line_filled(mv, cp, s.root().queue.len().min(u8::MAX as usize) as u8)
    } else { s.pv_line(mv, cp) };
    let (after, line_len, rose, alive) = line.unwrap_or((*after1, 1, 0, true));
    let lines = { let mut b = s.root().board; b.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32) as u8 };
    (*mv, CandInfo { mode, hold: mv.hold, time_ms: mv.time_ms, lines, attack: atk.max(0) as u32,
                     after, line_len, rose, dies: !alive, search_value: val as f32 / scale,
                     wait: WaitKind::None, waited_ms: 0, opp_wait_attack: 0.0 })
}

/// Root candidates of any search (Normal or Stack with its StackPlan), best value first, ties by the
/// placement key. `diversity` adds the best move of every (uses hold, places a T) group not yet present.
/// Mode is copied into every `CandInfo`.
pub fn search_cands(s: &CcSearch, cp: Option<&CancelPlan>, k: usize, scale: f32, mode: CandMode, diversity: bool) -> Vec<(Move, CandInfo)> {
    let mut all = s.candidates();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(key(&a.0).cmp(&key(&b.0))));
    let mut pick: Vec<usize> = (0..all.len().min(k)).collect();
    if diversity {
        let group = |m: &Move| (m.hold, m.pl.piece == Piece::T);
        let mut seen: Vec<(bool, bool)> = pick.iter().map(|&i| group(&all[i].0)).collect();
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
    add_wait_cands(v, s, k, &mut out);
    out
}

/// P6-3: waiting variants of the top `k` Normal candidates, appended after the plain ones: the same placement
/// locked as late as the lock-down rules allow (`WaitKind::Max`) and locked just before the next incoming garbage
/// packet confirms (`WaitKind::BeforeGarbage`). `after`/`rose` replay the same best line with the known
/// pending/incoming garbage confirming during the delayed locks; `opp_wait_attack` is the opponent's forecast gross
/// attack locking in the extra waited window (plain lock, wait lock].
fn add_wait_cands(v: &View, s: &CcSearch, k: usize, out: &mut Vec<(Move, CandInfo)>) {
    let me = v.me;
    let top_n = k.min(out.len());
    if top_n == 0 { return; }
    let rules = StallRules::default();
    // one stall-route search per position covers every top candidate's placement
    let routes = stall_algo::stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), &rules);
    let mut found: Vec<(usize, crate::wait::WaitOption)> = Vec::new();
    for j in 0..top_n {
        let base_mv = out[j].0;
        for o in crate::wait::wait_options(me, &base_mv, &routes, &rules) { found.push((j, o)); }
    }
    if found.is_empty() { return; }
    let max_abs = found.iter().map(|(_, o)| me.ready_at.saturating_add(o.mv.time_ms)).max().unwrap_or(me.ready_at);
    let horizon = max_abs.saturating_sub(v.now);
    let fc = crate::switch::forecast_gross_cached(v, horizon);
    for (j, o) in found {
        let base_mv = out[j].0;
        let base = out[j].1.clone();
        let moves = s.pv_line_moves(&base_mv).unwrap_or_else(|| vec![base_mv]);
        let (after, rose, alive) = replay_line_waited(me, &moves, o.mv.time_ms);
        let lo = me.ready_at.saturating_add(base_mv.time_ms);
        let hi = me.ready_at.saturating_add(o.mv.time_ms);
        let opp_atk: f32 = fc.iter().filter(|&&(t, _)| t > lo && t <= hi).map(|&(_, l)| l as f32).sum();
        let info = CandInfo { mode: CandMode::Normal, hold: o.mv.hold, time_ms: o.mv.time_ms, lines: base.lines, attack: base.attack,
                              after, line_len: base.line_len, rose, dies: !alive, search_value: base.search_value,
                              wait: o.kind, waited_ms: o.mv.time_ms.saturating_sub(base_mv.time_ms), opp_wait_attack: opp_atk };
        out.push((o.mv, info));
    }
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
                     wait: WaitKind::None, waited_ms: 0, opp_wait_attack: 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switch::{make_switch, ForcedCandidates, Mode};
    use v3core::board::Board;
```

## core/src/encode.rs (lines 100-230)
```rust
    + WAIT_KINDS + 2 /* waited ms, opponent forecast attack while waiting */;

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

/// Average time per piece without the line-clear delay (so a running REN does not look like slow play).
fn avg_piece_ms(p: &PlayerState) -> f32 {
    if p.last_pieces_ms.is_empty() { return 250.0; }
    let lc = crate::rules::rules().line_clear_ms;
    let s: u32 = p.last_pieces_ms.iter().map(|&x| if x >= lc + 50 { x - lc } else { x }.max(50)).sum();
    s as f32 / p.last_pieces_ms.len() as f32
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
    let mut g = [0f32; GARBAGE_BUCKETS];
    g[0] = p.pending as f32;
    for inc in &p.incoming {
        let dt = inc.confirm_at.saturating_sub(now);
        let b = if dt < 250 { 1 } else if dt < 500 { 2 } else if dt < 1000 { 3 } else { 4 };
        g[b] += inc.lines as f32;
    }
    for x in g { out.push(x / 10.0); }
    let mut inc: Vec<_> = p.incoming.iter().collect();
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
    out.push(p.ready_at.saturating_sub(now).min(2000) as f32 / 1000.0);
    out.push(now.saturating_sub(p.last_lock).min(5000) as f32 / 1000.0);
}

/// Max-REN tool slots for both players (`renfeat`): ([visible REN lengths], [expected REN lengths]).
pub fn ren_tools(me: &PlayerState, opp: &PlayerState) -> ([f32; 2], [f32; 2]) {
    let a = crate::renfeat::ren_feat_player(me);
    let b = crate::renfeat::ren_feat_player(opp);
    ([a.vis_len as f32, b.vis_len as f32], [a.exp_len, b.exp_len])
}

/// The position from `me`'s side. Appends exactly `STATE` values.
pub fn encode_state(me: &PlayerState, opp: &PlayerState, now: u32, t: &Tools, out: &mut Vec<f32>) {
    let n0 = out.len();
    side(me, now, out);
    side(opp, now, out);
    out.push(t.fc_lines / 10.0); out.push(t.fc_early / 10.0);
    for x in t.fc10_mean { out.push(x / 10.0); }
    for x in t.fc10_top { out.push(x / 10.0); }
    out.push(t.opp_burst / 10.0);
    // max-REN tool: compute both sides from the positions unless the caller already filled the slots
    let (ren_vis, ren_exp) = if t.ren_vis == [0.0; 2] || t.ren_exp == [0.0; 2] {
        let (cv, ce) = ren_tools(me, opp);
        (if t.ren_vis == [0.0; 2] { cv } else { t.ren_vis }, if t.ren_exp == [0.0; 2] { ce } else { t.ren_exp })
    } else { (t.ren_vis, t.ren_exp) };
    for x in ren_vis { out.push(x / 10.0); }
    for x in ren_exp { out.push(x / 10.0); }
    out.push(t.pc_ok as u8 as f32); out.push(t.pc_pieces / 10.0);
    onehot(Some(t.mode.min(2) as usize), 3, out);
    out.push(t.stacked / 20.0);
    onehot(Some(if (1..=10).contains(&t.well1) { t.well1 as usize - 1 } else { 10 }), 11, out);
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
    out.push(c.waited_ms as f32 / 1000.0);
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
```

## bench/src/lib.rs (speed estimate uses, lines 440-520 and 830-870)
```rust
                    match k.trim() { "fc_scale" => w.fc_scale = x, "knee" => w.knee = r, "cap" => w.cap = r, "w_overcap" => w.w_overcap = r,
                        "hcx_unk" => w.hcx_unk = r, "step_risk" => w.step_risk = r, "fire_hcx" => w.fire_hcx = r, "fire_unk" => w.fire_unk = r,
                        "fire_hollow" => w.fire_hollow = r, "fire_danger" => w.fire_danger = r, "vuln_ms" => w.vuln_ms = r,
                        "fc_nodes" => w.fc_nodes = r, "fc" => w.fc = r, "min_hf" => w.min_hf = r, _ => panic!("V3_PLANW: unknown key {k}") }
                }
            }
            w
        })
    }
    /// One shared opponent-forecast cache for `build_plan` and `build_cancel_plan` (keyed by the opponent position only).
    thread_local! { static FC: std::cell::RefCell<Option<OppFc>> = std::cell::RefCell::new(None); }
    /// The garbage schedule for this decision: pending (rises after our next lock), incoming at its confirm time,
    /// and the opponent forecast (scaled), in our lock slots (average piece time of our recent pieces).
    pub fn build_plan(v: &View, well: i32) -> v3core::ccsearch::StackPlan {
        let pw = plan_w();
        let me = v.me;
        let slot = if me.last_pieces_ms.is_empty() { 250.0 } else { (me.last_pieces_ms.iter().sum::<u32>() as f32 / me.last_pieces_ms.len() as f32).clamp(150.0, 400.0) };
        let ply = |t: u32| (((t.saturating_sub(v.now)) as f32 / slot).ceil() as i32).clamp(1, 60) as u8;
        let mut ev: Vec<(u8, u32)> = Vec::new();
        if me.pending > 0 { ev.push((1, me.pending)); }
        for g in &me.incoming { ev.push((ply(g.confirm_at), g.lines)); }
        if pw.fc != 0 {
            let f = FC.with(|c| {
                let mut c = c.borrow_mut();
                // V3_FC_THETA: the opponent weights (a path, or an inline JSON array where there is no file system)
                let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| "runs/tune5/theta_snap_0850.json".into());
                let fc = c.get_or_insert_with(|| OppFc::new(&format!("{}#theta={th};ren=20;pc=0", pw.fc_nodes)));
                fc.forecast(v, 2500)
            });
            for (t, l) in f { let l = (l as f32 * pw.fc_scale).round() as u32; if l > 0 { ev.push((ply(t), l)); } }
        }
        ev.sort();
        let mut merged: Vec<(u8, u8)> = Vec::new();
        for (p, l) in ev { match merged.last_mut() { Some(m) if m.0 == p => m.1 = (m.1 as u32 + l).min(40) as u8, _ => merged.push((p, l.min(40) as u8)) } }
        v3core::ccsearch::StackPlan { ev: merged, clear_slots: (v3core::rules::rules().line_clear_ms as f32 / slot).round() as u8, well, knee: pw.knee, cap: pw.cap, w_overcap: pw.w_overcap,
            hcx_unk: pw.hcx_unk, step_risk: pw.step_risk, fire: true, fire_hcx: pw.fire_hcx, fire_unk: pw.fire_unk, fire_hollow: pw.fire_hollow,
            fire_danger: pw.fire_danger, vuln_slots: (pw.vuln_ms as f32 / slot).round() as u8, min_hf: pw.min_hf }
    }

    /// The opponent's forecast gross attack (lock time, lines before cancels) from the shared forecast cache
    /// (one search per opponent position), cut to `now .. now + horizon_ms`.
    pub fn forecast_gross_cached(v: &View, horizon_ms: u32) -> Vec<(u32, u32)> {
        let pw = plan_w();
        FC.with(|c| {
            let mut c = c.borrow_mut();
            let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| "runs/tune5/theta_snap_0850.json".into());
            let fc = c.get_or_insert_with(|| OppFc::new(&format!("{}#theta={th};ren=20;pc=0", pw.fc_nodes)));
            fc.forecast_gross(v, horizon_ms)
        })
    }
    /// Garbage schedule for the Normal search's cancel-dodge terms (StdW cx_*), in our lock slots as in `build_plan`:
    /// our pending (slot 1) and incoming (at its confirm time); the opponent's forecast gross attack (same forecast
    /// search as the plan, V3_FC_THETA / fc_nodes) less the garbage already waiting on its side (earliest first), at
    /// the slot of its lock; vuln_slots = (1000 ms confirm + the opponent's average piece time) / our slot.
    pub fn build_cancel_plan(v: &View) -> v3core::ccsearch::CancelPlan {
        let pw = plan_w();
        let me = v.me;
        let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
        let slot = avg(me).clamp(150.0, 400.0);
        let ply = |t: u32| (((t.saturating_sub(v.now)) as f32 / slot).ceil() as i32).clamp(1, 60) as u8;
        let merge = |mut ev: Vec<(u8, u32)>| {
            ev.sort();
            let mut m: Vec<(u8, u8)> = Vec::new();
            for (p, l) in ev { if l == 0 { continue; } match m.last_mut() { Some(x) if x.0 == p => x.1 = (x.1 as u32 + l).min(40) as u8, _ => m.push((p, l.min(40) as u8)) } }
            m
        };
        let mut ev: Vec<(u8, u32)> = Vec::new();
        if me.pending > 0 { ev.push((1, me.pending)); }
        for g in &me.incoming { ev.push((ply(g.confirm_at), g.lines)); }
        // V3_CX_FC=1: the opponent's forecast attack (what reaches us, scaled by fc_scale as in the Stack plan) is
        // scheduled too, so the Normal search sees it rise
        let cx_fc = v3core::cfg::var("V3_CX_FC").map_or(false, |x| x == "1");
        let (g, f) = FC.with(|c| {
            let mut c = c.borrow_mut();
            let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| "runs/tune5/theta_snap_0850.json".into());
            let fc = c.get_or_insert_with(|| OppFc::new(&format!("{}#theta={th};ren=20;pc=0", pw.fc_nodes)));
            let g = fc.forecast_gross(v, 4000);
            let f = if cx_fc { fc.forecast(v, 2500) } else { Vec::new() };
            (g, f)
        });
        for (t, l) in f { let l = (l as f32 * pw.fc_scale).round() as u32; if l > 0 { ev.push((ply(t), l)); } }
                        sb.queue.push(v3core::piece::Piece::from_index(b as usize));
                    }
                    let mut s = v3core::ccsearch::CcSearch::new_with_cap(sb.clone(), w.clone(), seed ^ (smp * 977 + i) as u64, nodes.min(1 << 16));
                    let mut fails = 0;
                    while s.node_count() < nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
                    let c = s.candidates();
                    let Some(m) = c.first().map(|c| c.0) else { break };
                    let before = sb.inc;
                    let (lines, atk, _, _) = v3core::ccsearch::advance(&mut sb, &m);
                    mv.push((m.time_ms, lines, atk.saturating_sub(before - sb.inc)));
                    if dbg { raw.push(atk); }
                    tt += m.time_ms + if lines > 0 { v3core::rules::rules().line_clear_ms } else { 0 };
                    if tt > until + 2000 { break; }
                }
                // speed: the opponent's observed piece times (a clearing move's 750 ms clear delay taken off) against the
                // mean rule input time of the simulated moves
                let obs = &o.last_pieces_ms;
                let scale = if obs.len() >= 3 && !mv.is_empty() {
                    let ob: f32 = obs.iter().map(|&x| if x >= 800 { x - v3core::rules::rules().line_clear_ms } else { x }.max(50)).sum::<u32>() as f32 / obs.len() as f32;
                    let sim: f32 = mv.iter().map(|m| m.0).sum::<u32>().max(1) as f32 / mv.len() as f32;
                    (ob / sim).clamp(0.3, 5.0)
                } else { 1.0 };
                if dbg { eprintln!("SURVMV now {} smp {} t0 {} scale {:.3} opp_pieces {} opp_atk {} opp_ms {:?} mv {:?}", v.now, smp, t0, scale, o.pieces, o.attack_total, o.last_pieces_ms,
                    mv.iter().zip(raw.iter()).map(|(m, a)| (m.0, m.1, *a)).collect::<Vec<_>>()); }
                let mut ev = Vec::new();
                let mut t = t0;
                for (ti, lines, sent) in mv {
                    let lock = t + (ti as f32 * scale) as u32;
                    ev.push((lock, lines, sent));
                    t = lock + if lines > 0 { v3core::rules::rules().line_clear_ms } else { 0 };
                    if lock > until { break; }
                }
                out.push(ev);
            }
            self.otl = Some((key, until, out.clone()));
            out
        }
        /// V3_SURV: the highest spawn-danger level during a REN of `fuel` single clears in well `well` that starts
        /// after `delay_ms` more stacking with the side columns `extra_h` rows higher, worst over the opponent
        /// timeline samples. The level is what kills: the side columns inside the spawn area (columns 3..=6; each
        /// clear takes a row off them) and the well floor (REN pieces lock there: lock out at row 20), both lifted by
```
