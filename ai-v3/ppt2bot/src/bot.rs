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
    ("V3_SEEDQ", "0"),
    ("V3_WELLHOLE", "1"),
    ("V3_PLAN", "1"),
    ("V3_PLANW", "fc_scale=0.501;knee=12;cap=20;w_overcap=-76;hcx_unk=-2;step_risk=-1;fire_hcx=-1599;fire_unk=-92;fire_hollow=-1014;fire_danger=-25;vuln_ms=860;min_hf=4"),
    ("V3_ABORT_THR", "0.4"),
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
