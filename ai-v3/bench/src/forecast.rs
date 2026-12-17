//! Coarse 10-second attack forecast for both players (AZ-PREP-TASKS P1-4, V1).
//!
//! From a `View`, play both players forward with a light search (the same forecast theta as `OppFc`, a few
//! hundred nodes per move) under the real match rules (`v3core::game::match_run`: cancels, grace, clear delay,
//! garbage rises). Unseen pieces are not read from the real bag: each sample reshuffles the remaining kinds of
//! each player's current 7-bag and then draws fresh bags from a deterministic sample seed. The result is the
//! per-second mean and top-10 % of the cumulative lines sent by each side, plus the opponent's largest burst
//! (max REN attack it can send at once).
//!
//! Everything is deterministic: the same visible position, sample count and seed give the same answer.
use std::any::Any;

use v3core::ccsearch::CcStyleBot;
use v3core::encode::{Tools, FC10_SECS};
use v3core::game::{match_run, Bag, Bot, MatchConfig, MatchState, PlayerState, Rng, Tick, View};
use v3core::movegen::Move;

/// Seconds of the forecast (same as `encode::FC10_SECS`).
pub const SECS: usize = FC10_SECS;
/// Default number of sampled unseen futures.
pub const DEFAULT_SAMPLES: usize = 4;
/// Search nodes per move: light enough for a browser worker, a few hundred as the brief asks.
pub const LIGHT_NODES: usize = 200;
/// Forecast horizon in milliseconds.
pub const HORIZON_MS: u32 = 10_000;
/// Samples used for the direct MAX-REN burst estimate of the opponent.
const REN_SAMPLES: usize = 8;

/// Default forecast theta (the same file `OppFc` uses when `V3_FC_THETA` is not set). Embedded so the
/// forecast does not depend on the working directory; `V3_FC_THETA` (inline JSON or a path) still wins.
const DEFAULT_THETA: &str = include_str!("../../runs/tune5/theta_snap_0850.json");

/// Coarse 10 s forecast. `mean`/`top` are cumulative lines sent in seconds 1..=10, relative to the view's
/// time (the first second ends at now + 1000 ms). `top` is the average of the largest ceil(N/10) samples
/// (N = 4 -> the maximum). `opp_burst` is the opponent's largest single-REN burst (gross attack).
#[derive(Clone, Debug, PartialEq)]
pub struct Forecast {
    pub opp_mean: [f32; SECS],
    pub opp_top: [f32; SECS],
    pub me_mean: [f32; SECS],
    pub me_top: [f32; SECS],
    pub opp_burst: f32,
}

impl Default for Forecast {
    fn default() -> Forecast {
        Forecast { opp_mean: [0.0; SECS], opp_top: [0.0; SECS], me_mean: [0.0; SECS], me_top: [0.0; SECS], opp_burst: 0.0 }
    }
}

impl Forecast {
    /// Write the fields that belong to `encode::Tools`: the opponent's FC10 slots and `opp_burst`.
    pub fn apply_to_tools(&self, t: &mut Tools) {
        t.fc10_mean = self.opp_mean;
        t.fc10_top = self.opp_top;
        t.opp_burst = self.opp_burst;
    }
}

/// A light forecast bot: wraps a `CcStyleBot` and tracks the largest consecutive-clearing (REN) attack run
/// it sees in its own state. The tracked value is an observational side channel; it does not change moves.
#[derive(Clone)]
struct LightBot {
    inner: CcStyleBot,
    track: BurstTrack,
}

impl LightBot {
    fn new(mut inner: CcStyleBot, p: &PlayerState) -> LightBot {
        // no tree reuse across moves: every forecast move is an independent light search
        inner.reuse = false;
        inner.keep = None;
        inner.plan = None;
        inner.cancel = None;
        LightBot { inner, track: BurstTrack::new(p) }
    }
}

impl Bot for LightBot {
    fn name(&self) -> String { format!("fc10({})", self.inner.name()) }
    fn reset(&mut self) { self.inner.reset(); }
    fn seed_game(&mut self, seed: u64) { self.inner.seed_game(seed); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        self.track.observe(v.me);
        self.inner.choose(v)
    }
    fn box_clone(&self) -> Box<dyn Bot> { Box::new(self.clone()) }
    fn as_any_mut(&mut self) -> Option<&mut dyn Any> { Some(self) }
}

/// Largest attack run of consecutive clearing locks (a REN chain), from piece/attack counters sampled at
/// each decision. A non-clearing lock (`ren < 0`) ends the run.
#[derive(Clone, Default)]
struct BurstTrack {
    prev_pieces: u32,
    prev_attack: u32,
    run_attack: u32,
    max_run_attack: u32,
}

impl BurstTrack {
    fn new(p: &PlayerState) -> BurstTrack {
        BurstTrack { prev_pieces: p.pieces, prev_attack: p.attack_total, run_attack: 0, max_run_attack: 0 }
    }
    fn observe(&mut self, p: &PlayerState) {
        if p.pieces > self.prev_pieces {
            let d_atk = p.attack_total.saturating_sub(self.prev_attack);
            if p.ren >= 0 {
                self.run_attack = self.run_attack.saturating_add(d_atk);
                self.max_run_attack = self.max_run_attack.max(self.run_attack);
            } else {
                self.run_attack = 0;
            }
        }
        self.prev_pieces = p.pieces;
        self.prev_attack = p.attack_total;
    }
}

/// Forecast theta string: `V3_FC_THETA` if set (inline JSON in the browser), else the embedded default.
fn forecast_theta() -> String {
    v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| DEFAULT_THETA.trim().to_string())
}

/// The light search bot template: `CcStyleBot` with the opponent-forecast spec/theta (`V3_OSIM_SPEC`,
/// default `2#theta=<the theta OppFc uses>`) and a few hundred nodes. Tree reuse and plans stay off.
fn light_bot() -> CcStyleBot {
    let spec = v3core::cfg::var("V3_OSIM_SPEC").unwrap_or_else(|_| format!("2#theta={}", forecast_theta()));
    let mut b = crate::make_own(&spec);
    b.nodes = LIGHT_NODES;
    b.reuse = false;
    b.keep = None;
    b.plan = None;
    b.cancel = None;
    b.label = format!("fc10-{}n", LIGHT_NODES);
    b
}

/// Deterministic seed from the visible position (never reads the real hidden bag).
pub fn default_seed(v: &View) -> u64 {
    let mut h = 0xF0EC_A510_F0EC_A510u64;
    fn mix(h: &mut u64, x: u64) {
        *h ^= x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        *h = h.rotate_left(27).wrapping_mul(0x3C79_AC49_2BA7_B653) ^ (*h >> 31);
    }
    fn side(h: &mut u64, p: &PlayerState) {
        for &r in &p.board.rows { mix(h, r as u64); }
        mix(h, p.current as u64);
        for &q in &p.queue { mix(h, q as u64 + 1); }
        mix(h, p.hold.map_or(8, |x| x as u64 + 1));
        mix(h, p.b2b as u64);
        mix(h, (p.ren + 2) as u64);
        mix(h, p.pending as u64);
        for inc in &p.incoming { mix(h, ((inc.lines as u64) << 32) | inc.confirm_at as u64); }
        mix(h, p.ready_at as u64);
        mix(h, p.last_lock as u64);
        mix(h, p.pieces as u64);
        mix(h, p.sent as u64);
        mix(h, p.seen.len() as u64);
    }
    side(&mut h, v.me);
    side(&mut h, v.opp);
    mix(&mut h, v.now as u64);
    h
}

/// One sampled forward continuation: per-second cumulative sent (delta from the view) and the opponent's
/// largest simulated REN-run attack.
struct SampleResult {
    me: [f32; SECS],
    opp: [f32; SECS],
    opp_burst: u32,
}

fn run_sample(v: &View, sseed: u64, base: &CcStyleBot) -> SampleResult {
    let (me, me_rise) = shifted_state(v.me, v.now, sseed ^ 0x1111_2222_3333_4444);
    let (op, op_rise) = shifted_state(v.opp, v.now, sseed ^ 0x5555_6666_7777_8888);
    let mut bots: [Box<dyn Bot>; 2] = [
        Box::new(LightBot::new(base.clone(), &me)),
        Box::new(LightBot::new(base.clone(), &op)),
    ];
    bots[0].seed_game(sseed ^ 0x0A0A_0A0A_A0A0_A0A0);
    bots[1].seed_game(sseed ^ 0x0B0B_0B0B_B0B0_B0B0);
    let mut st = MatchState {
        ps: [me, op],
        rng: Rng::new(sseed ^ 0x5EED_6A5B_1234_5678),
        planned: [None, None],
        rise_at: [me_rise, op_rise],
        reseed: None,
        tl: Some(Vec::new()),
        wait: [None, None],
    };
    let cfg = MatchConfig { preview: v.me.queue.len(), time_cap_ms: HORIZON_MS, seed: sseed, start: None, reseed: None };
    let _res = match_run(&mut bots, &cfg, &mut st, None);
    // catch the last lock if it happened at the end without another decision
    for (i, b) in bots.iter_mut().enumerate() {
        if let Some(lb) = b.as_any_mut().and_then(|a| a.downcast_mut::<LightBot>()) { lb.track.observe(&st.ps[i]); }
    }
    let ticks: Vec<[Tick; 2]> = st.tl.take().unwrap_or_default();
    let base_sent = [v.me.sent, v.opp.sent];
    let mut out = SampleResult { me: [0.0; SECS], opp: [0.0; SECS], opp_burst: 0 };
    for sec in 1..=SECS {
        for side in 0..2 {
            let raw = if sec < ticks.len() { ticks[sec][side].sent } else { st.ps[side].sent };
            let val = raw.saturating_sub(base_sent[side]) as f32;
            if side == 0 { out.me[sec - 1] = val; } else { out.opp[sec - 1] = val; }
        }
    }
    if let Some(lb) = bots[1].as_any_mut().and_then(|a| a.downcast_mut::<LightBot>()) {
        out.opp_burst = lb.track.max_run_attack;
    }
    out
}

/// Forecast with explicit sample count and seed.
pub fn forecast(v: &View, samples: usize, seed: u64) -> Forecast {
    if samples == 0 {
        let mut f = Forecast::default();
        f.opp_burst = ren_burst(v.opp);
        return f;
    }
    let base = light_bot();
    let seeds: Vec<u64> = (0..samples).map(|smp| seed ^ (smp as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)).collect();
    // Samples are independent and deterministic; run them in parallel natively, sequentially in wasm.
    let results: Vec<SampleResult> = {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if samples > 1 {
                std::thread::scope(|sc| {
                    let hs: Vec<_> = seeds.iter().map(|&ss| { let b = base.clone(); sc.spawn(move || run_sample(v, ss, &b)) }).collect();
                    hs.into_iter().map(|h| h.join().unwrap()).collect()
                })
            } else {
                seeds.iter().map(|&ss| run_sample(v, ss, &base)).collect()
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            seeds.iter().map(|&ss| run_sample(v, ss, &base)).collect()
        }
    };
    let opp_s: Vec<[f32; SECS]> = results.iter().map(|r| r.opp).collect();
    let me_s: Vec<[f32; SECS]> = results.iter().map(|r| r.me).collect();
    let sim_max_burst = results.iter().map(|r| r.opp_burst).max().unwrap_or(0);
    let mut f = Forecast::default();
    aggregate(&opp_s, &mut f.opp_mean, &mut f.opp_top);
    aggregate(&me_s, &mut f.me_mean, &mut f.me_top);
    f.opp_burst = (sim_max_burst as f32).max(ren_burst(v.opp));
    f
}

/// Default forecast: N = 4 samples, seed derived from the visible position.
pub fn forecast10(v: &View) -> Forecast {
    forecast(v, DEFAULT_SAMPLES, default_seed(v))
}

/// Fill the `encode::Tools` FC10 slots (opponent mean/top per second and opponent burst) from the default
/// forecast. The caller decides when to run this; production play does not call it.
pub fn fill_tools(v: &View, t: &mut Tools) {
    fill_tools_with(v, t, DEFAULT_SAMPLES, default_seed(v));
}

/// [`fill_tools`] with explicit sample count and seed; returns the forecast it wrote.
pub fn fill_tools_with(v: &View, t: &mut Tools, samples: usize, seed: u64) -> Forecast {
    let f = forecast(v, samples, seed);
    f.apply_to_tools(t);
    f
}

/// `Tools` with only the FC10 slots and `opp_burst` filled (the other tools keep their defaults).
pub fn tools(v: &View) -> Tools {
    let mut t = Tools::default();
    fill_tools(v, &mut t);
    t
}

/// Shift one player's state so the forecast starts at relative time 0. Returns the state and an optional
/// pending garbage rise time (a player caught inside a line-clear delay rises when that delay ends).
fn shifted_state(p: &PlayerState, now: u32, bag_seed: u64) -> (PlayerState, Option<u32>) {
    let lc = v3core::rules::rules().line_clear_ms;
    let mid_clear = p.ren >= 0 && p.last_lock.saturating_add(lc) > p.ready_at;
    let rise_abs = if mid_clear { p.last_lock.saturating_add(lc).max(now) } else { 0 };
    let mut s = p.clone();
    s.ready_at = if mid_clear { rise_abs.saturating_sub(now) } else { p.ready_at.saturating_sub(now) };
    s.last_lock = p.last_lock.saturating_sub(now);
    for g in &mut s.incoming { g.confirm_at = g.confirm_at.saturating_sub(now); }
    // Unseen pieces: reshuffle the remaining kinds of the current bag, then fresh bags, all from `bag_seed`.
    let mut bag = Bag::from_seen(&p.seen, 0);
    bag.hide_future(bag_seed);
    s.bag = bag;
    (s, if mid_clear { Some(rise_abs.saturating_sub(now)) } else { None })
}

/// Mean and top-10 % across the samples, per second. Top-10 % = average of the largest ceil(N/10) samples
/// (at least one: with N = 4 it is the maximum).
fn aggregate(vals: &[[f32; SECS]], mean: &mut [f32; SECS], top: &mut [f32; SECS]) {
    let n = vals.len();
    if n == 0 { return; }
    let k = ((n + 9) / 10).max(1).min(n);
    let mut buf = Vec::with_capacity(n);
    for s in 0..SECS {
        let mut sum = 0.0f32;
        buf.clear();
        for row in vals { sum += row[s]; buf.push(row[s]); }
        mean[s] = sum / n as f32;
        buf.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        let mut t = 0.0f32;
        for &x in buf.iter().take(k) { t += x; }
        top[s] = t / k as f32;
    }
}

/// Direct opponent MAX-REN burst: expected total attack of the REN chain from the current board with the
/// visible pieces and the remaining bag kinds (the same deterministic `ren_expect_det` the features use).
fn ren_burst(p: &PlayerState) -> f32 {
    let bag = v3core::game::bag_left_kinds(p);
    let (_, atk) = v3core::ren::ren_expect_det(&p.board, p.current, &p.queue, p.hold, p.ren, p.b2b, bag, REN_SAMPLES);
    atk
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::board::Board;
    use v3core::piece::Piece;

    fn midgame() -> (PlayerState, PlayerState) {
        let mut me = PlayerState::new(11, 5);
        let mut op = PlayerState::new(12, 5);
        me.board = Board::from_strings(&[
            "..........",
            "..........",
            "##..#.....",
            "##..#..###",
            "###.#..###",
            "###.#..###",
            "####...###",
            "##########",
        ]);
        op.board = Board::from_strings(&[
            "..........",
            "..........",
            "..........",
            "###.......",
            "###...###.",
            "###...###.",
            "####..###.",
            "##########",
        ]);
        me.pieces = 12; op.pieces = 14;
        me.sent = 7; op.sent = 11;
        me.attack_total = 9; op.attack_total = 13;
        me.pending = 2;
        me.incoming.push(v3core::game::Incoming { lines: 3, confirm_at: 1400 });
        op.incoming.push(v3core::game::Incoming { lines: 4, confirm_at: 1250 });
        me.current = Piece::T; op.current = Piece::L;
        (me, op)
    }

    #[test]
    fn deterministic_same_input_same_output() {
        let _g = crate::cfg_lock();
        let (me, op) = midgame();
        let v = View { me: &me, opp: &op, now: 5000 };
        let a = forecast(&v, 4, 12345);
        let b = forecast(&v, 4, 12345);
        assert_eq!(a, b);
        let c = forecast10(&v);
        let d = forecast10(&v);
        assert_eq!(c, d);
        // shape and sanity of the output
        for s in 0..SECS {
            assert!(a.opp_mean[s] >= 0.0 && a.me_mean[s] >= 0.0);
            assert!(a.opp_top[s] + 1e-4 >= a.opp_mean[s]);
            assert!(a.me_top[s] + 1e-4 >= a.me_mean[s]);
        }
        assert!(a.opp_burst >= 0.0);
    }

    #[test]
    fn real_hidden_bag_is_not_read() {
        let _g = crate::cfg_lock();
        let (me, mut op) = midgame();
        let v0 = View { me: &me, opp: &op, now: 5000 };
        let a = forecast(&v0, 4, 777);
        // Change the real hidden future of both players (illegal in a real game, but same visible state).
        let mut me2 = me.clone();
        me2.bag.redraw(111, 222);
        op.bag.redraw(333, 444);
        let v1 = View { me: &me2, opp: &op, now: 5000 };
        let b = forecast(&v1, 4, 777);
        assert_eq!(a, b);
    }

    #[test]
    fn sample_stats_and_tools_fill() {
        let _g = crate::cfg_lock();
        let (me, op) = midgame();
        let v = View { me: &me, opp: &op, now: 5000 };
        let one = forecast(&v, 1, 99);
        assert_eq!(one.opp_mean, one.opp_top);
        assert_eq!(one.me_mean, one.me_top);
        let mut t = Tools::default();
        assert_eq!(t.fc10_mean, [0.0; SECS]);
        let f = fill_tools_with(&v, &mut t, 4, 99);
        assert_eq!(t.fc10_mean, f.opp_mean);
        assert_eq!(t.fc10_top, f.opp_top);
        assert_eq!(t.opp_burst, f.opp_burst);
        let mut t2 = Tools::default();
        let f2 = fill_tools_with(&v, &mut t2, DEFAULT_SAMPLES, default_seed(&v));
        let full = tools(&v);
        assert_eq!(full.fc10_mean, f2.opp_mean);
        assert_eq!(full.fc10_top, f2.opp_top);
        assert_eq!(full.opp_burst, f2.opp_burst);
        assert_eq!(full.fc10_mean, t2.fc10_mean);
    }

    #[test]
    fn empty_board_zero_forecast_like() {
        let _g = crate::cfg_lock();
        let me = PlayerState::new(1, 5);
        let op = PlayerState::new(2, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let f = forecast(&v, 2, 3);
        for s in 0..SECS {
            assert!(f.opp_mean[s] >= 0.0 && f.me_mean[s] >= 0.0);
            assert!(f.opp_top[s] >= f.opp_mean[s] && f.me_top[s] >= f.me_mean[s]);
        }
        assert!(f.opp_burst >= 0.0);
    }

    #[test]
    fn ren_fuel_gives_positive_opp_burst() {
        let _g = crate::cfg_lock();
        let mut me = PlayerState::new(1, 5);
        let mut op = PlayerState::new(2, 5);
        // 6 fuel rows: side columns filled, columns 3..6 (the 4-wide well) open.
        op.board = Board::from_strings(&[
            "###....###",
            "###....###",
            "###....###",
            "###....###",
            "###....###",
            "###....###",
        ]);
        op.current = Piece::I;
        op.queue = vec![Piece::I; 5];
        op.ren = -1;
        me.board = Board::default();
        let v = View { me: &me, opp: &op, now: 0 };
        let f = forecast(&v, 1, 5);
        assert!(f.opp_burst > 0.0, "a 4-wide fuel board should have a positive REN burst");
    }

    #[test]
    fn native_timing() {
        let _g = crate::cfg_lock();
        let (me, op) = midgame();
        let v = View { me: &me, opp: &op, now: 5000 };
        let _ = forecast(&v, 4, 1); // warm up
        let reps = 20u32;
        let t0 = std::time::Instant::now();
        for r in 0..reps { let _ = forecast(&v, 4, 100 + r as u64); }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / reps as f64;
        println!("forecast10(N=4, {LIGHT_NODES} nodes) avg {ms:.2} ms/call");
        assert!(ms < 250.0, "forecast10 unreasonably slow: {ms:.1} ms");
    }
}
