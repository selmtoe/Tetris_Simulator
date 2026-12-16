//! Native proofs for the speculative multi-worker path.
//!
//! The browser worker computes `opp_forecast(v, 15, 2, now ^ 0x0ff5)` on helper workers while the
//! main worker runs the Normal search speculatively. This module drives exactly those ABI calls
//! (`v3_spec_begin`/`v3_spec_step`/`v3_opp_forecast_sample`/`v3_spec_finish`) on the same
//! positions as the plain `v3_analyze` and checks that the moves are bit-identical:
//!
//! * all 97 `corpus_120k.txt` decisions (two bots kept in lockstep for whole games),
//! * the fixed fixtures (`fixtures::all()`, one decision each),
//! * a complete self-play match (`two_instances_play_a_whole_game`).
//!
//! The forecast is produced exactly like the JS worker: sample 0 with `skip_rng = 0`, sample 1
//! speculatively with `skip_rng = guess_draws`, and  Ewhen the guess was wrong, or when a forced
//! wrong guess is requested  Ea corrective sample 1 with `skip_rng = draws0`. Both the hit path and
//! the retry path are therefore covered on every corpus move.

use std::time::Instant;

use v3::*;
use v3core::game::{run_match, Bot, MatchConfig, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::{Piece, Spin};

fn init() {
    v3::install_settings();
}

#[derive(Default, Clone, Copy, Debug)]
struct Stats {
    decisions: u32,
    normal_decisions: u32,
    began: u32,
    hits: u32,
    misses: u32,
    forced_wrong: u32,
    ofc_checked: u32,
}

fn hex_to_bytes(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0, "odd hex length");
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex"))
        .collect()
}

fn sim_move_from_out(out: &V3Move) -> Option<SimMove> {
    if out.status != 1 {
        return None;
    }
    Some(SimMove {
        piece: Piece::from_char(out.piece as char).expect("piece byte"),
        hold: out.hold != 0,
        rotation: out.rotation,
        x: out.x,
        y: out.y,
        tspin: out.tspin,
        input_count: out.input_count,
    })
}

fn analyze_move(handle: *mut V3Bot, bytes: &[u8]) -> (Option<SimMove>, u32) {
    let mut out = V3Move::default();
    let status = unsafe { v3_analyze(handle, bytes.as_ptr(), bytes.len() as u32, &mut out) };
    assert_ne!(status, 2, "ABI rejected a well-formed snapshot");
    (sim_move_from_out(&out), status)
}

/// Exactly the main/helper worker protocol, synchronously.
///
/// `force_wrong` makes sample 1 first run with a knowingly wrong RNG skip (the speculative work the
/// browser throws away) and then re-run with the correct `draws0`.
fn speculative_move(
    handle: *mut V3Bot,
    bytes: &[u8],
    force_wrong: bool,
    stats: &mut Stats,
) -> Option<SimMove> {
    stats.decisions += 1;
    let snap = decode_snapshot(bytes).expect("snapshot decodes");
    let mut info = SpecInfo::default();
    let began = unsafe { v3_spec_begin(handle, bytes.as_ptr(), bytes.len() as u32, &mut info) };
    if began != 1 {
        stats.normal_decisions += 1;
        // the worker falls back to a plain analyze in this case
        let (m, _) = analyze_move(handle, bytes);
        return m;
    }
    stats.began += 1;

    let seen = initial_seen(&snap.me);
    let (me, opp) = view_for(&snap, &seen);
    let view = View { me: &me, opp: &opp, now: info.effective_now };
    let seed = info.effective_now as u64 ^ 0x0ff5;

    // sample 0: always correct
    let (sent0, draws0) = bench::switch::opp_forecast_sample_at(&view, 15, seed, 0, 0);
    // sample 1: speculative guess (dispatched immediately, before sample 0 is known)
    let (sent_guess, _) = bench::switch::opp_forecast_sample_at(&view, 15, seed, 1, info.guess_draws);
    let guess_ok = draws0 == info.guess_draws;
    if guess_ok {
        stats.hits += 1;
    } else {
        stats.misses += 1;
    }
    let wrong = force_wrong || !guess_ok;
    let (sent1, _) = if wrong {
        if force_wrong {
            stats.forced_wrong += 1;
        }
        bench::switch::opp_forecast_sample_at(&view, 15, seed, 1, draws0)
    } else {
        (sent_guess, 0)
    };
    let ofc = bench::switch::opp_forecast_pair(sent0, sent1);
    // the combined value must be the exact f32 the sequential implementation returns
    let reference_ofc = bench::switch::opp_forecast(&view, 15, 2, seed);
    assert_eq!(
        ofc.to_bits(),
        reference_ofc.to_bits(),
        "split forecast differs from opp_forecast: {ofc} vs {reference_ofc}"
    );
    stats.ofc_checked += 1;

    // run a few slices like the main worker's MessageChannel steps
    for _ in 0..3 {
        unsafe {
            v3_spec_step(handle, 48);
        }
    }
    let mut out = V3Move::default();
    let status = unsafe { v3_spec_finish(handle, 1, ofc, &mut out) };
    match status {
        0 | 1 => sim_move_from_out(&out),
        other => panic!("v3_spec_finish returned {other}"),
    }
}

fn mode(handle: *mut V3Bot) -> u32 {
    unsafe { v3_mode(handle) }
}

/// All 97 corpus decisions: the speculative path must reproduce `v3_analyze` exactly, including the
/// whole game state (the two bots stay in lockstep because every move is equal).
#[test]
fn corpus_is_bit_identical_and_reports_guess_rate() {
    init();
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus_120k.txt"
    ))
    .expect("corpus_120k.txt");
    let mut stats = Stats::default();
    let mut ref_handle: *mut V3Bot = std::ptr::null_mut();
    let mut spec_handle: *mut V3Bot = std::ptr::null_mut();
    let mut cur_game: i64 = -1;
    let mut moves = 0u32;
    let started = Instant::now();
    for (line_no, line) in text.trim().lines().take(97).enumerate() {
        let mut it = line.split_whitespace();
        let gseed: i64 = it.next().expect("gseed").parse().expect("gseed");
        let idx: u32 = it.next().expect("idx").parse().expect("idx");
        let _mode: u32 = it.next().expect("mode").parse().expect("mode");
        let _mv = it.next().expect("mv");
        let hex = it.next().expect("hex");
        let bytes = hex_to_bytes(hex);
        if gseed != cur_game {
            unsafe {
                if !ref_handle.is_null() {
                    v3_destroy(ref_handle);
                }
                if !spec_handle.is_null() {
                    v3_destroy(spec_handle);
                }
            }
            ref_handle = v3_create(120_000, 0x5eed1234);
            spec_handle = v3_create(120_000, 0x5eed1234);
            cur_game = gseed;
        }
        let (want, _) = analyze_move(ref_handle, &bytes);
        // exercise the forced-wrong-class retry path on every 5th decide-able move
        let force_wrong = (line_no % 5) == 0;
        let got = speculative_move(spec_handle, &bytes, force_wrong, &mut stats);
        assert_eq!(
            got, want,
            "corpus line {} (gseed {gseed} idx {idx}) differs: spec {got:?} vs plain {want:?}",
            line_no + 1
        );
        assert_eq!(
            mode(spec_handle),
            mode(ref_handle),
            "mode differs at corpus line {} (gseed {gseed} idx {idx})",
            line_no + 1
        );
        moves += 1;
    }
    unsafe {
        if !ref_handle.is_null() {
            v3_destroy(ref_handle);
        }
        if !spec_handle.is_null() {
            v3_destroy(spec_handle);
        }
    }
    let hit_rate = if stats.hits + stats.misses > 0 {
        100.0 * stats.hits as f64 / (stats.hits + stats.misses) as f64
    } else {
        f64::NAN
    };
    println!(
        "corpus: {moves} decisions in {:?}; speculative {} ({} plain), forecast checks {}, \
         guess hit {}/{} = {:.2}%, miss {}, forced-wrong retries {}",
        started.elapsed(),
        stats.began,
        stats.normal_decisions,
        stats.ofc_checked,
        stats.hits,
        stats.hits + stats.misses,
        hit_rate,
        stats.misses,
        stats.forced_wrong
    );
    assert_eq!(moves, 97, "the corpus must have 97 decisions in the first game");
    assert!(stats.began > 0, "no decision used the speculative path");
    assert!(stats.misses + stats.forced_wrong > 0, "the retry path was never exercised");
    // The brief's expectation: hold-from-empty must not make the guess useless.
    assert!(
        hit_rate >= 90.0,
        "guess-draws hit rate {hit_rate:.2}% is below 90%; the forecast split would still be \
         bit-identical but the retry cost would dominate"
    );
}

fn fixture_snapshot(fx: &v3::fixtures::Fixture) -> Vec<u8> {
    encode_snapshot(&fx.snapshot)
}

/// The three fixed positions (empty, stack-midgame, ren-midgame), one decision each, with a forced
/// wrong guess so the corrective re-run is used on every position.
#[test]
fn fixtures_are_bit_identical() {
    init();
    let mut stats = Stats::default();
    for fx in v3::fixtures::all() {
        let bytes = fixture_snapshot(&fx);
        let ref_handle = v3_create(120_000, fx.snapshot.seed);
        let spec_handle = v3_create(120_000, fx.snapshot.seed);
        let (want, _) = analyze_move(ref_handle, &bytes);
        let got = speculative_move(spec_handle, &bytes, true, &mut stats);
        assert_eq!(got, want, "{}: speculative move differs", fx.name);
        assert_eq!(
            mode(spec_handle),
            mode(ref_handle),
            "{}: switch mode differs",
            fx.name
        );
        println!("fixture {}: {:?}", fx.name, got);
        unsafe {
            v3_destroy(ref_handle);
            v3_destroy(spec_handle);
        }
    }
    println!(
        "fixtures: {} speculative, {} plain, {} hits, {} misses, {} forced",
        stats.began, stats.normal_decisions, stats.hits, stats.misses, stats.forced_wrong
    );
    assert!(stats.began > 0);
}

// ---------------------------------------------------------------------------
// Full self-play game through the ABI
// ---------------------------------------------------------------------------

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
    Snapshot {
        me: snap_player(v.me),
        opp: Some(snap_player(v.opp)),
        now: v.now,
        seed: 0,
    }
}

fn spin_from_u8(v: u8) -> Spin {
    match v {
        1 => Spin::Mini,
        2 => Spin::Full,
        _ => Spin::None,
    }
}

fn engine_move_from_out(out: &V3Move) -> Option<Move> {
    let sim = sim_move_from_out(out)?;
    let (x, y) = from_sim(sim.piece, sim.rotation, sim.x, sim.y);
    let inputs = out.input_count.max(1).min(255) as u8;
    Some(Move {
        pl: v3core::board::Placement {
            piece: sim.piece,
            rot: sim.rotation,
            x: x as i8,
            y: y as i8,
            spin: spin_from_u8(out.tspin),
        },
        hold: sim.hold,
        inputs,
        soft_rows: 0,
        time_ms: inputs as u32 * 50,
    })
}

struct AbiBot {
    handle: *mut V3Bot,
    spec: bool,
    decisions: u32,
    forced_wrong: u32,
}

impl AbiBot {
    fn new(nodes: u32, seed: u32, spec: bool) -> AbiBot {
        AbiBot {
            handle: v3_create(nodes, seed),
            spec,
            decisions: 0,
            forced_wrong: 0,
        }
    }
}

impl Drop for AbiBot {
    fn drop(&mut self) {
        unsafe { v3_destroy(self.handle) };
    }
}

unsafe impl Send for AbiBot {}

impl Bot for AbiBot {
    fn name(&self) -> String {
        if self.spec { "abi-spec".into() } else { "abi".into() }
    }
    fn reset(&mut self) {
        unsafe { v3_reset(self.handle) };
    }
    fn seed_game(&mut self, seed: u64) {
        unsafe {
            v3_reset(self.handle);
            (*self.handle).seed_game(seed);
        }
    }
    fn choose(&mut self, v: &View) -> Option<Move> {
        let snap = snapshot_from_view(v);
        let bytes = encode_snapshot(&snap);
        let out = if self.spec {
            self.decisions += 1;
            let force_wrong = self.decisions % 3 == 0;
            let mut info = SpecInfo::default();
            let began = unsafe {
                v3_spec_begin(self.handle, bytes.as_ptr(), bytes.len() as u32, &mut info)
            };
            if began == 1 {
                let seen = initial_seen(&snap.me);
                let (me, opp) = view_for(&snap, &seen);
                let view = View { me: &me, opp: &opp, now: info.effective_now };
                let seed = info.effective_now as u64 ^ 0x0ff5;
                let (s0, d0) = bench::switch::opp_forecast_sample_at(&view, 15, seed, 0, 0);
                let (sg, _) = bench::switch::opp_forecast_sample_at(&view, 15, seed, 1, info.guess_draws);
                let wrong = force_wrong || d0 != info.guess_draws;
                let s1 = if wrong {
                    if force_wrong {
                        self.forced_wrong += 1;
                    }
                    bench::switch::opp_forecast_sample_at(&view, 15, seed, 1, d0).0
                } else {
                    sg
                };
                let ofc = bench::switch::opp_forecast_pair(s0, s1);
                for _ in 0..4 {
                    unsafe { v3_spec_step(self.handle, 64) };
                }
                let mut out = V3Move::default();
                let status = unsafe { v3_spec_finish(self.handle, 1, ofc, &mut out) };
                assert!(status <= 1, "v3_spec_finish status {status}");
                out
            } else {
                let mut out = V3Move::default();
                let status =
                    unsafe { v3_analyze(self.handle, bytes.as_ptr(), bytes.len() as u32, &mut out) };
                assert_ne!(status, 2);
                out
            }
        } else {
            let mut out = V3Move::default();
            let status =
                unsafe { v3_analyze(self.handle, bytes.as_ptr(), bytes.len() as u32, &mut out) };
            assert_ne!(status, 2);
            out
        };
        if out.status != 1 {
            return None;
        }
        engine_move_from_out(&out)
    }
}

/// A complete game with one side on the speculative ABI path (including forced-wrong retries on every
/// third decision) must be identical to the same game with the plain ABI on both sides.
#[test]
fn self_play_game_is_bit_identical() {
    init();
    let cfg = MatchConfig {
        preview: 5,
        time_cap_ms: 180_000,
        seed: 50064,
        start: None,
        reseed: None,
    };
    let started = Instant::now();
    let mut plain: [Box<dyn Bot>; 2] = [
        Box::new(AbiBot::new(10_000, 11, false)),
        Box::new(AbiBot::new(10_000, 22, false)),
    ];
    let reference = run_match(&mut plain, &cfg);
    let mut spec: [Box<dyn Bot>; 2] = [
        Box::new(AbiBot::new(10_000, 11, true)),
        Box::new(AbiBot::new(10_000, 22, false)),
    ];
    let live = run_match(&mut spec, &cfg);
    println!("plain: {reference:?}");
    println!("spec:  {live:?}");
    println!("game with speculation took {:?}", started.elapsed());
    assert_eq!(live.winner, reference.winner, "winner");
    assert_eq!(live.time_ms, reference.time_ms, "time");
    assert_eq!(live.pieces, reference.pieces, "pieces");
    assert_eq!(live.sent, reference.sent, "sent");
    assert_eq!(live.received, reference.received, "received");
    assert_eq!(live.attack, reference.attack, "attack");
    assert_eq!(live.max_ren, reference.max_ren, "max_ren");
    assert_eq!(live.tspins, reference.tspins, "tspins");
    assert_eq!(live.tetrises, reference.tetrises, "tetrises");
    assert_eq!(live.ren_hist, reference.ren_hist, "ren_hist");
    assert!(live.pieces[0] > 0 && live.pieces[1] > 0);
}

/// `v3_spec_cancel` leaves the bot untouched: the next decision is identical to the plain path.
#[test]
fn cancel_is_a_no_op() {
    init();
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus_120k.txt"
    ))
    .expect("corpus");
    let lines: Vec<&str> = text.trim().lines().take(6).collect();
    let ref_handle = v3_create(120_000, 0x5eed1234);
    let spec_handle = v3_create(120_000, 0x5eed1234);
    for (i, line) in lines.iter().enumerate() {
        let hex = line.split_whitespace().nth(4).expect("hex");
        let bytes = hex_to_bytes(hex);
        if i == 5 {
            // start a speculative decision and cancel it, then run the decision normally
            let mut info = SpecInfo::default();
            let began = unsafe {
                v3_spec_begin(spec_handle, bytes.as_ptr(), bytes.len() as u32, &mut info)
            };
            if began == 1 {
                unsafe {
                    for _ in 0..2 {
                        v3_spec_step(spec_handle, 32);
                    }
                    v3_spec_cancel(spec_handle);
                }
                let (want, _) = analyze_move(ref_handle, &bytes);
                let (got, _) = analyze_move(spec_handle, &bytes);
                assert_eq!(got, want, "after cancel the plain analyze must be unchanged");
                unsafe {
                    v3_destroy(ref_handle);
                    v3_destroy(spec_handle);
                }
                return;
            }
        }
        let (want, _) = analyze_move(ref_handle, &bytes);
        let (got, _) = analyze_move(spec_handle, &bytes);
        assert_eq!(got, want);
    }
    unsafe {
        v3_destroy(ref_handle);
        v3_destroy(spec_handle);
    }
}
