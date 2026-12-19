//! The ai-v3 REN AI (Cold-Clear-style search + forced 4-wide stacking + REN executor)
//! wrapped in a small C ABI so it can run as a WebAssembly module inside a Web Worker.
//!
//! The ABI is intentionally tiny and allocation-free on the host side:
//!
//! * `v3_create(nodes, seed) -> handle`
//! * `v3_analyze(handle, snapshot_ptr, snapshot_len, move_ptr) -> status`
//! * `v3_destroy(handle)`, `v3_reset(handle)`, `v3_commit(handle)`, `v3_add_next_piece(handle, piece)`
//! * `v3_alloc(len) -> ptr`, `v3_dealloc(ptr, len)`, `v3_move_size()`
//!
//! The snapshot byte layout is documented in [`decode_snapshot`] (little endian, bounds checked).
//! `v3-wasm.js` implements the same layout in JavaScript; `test.html` cross-checks the two
//! encoders against moves produced by the native build.
//!
//! Coordinates: v3core's [`Board`] has `rows[y]` with `y = 0` at the **bottom** and bit `x` set
//! for an occupied cell. The simulator's board has row 0 at the **top** and uses top-down
//! `Player` coordinates, so the ABI input flips rows and the output move is converted exactly
//! like the Cold Clear WASM bridge (`cold-clear-wasm/src/lib.rs::simulator_anchor`).

#![allow(clippy::missing_safety_doc)]

use std::slice;

use v3core::board::Board;
use v3core::cceval::StdW;
use v3core::game::{Bot, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::Piece;

#[cfg(not(target_arch = "wasm32"))]
pub mod fixtures;

/// The theta file is embedded at build time: wasm32-unknown-unknown has no file system.
/// This is `../runs/tune5/theta_snap_0850.json` relative to the ai-v3 folder.
pub const THETA_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../runs/tune5/theta_snap_0850.json"
));

/// The tuned bot: normal play + forced 4-wide REN stacking + REN executor.
/// `theta=` is applied from [`THETA_JSON`] instead of from a path (there is no filesystem in wasm).
pub const SPEC: &str = "switch:600:99:-1:20|own30#ren=20";

/// REN-start predictor r1 (train/oracle_pred.py -> train/export_pred.py), embedded like the theta.
pub const PRED_TXT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../models/oracle_pred_r1.txt"));

/// Abort ("compromise") model a1 (train/abort_pred.py on runs/long1/a1-rows.csv): during a stack, hand the game to
/// normal play when 12 x the predicted win gain of aborting is >= V3_ABORT_THR.
pub const ABORT_TXT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../models/abort_a1.txt"));

/// Runtime settings = the env of the predbench "pred2" arm (runs/mid3/predbench.sh): learned REN-start
/// trigger at candidate moments, threshold +2. wasm has no environment variables.
pub const SETTINGS: &[(&str, &str)] = &[
    ("V3_REUSE", "1"),
    ("V3_TIMECAP", "600000"),
    ("V3_OWIN", "30000"),
    ("V3_REND", "0.5"),
    // the learned predictor judges every piece: no rule pre-filter (gap, piece count, well floor, incoming)
    ("V3_TRIG_GAP", "0"),
    // after a REN ends, return to normal play and keep judging (otherwise the switch stops after one REN)
    ("V3_RETRIG", "1"),
    ("V3_HOLEFLOOR", "1"),
    ("V3_DEFICIT", "150"),
    ("V3_FLAT", "1"),
    ("V3_MAXH", "20"),
    ("V3_WELLS", "0,1,2,3,4,5,6"),
    ("V3_WCHOOSE", "1"),
    ("V3_XF", "1"),
    ("V3_CANDTHR", "99"),
    ("V3_CAND_INC", "999"),
    ("V3_CAND_GAP", "0"),
    ("V3_CAND_MIN", "0"),
    ("V3_PRED_THR", "2"),
    // re-stacking (any stack after the first of the game) needs a stronger start score: val A 400 seeds,
    // REN-related deaths 5.5% -> 1.0% (runs/long1/STATUS.md P6d)
    ("V3_PRED_THR_RE", "6"),
    ("V3_RE_WIN", "40"), // the re-stack threshold applies only within 40 pieces after a REN/stack ended (rewin1)
    ("V3_PRED_THR_LATE", "4"), // a fresh later REN (after a return to normal play) starts at threshold 4: REN-related losses A 19->13, B 22->8 (late1)
    ("V3_SEEDQ", "0"),
    // prefer a well that contains the latest garbage hole (1800 paired seeds: 101 vs 77 discordant wins)
    ("V3_WELLHOLE", "1"),
    // REN stacking under pressure (V3_PLAN): forecast + pending/incoming rise inside the stacker's search, which
    // also decides when to fire; parameters from the stage-1 CMA-ES on the opponent drill (runs/cma1/snap-030.json:
    // +1.09 drill score vs the height-cap stop over 300 held-out episodes, deaths 9.0% -> 4.7%)
    ("V3_PLAN", "1"),
    ("V3_PLANW", "fc_scale=0.501;knee=12;cap=20;w_overcap=-76;hcx_unk=-2;step_risk=-1;fire_hcx=-1599;fire_unk=-92;fire_hollow=-1014;fire_danger=-25;vuln_ms=860;min_hf=4"),
    // abort the stack (hand the game to normal play) when the abort model says so: val B 800 seeds +3.0 pt wins,
    // stack/REN deaths 3.9% -> 2.4%; 120k nodes 179 seeds +4.2 pt (runs/long1/STATUS.md)
    ("V3_ABORT_THR", "0.4"),
    // REN survival check as a real game fork (V3_SURV=2): every stacking move forks the game (2 samples), stacks one
    // more piece, fires and runs the REN; fire now if we would die or pass the spawn-area cap. Opponent 500 ms ahead.
    // val A 400 seeds (surv8): 297W 27L, REN-related losses 7 (runs/long1/STATUS.md). Our side plays the fork at 5k
    // nodes (V3_SURV_ME_NODES) to fit the browser's time budget (runs/svme).
    ("V3_SURV", "2"),
    ("V3_SURV_LEAD", "500"),
    ("V3_SURV_ME_NODES", "5000"),
    ("V3_SURV_BG", "1"),
    // Phase-2A R1 "Arm C" (2026-12-19): the chooser net decides the REN mode (start / keep stacking / fire / abort)
    // and never picks a move with a higher predicted loss rate than the rule's. 120k nodes, 800 paired games vs
    // switch / strong / atk / pc: losses 115 -> 67 (ai-v3/reviews/neon-2026-12-18-night/neon_check15.md).
    // The weights are embedded (ARMC_WEIGHTS); V3_VNET="" (v3_set_setting) turns the chooser off.
    ("V3_VNET", "embedded:v2a_stage2"),
    ("V3_VNET_SCOPE", "mode"),
    ("V3_VNET_LAMBDA", "10.0"),
    ("V3_VNET_EPS", "0.15"),
    ("V3_VNET_MAX_DLOSS", "0.0"),
    ("V3_VNET_POL_W", "0"),
    ("V3_VNET_WAIT", "0"),
    ("V3_VNET_PC", "0"),
];

/// The Arm C chooser net (models/az/p2a/r1/v2a_stage2.az, sha256 e04ac0ba99197d8c...).
pub const ARMC_WEIGHTS: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../models/az/p2a/r1/v2a_stage2.az"));



static INIT: std::sync::Once = std::sync::Once::new();

/// Install the in-process settings exactly once. Safe to call from every entry point and test.
pub fn install_settings() {
    INIT.call_once(|| {
        for (k, v) in SETTINGS {
            v3core::cfg::set(k, Some(v));
        }
        // the predictor and the opponent forecast's tuned theta travel inline (no file system)
        v3core::cfg::set("V3_PRED", Some(&format!("inline:{PRED_TXT}")));
        v3core::cfg::set("V3_OSIM_SPEC", Some(&format!("2#theta={}", THETA_JSON.trim())));
        // the V3_SURV=2 fork's opponent (its default spec names a theta FILE: a panic in wasm, 2026-12-17)
        v3core::cfg::set("V3_SURV_SPEC", Some(&format!("2#theta={};pc=0", THETA_JSON.trim())));
        v3core::cfg::set("V3_FC_THETA", Some(THETA_JSON.trim()));
        v3core::cfg::set("V3_ABORT", Some(&format!("inline:{ABORT_TXT}")));
        // V3_VNET=embedded:v2a_stage2 resolves to this net (bench::chooser::VNetChooser::from_env)
        bench::chooser::register_embedded_net(
            v3core::vnet::VNet::from_bytes(ARMC_WEIGHTS).expect("embedded Arm C VNet weights"));
    });
}

// ---------------------------------------------------------------------------
// Bot construction
// ---------------------------------------------------------------------------

/// Same loader as `bench::apply_theta`, but from a string instead of a path.
pub fn apply_theta_str(w: &mut StdW, s: &str) {
    let t: Vec<f64> = s
        .split(|c: char| c == '[' || c == ']' || c == ',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    if t.len() < 25 {
        return;
    }
    let g = |i: usize| t[i].round() as i32;
    w.back_to_back = g(0);
    w.bumpiness = g(1);
    w.bumpiness_sq = g(2);
    w.row_transitions = g(3);
    w.height = g(4);
    w.top_half = g(5);
    w.top_quarter = g(6);
    w.jeopardy = g(7);
    w.cavity_cells = g(8);
    w.overhang_cells = g(9);
    w.covered_cells = g(10);
    w.tslot[1] = g(11);
    w.tslot[2] = g(12);
    w.tslot[3] = g(13);
    w.well_depth = g(14);
    w.b2b_clear = g(15);
    w.clear[4] = g(16);
    w.tspin[2] = g(17);
    w.tspin[3] = g(18);
    w.combo_garbage = g(19);
    w.wasted_t = g(20);
    w.st_hf = g(21);
    w.st_intrude = g(22);
    w.st_seed3 = g(23);
    w.kill = g(24);
    if t.len() >= 26 {
        w.ren_root = g(25);
    }
}

/// The `#k=v;k=v` part of a `make_own` spec (the same keys and the same order as bench).
/// `theta=` is accepted for spec compatibility but ignored: the theta is embedded.
pub fn apply_weight_spec(w: &mut StdW, spec: &str) {
    for kv in spec.split(';') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == "theta" {
                continue;
            }
            let v: i32 = v.parse().unwrap_or(0);
            match k {
                "st_hf" => w.st_hf = v,
                "st_intrude" => w.st_intrude = v,
                "st_seed3" => w.st_seed3 = v,
                "combo" => w.combo_garbage = v,
                "top_half" => w.top_half = v,
                "height" => w.height = v,
                "well" => w.well_depth = v,
                "ren" => w.ren_root = v,
                "renk" => w.ren_k = v as u8,
                "nopc" => w.no_pc = v != 0,
                "pc" => w.perfect_clear = v,
                "valley" => w.valley = v,
                "valleycap" => w.valley_cap = v,
                "wcol" => w.wcol = v,
                "kill" => w.kill = v,
                "wcolw" => w.wcol_w = v,
                "wcolcap" => w.wcol_cap = v,
                _ => {}
            }
        }
    }
}

/// Build the `switch:k:target:at:maxh|ownK#weights` bot. `nodes_override == 0` keeps the
/// `own<k>` node count from the spec; otherwise the node budget is replaced (the ABI does this
/// to follow the simulator's snapshot node limit).
pub fn make_switch_from_spec(spec: &str, nodes_override: usize) -> bench::switch::Switch {
    let rest = spec
        .strip_prefix("switch:")
        .unwrap_or_else(|| panic!("not a switch spec: {spec}"));
    let (cfg, me) = rest
        .split_once('|')
        .unwrap_or_else(|| panic!("switch spec needs `k:target:at:maxh|ownK...`: {spec}"));
    let c: Vec<i32> = cfg
        .split(':')
        .map(|x| x.trim().parse().expect("switch numeric field"))
        .collect();
    assert!(c.len() >= 4, "switch spec needs 4 numeric fields");
    let (k, target, at, max_h) = (c[0], c[1], c[2], c[3]);
    let me = me
        .strip_prefix("own")
        .expect("the switch spec's inner bot must start with `own`");
    let (dims, wspec) = match me.split_once('#') {
        Some((d, w)) => (d, w),
        None => (me, ""),
    };
    let spec_nodes: usize = dims
        .trim()
        .parse::<usize>()
        .unwrap_or(20)
        .saturating_mul(1000);
    let nodes = if nodes_override == 0 { spec_nodes } else { nodes_override };

    let mut base = v3core::ccsearch::CcStyleBot::new(nodes);
    apply_theta_str(&mut base.w, THETA_JSON);
    apply_weight_spec(&mut base.w, wspec);
    base.label = format!("v3own{}k", nodes / 1000);
    let stack = bench::switch::stacker(&base, k);
    let renner = bench::switch::renner(&base);
    let info = std::sync::Arc::new(std::sync::Mutex::new(
        bench::switch::BranchInfo::default(),
    ));
    let cx_on = base.w.cx_on();
    let cx_terms = base.w.cx_own != 0 || base.w.cx_reach != 0 || base.w.cx_wait != 0 || base.w.cx_ocan != 0;
    bench::switch::Switch {
        normal: Box::new(base),
        cx_on,
        cx_terms,
        oatt: Vec::new(),
        otl: None,
        surv_left: -1,
        chooser: None,
        surv_off: false,
        quiet: false,
        stack,
        renner,
        ren_started: false,
        ren_wait: 0,
        restarts: 0,
        e_max: 0.0,
        last_end: 0,
        force_stop: None,
        at: if at < 0 { None } else { Some(at as u32) },
        target,
        max_pieces: 60,
        max_h,
        max_h0: max_h,
        mode: bench::switch::Mode::Normal,
        n: 0,
        gseed: 0,
        rmax: 0,
        fuel0: 0,
        sp: 0,
        // Newer bench revisions can force stacking at specific decisions; the brief's
        // `switch:600:99:-1:20|...` spec uses the `at`/trigger path only.
        force: Vec::new(),
        abort_at: Vec::new(),
        pred_thr: None,
        skip_at: Vec::new(),
        info,
        bg_next: None,
        bg_stack: None,
        last_stack_seed_plan: None,
        // as bench::make_switch for production (only pool:openren enforces the target)
        enforce_target: false,
        wake_allow: None,
        wake_ctx: None,
        picked_wait: None,
        pre_stack: None,
        surv_pre: None,
        surv_bg: None,
        surv_bg_hit: false,
        surv_bg_miss: 0,
    }
}

// ---------------------------------------------------------------------------
// Snapshot (wire format)
// ---------------------------------------------------------------------------

pub const SNAP_MAGIC: [u8; 4] = *b"V3S1";
/// 2: per player also ready_at / last_lock (game ms, u32::MAX = unknown) and the garbage packets (lines, confirm ms)
pub const SNAP_VERSION: u32 = 2;
pub const ABI_VERSION: u32 = 1;

/// One player as the worker knows it. `rows` use the v3core convention (`rows[0]` = bottom row,
/// bit `x` = column), `queue[0]` is the next piece, `incoming` is the total garbage lines
/// (confirmed + queued) because the simulator only sends a number.
#[derive(Clone, Debug)]
pub struct SnapPlayer {
    pub rows: [u16; 40],
    pub current: Option<Piece>,
    pub queue: Vec<Piece>,
    pub hold: Option<Piece>,
    pub can_hold: bool,
    pub b2b: bool,
    pub ren: i32,
    pub incoming: u32,
    pub pieces: u32,
    pub avg_piece_ms: u32,
    /// garbage rows (bit y = row y bottom-up), from bit 15 of each wire row
    pub gmask: u64,
    /// game ms the player can act next (its piece spawned / its clear delay ends); u32::MAX = unknown (v1 wire)
    pub ready_at: u32,
    /// game ms of its last lock; u32::MAX = unknown
    pub last_lock: u32,
    /// garbage on its way to this player: (lines, game ms it confirms); confirm <= now = already pending.
    /// Empty = only the `incoming` total is known (all of it treated as pending).
    pub packets: Vec<(u32, u32)>,
}

impl Default for SnapPlayer {
    fn default() -> Self {
        SnapPlayer {
            rows: [0u16; 40],
            current: None,
            queue: Vec::new(),
            hold: None,
            can_hold: false,
            b2b: false,
            ren: -1,
            incoming: 0,
            pieces: 0,
            avg_piece_ms: 0,
            gmask: 0,
            ready_at: u32::MAX,
            last_lock: u32::MAX,
            packets: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub me: SnapPlayer,
    /// Optional opponent state (the simulator's `ga-v1` payload shape). An empty opponent is
    /// used when absent, exactly like a 1P game where the opponent board is not shown.
    pub opp: Option<SnapPlayer>,
    /// `View::now` in milliseconds (used as a seed for the REN rollouts).
    pub now: u32,
    /// Optional per-game seed (default: 0x5EED_1234 in the worker).
    pub seed: u32,
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader { b, p: 0 }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.p.checked_add(n)?;
        let s = self.b.get(self.p..end)?;
        self.p = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        let s = self.take(2)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.take(4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(self.u32()? as i32)
    }
    fn piece(&mut self) -> Option<Option<Piece>> {
        let c = self.u8()?;
        if c == 0 {
            Some(None)
        } else {
            Some(Some(Piece::from_char(c as char)?))
        }
    }
}

fn read_player(r: &mut Reader<'_>, version: u32) -> Option<SnapPlayer> {
    let mut rows = [0u16; 40];
    let (mut gmask, mut y_i) = (0u64, 0u32);
    for y in rows.iter_mut() {
        let raw = r.u16()?;
        *y = raw & 0x03ff;
        if raw & 0x8000 != 0 { gmask |= 1u64 << (y_i); }
        y_i += 1;
    }
    let current = r.piece()?;
    let n = r.u8()? as usize;
    let raw = r.take(n)?;
    let mut queue = Vec::with_capacity(n);
    for &c in raw {
        // A zero byte means "no piece" (the simulator's 'E' placeholder); drop it.
        if c == 0 {
            continue;
        }
        queue.push(Piece::from_char(c as char)?);
    }
    let hold = r.piece()?;
    let can_hold = r.u8()? != 0;
    let b2b = r.u8()? != 0;
    let ren = r.i32()?;
    let incoming = r.u32()?;
    let pieces = r.u32()?;
    let avg_piece_ms = r.u32()?;
    let (mut ready_at, mut last_lock, mut packets) = (u32::MAX, u32::MAX, Vec::new());
    if version >= 2 {
        ready_at = r.u32()?;
        last_lock = r.u32()?;
        let n = r.u8()? as usize;
        for _ in 0..n {
            let lines = r.u16()? as u32;
            let at = r.u32()?;
            packets.push((lines, at));
        }
    }
    Some(SnapPlayer {
        rows,
        current,
        queue,
        hold,
        can_hold,
        b2b,
        ren,
        incoming,
        pieces,
        avg_piece_ms,
        gmask,
        ready_at,
        last_lock,
        packets,
    })
}

/// Decode a snapshot. Returns `None` for anything malformed (the ABI then reports status 2).
pub fn decode_snapshot(bytes: &[u8]) -> Option<Snapshot> {
    let mut r = Reader::new(bytes);
    if r.take(4)? != SNAP_MAGIC {
        return None;
    }
    let version = r.u32()?;
    if version != 1 && version != SNAP_VERSION {
        return None;
    }
    let flags = r.u8()?;
    let me = read_player(&mut r, version)?;
    let opp = if flags & 1 != 0 {
        Some(read_player(&mut r, version)?)
    } else {
        None
    };
    let now = r.u32()?;
    let seed = r.u32()?;
    if r.p != bytes.len() {
        return None;
    }
    Some(Snapshot { me, opp, now, seed })
}

fn write_player(out: &mut Vec<u8>, p: &SnapPlayer) {
    for y in 0..40 {
        out.extend_from_slice(&((p.rows[y] & 0x03ff) | if p.gmask >> y & 1 != 0 { 0x8000 } else { 0 }).to_le_bytes());
    }
    out.push(p.current.map_or(0, |c| c.to_char() as u8));
    out.push(p.queue.len().min(255) as u8);
    for &q in p.queue.iter().take(255) {
        out.push(q.to_char() as u8);
    }
    out.push(p.hold.map_or(0, |c| c.to_char() as u8));
    out.push(p.can_hold as u8);
    out.push(p.b2b as u8);
    out.extend_from_slice(&p.ren.to_le_bytes());
    out.extend_from_slice(&p.incoming.to_le_bytes());
    out.extend_from_slice(&p.pieces.to_le_bytes());
    out.extend_from_slice(&p.avg_piece_ms.to_le_bytes());
    out.extend_from_slice(&p.ready_at.to_le_bytes());
    out.extend_from_slice(&p.last_lock.to_le_bytes());
    let n = p.packets.len().min(255);
    out.push(n as u8);
    for &(lines, at) in p.packets.iter().take(n) {
        out.extend_from_slice(&(lines.min(65535) as u16).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
    }
}

/// Encode a snapshot in the wire format (the reference implementation of the JS encoder).
pub fn encode_snapshot(s: &Snapshot) -> Vec<u8> {
    let mut out = Vec::with_capacity(320);
    out.extend_from_slice(&SNAP_MAGIC);
    out.extend_from_slice(&SNAP_VERSION.to_le_bytes());
    out.push(if s.opp.is_some() { 1 } else { 0 });
    write_player(&mut out, &s.me);
    if let Some(o) = &s.opp {
        write_player(&mut out, o);
    }
    out.extend_from_slice(&s.now.to_le_bytes());
    out.extend_from_slice(&s.seed.to_le_bytes());
    out
}

// ---------------------------------------------------------------------------
// Simulator move conversion
// ---------------------------------------------------------------------------

/// A move in the simulator's coordinate system (what the worker posts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimMove {
    pub piece: Piece,
    pub hold: bool,
    pub rotation: u8,
    pub x: i32,
    pub y: i32,
    pub tspin: u8,
    pub input_count: u32,
}

/// Same conversion as the Cold Clear bridge's `simulator_anchor`: the I-piece anchor differs
/// between SRS implementations, and the simulator's `y` grows downwards (row 0 at the top).
pub fn to_sim(mv: &Move, input_count: u32) -> SimMove {
    let piece = mv.pl.piece;
    let rotation = mv.pl.rot;
    let x_offset = match (piece, rotation) {
        (Piece::I, 0) | (Piece::I, 3) => -1,
        (Piece::I, 1) | (Piece::I, 2) => -2,
        _ => 0,
    };
    let y_offset = match (piece, rotation) {
        (Piece::I, 2) | (Piece::I, 3) => -1,
        _ => 0,
    };
    SimMove {
        piece,
        hold: mv.hold,
        rotation,
        x: mv.pl.x as i32 + x_offset,
        y: 39 - mv.pl.y as i32 + y_offset,
        tspin: mv.pl.spin as u8,
        input_count,
    }
}

/// Inverse of [`to_sim`] (used by the native tests to replay an ABI move through v3core).
pub fn from_sim(piece: Piece, rotation: u8, x: i32, y: i32) -> (i32, i32) {
    let x_offset = match (piece, rotation) {
        (Piece::I, 0) | (Piece::I, 3) => -1,
        (Piece::I, 1) | (Piece::I, 2) => -2,
        _ => 0,
    };
    let y_offset = match (piece, rotation) {
        (Piece::I, 2) | (Piece::I, 3) => -1,
        _ => 0,
    };
    (x - x_offset, 39 - (y - y_offset))
}

// ---------------------------------------------------------------------------
// The long-lived bot
// ---------------------------------------------------------------------------

/// One bot instance. `Switch` keeps its mode/counters across decisions, so the same instance must
/// live for a whole game. The piece history (`seen`) is maintained here because the simulator's
/// snapshot only contains the visible window; it is used by the search to know the current 7-bag.
pub struct V3Bot {
    bot: bench::switch::Switch,
    seen: Vec<Piece>,
    window: Vec<Piece>,
    pub nodes: u32,
    last_nodes: u32,
    decisions: u32,
    /// Started-but-not-finished speculative decision (`v3_spec_begin`). Nothing in the bot
    /// (`seen`, `window`, `decisions`) is touched until `v3_spec_finish`, so `v3_spec_cancel`
    /// leaves it 100% untouched.
    pending: Option<PendingSpec>,
    /// Started-but-not-finished stepped Stack decision (`v3_stack_step_begin`). Same rule: the
    /// game state is only committed by `v3_stack_step_finish`.
    pending_stack: Option<PendingStackStep>,
    /// The state and move of the last decision (`v3_wait_route` delays it).
    last_choice: Option<(v3core::game::PlayerState, Move)>,
}

struct PendingSpec {
    snap: Snapshot,
    seen: Vec<Piece>,
    window: Vec<Piece>,
    effective_now: u32,
    spec: v3core::ccsearch::NormalSpec,
}

struct PendingStackStep {
    snap: Snapshot,
    seen: Vec<Piece>,
    window: Vec<Piece>,
    effective_now: u32,
    spec: v3core::ccsearch::StackSpec,
}

/// The one `now` value `V3Bot::analyze` uses (the snapshot's `now`, or the decision count x 250 ms).
fn effective_now(decisions: u32, snap_now: u32) -> u32 {
    if snap_now > 0 {
        snap_now
    } else {
        decisions.saturating_mul(250)
    }
}

fn empty_player() -> PlayerState {
    let mut ps = PlayerState::new(0, 0);
    ps.current = Piece::I;
    ps.hold = None;
    ps.queue.clear();
    ps.seen = vec![Piece::I];
    ps
}

/// The piece history implied by one visible window (current + preview). This is what the bot
/// assumes on the first decision of a game.
pub fn initial_seen(p: &SnapPlayer) -> Vec<Piece> {
    let mut seen = Vec::with_capacity(p.queue.len() + 1);
    if let Some(c) = p.current {
        seen.push(c);
    }
    seen.extend_from_slice(&p.queue);
    seen
}

/// Build the two `PlayerState`s the bot's `View` needs. Used by the ABI and by the native
/// same-position test so both feed the engine identical state.
pub fn view_for(snap: &Snapshot, seen: &[Piece]) -> (PlayerState, PlayerState) {
    let me = player_state(&snap.me, seen, snap.now, true);
    let opp = match &snap.opp {
        Some(o) => {
            let seen = opp_seen(o);
            player_state(o, &seen, snap.now, false)
        }
        None => empty_player(),
    };
    (me, opp)
}

/// The opponent's history for the 7-bag position: the worker sees only its window, but every drawn piece before
/// the current one was placed or is in hold, so the window starts at draw index `pieces + hold`. Only the length mod
/// 7, the length and the window's own pieces are ever read, so the earlier part is padding.
pub fn opp_seen(o: &SnapPlayer) -> Vec<Piece> {
    let w = initial_seen(o);
    let i0 = o.pieces as usize + o.hold.is_some() as usize;
    // padded to the real draw count, so its length compares with ours (the survival fork's shared future)
    let mut s = vec![Piece::I; i0];
    s.extend_from_slice(&w);
    s
}

fn player_state(p: &SnapPlayer, seen: &[Piece], now: u32, is_me: bool) -> PlayerState {
    let mut ps = PlayerState::new(0, p.queue.len());
    ps.board = Board { rows: p.rows };
    ps.current = p.current.unwrap_or(Piece::I);
    ps.queue = p.queue.clone();
    // the REN executor keys on the REN counter (start / continue / end) and attack on B2B
    ps.ren = p.ren;
    ps.b2b = p.b2b;
    // risen garbage rows: the stacker keeps the latest garbage hole (下穴) open and its column lowest
    ps.gmask = p.gmask;
    // `PlayerState` has no `can_hold` flag (the native engine allows holding every piece). The
    // simulator forbids a second hold until the next spawn, so when the snapshot says
    // `canHold: false` we pretend the hold slot already contains the current piece: then the
    // search's hold branch is a no-op (`alt == cur`) and only plain placements are considered.
    // See proposed.patch for the small core change that makes this explicit.
    ps.hold = if p.can_hold { p.hold } else { Some(ps.current) };
    // garbage: the packets with their confirm times when the simulator sent them (wire v2), else the total as
    // already confirmed (the conservative reading: it rises at the next lock)
    if p.packets.is_empty() {
        ps.pending = p.incoming;
        ps.incoming = Vec::new();
    } else {
        ps.pending = p.packets.iter().filter(|g| g.1 <= now).map(|g| g.0).sum();
        ps.incoming = p.packets.iter().filter(|g| g.1 > now).map(|g| v3core::game::Incoming { lines: g.0, confirm_at: g.1 }).collect();
        ps.incoming.sort_by_key(|g| g.confirm_at);
    }
    ps.pieces = p.pieces;
    // timing: we decide now; the opponent acts at its own ready time (mid-move: when its piece spawned; clearing:
    // when the delay ends). Unknown (v1 wire): now. Without this the opponent forecast (cut 8 s after the
    // opponent's ready time) was empty from 8 s into every browser game (adversarial review 2, 2026-12-17).
    let lc = v3core::rules::rules().line_clear_ms;
    ps.ready_at = if is_me || p.ready_at == u32::MAX { now } else { p.ready_at };
    ps.last_lock = if p.last_lock != u32::MAX { p.last_lock } else if p.ren >= 0 { ps.ready_at.saturating_sub(lc) } else { ps.ready_at };
    // the real current bag (its leftover after the window), not the seed-0 bag `PlayerState::new` drew: the
    // survival fork plays on from `bag` (hide_future keeps its composition)
    ps.bag = v3core::game::Bag::from_seen(seen, 0x5EED ^ p.pieces as u64);
    ps.last_pieces_ms = if p.avg_piece_ms > 0 {
        vec![p.avg_piece_ms]
    } else {
        Vec::new()
    };
    // operation time per piece (WAIT-THEORY 4.3, 9941845: build_plan / the REN survival horizon / the opponent speed
    // scale / encode use it). The simulator's averagePieceMs runs from the spawn (after any clear delay) to the lock,
    // which is that time; without this the browser always used the 250 ms fallback.
    ps.last_base_ms = ps.last_pieces_ms.clone();
    ps.seen = seen.to_vec();
    ps
}

/// Advance the drawn-piece history from one visible window.
///
/// The simulator calls `analyze` once per decision. Normally the window shifts by one piece
/// (the new preview). A HOLD *swap* (non-empty hold slot) replaces the current piece but draws
/// nothing, so the queue is unchanged and the history must not grow. Anything else is an unknown
/// history (new game, custom sequence, preview length change) and resynchronises to the window.
fn advance_history(seen: &mut Vec<Piece>, window: &mut Vec<Piece>, me: &SnapPlayer) {
    let mut expected = Vec::with_capacity(me.queue.len() + 1);
    if let Some(c) = me.current {
        expected.push(c);
    }
    expected.extend_from_slice(&me.queue);
    if seen.is_empty() {
        *seen = expected.clone();
    } else if expected != *window {
        let n = window.len().saturating_sub(1);
        if expected.len() == window.len() && expected.len() >= 2 && expected[1..] == window[1..] {
            // HOLD swap: the queue did not move, nothing new was drawn.
        } else if let Some(k) = (1..window.len()).find(|&k| expected.len() >= window.len() - k && expected[..window.len() - k] == window[k..]) {
            // the window moved by k pieces (k = 2: a hold from the empty slot and a placement in one decision)
            let _ = n;
            seen.extend_from_slice(&expected[window.len() - k..]);
        } else {
            *seen = expected.clone();
        }
    }
    *window = expected;
}

impl V3Bot {
    pub fn new(nodes: u32, seed: u32) -> V3Bot {
        install_settings();
        let nodes = nodes.clamp(100, 2_000_000);
        // V3_ME_EXTRA: weight overrides appended to our spec (e.g. ";cxrise=1"), for experiments and tests
        let spec = match v3core::cfg::var("V3_ME_EXTRA") { Ok(x) => format!("{SPEC}{x}"), Err(_) => SPEC.to_string() };
        let mut bot = make_switch_from_spec(&spec, nodes as usize);
        // the Arm C chooser (on unless V3_VNET was set to "")
        if v3core::cfg::var("V3_VNET").map_or(false, |x| !x.trim().is_empty()) {
            bot.chooser = Some(Box::new(bench::chooser::VNetChooser::from_env()));
        }
        bot.seed_game(seed as u64);
        V3Bot {
            bot,
            seen: Vec::new(),
            window: Vec::new(),
            nodes,
            last_nodes: 0,
            decisions: 0,
            pending: None,
            pending_stack: None,
            last_choice: None,
        }
    }

    /// The drawn-piece history the search uses for the 7-bag mask (exposed for tests).
    pub fn seen(&self) -> &[Piece] {
        &self.seen
    }

    fn update_seen(&mut self, me: &SnapPlayer) {
        advance_history(&mut self.seen, &mut self.window, me);
    }

    /// One decision. `None` = no legal placement (the simulator treats that as a top-out).
    pub fn analyze(&mut self, snap: &Snapshot) -> Option<SimMove> {
        let _current = snap.me.current?;
        self.update_seen(&snap.me);
        let now = effective_now(self.decisions, snap.now);
        self.decisions = self.decisions.saturating_add(1);
        // the diagnostic flag is per timed decision; a blocking decision never hits a pre-search
        if let Ok(mut i) = self.bot.info.lock() {
            i.bg_hit_last = false;
        }
        let (me, opp) = view_for(snap, &self.seen);
        let mv = self.bot.choose(&View {
            me: &me,
            opp: &opp,
            now,
        })?;
        self.last_nodes = self.nodes;
        self.last_choice = Some((me.clone(), mv));
        Some(to_sim(&mv, (mv.inputs as u32).max(1)))
    }

    /// Same as `analyze` but returns the engine move (native harness: plays the worker's view in a native match).
    pub fn choose_native(&mut self, snap: &Snapshot) -> Option<Move> {
        snap.me.current?;
        self.update_seen(&snap.me);
        self.decisions = self.decisions.saturating_add(1);
        let (me, opp) = view_for(snap, &self.seen);
        self.bot.choose(&View { me: &me, opp: &opp, now: snap.now })
    }

    /// Re-decide the current piece from its actual state (a mid-board position after an
    /// interrupted stall route). `x`, `y` and `rotation` use the simulator's piece coordinates
    /// (the same convention as the returned move); `already_held` means HOLD was already used
    /// for this piece, so no hold alternative is generated. Only placements reachable from the
    /// given state are considered (the normal search with its root moves restricted). Does not
    /// advance the decision counters or touch the retained tree.
    pub fn rechoose(&mut self, snap: &Snapshot, x: i32, y: i32, rotation: u8, already_held: bool) -> Option<SimMove> {
        let cur = snap.me.current?;
        self.update_seen(&snap.me);
        let now = effective_now(self.decisions, snap.now);
        let (me, opp) = view_for(snap, &self.seen);
        let rot = rotation % 4;
        let (cx, cy) = from_sim(cur, rot, x, y);
        let state = v3core::ccsearch::RootState { x: cx, y: cy, rot, already_held };
        let mv = self.bot.choose_from_state(&View { me: &me, opp: &opp, now }, state)?;
        self.last_nodes = self.nodes;
        Some(to_sim(&mv, (mv.inputs as u32).max(1)))
    }

    pub fn reset(&mut self) {
        self.bot.reset();
        self.bot.clear_bg();
        self.seen.clear();
        self.window.clear();
        self.last_nodes = 0;
        self.decisions = 0;
        self.pending = None;
        self.pending_stack = None;
    }

    /// After a *timed* decision: drop the consumed pre-searches and, when the decision stayed in
    /// Stack mode, capture the recipe for the next Stack move (the background loop builds it lazily).
    fn post_timed_decision(&mut self, view: &View, m: &v3core::movegen::Move) {
        self.bot.clear_bg();
        self.bot.capture_stack_seed(view, m);
    }

    pub fn seed_game(&mut self, seed: u64) {
        self.bot.seed_game(seed);
    }

    pub fn last_nodes(&self) -> u32 {
        self.last_nodes
    }
}

// ---------------------------------------------------------------------------
// C ABI
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct V3Move {
    pub status: u32,
    pub piece: u8,
    pub hold: u8,
    pub rotation: u8,
    pub tspin: u8,
    pub x: i32,
    pub y: i32,
    pub nodes: u32,
    pub depth: u32,
    pub input_count: u32,
}

#[no_mangle]
pub extern "C" fn v3_abi_version() -> u32 {
    ABI_VERSION
}

#[no_mangle]
pub extern "C" fn v3_move_size() -> usize {
    std::mem::size_of::<V3Move>()
}

#[no_mangle]
pub unsafe extern "C" fn v3_alloc(size: usize) -> *mut u8 {
    if size == 0 {
        return std::ptr::null_mut();
    }
    let layout = std::alloc::Layout::from_size_align(size, 8).unwrap();
    std::alloc::alloc_zeroed(layout)
}

#[no_mangle]
pub unsafe extern "C" fn v3_dealloc(ptr: *mut u8, size: usize) {
    if ptr.is_null() || size == 0 {
        return;
    }
    let layout = std::alloc::Layout::from_size_align(size, 8).unwrap();
    std::alloc::dealloc(ptr, layout);
}

/// Set one in-process setting (UTF-8 key and value) for bots created after this call, e.g. the debug-mode
/// stacking clear penalty `V3_STACK_CLEARPEN`. An empty value clears the setting. Returns 1 on success.
#[no_mangle]
pub unsafe extern "C" fn v3_set_setting(key: *const u8, key_len: u32, val: *const u8, val_len: u32) -> u32 {
    install_settings();
    if key.is_null() || key_len == 0 { return 0; }
    let Ok(k) = std::str::from_utf8(slice::from_raw_parts(key, key_len as usize)) else { return 0 };
    let v = if val.is_null() || val_len == 0 { "" } else {
        match std::str::from_utf8(slice::from_raw_parts(val, val_len as usize)) { Ok(v) => v, Err(_) => return 0 }
    };
    // the rule set is fixed for the life of this wasm instance once a bot used it: refuse instead of silently
    // ignoring a change (the worker then has to be restarted)
    if k == "V3_RULES" && v3core::rules::rules_in_use() { return 0; }
    v3core::cfg::set(k, if v.is_empty() { None } else { Some(v) });
    1
}

#[no_mangle]
pub extern "C" fn v3_create(nodes: u32, seed: u32) -> *mut V3Bot {
    Box::into_raw(Box::new(V3Bot::new(nodes, seed)))
}

#[no_mangle]
pub unsafe extern "C" fn v3_destroy(bot: *mut V3Bot) {
    if !bot.is_null() {
        drop(Box::from_raw(bot));
    }
}

/// The switch's mode after the last decision: 0 normal, 1 stacking, 2 REN, 3 normal after a REN.
#[no_mangle]
pub unsafe extern "C" fn v3_mode(bot: *const V3Bot) -> u32 {
    if bot.is_null() { return 0; }
    (*bot).bot.info.lock().map(|i| i.mode_now as u32).unwrap_or(0)
}

#[no_mangle]
pub unsafe extern "C" fn v3_reset(bot: *mut V3Bot) {
    if !bot.is_null() {
        (*bot).reset();
    }
}

#[no_mangle]
pub unsafe extern "C" fn v3_commit(_bot: *mut V3Bot) -> u32 {
    // The v3 search is rebuilt from the snapshot on every decision; there is no retained tree
    // to commit. Accepted for protocol compatibility.
    1
}

#[no_mangle]
pub unsafe extern "C" fn v3_add_next_piece(bot: *mut V3Bot, piece: u8) -> u32 {
    // The next snapshot already contains the full visible queue, but the *timed* path also keeps a
    // background pre-search alive across the animation: specialize it on the newly revealed piece
    // right away. A no-op for untimed bots (both background trees are None there).
    if bot.is_null() {
        return 0;
    }
    let p = match Piece::from_char(piece as char) {
        Some(p) => p,
        None => return 0,
    };
    let bot = &mut *bot;
    if bot.pending.is_some() || bot.pending_stack.is_some() {
        return 0;
    }
    if bot.bot.bg_add_next_piece(p) { 1 } else { 0 }
}

/// Drop every background pre-search (soft simulator reset on a garbage rise: invalidates a stale
/// pre-search without touching the bot's mode/counters).
#[no_mangle]
pub unsafe extern "C" fn v3_bg_clear(bot: *mut V3Bot) {
    if !bot.is_null() {
        (*bot).bot.clear_bg();
    }
}

#[no_mangle]
pub unsafe extern "C" fn v3_node_count(bot: *const V3Bot) -> u32 {
    if bot.is_null() {
        0
    } else {
        (*bot).last_nodes()
    }
}

/// Like `v3_analyze`, but the snapshot's current piece is already at `(x, y, rotation)` instead of
/// at spawn (simulator coordinates, the same convention as the returned move): only placements
/// reachable from that state are considered. `already_held != 0` = HOLD was already used for this
/// piece (no hold alternative). Same return codes as `v3_analyze`.
#[no_mangle]
pub unsafe extern "C" fn v3_rechoose(
    bot: *mut V3Bot,
    snapshot: *const u8,
    snapshot_len: u32,
    x: i32,
    y: i32,
    rotation: u32,
    already_held: u32,
    out: *mut V3Move,
) -> u32 {
    if bot.is_null() || out.is_null() {
        return 2;
    }
    if rotation > 3 {
        return 2;
    }
    let bytes = if snapshot.is_null() || snapshot_len == 0 {
        return 2;
    } else {
        slice::from_raw_parts(snapshot, snapshot_len as usize)
    };
    let Some(snap) = decode_snapshot(bytes) else {
        return 2;
    };
    let bot = &mut *bot;
    let out = &mut *out;
    *out = V3Move::default();
    match bot.rechoose(&snap, x, y, rotation as u8, already_held != 0) {
        Some(m) => {
            fill_move(out, &m, bot.last_nodes());
            1
        }
        None => 0,
    }
}

/// Returns 1 = move written, 0 = no legal placement, 2 = malformed snapshot.
#[no_mangle]
pub unsafe extern "C" fn v3_analyze(
    bot: *mut V3Bot,
    snapshot: *const u8,
    snapshot_len: u32,
    out: *mut V3Move,
) -> u32 {
    if bot.is_null() || out.is_null() {
        return 2;
    }
    let bytes = if snapshot.is_null() || snapshot_len == 0 {
        return 2;
    } else {
        slice::from_raw_parts(snapshot, snapshot_len as usize)
    };
    let Some(snap) = decode_snapshot(bytes) else {
        return 2;
    };
    let bot = &mut *bot;
    let out = &mut *out;
    *out = V3Move::default();
    match bot.analyze(&snap) {
        Some(m) => {
            out.status = 1;
            out.piece = m.piece.to_char() as u8;
            out.hold = m.hold as u8;
            out.rotation = m.rotation;
            out.tspin = m.tspin;
            out.x = m.x;
            out.y = m.y;
            out.nodes = bot.last_nodes();
            out.depth = 0;
            out.input_count = m.input_count;
            1
        }
        None => 0,
    }
}

// ---------------------------------------------------------------------------
// Speculative multi-worker ABI
//
// The main worker starts a Normal decision speculatively (`v3_spec_begin`), runs it in slices
// (`v3_spec_step`) while helper workers compute the two `opp_forecast` samples
// (`v3_opp_forecast_sample`), then commits it with the precomputed forecast (`v3_spec_finish`).
// The result is bit-identical to `v3_analyze` because the forecast value and the Normal search are
// the same ones `v3_analyze` would compute; only the scheduling and the worker differ.
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SpecInfo {
    /// `View::now` the decision uses (snapshot `now`, or `decisions * 250` when it is 0).
    pub effective_now: u32,
    /// Expected number of RNG draws of forecast sample 0 (see `opp_forecast_guess_draws`).
    pub guess_draws: u32,
}

fn fill_move(out: &mut V3Move, m: &SimMove, nodes: u32) {
    out.status = 1;
    out.piece = m.piece.to_char() as u8;
    out.hold = m.hold as u8;
    out.rotation = m.rotation;
    out.tspin = m.tspin;
    out.x = m.x;
    out.y = m.y;
    out.nodes = nodes;
    out.depth = 0;
    out.input_count = m.input_count;
}

/// Start a speculative Normal decision. Returns 1 when `out_info` was written and the decision is
/// pending in the bot, 0 when the caller should use `v3_analyze` instead. Mutates nothing the game
/// can observe (`seen`/`window`/`decisions` are only committed by `v3_spec_finish`).
#[no_mangle]
pub unsafe extern "C" fn v3_spec_begin(
    bot: *mut V3Bot,
    snapshot: *const u8,
    snapshot_len: u32,
    out_info: *mut SpecInfo,
) -> u32 {
    if bot.is_null() {
        return 0;
    }
    let bytes = if snapshot.is_null() || snapshot_len == 0 {
        return 0;
    } else {
        slice::from_raw_parts(snapshot, snapshot_len as usize)
    };
    let Some(snap) = decode_snapshot(bytes) else {
        return 0;
    };
    if snap.me.current.is_none() {
        return 0;
    }
    let bot = &mut *bot;
    // the candidate history `analyze` would build, held aside so a cancel is a no-op
    let mut seen = bot.seen.clone();
    let mut window = bot.window.clone();
    advance_history(&mut seen, &mut window, &snap.me);
    let now = effective_now(bot.decisions, snap.now);
    let (me, opp) = view_for(&snap, &seen);
    let view = View { me: &me, opp: &opp, now };
    let Some(spec) = bot.bot.spec_normal_begin(&view) else {
        return 0;
    };
    let guess_draws = bench::switch::opp_forecast_guess_draws(&view, 15);
    bot.pending = Some(PendingSpec {
        snap,
        seen,
        window,
        effective_now: now,
        spec,
    });
    if !out_info.is_null() {
        *out_info = SpecInfo {
            effective_now: now,
            guess_draws,
        };
    }
    1
}

/// Run up to `max_steps` search expansions of the pending speculative decision.
/// Returns 1 while work remains, 0 when the search is complete (or nothing is pending).
#[no_mangle]
pub unsafe extern "C" fn v3_spec_step(bot: *mut V3Bot, max_steps: u32) -> u32 {
    if bot.is_null() {
        return 0;
    }
    let bot = &mut *bot;
    match bot.pending.as_mut() {
        Some(p) => {
            if v3core::ccsearch::CcStyleBot::spec_step(&mut p.spec, max_steps) {
                1
            } else {
                0
            }
        }
        None => 0,
    }
}

/// Finish the pending speculative decision with the forecast computed by the helper workers
/// (`has_ofc != 0`) or without one. Commits the same state changes as `v3_analyze`.
/// Returns 1 = move written, 0 = no legal placement, 2 = no pending decision / bad args.
#[no_mangle]
pub unsafe extern "C" fn v3_spec_finish(
    bot: *mut V3Bot,
    has_ofc: u32,
    ofc: f32,
    out: *mut V3Move,
) -> u32 {
    if bot.is_null() || out.is_null() {
        return 2;
    }
    let bot = &mut *bot;
    let out = &mut *out;
    *out = V3Move::default();
    let Some(p) = bot.pending.take() else {
        return 2;
    };
    if p.snap.me.current.is_none() {
        return 0;
    }
    bot.seen = p.seen;
    bot.window = p.window;
    bot.decisions = bot.decisions.saturating_add(1);
    let (me, opp) = view_for(&p.snap, &bot.seen);
    let view = View { me: &me, opp: &opp, now: p.effective_now };
    let ofc = if has_ofc != 0 { Some(ofc) } else { None };
    match bot.bot.choose_with_ofc(&view, ofc, Some(p.spec)) {
        Some(m) => {
            bot.last_choice = Some((me.clone(), m));
            bot.last_nodes = bot.nodes;
            let sim = to_sim(&m, (m.inputs as u32).max(1));
            fill_move(out, &sim, bot.last_nodes);
            1
        }
        None => 0,
    }
}

/// Drop a pending speculative decision without changing any bot state.
#[no_mangle]
pub unsafe extern "C" fn v3_spec_cancel(bot: *mut V3Bot) {
    if !bot.is_null() {
        (*bot).pending = None;
    }
}

/// Like `v3_spec_begin`, but consumes and specializes the background pre-search (`bg_next`) when it
/// matches this position. `v3_spec_begin` stays untouched for the untimed bit-identical path.
#[no_mangle]
pub unsafe extern "C" fn v3_spec_begin_timed(
    bot: *mut V3Bot,
    snapshot: *const u8,
    snapshot_len: u32,
    out_info: *mut SpecInfo,
) -> u32 {
    if bot.is_null() {
        return 0;
    }
    let bytes = if snapshot.is_null() || snapshot_len == 0 {
        return 0;
    } else {
        slice::from_raw_parts(snapshot, snapshot_len as usize)
    };
    let Some(snap) = decode_snapshot(bytes) else {
        return 0;
    };
    if snap.me.current.is_none() {
        return 0;
    }
    let bot = &mut *bot;
    let mut seen = bot.seen.clone();
    let mut window = bot.window.clone();
    advance_history(&mut seen, &mut window, &snap.me);
    let now = effective_now(bot.decisions, snap.now);
    let (me, opp) = view_for(&snap, &seen);
    let view = View { me: &me, opp: &opp, now };
    let Some(spec) = bot.bot.spec_normal_begin_timed(&view) else {
        return 0;
    };
    let guess_draws = bench::switch::opp_forecast_guess_draws(&view, 15);
    bot.pending = Some(PendingSpec { snap, seen, window, effective_now: now, spec });
    if !out_info.is_null() {
        *out_info = SpecInfo { effective_now: now, guess_draws };
    }
    1
}

/// Current `node_count()` of the pending speculative Normal search (0 when none is pending).
#[no_mangle]
pub unsafe extern "C" fn v3_spec_nodes(bot: *const V3Bot) -> u32 {
    if bot.is_null() {
        return 0;
    }
    (*bot).pending.as_ref().map_or(0, |p| p.spec.s.node_count() as u32)
}

/// Like `v3_spec_finish`, but the Normal search stops at the nodes already searched instead of
/// topping up to the node limit (Cold-Clear-style `thinkTimeMs`). `last_nodes` reports the nodes
/// the retained tree holds, i.e. what this decision actually searched.
#[no_mangle]
pub unsafe extern "C" fn v3_spec_finish_now(
    bot: *mut V3Bot,
    has_ofc: u32,
    ofc: f32,
    out: *mut V3Move,
) -> u32 {
    if bot.is_null() || out.is_null() {
        return 2;
    }
    let bot = &mut *bot;
    let out = &mut *out;
    *out = V3Move::default();
    let Some(p) = bot.pending.take() else {
        return 2;
    };
    if p.snap.me.current.is_none() {
        return 0;
    }
    let searched = p.spec.s.node_count().max(1) as u32;
    bot.seen = p.seen;
    bot.window = p.window;
    bot.decisions = bot.decisions.saturating_add(1);
    let (me, opp) = view_for(&p.snap, &bot.seen);
    let view = View { me: &me, opp: &opp, now: p.effective_now };
    let ofc = if has_ofc != 0 { Some(ofc) } else { None };
    match bot.bot.choose_with_ofc_now(&view, ofc, Some(p.spec)) {
        Some(m) => {
            bot.last_choice = Some((me.clone(), m));
            // the retained tree is the search that just ran; when the trigger switched straight
            // into Stack (running a full `stack.choose`), report `bot.nodes`; otherwise report the
            // node count observed before the finish
            let kept = bot.bot.bg_node_count();
            let mode_now = bot.bot.info.lock().map(|i| i.mode_now).unwrap_or(0);
            bot.last_nodes = if kept > 0 {
                kept as u32
            } else if mode_now == 1 {
                bot.nodes
            } else {
                searched
            };
            bot.post_timed_decision(&view, &m);
            let sim = to_sim(&m, (m.inputs as u32).max(1));
            fill_move(out, &sim, bot.last_nodes);
            1
        }
        None => {
            bot.last_nodes = searched;
            0
        }
    }
}

/// Background thinking between moves: expand the retained Normal tree *or* the pre-searched Stack
/// tree by at most `max_steps` nodes while it holds fewer than `max_nodes` nodes. Refused while a
/// decision is pending. Returns the nodes added (0 = nothing to do / budget reached).
#[no_mangle]
pub unsafe extern "C" fn v3_bg_step(bot: *mut V3Bot, max_steps: u32, max_nodes: u32) -> u32 {
    if bot.is_null() {
        return 0;
    }
    let bot = &mut *bot;
    if bot.pending.is_some() || bot.pending_stack.is_some() {
        return 0;
    }
    bot.bot.bg_think_step(max_steps, max_nodes as usize)
}

/// Node count of the tree `v3_bg_step` is deepening (0 outside Normal/Done/Stack mode).
#[no_mangle]
pub unsafe extern "C" fn v3_bg_node_count(bot: *mut V3Bot) -> u32 {
    if bot.is_null() {
        return 0;
    }
    (*bot).bot.bg_node_count() as u32
}

/// Bit 0: the last `v3_stack_step_begin` used the survival fork precomputed between moves (V3_SURV_BG); the
/// higher bits are `Switch::surv_bg_miss << 1` (why it could not).
#[no_mangle]
pub unsafe extern "C" fn v3_surv_bg_hit_last(bot: *const V3Bot) -> u32 {
    if bot.is_null() {
        return 0;
    }
    (*bot).bot.surv_bg_hit as u32 | (*bot).bot.surv_bg_miss << 1
}

/// 1 when the last timed decision hit and specialized a background pre-search, else 0.
#[no_mangle]
pub unsafe extern "C" fn v3_bg_hit_last(bot: *const V3Bot) -> u32 {
    if bot.is_null() {
        return 0;
    }
    (*bot)
        .bot
        .info
        .lock()
        .map(|i| i.bg_hit_last as u32)
        .unwrap_or(0)
}

/// Prepare a stepped Stack decision (V3_PLAN stacking) from a snapshot. `use_bg != 0` tries the
/// pre-searched `bg_stack` tree (specialized on this position); 0 always searches fresh, which is
/// the bit-identical `v3_analyze` path. Returns 1 when a `pending_stack` was installed, 0 when the
/// decision is not a plain stepped Stack decision (the caller then uses `v3_analyze`).
#[no_mangle]
pub unsafe extern "C" fn v3_stack_step_begin(
    bot: *mut V3Bot,
    snapshot: *const u8,
    snapshot_len: u32,
    use_bg: u32,
) -> u32 {
    if bot.is_null() {
        return 0;
    }
    let bytes = if snapshot.is_null() || snapshot_len == 0 {
        return 0;
    } else {
        slice::from_raw_parts(snapshot, snapshot_len as usize)
    };
    let Some(snap) = decode_snapshot(bytes) else {
        return 0;
    };
    if snap.me.current.is_none() {
        return 0;
    }
    let bot = &mut *bot;
    let mut seen = bot.seen.clone();
    let mut window = bot.window.clone();
    advance_history(&mut seen, &mut window, &snap.me);
    let now = effective_now(bot.decisions, snap.now);
    let (me, opp) = view_for(&snap, &seen);
    let view = View { me: &me, opp: &opp, now };
    let Some(spec) = bot.bot.stack_step_begin(&view, use_bg != 0) else {
        return 0;
    };
    bot.pending_stack = Some(PendingStackStep { snap, seen, window, effective_now: now, spec });
    1
}

/// Run up to `max_steps` expansions of the pending stepped Stack search. Returns 1 while work
/// remains (< the node budget and fewer than 200 consecutive failed descents), 0 when done.
#[no_mangle]
pub unsafe extern "C" fn v3_stack_step(bot: *mut V3Bot, max_steps: u32) -> u32 {
    if bot.is_null() {
        return 0;
    }
    let bot = &mut *bot;
    match bot.pending_stack.as_mut() {
        Some(p) => {
            if v3core::ccsearch::stack_spec_step(&mut p.spec, max_steps) { 1 } else { 0 }
        }
        None => 0,
    }
}

/// Current node count of the pending stepped Stack search.
#[no_mangle]
pub unsafe extern "C" fn v3_stack_step_nodes(bot: *const V3Bot) -> u32 {
    if bot.is_null() {
        return 0;
    }
    (*bot).pending_stack.as_ref().map_or(0, |p| v3core::ccsearch::stack_spec_nodes(&p.spec) as u32)
}

/// Commit the pending stepped Stack decision. `finish_to_target != 0` tops the search up to the
/// node budget (bit-identical to `v3_analyze`); 0 stops at the nodes already searched.
/// Returns 1 = move written, 0 = no legal placement, 2 = no pending decision / bad args.
#[no_mangle]
pub unsafe extern "C" fn v3_stack_step_finish(
    bot: *mut V3Bot,
    finish_to_target: u32,
    out: *mut V3Move,
) -> u32 {
    if bot.is_null() || out.is_null() {
        return 2;
    }
    let bot = &mut *bot;
    let out = &mut *out;
    *out = V3Move::default();
    let Some(p) = bot.pending_stack.take() else {
        return 2;
    };
    if p.snap.me.current.is_none() {
        return 0;
    }
    bot.seen = p.seen;
    bot.window = p.window;
    bot.decisions = bot.decisions.saturating_add(1);
    let (me, opp) = view_for(&p.snap, &bot.seen);
    let view = View { me: &me, opp: &opp, now: p.effective_now };
    let m = bot.bot.stack_step_finish(&view, p.spec, finish_to_target != 0);
    // nodes actually searched (written by stack_step_finish once the search is finished)
    let searched = bot.bot.info.lock().map(|i| i.stack_nodes).unwrap_or(0).max(1);
    bot.last_nodes = searched;
    match m {
        Some(m) => {
            bot.last_choice = Some((me.clone(), m));
            if finish_to_target == 0 {
                bot.post_timed_decision(&view, &m);
            }
            let sim = to_sim(&m, (m.inputs as u32).max(1));
            fill_move(out, &sim, searched);
            1
        }
        None => 0,
    }
}

/// Drop the pending stepped Stack decision without changing any bot state.
#[no_mangle]
pub unsafe extern "C" fn v3_stack_step_cancel(bot: *mut V3Bot) {
    if !bot.is_null() {
        (*bot).pending_stack = None;
    }
}

/// One `opp_forecast(v, 15, 2, now ^ 0x0ff5)` sample, computed in isolation.
///
/// The snapshot's `now` field must be the decision's effective `now` (the main worker patches it
/// from `v3_spec_begin`'s `SpecInfo.effective_now`), so the sample seed matches `v3_analyze`.
/// `skip_rng` pre-consumes that many RNG draws from the shared forecast RNG. Writes the number of
/// draws this sample made to `out_draws` and returns its `sent` value.
#[no_mangle]
pub unsafe extern "C" fn v3_opp_forecast_sample(
    snapshot: *const u8,
    snapshot_len: u32,
    smp: u32,
    skip_rng: u32,
    out_draws: *mut u32,
) -> u32 {
    install_settings();
    if !out_draws.is_null() {
        *out_draws = 0;
    }
    let bytes = if snapshot.is_null() || snapshot_len == 0 {
        return 0;
    } else {
        slice::from_raw_parts(snapshot, snapshot_len as usize)
    };
    let Some(snap) = decode_snapshot(bytes) else {
        return 0;
    };
    let seen = initial_seen(&snap.me);
    let (me, opp) = view_for(&snap, &seen);
    let view = View { me: &me, opp: &opp, now: snap.now };
    let (sent, draws) = bench::switch::opp_forecast_sample_at(
        &view,
        15,
        snap.now as u64 ^ 0x0ff5,
        smp as usize,
        skip_rng,
    );
    if !out_draws.is_null() {
        *out_draws = draws;
    }
    sent
}

/// Exact `0.5 * (sent0 + sent1)` of `opp_forecast(v, 15, 2, ...)`, as an `f32`
/// (used by the helpers so the main worker never rounds in JS).
#[no_mangle]
pub extern "C" fn v3_opp_forecast_combine(sent0: u32, sent1: u32) -> f32 {
    bench::switch::opp_forecast_pair(sent0, sent1)
}

#[cfg(test)]
mod history_tests {
    use super::*;

    fn p(c: char) -> Piece {
        Piece::from_char(c).expect("piece")
    }

    fn window(current: char, queue: &str) -> SnapPlayer {
        let mut s = SnapPlayer::default();
        s.current = Some(p(current));
        s.queue = queue.chars().map(p).collect();
        s
    }

    fn chars(v: &[Piece]) -> String {
        v.iter().map(|x| x.to_char()).collect()
    }

    #[test]
    fn advance_draw_hold_swap_and_resync() {
        let mut seen = Vec::new();
        let mut win = Vec::new();
        // first snapshot: the visible window is the whole history
        advance_history(&mut seen, &mut win, &window('T', "ILJSZ"));
        assert_eq!(chars(&seen), "TILJSZ");
        // normal advance: I is played, L..O visible, O newly drawn
        advance_history(&mut seen, &mut win, &window('I', "LJSZO"));
        assert_eq!(chars(&seen), "TILJSZO");
        // HOLD with an empty slot: I is held, L becomes current, P is drawn
        advance_history(&mut seen, &mut win, &window('L', "JSZOT"));
        assert_eq!(chars(&seen), "TILJSZOT");
        // HOLD swap: L is held and I comes back; the queue does not move, nothing is drawn
        advance_history(&mut seen, &mut win, &window('I', "JSZOT"));
        assert_eq!(chars(&seen), "TILJSZOT");
        // normal advance again
        advance_history(&mut seen, &mut win, &window('J', "SZOTL"));
        assert_eq!(chars(&seen), "TILJSZOTL");
        // unknown history: resynchronise to the window
        advance_history(&mut seen, &mut win, &window('S', "ZJLOT"));
        assert_eq!(chars(&seen), "SZJLOT");
    }

    #[test]
    fn hold_from_empty_and_place_in_one_decision() {
        // the simulator runs "hold (empty slot) + place the next piece" as one AI move: the window moves by 2
        let mut seen = Vec::new();
        let mut win = Vec::new();
        advance_history(&mut seen, &mut win, &window('T', "ILJSZ"));
        advance_history(&mut seen, &mut win, &window('L', "JSZOI"));
        assert_eq!(chars(&seen), "TILJSZOI");
        assert_eq!(seen.len() % 7, 1);
    }

    #[test]
    fn opponent_bag_position_from_its_piece_count() {
        // 9 placed + 1 in hold: the window starts at draw 10 (bag position 3)
        let mut o = window('J', "SZOTLIJ");
        o.pieces = 9;
        o.hold = Some(p('T'));
        let s = opp_seen(&o);
        assert_eq!(s.len(), 10 + 8);
        // the last (len % 7) entries are the start of the current bag = real window pieces
        let k = s.len() % 7;
        assert_eq!(chars(&s[s.len() - k..]), "TLIJ");
    }

    #[test]
    fn browser_timing_reaches_the_engine() {
        let mut snap = Snapshot::default();
        snap.now = 30_000;
        snap.me = window('T', "ILJSZ");
        snap.me.packets = vec![(2, 29_500), (4, 30_400)];
        let mut o = window('I', "LJSZO");
        o.ready_at = 30_200; // clearing until 30.2 s
        o.last_lock = 29_450;
        o.ren = 0;
        snap.opp = Some(o);
        let seen = initial_seen(&snap.me);
        let (me, opp) = view_for(&snap, &seen);
        assert_eq!((me.ready_at, me.pending), (30_000, 2));
        assert_eq!(me.incoming.len(), 1);
        assert_eq!((me.incoming[0].lines, me.incoming[0].confirm_at), (4, 30_400));
        assert_eq!((opp.ready_at, opp.last_lock), (30_200, 29_450));
        // wire v2 round trip
        let back = decode_snapshot(&encode_snapshot(&snap)).unwrap();
        assert_eq!(back.me.packets, snap.me.packets);
        assert_eq!(back.opp.as_ref().unwrap().ready_at, 30_200);
    }
}


/// The last decision's move delayed to its latest lock (Extended Placement Lock Down, `bench::wait`).
/// Writes `out[0]` = lock time in ms from the moment the piece is controllable, then one word per input:
/// `at_ms << 3 | action` (0 L, 1 R, 2 CW, 3 CCW, 4 SOFT1, 5 HOLD, 6 HARD). Returns the number of inputs, or -1
/// when there is no decision or no longer route, -2 when `cap` is too small.
#[no_mangle]
pub unsafe extern "C" fn v3_wait_route(bot: *mut V3Bot, out: *mut u32, cap: u32) -> i32 {
    if bot.is_null() || out.is_null() { return -1; }
    let Some((me, m)) = (*bot).last_choice.as_ref() else { return -1 };
    // the longest-stall route for exactly this move (bench::wait::wait_max was removed with the blind wait, a105d5c)
    let rules = stall_algo::StallRules::default();
    let routes = stall_algo::stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), &rules);
    let k = stall_algo::place_key(&m.pl);
    let Some(r) = routes.into_iter().find(|r| r.used_hold == m.hold && stall_algo::place_key(&r.placement) == k) else { return -1 };
    if r.lock_at_ms <= m.time_ms { return -1; }
    if r.steps.len() + 1 > cap as usize { return -2; }
    let o = slice::from_raw_parts_mut(out, cap as usize);
    o[0] = r.lock_at_ms;
    for (i, st) in r.steps.iter().enumerate() {
        use stall_algo::Action::*;
        let a = match st.action { L => 0, R => 1, CW => 2, CCW => 3, SOFT1 => 4, HOLD => 5, HARD => 6 };
        o[1 + i] = st.at_ms << 3 | a;
    }
    r.steps.len() as i32
}

#[cfg(feature = "vnet")]
pub mod az;
