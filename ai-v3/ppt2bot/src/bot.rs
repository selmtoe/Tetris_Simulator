//! The production Switch bot with the simulator's settings (the same list as
//! `ds-v3wasm/src/lib.rs::SETTINGS`), built through `bench::switch::make_switch` so it follows
//! bench's own constructor. The snapshot -> `View` conversion mirrors ds-v3wasm (`view_for`,
//! `player_state`, `advance_history`).

use v3core::board::Board;
use v3core::game::{Bot, PlayerState, View};
use v3core::movegen::Move;
use v3core::piece::Piece;

const DIR: &str = env!("CARGO_MANIFEST_DIR");
pub const THETA_JSON: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../runs/tune5/theta_snap_0850.json"));
const PRED_TXT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../models/oracle_pred_r1.txt"));
const ABORT_TXT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../models/abort_a1.txt"));

/// switch:600:99:-1:20|own<k>#theta=..;ren=20 (simulator SPEC); node count = `nodes`.
const SWITCH: (i32, i32, i32) = (600, 99, 20);

/// Same as the simulator's `SETTINGS` (ds-v3wasm/src/lib.rs).
pub const SETTINGS: &[(&str, &str)] = &[
    ("V3_REUSE", "1"),
    ("V3_TIMECAP", "600000"),
    ("V3_OWIN", "30000"),
    ("V3_REND", "0.5"),
    ("V3_TRIG_GAP", "0"),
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
    ("V3_PRED_THR_RE", "6"),
    ("V3_RE_WIN", "40"), // the re-stack threshold applies only within 40 pieces after a REN/stack ended (rewin1)
    ("V3_PRED_THR_LATE", "4"), // a fresh later REN (after a return to normal play) starts at threshold 4: REN-related losses A 19->13, B 22->8 (late1)
    ("V3_SEEDQ", "0"),
    ("V3_WELLHOLE", "1"),
    ("V3_PLAN", "1"),
    ("V3_PLANW", "fc_scale=0.501;knee=12;cap=20;w_overcap=-76;hcx_unk=-2;step_risk=-1;fire_hcx=-1599;fire_unk=-92;fire_hollow=-1014;fire_danger=-25;vuln_ms=860;min_hf=4"),
    ("V3_ABORT_THR", "0.4"),
    // REN survival check (V3_SURV=2), as the simulator since 2026-12-17 (A3: these three lines were missing here)
    ("V3_SURV", "2"),
    ("V3_SURV_LEAD", "500"),
    ("V3_SURV_ME_NODES", "5000"),
];

pub fn install_settings() {
    for (k, v) in SETTINGS {
        // an explicit environment variable wins (for experiments); otherwise the production value
        if std::env::var(k).is_err() {
            v3core::cfg::set(k, Some(v));
        }
    }
    v3core::cfg::set("V3_PRED", Some(&format!("inline:{PRED_TXT}")));
    v3core::cfg::set("V3_OSIM_SPEC", Some(&format!("2#theta={}", THETA_JSON.trim())));
    // the survival fork's opponent (its default spec names a theta file path)
    v3core::cfg::set("V3_SURV_SPEC", Some(&format!("2#theta={};pc=0", THETA_JSON.trim())));
    v3core::cfg::set("V3_FC_THETA", Some(THETA_JSON.trim()));
    v3core::cfg::set("V3_ABORT", Some(&format!("inline:{ABORT_TXT}")));
}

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
    pub gmask: u64,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub me: SnapPlayer,
    pub opp: Option<SnapPlayer>,
    pub now: u32,
    pub seed: u32,
}

fn empty_player() -> PlayerState {
    let mut ps = PlayerState::new(0, 0);
    ps.current = Piece::I;
    ps.hold = None;
    ps.queue.clear();
    ps.seen = vec![Piece::I];
    ps
}

fn initial_seen(p: &SnapPlayer) -> Vec<Piece> {
    let mut seen: Vec<Piece> = p.current.into_iter().collect();
    seen.extend_from_slice(&p.queue);
    seen
}

fn player_state(p: &SnapPlayer, seen: &[Piece]) -> PlayerState {
    let mut ps = PlayerState::new(0, p.queue.len());
    ps.board = Board { rows: p.rows };
    ps.current = p.current.unwrap_or(Piece::I);
    ps.queue = p.queue.clone();
    ps.ren = p.ren;
    ps.b2b = p.b2b;
    ps.gmask = p.gmask;
    // no can_hold flag in PlayerState: a forbidden hold = hold slot holds the current piece
    ps.hold = if p.can_hold { p.hold } else { Some(ps.current) };
    ps.pending = p.incoming;
    ps.incoming = Vec::new();
    ps.pieces = p.pieces;
    ps.ready_at = 0;
    ps.last_pieces_ms = if p.avg_piece_ms > 0 { vec![p.avg_piece_ms] } else { Vec::new() };
    ps.last_base_ms = ps.last_pieces_ms.clone();
    ps.seen = seen.to_vec();
    ps
}

fn advance_history(seen: &mut Vec<Piece>, window: &mut Vec<Piece>, me: &SnapPlayer) {
    let expected = initial_seen(me);
    if seen.is_empty() {
        *seen = expected.clone();
    } else if expected != *window {
        let n = window.len().saturating_sub(1);
        if expected.len() == window.len() && expected.len() >= 2 && expected[1..] == window[1..] {
            // hold swap: nothing new drawn
        } else if !window.is_empty() && expected.len() >= n && expected[..n] == window[1..] {
            seen.extend_from_slice(&expected[n..]);
        } else {
            *seen = expected.clone();
        }
    }
    *window = expected;
}

enum Brain {
    /// production ai-v3 Switch bot
    V3(bench::switch::Switch),
    /// any other bench bot (Cold Clear: PPT2BOT_BOT=ccN)
    Other(Box<dyn Bot>),
}

pub struct V3Bot {
    bot: Brain,
    seen: Vec<Piece>,
    window: Vec<Piece>,
    decisions: u32,
}

impl V3Bot {
    /// spec: "v3" (default) or a bench bot spec such as "cc30" (Cold Clear, 30k nodes; needs --features cc).
    pub fn new(nodes: u32, seed: u32, spec: &str) -> Result<V3Bot, String> {
        let bot = if spec.is_empty() || spec == "v3" {
            install_settings();
            let theta = format!("{DIR}/../runs/tune5/theta_snap_0850.json");
            let k = (nodes / 1000).max(1);
            let me = format!("own{k}#theta={theta};ren=20");
            let (bot, _info) = bench::switch::make_switch(&me, SWITCH.0, SWITCH.1, None, SWITCH.2);
            Brain::V3(bot)
        } else {
            #[cfg(not(feature = "cc"))]
            if spec.starts_with("cc") {
                return Err("this ppt2bot.exe was built without Cold Clear (cargo build --release --features cc)".into());
            }
            Brain::Other(bench::make_bot(spec))
        };
        let mut b = V3Bot { bot, seen: Vec::new(), window: Vec::new(), decisions: 0 };
        b.seed_game(seed as u64);
        Ok(b)
    }

    pub fn name(&self) -> String {
        match &self.bot { Brain::V3(_) => "ai-v3".into(), Brain::Other(b) => b.name() }
    }

    pub fn reset(&mut self) {
        match &mut self.bot { Brain::V3(b) => b.reset(), Brain::Other(b) => b.reset() }
        self.seen.clear();
        self.window.clear();
        self.decisions = 0;
    }

    pub fn seed_game(&mut self, seed: u64) {
        match &mut self.bot { Brain::V3(b) => b.seed_game(seed), Brain::Other(b) => b.seed_game(seed) }
    }

    pub fn mode(&self) -> &'static str {
        match &self.bot {
            Brain::V3(b) => match b.mode {
                bench::switch::Mode::Normal => "normal",
                bench::switch::Mode::Stack => "stack",
                bench::switch::Mode::Ren => "ren",
                _ => "other",
            },
            Brain::Other(_) => "cc",
        }
    }

    pub fn choose_native(&mut self, snap: &Snapshot) -> Option<Move> {
        snap.me.current?;
        advance_history(&mut self.seen, &mut self.window, &snap.me);
        let now = if snap.now > 0 { snap.now } else { self.decisions.saturating_mul(250) };
        self.decisions = self.decisions.saturating_add(1);
        let me = player_state(&snap.me, &self.seen);
        let opp = match &snap.opp {
            Some(o) => player_state(o, &initial_seen(o)),
            None => empty_player(),
        };
        let v = View { me: &me, opp: &opp, now };
        match &mut self.bot { Brain::V3(b) => b.choose(&v), Brain::Other(b) => b.choose(&v) }
    }
}

// ---------------------------------------------------------------------------
// Simulator wire format (copy of ds-v3wasm `encode_snapshot` / `decode_snapshot` / `to_sim`), used by
// `ppt2bot replay` and PPT2BOT_DUMP so the same snapshots can be fed to the simulator's ren-ai.wasm.
// ---------------------------------------------------------------------------

const SNAP_MAGIC: [u8; 4] = *b"V3S1";
const SNAP_VERSION: u32 = 1;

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
}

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

struct Reader<'a> { b: &'a [u8], p: usize }
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p + n)?;
        self.p += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> { Some(self.take(1)?[0]) }
    fn u16(&mut self) -> Option<u16> { Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?)) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn piece(&mut self) -> Option<Option<Piece>> {
        let c = self.u8()?;
        Some(if c == 0 { None } else { Some(Piece::from_char(c as char)?) })
    }
}

fn read_player(r: &mut Reader) -> Option<SnapPlayer> {
    let mut rows = [0u16; 40];
    let mut gmask = 0u64;
    for (y, row) in rows.iter_mut().enumerate() {
        let w = r.u16()?;
        *row = w & 0x03ff;
        if w & 0x8000 != 0 { gmask |= 1 << y; }
    }
    let current = r.piece()?;
    let n = r.u8()? as usize;
    let mut queue = Vec::with_capacity(n);
    for _ in 0..n { queue.push(r.piece()??); }
    let hold = r.piece()?;
    let can_hold = r.u8()? != 0;
    let b2b = r.u8()? != 0;
    let ren = r.u32()? as i32;
    let incoming = r.u32()?;
    let pieces = r.u32()?;
    let avg_piece_ms = r.u32()?;
    Some(SnapPlayer { rows, current, queue, hold, can_hold, b2b, ren, incoming, pieces, avg_piece_ms, gmask })
}

pub fn decode_snapshot(bytes: &[u8]) -> Option<Snapshot> {
    let mut r = Reader { b: bytes, p: 0 };
    if r.take(4)? != SNAP_MAGIC || r.u32()? != SNAP_VERSION { return None; }
    let flags = r.u8()?;
    let me = read_player(&mut r)?;
    let opp = if flags & 1 != 0 { Some(read_player(&mut r)?) } else { None };
    let now = r.u32()?;
    let seed = r.u32()?;
    if r.p != bytes.len() { return None; }
    Some(Snapshot { me, opp, now, seed })
}

/// The simulator's move coordinates (ds-v3wasm `to_sim`): (piece, hold, rotation, x, y, tspin).
pub fn to_sim(mv: &Move) -> (char, u8, u8, i32, i32, u8) {
    let p = mv.pl.piece;
    let r = mv.pl.rot;
    let xo = match (p, r) { (Piece::I, 0) | (Piece::I, 3) => -1, (Piece::I, 1) | (Piece::I, 2) => -2, _ => 0 };
    let yo = match (p, r) { (Piece::I, 2) | (Piece::I, 3) => -1, _ => 0 };
    (p.to_char(), mv.hold as u8, r, mv.pl.x as i32 + xo, 39 - mv.pl.y as i32 + yo, mv.pl.spin as u8)
}

#[cfg(test)]
mod settings_tests {
    /// The simulator's settings (ds-v3wasm SETTINGS) and these are the same list (A3, 2026-12-17: the survival
    /// check's lines were missing here).
    #[test]
    fn same_settings_as_the_simulator() {
        let src = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../ds-v3wasm/src/lib.rs"));
        let body = &src[src.find("pub const SETTINGS").unwrap()..];
        let body = &body[..body.find("];").unwrap()];
        let mut sim: Vec<(String, String)> = Vec::new();
        for line in body.lines() {
            let l = line.trim();
            if !l.starts_with("(\"V3_") { continue; }
            let parts: Vec<&str> = l.split('"').collect();
            sim.push((parts[1].to_string(), parts[3].to_string()));
        }
        let mut ours: Vec<(String, String)> = super::SETTINGS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        sim.sort(); ours.sort();
        assert_eq!(ours, sim);
    }
}
