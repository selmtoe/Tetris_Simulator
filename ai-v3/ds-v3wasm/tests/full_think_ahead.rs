//! Native checks for the full Cold-Clear-style think-ahead path:
//!
//! (a) `stepped_stack_no_bg_is_bit_identical`  Ethe stepped Stack path with `use_bg = 0` and
//!     `finish_to_target = 1` reproduces `v3_analyze` on all 97 moves of `corpus_120k.txt`
//!     (moves_hash = 0x028cddeb), i.e. the untimed path is untouched.
//! (b) `bg_think_ahead_normal_and_stack_hits_and_valid_moves`  Ethe timed path with background
//!     thinking between moves: high background hit rate in BOTH Normal and Stack, high effective
//!     node counts, 100% legal moves.
//! (c) `full_think_ahead_self_play_games_finish_cleanly`  E4 full 2P self-play games (seeds
//!     50064..50067, 30k budget) with Normal + Stack background pre-search, `addNextPiece` and the
//!     timed finish: no panics, no illegal moves.
//! (d) `cancel_and_soft_reset_bg_clear_are_safe`  E`v3_stack_step_cancel`, `v3_spec_cancel` and
//!     `v3_bg_clear` leave the game state valid.

use std::time::Instant;

use v3core::board::Placement;
use v3core::game::{run_match, Bot, MatchConfig, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::{Piece, Spin};
use v3::*;

fn init() {
    v3::install_settings();
    // corpus_120k.txt was recorded before V3_PRED_THR_RE existed (re-stacks used V3_PRED_THR = 2). The static
    // replay needs the bot to follow the recorded game, so pin the setting it was recorded with; this file
    // tests the think-ahead machinery, not the start policy.
    v3core::cfg::set("V3_PRED_THR_RE", Some("2"));
    // the corpus was also recorded without the Arm C chooser; with it the Stack decisions go to the blocking
    // chooser path (`Switch::stack_step_begin` declines), so this file tests the stepped machinery with it off.
    // The chooser itself is checked against the native bench switch in tests/abi.rs (same_position_native_vs_abi).
    // FTA_CHOOSER=1 keeps the chooser on (manual check of the live hit rates with Arm C)
    if std::env::var("FTA_CHOOSER").is_err() { v3core::cfg::set("V3_VNET", Some("")); }
}

// ---------------------------------------------------------------------------
// corpus / snapshot helpers
// ---------------------------------------------------------------------------

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    let b = hex.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    let v = |c: u8| -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => panic!("bad hex digit {}", c as char),
        }
    };
    for i in (0..b.len()).step_by(2) {
        out.push(v(b[i]) << 4 | v(b[i + 1]));
    }
    out
}

struct CorpusCase {
    gseed: u32,
    idx: u32,
    bytes: Vec<u8>,
    snap: Snapshot,
}

fn corpus(limit: usize) -> Vec<CorpusCase> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus_120k.txt");
    let text = std::fs::read_to_string(path).expect("corpus_120k.txt");
    text.trim()
        .lines()
        .take(limit)
        .map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let gseed: u32 = f[0].parse().unwrap();
            let idx: u32 = f[1].parse().unwrap();
            let bytes = hex_to_bytes(f[4]);
            let snap = decode_snapshot(&bytes).unwrap_or_else(|| panic!("bad corpus snapshot {gseed}:{idx}"));
            CorpusCase { gseed, idx, bytes, snap }
        })
        .collect()
}

fn avg_ms(p: &PlayerState) -> u32 {
    if p.last_pieces_ms.is_empty() {
        250
    } else {
        (p.last_pieces_ms.iter().sum::<u32>() / p.last_pieces_ms.len() as u32).max(1)
    }
}

fn snap_player(p: &PlayerState) -> SnapPlayer {
    SnapPlayer {
        rows: p.board.rows,
        current: Some(p.current),
        queue: p.queue.clone(),
        hold: p.hold,
        can_hold: true,
        b2b: p.b2b,
        ren: p.ren,
        incoming: p.total_incoming(),
        pieces: p.pieces,
        avg_piece_ms: avg_ms(p),
        gmask: p.gmask,
        ready_at: p.ready_at,
        last_lock: p.last_lock,
        packets: std::iter::once((p.pending, 0)).filter(|g| g.0 > 0).chain(p.incoming.iter().map(|g| (g.lines, g.confirm_at))).collect(),
    }
}

fn snapshot_from_view(v: &View) -> Snapshot {
    Snapshot { me: snap_player(v.me), opp: Some(snap_player(v.opp)), now: v.now, seed: 0 }
}

// ---------------------------------------------------------------------------
// ABI driver
// ---------------------------------------------------------------------------

struct Abi {
    h: *mut V3Bot,
}

unsafe impl Send for Abi {}

impl Abi {
    fn new(nodes: u32, seed: u32) -> Abi {
        Abi { h: v3_create(nodes, seed) }
    }
    fn mode(&self) -> u32 {
        unsafe { v3_mode(self.h) }
    }
    fn analyze(&mut self, bytes: &[u8]) -> (u32, V3Move) {
        let mut out = V3Move::default();
        let st = unsafe { v3_analyze(self.h, bytes.as_ptr(), bytes.len() as u32, &mut out) };
        (st, out)
    }
    fn bg_step(&mut self, steps: u32, max_nodes: u32) -> u32 {
        unsafe { v3_bg_step(self.h, steps, max_nodes) }
    }
    fn bg_nodes(&mut self) -> u32 {
        unsafe { v3_bg_node_count(self.h) }
    }
    fn bg_hit(&self) -> bool {
        (unsafe { v3_bg_hit_last(self.h) }) != 0
    }
    fn add_next_piece(&mut self, p: Option<Piece>) -> u32 {
        match p {
            Some(p) => unsafe { v3_add_next_piece(self.h, p.to_char() as u8) },
            None => 0,
        }
    }
    /// One *timed* decision, mirroring `simulator/workers/ren-ai-worker.js`: Normal uses
    /// `spec_begin_timed` + slices + `spec_finish_now`, Stack uses `stack_step_begin(use_bg)` +
    /// slices + `stack_step_finish(0)`, everything else (REN) is the blocking `analyze`.
    /// Returns (status, move, mode after the decision, nodes searched, bg_hit).
    fn decide_timed(&mut self, bytes: &[u8], use_bg: bool) -> (u32, V3Move, u32, u32, bool) {
        let mode = self.mode();
        let mut out = V3Move::default();
        let mut info = SpecInfo::default();
        let result = if mode == 1 {
            let began = unsafe { v3_stack_step_begin(self.h, bytes.as_ptr(), bytes.len() as u32, use_bg as u32) };
            if began == 1 {
                let mut n = 0u32;
                while n < 4000 && unsafe { v3_stack_step(self.h, 512) } != 0 {
                    n += 1;
                }
                let nodes = unsafe { v3_stack_step_nodes(self.h) };
                let st = unsafe { v3_stack_step_finish(self.h, 0, &mut out) };
                (st, out, nodes)
            } else {
                let (st, o) = self.analyze(bytes);
                (st, o, 0)
            }
        } else if mode == 0 || mode == 3 {
            let began = unsafe { v3_spec_begin_timed(self.h, bytes.as_ptr(), bytes.len() as u32, &mut info) };
            if began == 1 {
                let mut n = 0u32;
                while n < 4000 && unsafe { v3_spec_step(self.h, 512) } != 0 {
                    n += 1;
                }
                let nodes = unsafe { v3_spec_nodes(self.h) };
                let st = unsafe { v3_spec_finish_now(self.h, 0, 0.0, &mut out) };
                (st, out, nodes)
            } else {
                let (st, o) = self.analyze(bytes);
                (st, o, 0)
            }
        } else {
            let (st, o) = self.analyze(bytes);
            (st, o, 0)
        };
        (result.0, result.1, self.mode(), result.2, self.bg_hit())
    }
}

impl Drop for Abi {
    fn drop(&mut self) {
        unsafe { v3_destroy(self.h) };
    }
}

fn spin_from_u8(v: u8) -> Spin {
    match v {
        1 => Spin::Mini,
        2 => Spin::Full,
        _ => Spin::None,
    }
}

fn move_string(out: &V3Move) -> String {
    if out.status != 1 {
        return "NONE".into();
    }
    format!("{},{},{},{},{},{},{}", out.piece as char, out.hold, out.rotation, out.x, out.y, out.tspin, out.input_count)
}

fn fnv(strings: &[String]) -> u32 {
    let mut h: u32 = 2166136261;
    for s in strings {
        for b in s.as_bytes() {
            h ^= *b as u32;
            h = h.wrapping_mul(16777619);
        }
    }
    h
}

/// Verify that the returned ABI move is a legal, grounded placement of the expected piece.
fn assert_legal(out: &V3Move, snap: &Snapshot, label: &str) {
    assert_eq!(out.status, 1, "{label}: no move");
    let piece = Piece::from_char(out.piece as char).unwrap_or_else(|| panic!("{label}: bad piece byte"));
    let (x, y) = from_sim(piece, out.rotation, out.x, out.y);
    let p = &snap.me;
    let board = v3core::board::Board { rows: p.rows };
    let expect = if out.hold != 0 {
        p.hold.unwrap_or(p.queue[0])
    } else {
        p.current.expect("current piece")
    };
    assert_eq!(piece, expect, "{label}: wrong piece");
    assert!(
        board.fits(piece, out.rotation, x, y),
        "{label}: illegal placement {:?} rot {} at {x},{y}",
        piece,
        out.rotation
    );
    assert_eq!(board.drop_y(piece, out.rotation, x, y), y, "{label}: not grounded");
}

/// A `v3core` Move from an ABI move (used by the self-play bot).
fn core_move(out: &V3Move) -> Move {
    let piece = Piece::from_char(out.piece as char).expect("piece");
    let (x, y) = from_sim(piece, out.rotation, out.x, out.y);
    let inputs = out.input_count.max(1).min(255) as u8;
    Move {
        pl: Placement { piece, rot: out.rotation, x: x as i8, y: y as i8, spin: spin_from_u8(out.tspin) },
        hold: out.hold != 0,
        inputs,
        soft_rows: 0,
        time_ms: inputs as u32 * 50,
    }
}

// ---------------------------------------------------------------------------
// (a) bit identity of the stepped Stack path without background
// ---------------------------------------------------------------------------

#[test]
fn stepped_stack_no_bg_is_bit_identical() {
    init();
    let cases = corpus(97);
    assert_eq!(cases.len(), 97);
    let mut reference = Abi::new(120_000, 0x5eed1234);
    // the same seed/budget, driven through the stepped Stack path
    let mut stepped = Abi::new(120_000, 0x5eed1234);
    let mut ref_hashes = Vec::new();
    let mut step_hashes = Vec::new();
    let mut stack_moves = 0;
    for c in cases.iter() {
        let mode = reference.mode();
        let (st_ref, m_ref) = reference.analyze(&c.bytes);
        let (st_step, m_step) = if mode == 1 {
            let began = unsafe { v3_stack_step_begin(stepped.h, c.bytes.as_ptr(), c.bytes.len() as u32, 0) };
            assert_eq!(began, 1, "corpus {}:{}: stepped Stack begin refused", c.gseed, c.idx);
            // a few slices, then the exact finish-to-target tail
            for _ in 0..3 {
                unsafe { v3_stack_step(stepped.h, 256) };
            }
            let mut out = V3Move::default();
            let st = unsafe { v3_stack_step_finish(stepped.h, 1, &mut out) };
            (st, out)
        } else {
            stepped.analyze(&c.bytes)
        };
        assert_eq!(st_ref, st_step, "corpus {}:{}: status differs", c.gseed, c.idx);
        assert_eq!(move_string(&m_ref), move_string(&m_step), "corpus {}:{} (mode {mode}): moves differ", c.gseed, c.idx);
        if mode == 1 {
            stack_moves += 1;
            assert_legal(&m_step, &c.snap, &format!("stack {}:{}", c.gseed, c.idx));
        }
        ref_hashes.push(format!("{}:{}:m{}:{}", c.gseed, c.idx, reference.mode(), move_string(&m_ref)));
        step_hashes.push(format!("{}:{}:m{}:{}", c.gseed, c.idx, stepped.mode(), move_string(&m_step)));
    }
    let h_ref = fnv(&ref_hashes);
    let h_step = fnv(&step_hashes);
    println!("stepped Stack moves: {stack_moves}/{}; hash ref=0x{:08x} stepped=0x{:08x}", cases.len(), h_ref, h_step);
    assert_eq!(h_ref, h_step, "stepped Stack path changed the corpus moves");
    // 0x0ce8eb54 since the PPT2-measured line clear 650 / garbage grace 950 ms (2026-12-17); 0x96be535c since the T-slot fix (cceval keeps the solid stand-in rows, adopted 2026-12-17); 0x101a2e97 before (snapshot timing; was 0x028cddeb
    // while the browser forecast was empty after 8 s)
    assert_eq!(h_ref, 0x0ce8eb54, "corpus moves_hash regressed");
}

// ---------------------------------------------------------------------------
// (b) background thinking on the corpus, Normal + Stack
// ---------------------------------------------------------------------------

#[test]
fn bg_think_ahead_normal_and_stack_hits_and_valid_moves() {
    init();
    let cases = corpus(97);
    let mut bot = Abi::new(120_000, 0x5eed1234);
    // per-mode stats: [decisions, hits, nodes]
    let mut stat = [[0u64; 3]; 4];
    let mut hash = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let (st, m, mode, nodes, hit) = bot.decide_timed(&c.bytes, true);
        assert_ne!(st, 2, "corpus {}:{}: malformed snapshot", c.gseed, c.idx);
        assert_ne!(st, 0, "corpus {}:{}: the bot found no move", c.gseed, c.idx);
        assert_legal(&m, &c.snap, &format!("bg {}:{}", c.gseed, c.idx));
        let mi = (mode as usize).min(3);
        stat[mi][0] += 1;
        if hit {
            stat[mi][1] += 1;
        }
        stat[mi][2] += nodes as u64;
        hash.push(format!("{}:{}:m{}:{}", c.gseed, c.idx, mode, move_string(&m)));
        // the animation window: background thinking, bounded by the node budget
        if i + 1 < cases.len() {
            let mut calls = 0;
            while calls < 400 {
                if bot.bg_step(256, 120_000) == 0 {
                    break;
                }
                calls += 1;
            }
            let next = &cases[i + 1];
            if next.gseed == c.gseed {
                // the simulator passes the newly generated piece (tail of the next nextQueue)
                bot.add_next_piece(next.snap.me.queue.last().copied());
            }
        }
    }
    let names = ["normal", "stack", "ren", "after-ren"];
    for m in 0..4 {
        if stat[m][0] == 0 {
            continue;
        }
        println!(
            "mode {m} ({}): decisions {} bg hits {} ({:.0}%) avg effective nodes {}",
            names[m],
            stat[m][0],
            stat[m][1],
            100.0 * stat[m][1] as f64 / stat[m][0] as f64,
            stat[m][2] / stat[m][0]
        );
    }
    // the corpus is a real 2P game: both modes must be exercised
    assert!(stat[0][0] + stat[3][0] >= 10, "not enough Normal decisions");
    assert!(stat[1][0] >= 10, "not enough Stack decisions");
    // The corpus is a *static replay*: when a timed move differs from the corpus's recorded move,
    // the next corpus snapshot has the corpus's board, which invalidates a pre-search that was
    // built for our own move. These floors are the artificial-replay floor; the live closed-loop
    // rate is asserted in `full_think_ahead_self_play_games_finish_cleanly`.
    let normal_hits = stat[0][1] + stat[3][1];
    let normal_n = stat[0][0] + stat[3][0];
    assert!(
        normal_hits * 100 >= normal_n * 50,
        "Normal background hit rate too low: {normal_hits}/{normal_n}"
    );
    assert!(
        // the Stack pre-search is kept only when the stack plan (forecast events) is still compatible: since the
        // forecast works in the worker the static replay hits ~19% (it was 40%+ while the forecast was empty)
        stat[1][1] * 100 >= stat[1][0] * 15,
        "Stack background hit rate too low: {}/{}",
        stat[1][1],
        stat[1][0]
    );
    let normal_nodes = (stat[0][2] + stat[3][2]) / normal_n.max(1);
    let stack_nodes = stat[1][2] / stat[1][0].max(1);
    assert!(normal_nodes >= 90_000, "Normal effective nodes too low: {normal_nodes}");
    assert!(stack_nodes >= 50_000, "Stack effective nodes too low: {stack_nodes}");
    println!("moves_hash (timed) = 0x{:08x}", fnv(&hash));
}

// ---------------------------------------------------------------------------
// (b2) live background diagnostics (ignored by default; V3_BGDBG=1 for the reason breakdown)
// ---------------------------------------------------------------------------

#[test]
#[ignore]
fn live_bg_one_game_debug() {
    init();
    let mut bots: [Box<dyn Bot>; 2] = [
        Box::new(TimedAbiBot { abi: Abi::new(30_000, 50064) }),
        bench::make_bot("own30#ren=20"),
    ];
    let cfg = MatchConfig { preview: 5, time_cap_ms: 120_000, seed: 50064, start: None, reseed: None };
    let r = run_match(&mut bots, &cfg);
    println!("debug game: winner {:?} t {} pieces {:?}", r.winner, r.time_ms, r.pieces);
    use std::sync::atomic::Ordering::Relaxed;
    let n = LIVE[0].load(Relaxed);
    let sn = LIVE[2].load(Relaxed);
    println!(
        "live: normal {}/{} ({:.0}%) stack {}/{} ({:.0}%)",
        LIVE[1].load(Relaxed), n, if n > 0 { 100.0 * LIVE[1].load(Relaxed) as f64 / n as f64 } else { 0.0 },
        LIVE[3].load(Relaxed), sn, if sn > 0 { 100.0 * LIVE[3].load(Relaxed) as f64 / sn as f64 } else { 0.0 }
    );
}

// ---------------------------------------------------------------------------
// (c) self-play with the timed think-ahead driver
// ---------------------------------------------------------------------------

struct TimedAbiBot {
    abi: Abi,
}

/// Live closed-loop background hit counters (the self-play games are the real simulator case).
/// live Stack decisions without / with the between-moves survival fork (V3_SURV_BG), and their wall time (us)
static SURV: [std::sync::atomic::AtomicU32; 2] = [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
static SURV_US: [std::sync::atomic::AtomicU64; 2] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];
static LIVE: [std::sync::atomic::AtomicU32; 7] = [
    std::sync::atomic::AtomicU32::new(0), // normal/after-REN decisions
    std::sync::atomic::AtomicU32::new(0), // normal hits
    std::sync::atomic::AtomicU32::new(0), // stack decisions
    std::sync::atomic::AtomicU32::new(0), // stack hits
    std::sync::atomic::AtomicU32::new(0), // no-move
    std::sync::atomic::AtomicU32::new(0), // decisions
    std::sync::atomic::AtomicU32::new(0), // REN decisions (no pre-search path)
];

impl Bot for TimedAbiBot {
    fn name(&self) -> String {
        "timed-think-ahead".into()
    }
    fn reset(&mut self) {
        unsafe { v3_reset(self.abi.h) };
    }
    fn seed_game(&mut self, seed: u64) {
        unsafe {
            v3_reset(self.abi.h);
            (*self.abi.h).seed_game(seed);
        }
    }
    fn choose(&mut self, v: &View) -> Option<Move> {
        use std::sync::atomic::Ordering::Relaxed;
        let snap = snapshot_from_view(v);
        let bytes = encode_snapshot(&snap);
        let t0 = Instant::now();
        let (st, m, mode, _nodes, hit) = self.abi.decide_timed(&bytes, true);
        let us = t0.elapsed().as_micros() as u64;
        LIVE[5].fetch_add(1, Relaxed);
        if mode == 1 {
            let sh = (unsafe { v3_surv_bg_hit_last(self.abi.h) } & 1) as usize;
            SURV[sh].fetch_add(1, Relaxed);
            SURV_US[sh].fetch_add(us, Relaxed);
            LIVE[2].fetch_add(1, Relaxed);
            if hit { LIVE[3].fetch_add(1, Relaxed); }
        } else if mode == 2 {
            LIVE[6].fetch_add(1, Relaxed); // REN executor: no pre-search by design
        } else {
            LIVE[0].fetch_add(1, Relaxed);
            if hit { LIVE[1].fetch_add(1, Relaxed); }
        }
        if st == 0 {
            LIVE[4].fetch_add(1, Relaxed);
            return None;
        }
        assert_eq!(st, 1, "malformed ABI snapshot");
        assert_legal(&m, &snap, "self-play");
        // the real simulator's piece-fall / line-clear window: think ahead between moves
        let mut calls = 0;
        while calls < 400 {
            if self.abi.bg_step(256, 30_000) == 0 {
                break;
            }
            calls += 1;
        }
        Some(core_move(&m))
    }
}

#[test]
fn full_think_ahead_self_play_games_finish_cleanly() {
    init();
    let started = Instant::now();
    for seed in 50064u64..50068 {
        let mut bots: [Box<dyn Bot>; 2] = [
            Box::new(TimedAbiBot { abi: Abi::new(30_000, seed as u32) }),
            Box::new(TimedAbiBot { abi: Abi::new(30_000, (seed as u32) ^ 0x7373) }),
        ];
        let cfg = MatchConfig { preview: 5, time_cap_ms: 120_000, seed, start: None, reseed: None };
        let r = run_match(&mut bots, &cfg);
        println!(
            "seed {seed}: winner {:?} t {} ms pieces {:?} sent {:?} max_ren {:?}",
            r.winner, r.time_ms, r.pieces, r.sent, r.max_ren
        );
        assert!(r.pieces[0] > 0 && r.pieces[1] > 0, "both bots must play");
        assert!(
            r.winner.is_some() || r.time_ms + 2000 >= cfg.time_cap_ms,
            "the game must terminate"
        );
    }
    use std::sync::atomic::Ordering::Relaxed;
    let n = LIVE[0].load(Relaxed);
    let nh = LIVE[1].load(Relaxed);
    let sn = LIVE[2].load(Relaxed);
    let sh = LIVE[3].load(Relaxed);
    println!(
        "live closed loop: {} decisions ({} REN) | normal {}/{} hits ({:.0}%) | stack {}/{} hits ({:.0}%) | no-move {}",
        LIVE[5].load(Relaxed),
        LIVE[6].load(Relaxed),
        nh,
        n,
        if n > 0 { 100.0 * nh as f64 / n as f64 } else { 0.0 },
        sh,
        sn,
        if sn > 0 { 100.0 * sh as f64 / sn as f64 } else { 0.0 },
        LIVE[4].load(Relaxed)
    );
    // The live closed loop is the real simulator situation: the board follows the worker's own
    // moves, so the pre-searched tree is the one the next decision needs.
    assert!(n >= 100, "not enough live Normal decisions: {n}");
    assert!(sn >= 50, "not enough live Stack decisions: {sn}");
    assert!(nh * 100 >= n * 60, "live Normal background hit rate too low: {nh}/{n}");
    // native browser emulation (V3_PACE bg=20000,fg=10000, runs/p0/pace-base.log): Stack 42.5%, Normal 92.2%
    assert!(sh * 100 >= sn * 35, "live Stack background hit rate too low: {sh}/{sn}");
    // V3_SURV_BG: the next Stack decision's survival fork runs between moves; the decision then skips it
    let (s0, s1) = (SURV[0].load(Relaxed) as u64, SURV[1].load(Relaxed) as u64);
    println!(
        "survival fork between moves: {s1}/{} Stack decisions | avg decision ms: with {:.1} without {:.1}",
        s0 + s1,
        SURV_US[1].load(Relaxed) as f64 / 1000.0 / s1.max(1) as f64,
        SURV_US[0].load(Relaxed) as f64 / 1000.0 / s0.max(1) as f64
    );
    assert!(s1 * 100 >= (s0 + s1) * 30, "the between-moves survival fork is rarely used: {s1}/{}", s0 + s1);
    println!("4 self-play games in {:?}", started.elapsed());
}

// ---------------------------------------------------------------------------
// (d) cancel / soft-reset safety
// ---------------------------------------------------------------------------

#[test]
fn cancel_and_soft_reset_bg_clear_are_safe() {
    init();
    let cases = corpus(12);
    let mut bot = Abi::new(120_000, 0x5eed1234);
    // a few real decisions so the switch is in a real mode
    for (i, c) in cases.iter().take(4).enumerate() {
        let (st, m, _, _, _) = bot.decide_timed(&c.bytes, true);
        assert_ne!(st, 2);
        assert_legal(&m, &c.snap, &format!("warmup {i}"));
        if let Some(next) = cases.get(i + 1) {
            bot.add_next_piece(next.snap.me.queue.last().copied());
        }
    }
    // background then clear (soft reset on a garbage rise)
    bot.bg_step(256, 120_000);
    unsafe { v3_bg_clear(bot.h) };
    assert_eq!(bot.bg_nodes(), 0);
    // spec begin + cancel, stack begin + cancel
    let c = &cases[4];
    let mut info = SpecInfo::default();
    if unsafe { v3_spec_begin_timed(bot.h, c.bytes.as_ptr(), c.bytes.len() as u32, &mut info) } == 1 {
        unsafe { v3_spec_cancel(bot.h) };
    }
    if unsafe { v3_stack_step_begin(bot.h, c.bytes.as_ptr(), c.bytes.len() as u32, 1) } == 1 {
        unsafe { v3_stack_step_cancel(bot.h) };
    }
    assert_eq!(bot.bg_nodes(), 0);
    // the bot must still play a legal move afterwards
    let (st, m) = bot.analyze(&c.bytes);
    assert_eq!(st, 1, "the bot must still respond after cancels");
    assert_legal(&m, &c.snap, "after cancel");
    // and a timed decision must still work
    let (st, m, _, _, _) = bot.decide_timed(&cases[5].bytes, true);
    assert_eq!(st, 1);
    assert_legal(&m, &cases[5].snap, "after cancel, timed");
}
