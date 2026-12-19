use v3core::game::Bot;

/// ownK[@model[*scale]][#k=v;k=v] (spec without the "own" prefix)
pub fn make_own(r: &str) -> v3core::ccsearch::CcStyleBot {
    // ownK[@model[*scale]][#k=v;k=v] : own Cold-Clear-style DAG search with K thousand nodes
    let (r, wspec) = match r.split_once('#') { Some((a, t)) => (a, t.to_string()), None => (r, String::new()) };
    let (r, model) = match r.split_once('@') { Some((a, m)) => (a, Some(m.to_string())), None => (r, None) };
    let k: usize = r.parse().unwrap_or(20);
    let mut b = v3core::ccsearch::CcStyleBot::new(k * 1000);
    if let Some(m) = model {
        let (path, scale) = match m.split_once('*') { Some((p, s)) => (p.to_string(), s.parse().unwrap_or(100.0)), None => (m, 100.0) };
        b.mlp = Some(std::sync::Arc::new(v3core::nn::Mlp::load(&path).expect("model")));
        b.nn_scale = scale;
    }
    if let Ok(t) = v3core::cfg::var("V3_THETA") { apply_theta(&mut b.w, &t); }
    for kv in wspec.split(';') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == "theta" { apply_theta(&mut b.w, v); continue; }
            let v: i32 = v.parse().unwrap_or(0);
            match k { "st_hf" => b.w.st_hf = v, "st_intrude" => b.w.st_intrude = v, "st_seed3" => b.w.st_seed3 = v,
                      "combo" => b.w.combo_garbage = v, "top_half" => b.w.top_half = v, "height" => b.w.height = v,
                      "well" => b.w.well_depth = v, "ren" => b.w.ren_root = v, "renk" => b.w.ren_k = v as u8, "nopc" => b.w.no_pc = v != 0, "pc" => b.w.perfect_clear = v, "valley" => b.w.valley = v, "valleycap" => b.w.valley_cap = v, "wcol" => b.w.wcol = v, "kill" => b.w.kill = v, "wcolw" => b.w.wcol_w = v, "wcolcap" => b.w.wcol_cap = v, "reuse" => b.reuse = v != 0, "cxown" => b.w.cx_own = v, "cxreach" => b.w.cx_reach = v, "cxwait" => b.w.cx_wait = v, "cxocan" => b.w.cx_ocan = v, "cxrise" => b.w.cx_rise = v != 0, "dodge" => b.w.dodge_h = v, "dodgegap" => b.w.dodge_gap = v, "odren" => b.w.od_ren = v, "odgap" => b.w.od_gap = v, "odh" => b.w.od_h = v, _ => eprintln!("unknown {k}") }
        }
    }
    static S: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(11);
    b.seed = S.fetch_add(1000, std::sync::atomic::Ordering::SeqCst);
    b
}

pub fn make_bot(spec: &str) -> Box<dyn Bot> {
    #[cfg(feature = "cc")]
    if let Some(r) = spec.strip_prefix("cc") {
        // ccK or ccK;pc=0 (Cold Clear with its perfect-clear weight overridden)
        let (kpart, rest) = r.split_once(';').unwrap_or((r, ""));
        let k: u32 = kpart.parse().unwrap_or(50);
        if let Some(v) = rest.strip_prefix("pc=") { return Box::new(ccbridge::CcBot::with_weights(k * 1000, &format!("{{\"perfect_clear\":{v}}}"))); }
        return Box::new(ccbridge::CcBot::new(k * 1000));
    }
    if let Some(r) = spec.strip_prefix("pool:") { return pool::make(r); }
    if let Some(r) = spec.strip_prefix("own") { return Box::new(make_own(r)); }
    if let Some(r) = spec.strip_prefix("beam") {
        let mut it = r.split('x');
        let w = it.next().and_then(|s| s.parse().ok()).unwrap_or(200);
        let d = it.next().and_then(|s| s.parse().ok()).unwrap_or(6);
        return Box::new(v3core::search::BeamBot::new(w, d));
    }
    if let Some(r) = spec.strip_prefix("nn") {
        // nnWxD[@model][~temp][!stack][#weights k=v;k=v]
        let (r, wspec) = match r.split_once('#') { Some((a, t)) => (a, t.replace(';', ",")), None => (r, String::new()) };
        let (r, stack) = match r.split_once('!') { Some((a, t)) => (a, t.parse().unwrap_or(1.0)), None => (r, 0.0) };
        let (r, temp) = match r.split_once('~') { Some((a, t)) => (a, t.parse().unwrap_or(0.0)), None => (r, 0.0) };
        let (dims, model) = match r.split_once('@') { Some((a, m)) => (a, Some(m)), None => (r, None) };
        let mut it = dims.split('x');
        let w = it.next().and_then(|s| s.parse().ok()).unwrap_or(100);
        let d = it.next().and_then(|s| s.parse().ok()).unwrap_or(5);
        let mlp = model.map(|m| std::sync::Arc::new(v3core::nn::Mlp::load(m).expect("model")));
        static SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let s = SEED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut b = v3core::nnbot::NnBot::new(mlp, w, d, temp, s);
        b.w.stack = stack;
        b.w.apply(&wspec);
        return Box::new(b);
    }
    panic!("unknown bot {spec}");
}


pub mod cands;
pub mod chooser;
pub mod forecast;
pub mod pc;
pub mod pool;
pub mod waitcand;

/// Test setup shared by the cancel-plan tests: inline tuned theta (no file system / cwd needed) and the
/// default forecast off (garbage schedule = our pending + incoming).
/// Tests that change the process-wide settings hold this lock (cargo runs tests in parallel threads).
#[cfg(test)]
pub(crate) fn cfg_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) fn test_theta() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        v3core::cfg::set("V3_FC_THETA", Some(include_str!("../../runs/tune5/theta_snap_0850.json")));
        v3core::cfg::set("V3_CX_FC", Some("0"));
    });
}

pub mod rec {
    use std::sync::{Arc, Mutex};
    use v3core::features::{side_summary, NF};
    use v3core::game::{Bot, View};
    use v3core::movegen::Move;

    #[derive(Clone)]
    pub struct Row { pub t: u32, pub attack: u32, pub received: u32, pub pieces: u32, pub f: [f32; NF] }

    pub struct Recorder { pub inner: Box<dyn Bot>, pub rows: Arc<Mutex<Vec<Row>>> }
    impl Bot for Recorder {
        fn name(&self) -> String { self.inner.name() }
        fn reset(&mut self) { self.inner.reset(); }
        fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
        fn choose(&mut self, v: &View) -> Option<Move> {
            let me = v.me;
            let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
            let mut f = [0f32; NF];
            let bag = v3core::ccsearch::root_from_view(v).bag;
            v3core::features::features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
            self.rows.lock().unwrap().push(Row { t: v.now, attack: me.attack_total, received: me.received, pieces: me.pieces, f });
            self.inner.choose(v)
        }
    }
}

/// Load SPSA theta (same order as bench/src/bin/tune.rs) into StdW.
pub fn apply_theta(w: &mut v3core::cceval::StdW, path: &str) {
    // `theta=` may be an inline JSON array (a wasm host has no file system) or a file path
    let inline = path.trim_start().starts_with('[');
    let s = if inline { path.to_string() } else { std::fs::read_to_string(path).unwrap_or_else(|e| panic!("theta file {path}: {e}")) };
    let t: Vec<f64> = s.split(|c: char| c == '[' || c == ']' || c == ',').filter_map(|x| x.trim().parse().ok()).collect();
    if t.len() < 25 { panic!("theta {path}: too short"); }
    let g = |i: usize| t[i].round() as i32;
    w.back_to_back = g(0); w.bumpiness = g(1); w.bumpiness_sq = g(2); w.row_transitions = g(3); w.height = g(4);
    w.top_half = g(5); w.top_quarter = g(6); w.jeopardy = g(7); w.cavity_cells = g(8); w.overhang_cells = g(9);
    w.covered_cells = g(10); w.tslot[1] = g(11); w.tslot[2] = g(12); w.tslot[3] = g(13); w.well_depth = g(14);
    w.b2b_clear = g(15); w.clear[4] = g(16); w.tspin[2] = g(17); w.tspin[3] = g(18); w.combo_garbage = g(19);
    w.wasted_t = g(20); w.st_hf = g(21); w.st_intrude = g(22); w.st_seed3 = g(23); w.kill = g(24);
    if t.len() >= 26 { w.ren_root = g(25); }
}

/// Start boards from `V3_STARTS` (a starts.json with "boards": [[40 row ints], ...]); the game seed picks one.
pub fn start_for(seed: u64) -> Option<v3core::board::Board> {
    static B: std::sync::OnceLock<Vec<v3core::board::Board>> = std::sync::OnceLock::new();
    let boards = B.get_or_init(|| {
        let Ok(p) = v3core::cfg::var("V3_STARTS") else { return Vec::new() };
        let s = std::fs::read_to_string(&p).expect("V3_STARTS file");
        let body = &s[s.find("\"boards\"").expect("boards key")..];
        let body = &body[..body.find("\"meta\"").unwrap_or(body.len())];
        let nums: Vec<u16> = body.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
        nums.chunks_exact(40).map(|c| { let mut b = v3core::board::Board::default(); b.rows.copy_from_slice(c); b }).collect()
    });
    if boards.is_empty() { None } else { Some(boards[(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) as usize % boards.len()]) }
}

/// Forced 4-wide stacking for the branch experiment.
pub mod switch {
    use std::sync::{Arc, Mutex};
    use v3core::ccsearch::{CcSearch, CcStyleBot, NormalSpec, StackPlan, StackSpec};
    use v3core::encode::{CandInfo, CandMode};
    use v3core::features::{features_full, plan_floor, side_summary, NF};
    use v3core::game::{Bot, View};
    use v3core::movegen::Move;

    /// Stacking weights on top of `base`: reward fuel rows of the best 4-wide well, punish cells in the well
    /// above the fuel and punish line clears, so the bot builds fuel instead of clearing.
    pub fn stacker(base: &CcStyleBot, k: i32) -> CcStyleBot {
        let mut s = CcStyleBot::new(base.nodes);
        s.w = base.w.clone();
        s.w.st_hf = k; s.w.st_intrude = -k; s.w.st_seed3 = k;
        // V3_STACK_CLEARPEN (x10, default 30 = 3.0): the per-clear penalty in units of k (fuel first, no clearing)
        let cp = v3core::cfg::var("V3_STACK_CLEARPEN").ok().and_then(|x| x.parse::<i32>().ok()).unwrap_or(30);
        let pen = cp * k / 10;
        for i in 1..5 { s.w.clear[i] -= pen; }
        s.w.tspin = [0, s.w.tspin[1] - pen, s.w.tspin[2] - pen, s.w.tspin[3] - pen];
        s.w.combo_garbage = 0; s.w.st_floor = true; s.w.tall_ok = true; s.w.valley = 0; s.w.wcol = 0;
        let e = |k: &str, d: i32| v3core::cfg::var(k).ok().and_then(|x| x.parse().ok()).unwrap_or(d);
        s.w.st_holecol = -e("V3_HOLECOL", k / 2);          // per cell above the fuel top over a buried hole
        s.w.ren_root = e("V3_SREN", 0); s.w.ren_k = e("V3_SRENK", 8) as u8; // REN-expectation rerank while stacking
        s.w.st_holefloor = e("V3_HOLEFLOOR", 0) == 1;
        s.w.st_balance = -e("V3_BALANCE", 0);
        s.w.st_deficit = -e("V3_DEFICIT", 0);
        s.w.st_hollow = -e("V3_SHOLLOW", 0); s.w.st_step = -e("V3_SSTEP", 0); s.w.st_hcx = -e("V3_SHCX", 0); // per missing side cell below that side's top
        s.w.st_ren = e("V3_STREN", 300); s.w.st_ren_k = e("V3_STRENK", 6) as u8; // rerank by REN length if started right after
        // a tall stack is the point: soften the height terms
        // building high on the sides is the point of stacking (danger is handled by the stop rules):
        // keep only a small share of the height terms (V3_TOPDIV, default 10)
        let td: i32 = v3core::cfg::var("V3_TOPDIV").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
        s.w.top_half /= td; s.w.top_quarter /= td; s.w.height /= td; s.w.jeopardy /= td;
        // holes inside the fuel stack ruin the REN: make them very expensive (V3_HOLEX, default 5x)
        let hx: i32 = v3core::cfg::var("V3_HOLEX").ok().and_then(|x| x.parse().ok()).unwrap_or(5);
        s.w.cavity_cells *= hx; s.w.overhang_cells *= hx; s.w.covered_cells *= hx;
        if s.w.st_hollow != 0 && v3core::cfg::var("V3_KEEPHOLES").map_or(true, |x| x != "1") {
            // the generic hole terms scan down to row 0: covering the garbage hole (下穴) under fuel, which every fuel
            // row over a side-column hole must do, would cost ~1000 per garbage row. st_hollow counts the real thing.
            s.w.cavity_cells = 0; s.w.cavity_cells_sq = 0; s.w.overhang_cells = 0; s.w.overhang_cells_sq = 0;
            s.w.covered_cells = 0; s.w.covered_cells_sq = 0;
        }
        if v3core::cfg::var("V3_PURESTACK").map_or(false, |x| x == "1") {
            // no T-slot bonus (it scores a board with phantom T-spins cleared), no T penalty, minis and PCs cost like clears
            s.w.tslot = [0; 4]; s.w.wasted_t = 0;
            s.w.mini = [0, s.w.mini[1] - 3 * k, s.w.mini[2] - 3 * k]; s.w.perfect_clear = -3 * k;
        }
        if v3core::cfg::var("V3_FLAT").is_ok() { s.w.bumpiness /= 4; s.w.bumpiness_sq /= 4; s.w.well_depth = 0; s.w.row_transitions /= 2; }
        // V3_SW="name=value;...": override any stacker weight by name (the drill tuner sets these)
        if let Ok(spec) = v3core::cfg::var("V3_SW") { s.w.apply_named(&spec); }
        s.label = format!("stack{k}");
        s
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Mode { Normal, Stack, Ren, Done }

    /// Candidate scope of a chooser (`V3_VNET_SCOPE`): `All` = every mode's candidate list (legacy),
    /// `Mode` = only Normal/Stack decisions and only the minimal mode-relevant candidates,
    /// `ModeStart` = only Normal decisions (minimal mode list), `ModeStack` = only Stack decisions,
    /// `Normal` = only Normal/Done decisions (no stack candidates).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum CandScope { All, Mode, ModeStart, ModeStack, Normal }
    impl CandScope {
        pub fn parse(s: &str) -> Result<CandScope, String> {
            match s.trim().to_ascii_lowercase().as_str() {
                "" | "all" => Ok(CandScope::All),
                "mode" => Ok(CandScope::Mode),
                "mode_start" => Ok(CandScope::ModeStart),
                "mode_stack" => Ok(CandScope::ModeStack),
                "normal" => Ok(CandScope::Normal),
                other => Err(format!(
                    "V3_VNET_SCOPE: expected all|mode|mode_start|mode_stack|normal, got {other:?}"
                )),
            }
        }
        /// True for the minimal mode-candidate scopes (`Mode`, `ModeStart`, `ModeStack`); they build
        /// the exact same minimal candidate lists, only the set of modes that use the chooser differs.
        pub fn is_mode_like(self) -> bool {
            matches!(self, CandScope::Mode | CandScope::ModeStart | CandScope::ModeStack)
        }
    }

    /// Where the switch asks its mode chooser (AZ-PREP-TASKS P2-1/P2-2).
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum ModeAt {
        /// a Normal decision: Stack = start stacking now, Normal = keep playing normally
        Start,
        /// a stacking decision after the stack search: Normal = abort, Ren = fire now, Stack = stack on
        StackStep,
    }
    /// One candidate for the chooser: a move and what its generator knows about it (`CandInfo::mode` says whether
    /// it is a Normal move or a mode candidate from another generator: start stacking / stack / fire / abort).
    pub type Cand = (Move, v3core::encode::CandInfo);
    /// Replaces the switch's rule answers at its mode decisions (learned chooser, forced alternatives for training).
    /// Without a chooser (`Switch::chooser = None`) the switch plays exactly as before.
    pub trait ModeChooser: Send {
        /// `n` = this decision's index (0-based: the switch's decision counter before this decision, the same
        /// numbering as `Switch::force` / `abort_at`); `rule` = what the rules decided.
        fn choose_mode(&mut self, v: &View, at: ModeAt, n: u32, rule: Mode) -> Mode;
        /// Whether the switch should build `Switch::candidates` (Normal + mode candidates) and offer it to
        /// `choose_candidate` at every decision. The default (false) keeps the rule path exact (rule-only and
        /// forced-mode choosers).
        fn wants_candidates(&self) -> bool { false }
        /// Pick a candidate index from the full list at decision `n`. `rule` = index of the rule (production)
        /// choice in `cands`; `tools` = the real position tools (forecast, REN, PC, mode, wake) for the net.
        /// None = keep the rules (the switch then plays exactly the production path).
        fn choose_candidate(&mut self, _v: &View, _tools: &v3core::encode::Tools, _n: u32, _cands: &[Cand], _rule: usize) -> Option<usize> { None }
        /// Decision-selective variant of `wants_candidates` (default: same as `wants_candidates`). A chooser that
        /// only needs the candidate path at one decision (e.g. a one-shot training fork) can return true for that
        /// `n` only, keeping the production rule path everywhere else.
        fn wants_candidates_at(&self, _n: u32) -> bool { self.wants_candidates() }
        /// Candidate scope of this chooser (default `All`: every mode and full candidate lists).
        fn candidate_scope(&self) -> CandScope { CandScope::All }
        /// Mode-aware variant of `wants_candidates_at` (default: same as `wants_candidates_at`).
        fn wants_candidates_in(&self, _mode: Mode, n: u32) -> bool { self.wants_candidates_at(n) }
        /// Exact one-shot candidate override at decision `n`: when Some((move, mode)) the switch plays that
        /// candidate (the candidate is appended to the list when the search did not produce it) instead of asking
        /// `choose_candidate`. None = normal chooser handling (the default).
        fn force_candidate(&self, _n: u32) -> Option<(Move, v3core::encode::CandMode)> { None }
        fn box_clone(&self) -> Box<dyn ModeChooser>;
    }
    /// P2-2: force given answers at given decisions (n, at) -> mode; the rules everywhere else.
    #[derive(Clone, Default)]
    pub struct ForcedModes(pub Vec<(u32, ModeAt, Mode)>);
    impl ModeChooser for ForcedModes {
        fn choose_mode(&mut self, _v: &View, at: ModeAt, n: u32, rule: Mode) -> Mode {
            self.0.iter().find(|f| f.0 == n && f.1 == at).map_or(rule, |f| f.2)
        }
        fn wants_candidates(&self) -> bool { false }
        fn box_clone(&self) -> Box<dyn ModeChooser> { Box::new(self.clone()) }
    }
    /// P2-3: pick candidate `i` from `Switch::candidates` at given decisions n; the rules everywhere else.
    #[derive(Clone, Default)]
    pub struct ForcedCandidates(pub Vec<(u32, usize)>);
    impl ModeChooser for ForcedCandidates {
        fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode { rule }
        fn wants_candidates(&self) -> bool { true }
        fn choose_candidate(&mut self, _v: &View, _tools: &v3core::encode::Tools, n: u32, _cands: &[Cand], _rule: usize) -> Option<usize> {
            self.0.iter().find(|f| f.0 == n).map(|f| f.1)
        }
        fn box_clone(&self) -> Box<dyn ModeChooser> { Box::new(self.clone()) }
    }

    /// Node budget for the stack search of a decision that *becomes* a stacking decision (the
    /// predictor trigger fires inside the Normal decision, so that one search cannot be stepped).
    /// The original stacker tuning used 30k nodes; the timed path keeps that bound.
    pub const TIMED_STACK_NODES: usize = 30_000;

    /// Helper env knob (usize, default when unset/bad).
    pub fn cand_env_usize(k: &str, d: usize) -> usize {
        v3core::cfg::var(k).ok().and_then(|x| x.trim().parse().ok()).unwrap_or(d)
    }

    // ------------------------------------------------------------------
    // Deterministic node-budget emulation of the worker's timed+background path
    // (V3_PACE="bg=<N>,fg=<M>")
    // ------------------------------------------------------------------

    /// The worker's `NORMAL_MIN_NODES`: a timed Normal decision searches at least this many nodes
    /// even when its time budget expired (Cold Clear's thinkTimeMs alone is far too shallow on a
    /// cold root). The actual floor is `min(botNodes, this)`.
    pub const PACE_NORMAL_MIN_NODES: usize = 15_000;
    /// The worker's `STACK_MIN_NODES` (same rule for the stepped Stack decision).
    pub const PACE_STACK_MIN_NODES: usize = 20_000;
    /// The worker's `BG_STEP`: search expansions per `v3_bg_step` call (~10k-30k nodes).
    pub const PACE_BG_STEP: u32 = 128;
    /// The production browser bot's node budget: `V3_DEFAULT_NODES` in ren-ai-worker.js (the
    /// simulator's default nodeLimit). The native bench's `own30` spec only sizes the *blocking*
    /// bench path; the paced path follows the browser's budget unless `V3_PACE_NODES` says otherwise.
    pub const PACE_TOTAL_NODES: usize = 120_000;

    /// `V3_PACE="bg=N,fg=M"`: emulate the worker's timed+background path with node budgets instead
    /// of wall-clock time. `bg` = nodes the between-move background pre-search may add to the next
    /// position's tree; `fg` = nodes the foreground decision may add on top of the pre-searched tree.
    /// `total` = the node budget of the browser bot (120k by default, `V3_PACE_NODES` override).
    #[derive(Clone, Copy, Debug)]
    pub struct Pace { pub bg: usize, pub fg: usize, pub total: usize }

    /// Parse `V3_PACE` (None when unset/empty = the original, bit-identical path).
    pub fn pace_cfg() -> Option<Pace> {
        let s = v3core::cfg::var("V3_PACE").ok()?;
        let s = s.trim();
        if s.is_empty() { return None; }
        let total = match v3core::cfg::var("V3_PACE_NODES") {
            Ok(t) => t.trim().parse().unwrap_or_else(|_| panic!("V3_PACE_NODES: bad value {t:?}")),
            Err(_) => PACE_TOTAL_NODES,
        };
        let mut p = Pace { bg: 0, fg: 0, total };
        let mut seen = false;
        for kv in s.split(',') {
            let (k, v) = kv.split_once('=').unwrap_or_else(|| panic!("V3_PACE: expected bg=<N>,fg=<M> (got {s:?})"));
            let n: usize = v.trim().parse().unwrap_or_else(|_| panic!("V3_PACE: bad number in {kv:?}"));
            match k.trim() {
                "bg" => { p.bg = n; seen = true; }
                "fg" => { p.fg = n; seen = true; }
                "total" => p.total = n,
                _ => panic!("V3_PACE: unknown key {k:?}"),
            }
        }
        if !seen { panic!("V3_PACE: neither bg= nor fg= given (got {s:?})"); }
        Some(p)
    }

    /// What happened at the branch point (side features) and during stacking.
    #[derive(Clone, Default)]
    pub struct BranchInfo { pub nfork_swaps: u32, pub mode_now: u8, pub stop_f: Vec<f32>, pub t: u32, pub f: Vec<f32>, pub stack_pieces: u32, pub fuel_reached: i32, pub stack_end_t: u32, pub stop_reason: u8, pub cand: Vec<(u32, u32)>, pub ofc: f32, pub xf: Vec<f32>,
        /// V3_FIRE flatten phase: the stacker's (bumpiness, bumpiness_sq, st_balance) before it was switched to flattening
        pub flat_save: Option<(i32, i32, i32)>,
        /// every V3_PLAN stacking decision: (decision index, time, abort features); stacks started, stacks aborted
        pub sdec: Vec<(u32, u32, Vec<f32>)>, pub starts: u32, pub aborts: u32,
        /// time the last REN ended and its length
        pub ren_end_t: u32, pub ren_end_max: i32,
        /// start candidates judged by the predictor: (decision, time, start-veto features); starts vetoed
        pub cand_x: Vec<(u32, u32, Vec<f32>)>, pub vetoes: u32,
        /// nodes the last stepped Stack decision searched (written by `stack_step_finish`)
        pub stack_nodes: u32,
        /// measurement: per mode (normal, stack, ren, done) of the move that made it: [attack, own-side cancel, sent];
        /// the counters of `me` at the last decision (the last move of a game is not counted)
        pub atk_mode: [[u32; 3]; 4], pub acct_snap: Option<(u32, u32, u32)>,
        /// true when the last timed decision consumed a specialized background pre-search
        pub bg_hit_last: bool,
        /// V3_PACE per-mode counters (`normal`, `stack`, `ren`, `done` as indexed by
        /// [`Mode` as usize]): [decisions, background hits, pre-searched nodes (all), effective
        /// nodes (all), pre-searched nodes (hits), effective nodes (hits)]. Filled only by the
        /// paced driver, so it stays all-zero on the bit-identical path.
        pub pace: [[u64; 6]; 4],
        /// Candidate-path override telemetry: `ov[rule_mode][chosen_mode]` counts decisions where the
        /// chooser picked a candidate whose mode differs from the production rule's. Mode indices are
        /// `CandMode` (0=Normal, 1=StartStack, 2=Stack, 3=Fire, 4=Ren, 5=Abort, 6=Pc). All zero on the
        /// production path (no chooser -> `choose_with_candidates` is never called).
        pub ov: [[u32; 7]; 7] }

    /// Plays `normal`; from decision `at` on (if Some) it stacks with `stack` until the 4-wide fuel reaches
    /// `target` rows, the stack gets too high, or `max_pieces` were stacked; then `normal` again.
    /// ridge model for the start decision: (mean, std, weight, bias), loaded once from V3_TMODEL
    /// Opponent attack forecast: lines the opponent is expected to send us (after cancelling the garbage we already
    /// sent them) over its next `k` pieces. The opponent is played forward by a small search (V3_OSIM_SPEC, default
    /// own2 with the tuned theta) from its real board, hold and preview; unknown pieces come from its 7-bag.
    /// Mean over `samples` continuations.
    /// Timed opponent-attack forecast: one search on the opponent's position with the opponent's own weights
    /// (`spec`, e.g. "5#theta=...;ren=20;pc=0" = 5k nodes), then its best line over the known pieces (current +
    /// preview + hold) is played out with the real timing: each move takes its input time, a clearing move adds the
    /// 750 ms clear delay, and whatever it sends (after cancelling its own incoming) confirms on our side 1000 ms after
    /// the lock. Returns (confirm_at_ms, lines) events with confirm_at <= now + horizon_ms. Deterministic per position.
    #[derive(Clone)]
    pub struct OppFc { pub nodes: usize, pub w: v3core::cceval::StdW, key: Option<u64>, last: Vec<(u32, u32)>, last_g: Vec<(u32, u32)> }
    impl OppFc {
        pub fn new(spec: &str) -> OppFc { let b = crate::make_own(spec); OppFc { nodes: b.nodes, w: b.w.clone(), key: None, last: Vec::new(), last_g: Vec::new() } }
        /// Opponent position key: the opponent's board, current, queue, hold, b2b, ren, pieces, ready/last lock and
        /// current bag. Deliberately no incoming garbage: the search (PV and gross attack) does not depend on it;
        /// `forecast` derives the net lines from `last_g` and the current incoming count.
        fn key(&self, v: &View) -> u64 {
            let o = v.opp;
            let bag = v3core::ccsearch::root_from_view(&View { me: o, opp: v.me, now: v.now }).bag;
            let mut k = (o.pieces as u64) ^ (o.ready_at as u64) << 32 ^ (o.current as u64) << 60;
            k ^= (o.b2b as u64) << 13 ^ ((o.ren + 2) as u64) << 15 ^ (bag as u64) << 24 ^ (o.last_lock as u64).rotate_left(41);
            for r in o.board.rows.iter() { k = k.rotate_left(5) ^ *r as u64; }
            for q in o.queue.iter().chain(o.hold.iter()) { k = k.rotate_left(3) ^ (*q as u64 + 1); }
            k
        }
        /// Run the search for this opponent position if the cache is stale (one search per position, also
        /// shared between `forecast` and `forecast_gross`).
        fn ensure(&mut self, v: &View) {
            let key = self.key(v);
            if self.key == Some(key) { return; }
            let o = v.opp;
            FC_SEARCHES.with(|c| c.set(c.get() + 1));
            let ov = View { me: o, opp: v.me, now: v.now };
            let mut root = v3core::ccsearch::root_from_view(&ov);
            // the search result is a property of the opponent's position only (the search does not read inc)
            root.inc = 0;
            let seed = (o.pieces as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (o.board.rows.iter().fold(0u64, |a, r| a.rotate_left(7) ^ *r as u64));
            let mut s = v3core::ccsearch::CcSearch::new_with_cap(root.clone(), self.w.clone(), seed, self.nodes.min(1 << 16));
            let mut fails = 0;
            while s.node_count() < self.nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
            let mut sb = root;
            // a clearing lock leaves ready_at stale until its 750 ms delay ends
            let mut t = if o.ren >= 0 { o.ready_at.max(o.last_lock + v3core::rules::rules().line_clear_ms) } else { o.ready_at };
            let t_end = t + 8000;
            let mut evg = Vec::new();
            for m in s.pv_moves() {
                let t_lock = t + m.time_ms;
                if t_lock + v3core::rules::rules().garbage_grace_ms > t_end { break; }
                let (lines, atk, _, _) = v3core::ccsearch::advance(&mut sb, &m);
                if atk > 0 { evg.push((t_lock, atk)); }
                t = t_lock + if lines > 0 { v3core::rules::rules().line_clear_ms } else { 0 };
            }
            self.key = Some(key); self.last.clear(); self.last_g = evg;
        }
        /// Net forecast lines: the cached gross attacks, each reduced by the incoming garbage the opponent has
        /// now (earliest attack cancels it first), cut at the opponent's lock time + grace, in (confirm_at_ms, lines).
        pub fn forecast(&mut self, v: &View, horizon_ms: u32) -> Vec<(u32, u32)> {
            self.ensure(v);
            let grace = v3core::rules::rules().garbage_grace_ms;
            let mut left = v.opp.total_incoming();
            let OppFc { last_g, last, .. } = self;
            last.clear();
            for &(t_lock, atk) in last_g.iter() {
                let c = atk.min(left);
                left -= c;
                let sent = atk - c;
                if sent > 0 { last.push((t_lock + grace, sent)); }
            }
            // the cached line is independent of `now` (cut at a fixed time after the opponent's next move), so a fork
            // that hits the cache gets exactly what a fresh computation would give
            last.iter().copied().filter(|e| e.0 > v.now && e.0 <= v.now + horizon_ms).collect()
        }
        /// The same forecast line as `forecast`, as (opponent lock time, gross attack) with now <= t <= now + horizon_ms
        /// (gross: before the opponent cancels anything; what could cancel garbage we send).
        pub fn forecast_gross(&mut self, v: &View, horizon_ms: u32) -> Vec<(u32, u32)> {
            self.ensure(v);
            self.last_g.iter().copied().filter(|e| e.0 >= v.now && e.0 <= v.now + horizon_ms).collect()
        }
    }

    /// Number of actual opponent-forecast searches (`CcSearch` builds) since the last reset (diagnostics).
    // per thread, like the cache itself (a game runs on one thread; parallel tests do not mix their counts)
    thread_local! { pub static FC_SEARCHES: std::cell::Cell<u64> = std::cell::Cell::new(0); }
    pub fn fc_searches() -> u64 { FC_SEARCHES.with(|c| c.get()) }
    pub fn fc_searches_reset() { FC_SEARCHES.with(|c| c.set(0)); }

    /// V3_PLAN parameters ("k=v;..." in V3_PLANW; defaults below).
    #[derive(Clone, Debug)]
    pub struct PlanW { pub fc_scale: f32, pub knee: i32, pub cap: i32, pub w_overcap: i32, pub hcx_unk: i32, pub step_risk: i32,
                       pub fire_hcx: i32, pub fire_unk: i32, pub fire_hollow: i32, pub fire_danger: i32, pub vuln_ms: i32, pub fc_nodes: i32, pub fc: i32, pub min_hf: i32 }
    pub fn plan_w() -> &'static PlanW {
        static W: std::sync::OnceLock<PlanW> = std::sync::OnceLock::new();
        W.get_or_init(|| {
            let mut w = PlanW { fc_scale: 1.0, knee: 14, cap: 18, w_overcap: -120, hcx_unk: -35, step_risk: -25,
                                fire_hcx: -700, fire_unk: -100, fire_hollow: -1200, fire_danger: -250, vuln_ms: 1800, fc_nodes: 5, fc: 1, min_hf: 6 };
            if let Ok(t) = v3core::cfg::var("V3_PLANW") {
                for kv in t.split(';').filter(|x| !x.trim().is_empty()) {
                    let (k, x) = kv.split_once('=').unwrap_or_else(|| panic!("V3_PLANW: bad entry {kv}"));
                    let x: f32 = x.trim().parse().unwrap_or_else(|_| panic!("V3_PLANW: bad value {kv}"));
                    let r = x.round() as i32;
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
        // one slot = our operation time per piece; clears are added by clear_slots (WAIT-THEORY 4.3: the old slot had
        // the clear delay in it too, so a clearing piece counted it twice)
        let slot = if me.last_base_ms.is_empty() { 250.0 } else { (me.last_base_ms.iter().sum::<u32>() as f32 / me.last_base_ms.len() as f32).clamp(150.0, 400.0) };
        let ply = |t: u32| (((t.saturating_sub(v.now)) as f32 / slot).ceil() as i32).clamp(1, 60) as u8;
        let mut ev: Vec<(u8, u32)> = Vec::new();
        if me.pending > 0 { ev.push((1, me.pending)); }
        for g in &me.incoming { ev.push((ply(g.confirm_at), g.lines)); }
        if pw.fc != 0 {
            let f = FC.with(|c| {
                let mut c = c.borrow_mut();
                // V3_FC_THETA: the opponent weights (a path, or an inline JSON array where there is no file system)
                let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| include_str!("../../runs/tune5/theta_snap_0850.json").into());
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
            let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| include_str!("../../runs/tune5/theta_snap_0850.json").into());
            let fc = c.get_or_insert_with(|| OppFc::new(&format!("{}#theta={th};ren=20;pc=0", pw.fc_nodes)));
            fc.forecast_gross(v, horizon_ms)
        })
    }
    /// The opponent's net forecast (confirm_at, lines after cancels) from the same shared cache as
    /// `forecast_gross_cached`, cut to `now .. now + horizon_ms`.
    pub fn forecast_net_cached(v: &View, horizon_ms: u32) -> Vec<(u32, u32)> {
        let pw = plan_w();
        FC.with(|c| {
            let mut c = c.borrow_mut();
            let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| include_str!("../../runs/tune5/theta_snap_0850.json").into());
            let fc = c.get_or_insert_with(|| OppFc::new(&format!("{}#theta={th};ren=20;pc=0", pw.fc_nodes)));
            fc.forecast(v, horizon_ms)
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
        // slot: operation time only, clear_slots adds the clears (as in build_plan); vuln_slots keeps the opponent's
        // real time per piece (its next lock comes after its clear delay)
        let slot = if me.last_base_ms.is_empty() { 250.0 } else { (me.last_base_ms.iter().sum::<u32>() as f32 / me.last_base_ms.len() as f32).clamp(150.0, 400.0) };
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
            let th = v3core::cfg::var("V3_FC_THETA").unwrap_or_else(|_| include_str!("../../runs/tune5/theta_snap_0850.json").into());
            let fc = c.get_or_insert_with(|| OppFc::new(&format!("{}#theta={th};ren=20;pc=0", pw.fc_nodes)));
            let g = fc.forecast_gross(v, 4000);
            let f = if cx_fc { fc.forecast(v, 2500) } else { Vec::new() };
            (g, f)
        });
        for (t, l) in f { let l = (l as f32 * pw.fc_scale).round() as u32; if l > 0 { ev.push((ply(t), l)); } }
        let mut left = v.opp.total_incoming();
        let mut opp: Vec<(u8, u32)> = Vec::new();
        for (t, l) in g { let c = l.min(left); left -= c; if l > c { opp.push((ply(t), l - c)); } }
        v3core::ccsearch::CancelPlan { ev: merge(ev), opp: merge(opp), clear_slots: (v3core::rules::rules().line_clear_ms as f32 / slot).round() as u8,
            vuln_slots: ((v3core::rules::rules().garbage_grace_ms as f32 + avg(v.opp)) / slot).round() as u8 }
    }

    /// Shift a CancelPlan by `slots` of our locks: event plies move earlier by `slots`; events due within
    /// those slots are dropped (they have already risen / been cancelled in the position being evaluated).
    pub fn shift_cancel_plan(cp: &v3core::ccsearch::CancelPlan, slots: u8) -> v3core::ccsearch::CancelPlan {
        let sh = |ev: &[(u8, u8)]| ev.iter().filter_map(|&(p, l)| if p > slots { Some((p - slots, l)) } else { None }).collect::<Vec<_>>();
        v3core::ccsearch::CancelPlan { ev: sh(&cp.ev), opp: sh(&cp.opp), clear_slots: cp.clear_slots, vuln_slots: cp.vuln_slots }
    }

    /// Garbage schedule for evaluating a position `elapsed_slots` of our locks after `v` (0 = now, the same
    /// schedule as `build_cancel_plan(v)`): the schedule built at `v`, shifted earlier by `elapsed_slots`.
    pub fn build_cancel_plan_at(v: &View, elapsed_slots: u8) -> v3core::ccsearch::CancelPlan {
        let cp = build_cancel_plan(v);
        if elapsed_slots == 0 { cp } else { shift_cancel_plan(&cp, elapsed_slots) }
    }

    /// The opponent-forecast search weights (V3_OSIM_SPEC, default `own2` with the tuned theta).
    /// The opponent of the V3_SURV=2 / V3_NFORK game forks: V3_SURV_SPEC (PC search off), V3_SURV_NODES (1000) per move.
    fn surv_opp_bot() -> v3core::ccsearch::CcStyleBot {
        static OPP: std::sync::OnceLock<v3core::ccsearch::CcStyleBot> = std::sync::OnceLock::new();
        OPP.get_or_init(|| {
            let sp = v3core::cfg::var("V3_SURV_SPEC").unwrap_or("2#theta=runs/tune5/theta_snap_0850.json;pc=0".into());
            let mut b = crate::make_own(&sp); b.w.perfect_clear = 0;
            b.nodes = v3core::cfg::var("V3_SURV_NODES").ok().and_then(|x| x.parse().ok()).unwrap_or(1000);
            b
        }).clone()
    }

    fn opp_forecast_weights() -> (usize, v3core::cceval::StdW) {
        static W: std::sync::OnceLock<(usize, v3core::cceval::StdW)> = std::sync::OnceLock::new();
        W.get_or_init(|| {
            let spec = v3core::cfg::var("V3_OSIM_SPEC").unwrap_or("2#theta=runs/tune5/theta_snap_0850.json".into());
            let b = crate::make_own(&spec); (b.nodes, b.w.clone())
        }).clone()
    }

    /// One sample of [`opp_forecast`], restartable at an arbitrary RNG position.
    ///
    /// The only state carried from sample to sample in `opp_forecast` is the `Rng` (each sample
    /// starts from a fresh clone of the root and of `root.bag`). `skip_rng_draws` pre-consumes that
    /// many `rng.next_u64()` calls, so `(sample 0, skip 0)` and `(sample 1, skip = draws of sample 0)`
    /// reproduce the samples of a single `opp_forecast` run exactly.
    ///
    /// Returns `(sent, rng_calls_made_in_this_sample)`.
    pub fn opp_forecast_sample_at(v: &View, k: usize, seed: u64, smp: usize, skip_rng_draws: u32) -> (u32, u32) {
        let (nodes, w) = opp_forecast_weights();
        let ov = View { me: v.opp, opp: v.me, now: v.now };
        let root = v3core::ccsearch::root_from_view(&ov);
        let mut rng = v3core::game::Rng::new(seed);
        for _ in 0..skip_rng_draws { rng.next_u64(); }
        let mut sb = root.clone();
        let mut bag = sb.bag;
        let mut sent = 0u32;
        let mut draws = 0u32;
        for i in 0..k {
            while sb.queue.len() < 7 {
                if bag == 0 { bag = 127; }
                let opts: Vec<u8> = (0..7u8).filter(|b| bag >> b & 1 == 1).collect();
                let b = opts[(rng.next_u64() % opts.len() as u64) as usize];
                draws += 1;
                bag &= !(1 << b);
                sb.queue.push(v3core::piece::Piece::from_index(b as usize));
            }
            let mut s = v3core::ccsearch::CcSearch::new_with_cap(sb.clone(), w.clone(), seed ^ (smp * 977 + i) as u64, nodes.min(1 << 16));
            let mut fails = 0;
            while s.node_count() < nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
            let c = s.candidates();
            let Some(m) = c.first().map(|c| c.0) else { break };
            let before = sb.inc;
            let (_, atk, _, _) = v3core::ccsearch::advance(&mut sb, &m);
            sent += atk.saturating_sub(before - sb.inc);
        }
        (sent, draws)
    }

    /// One sample of [`opp_forecast`] identified by index; the RNG is advanced through the earlier
    /// samples exactly as the sequential implementation would (used by tests and single-thread tools).
    pub fn opp_forecast_sample(v: &View, k: usize, samples: usize, seed: u64, sample_idx: usize) -> u32 {
        let mut skip = 0u32;
        for smp in 0..sample_idx.min(samples) { skip += opp_forecast_sample_at(v, k, seed, smp, skip).1; }
        opp_forecast_sample_at(v, k, seed, sample_idx, skip).0
    }

    /// How many pieces `opp_forecast` draws for one sample when every step plays and no hold-from-empty
    /// pops a second piece. The true count is verified by `opp_forecast_sample_at` (it returns the
    /// actual draws); the caller re-runs sample 1 when the guess was wrong.
    pub fn opp_forecast_guess_draws(v: &View, k: usize) -> u32 {
        // root queue = current + preview; each step pops one piece, and from the moment the queue has
        // 6 pieces the `while queue.len() < 7` loop draws exactly one piece per step. When the
        // opponent's hold slot is empty (e.g. opening board), the first hold pops one extra piece.
        let q0 = 1 + v.opp.queue.len();
        let hold_extra = if v.opp.hold.is_none() { 1 } else { 0 };
        let n = k as i64 + 6 - q0 as i64 + hold_extra;
        n.max(0) as u32
    }

    /// The multi-sample value from two already-computed samples: the exact `sum(sent) / samples`
    /// of [`opp_forecast`] for `samples = 2` (the only sample count the Normal path uses).
    pub fn opp_forecast_pair(sent0: u32, sent1: u32) -> f32 {
        ((sent0 as f32) + (sent1 as f32)) / 2.0
    }

    /// The sequential implementation (kept as the reference every split path is checked against).
    pub fn opp_forecast(v: &View, k: usize, samples: usize, seed: u64) -> f32 {
        let mut tot = 0.0f32;
        let mut skip = 0u32;
        for smp in 0..samples {
            let (sent, draws) = opp_forecast_sample_at(v, k, seed, smp, skip);
            skip += draws;
            tot += sent as f32;
        }
        tot / samples.max(1) as f32
    }

    fn tmodel() -> Option<&'static (Vec<f32>, Vec<f32>, Vec<f32>, f32)> {
        static M: std::sync::OnceLock<Option<(Vec<f32>, Vec<f32>, Vec<f32>, f32)>> = std::sync::OnceLock::new();
        M.get_or_init(|| {
            let p = v3core::cfg::var("V3_TMODEL").ok()?;
            let t = std::fs::read_to_string(p).ok()?;
            let l: Vec<Vec<f32>> = t.lines().map(|l| l.split_whitespace().filter_map(|x| x.parse().ok()).collect()).collect();
            Some((l[0].clone(), l[1].clone(), l[2].clone(), l[3][0]))
        }).as_ref()
    }
    /// REN-start predictor (V3_PRED = text file from train/export_pred.py): MLP over [t s, n, xf(8), side features];
    /// returns 12 * (p_win - p_loss) of "start the stack now" (futures of V3_OWIN after the decision).
    pub struct PredModel { pub n_in: usize, pub keep: Vec<usize>, pub mu: Vec<f32>, pub sd: Vec<f32>, pub layers: Vec<(usize, usize, Vec<f32>, Vec<f32>)> }
    impl PredModel {
        /// `V3_PRED=inline:<file text>` carries the model itself (wasm has no file system).
        pub fn load(path: &str) -> PredModel {
            let t = match path.strip_prefix("inline:") { Some(x) => x.to_string(), None => std::fs::read_to_string(path).unwrap_or_else(|e| panic!("V3_PRED {path}: {e}")) };
            let mut l = t.lines();
            let mut nums = |l: Option<&str>| -> Vec<f32> { l.unwrap().split_whitespace().map(|x| x.parse().unwrap()).collect() };
            let n_in = nums(l.next())[0] as usize;
            let keep: Vec<usize> = nums(l.next()).iter().map(|&x| x as usize).collect();
            let (mu, sd) = (nums(l.next()), nums(l.next()));
            let mut layers = Vec::new();
            while let Some(h) = l.next() {
                if h.trim().is_empty() { continue; }
                let d: Vec<usize> = h.split_whitespace().map(|x| x.parse().unwrap()).collect();
                let (w, b) = (nums(l.next()), nums(l.next()));
                assert!(w.len() == d[0] * d[1] && b.len() == d[0]);
                layers.push((d[0], d[1], w, b));
            }
            PredModel { n_in, keep, mu, sd, layers }
        }
        /// softmax(win, loss, draw) of the raw input -> 12 * (p_win - p_loss)
        pub fn predict(&self, raw: &[f32]) -> f32 {
            assert_eq!(raw.len(), self.n_in, "V3_PRED input size");
            let mut x: Vec<f32> = self.keep.iter().enumerate().map(|(j, &i)| (raw[i] - self.mu[j]) / self.sd[j]).collect();
            for (li, (o, n, w, b)) in self.layers.iter().enumerate() {
                let mut y = b.clone();
                for r in 0..*o { for c in 0..*n { y[r] += w[r * n + c] * x[c]; } }
                if li + 1 < self.layers.len() { for v in y.iter_mut() { *v = v.max(0.0); } }
                x = y;
            }
            let m = x.iter().cloned().fold(f32::MIN, f32::max);
            let e: Vec<f32> = x.iter().map(|v| (v - m).exp()).collect();
            let z: f32 = e.iter().sum();
            12.0 * (e[0] - e[1]) / z
        }
    }
    /// V3_ABORT: abort model (same format as V3_PRED, input = Switch::abort_feats); abort when its output >= V3_ABORT_THR
    pub fn abort_model() -> Option<&'static PredModel> {
        static M: std::sync::OnceLock<Option<PredModel>> = std::sync::OnceLock::new();
        M.get_or_init(|| v3core::cfg::var("V3_ABORT").ok().map(|p| PredModel::load(&p))).as_ref()
    }
    /// V3_SVETO: start-veto model (PredModel format, input = start-veto features, see Switch candidate block)
    pub fn sveto_model() -> Option<&'static PredModel> {
        static M: std::sync::OnceLock<Option<PredModel>> = std::sync::OnceLock::new();
        M.get_or_init(|| v3core::cfg::var("V3_SVETO").ok().map(|p| PredModel::load(&p))).as_ref()
    }
    pub fn pred_model() -> Option<&'static PredModel> {
        static M: std::sync::OnceLock<Option<PredModel>> = std::sync::OnceLock::new();
        M.get_or_init(|| v3core::cfg::var("V3_PRED").ok().map(|p| PredModel::load(&p))).as_ref()
    }
    /// Is the pre-searched Stack plan still the one this decision would use? The schedule `ev` must
    /// match exactly (the garbage rise is what the stop value is about). The slot-derived fields
    /// (`clear_slots`, `vuln_slots`) only matter when an event exists, so an empty schedule is
    /// accepted even if the average piece time (and with it the slot length) moved a little.
    fn plan_compatible(a: &StackPlan, b: &StackPlan) -> bool {
        a.ev == b.ev
            && a.well == b.well && a.knee == b.knee && a.cap == b.cap && a.w_overcap == b.w_overcap
            && a.hcx_unk == b.hcx_unk && a.step_risk == b.step_risk && a.fire == b.fire
            && a.fire_hcx == b.fire_hcx && a.fire_unk == b.fire_unk && a.fire_hollow == b.fire_hollow
            && a.fire_danger == b.fire_danger && a.min_hf == b.min_hf
            && (a.ev.is_empty() || (a.clear_slots == b.clear_slots && a.vuln_slots == b.vuln_slots))
    }

    /// Pre-searched Stack tree for the *next* decision (`bg_stack`): the search object, the weights
    /// it scores with (including the post-move root shape terms) and the garbage plan it knows.
    pub struct BgStack { pub s: CcSearch, pub w: v3core::cceval::StdW, pub plan: StackPlan, pub well: i32 }

    /// Lightweight recipe captured at the end of a timed Stack decision, so the background worker
    /// can lazily build the `BgStack` search during the animation window (zero cost in the reply).
    #[derive(Clone)]
    pub struct BgStackSeed { pub root: v3core::ccsearch::SB, pub w: v3core::cceval::StdW, pub plan: StackPlan, pub well: i32, pub seed: u64 }

    pub struct Switch {
        pub normal: Box<dyn Bot>, pub stack: CcStyleBot, pub renner: CcStyleBot, pub ren_started: bool, pub ren_wait: u32, pub restarts: u32, pub e_max: f32, pub last_end: u32, pub force_stop: Option<u32>, pub at: Option<u32>, pub target: i32,
        /// enforce the fuel-row `target` stop even under `V3_PLAN=1` (used only by `pool:openren`; default false)
        pub enforce_target: bool, pub max_pieces: u32, pub max_h: i32, pub max_h0: i32,
        pub mode: Mode, pub n: u32, pub info: Arc<Mutex<BranchInfo>>, pub gseed: u64, pub rmax: i32, pub fuel0: i32, pub sp: u32, pub force: Vec<u32>,
        /// abort the stack (hand the game to the normal bot) at these decisions; V3_PRED_THR override for this game
        pub abort_at: Vec<u32>, pub pred_thr: Option<f32>,
        /// decisions at which a stack start is forbidden (paired start data: "skip this candidate")
        pub skip_at: Vec<u32>,
        /// Thinking ahead (timed + background path only; all None on the untimed path):
        /// pre-rerooted Normal tree of the next turn, pre-searched Stack tree, and the recipe the
        /// background loop builds the Stack tree from.
        pub bg_next: Option<CcSearch>, pub bg_stack: Option<BgStack>, pub last_stack_seed_plan: Option<BgStackSeed>,
        /// cancel-dodge mode of the Normal bot (its StdW cx_* weights set): build a CancelPlan every Normal decision
        pub cx_on: bool,
        /// the cancel-dodge value terms (cx_own / cx_reach / cx_wait / cx_ocan) are on (not rise only)
        pub cx_terms: bool,
        /// (time, opponent attack_total) of recent decisions: the opponent's attack rate for V3_SURV
        pub oatt: Vec<(u32, u32)>,
        /// V3_SURV opponent timeline cache: (opponent position key, horizon end, per-sample (confirm_at, lines) events)
        pub otl: Option<(u64, u32, Vec<Vec<(u32, u32, u32)>>)>,
        /// V3_SURV=2 game fork: stacking moves left before the forced fire (-1 = not a fork); the fork never runs the survival check itself
        pub surv_left: i32, pub quiet: bool, pub surv_off: bool,
        /// replaces the rule answers at the mode decisions (None = the rules; see `ModeChooser`)
        pub chooser: Option<Box<dyn ModeChooser>>,
        /// WAIT-THEORY 8: at a wake, the reachable set R (`movegen::place_key`, hold) the candidate searches are
        /// restricted to (None at a normal turn)
        pub wake_allow: Option<Vec<(u64, bool)>>,
        /// at a wake: the wake and R with the earliest lock times
        pub wake_ctx: Option<(v3core::game::WakeInfo, Vec<((u64, bool), u32)>)>,
        /// the wait plan of the candidate the chooser just picked (taken by `choose_action`)
        pub picked_wait: Option<v3core::game::WaitPlan>,
        /// the stepped Stack search of this decision (`stack_step_finish` with a chooser): the chooser's Stack branch
        /// uses this tree instead of searching again (browser: the search ran during the previous piece's inputs)
        pub pre_stack: Option<CcSearch>,
        /// (decision n, result) of the V3_SURV=2 fork `stack_step_begin` ran: the chooser's Stack branch on the same
        /// decision reuses it (`surv_fork` is a pure function of the view) instead of forking the game again
        pub surv_pre: Option<(u32, i32)>,
        /// V3_SURV_BG=1 (browser): the V3_SURV=2 fork of the NEXT decision, run between moves (during the inputs of
        /// the previous piece) on the predicted position; `stack_step_begin` uses it when our side matches
        pub surv_bg: Option<SurvBg>,
        /// true when the last `stack_step_begin` used the precomputed `surv_bg` fork
        pub surv_bg_hit: bool,
        /// why the last `stack_step_begin` could not use `surv_bg` (bits: 1 none kept, 2 fork not run yet,
        /// 8 board, 16 current, 32 hold, 64 garbage, 128 pending, 256 queue); 0 = used or no fork needed
        pub surv_bg_miss: u32,
    }
    /// The next decision's survival fork, precomputed between moves (see `Switch::surv_bg`). `me` is our state after
    /// the committed move (the next piece's reveal not yet known), `opp` the opponent as it was at our decision.
    #[derive(Clone)]
    pub struct SurvBg { pub me: v3core::game::PlayerState, pub opp: v3core::game::PlayerState, pub now: u32, pub result: Option<i32> }
    impl Bot for Switch {
        fn name(&self) -> String { format!("switch({})", self.normal.name()) }
        /// A fork gets its own BranchInfo (a copy of the current one).
        fn box_clone(&self) -> Box<dyn Bot> { Box::new(self.fork()) }
        fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> { Some(self) }
        fn reset(&mut self) { self.normal.reset(); self.stack.reset(); self.renner.reset(); self.mode = Mode::Normal; self.n = 0; self.ren_started = false; self.ren_wait = 0; self.restarts = 0; self.e_max = 0.0; self.last_end = 0; self.sp = 0; self.oatt.clear(); self.otl = None; self.clear_bg(); }
        fn seed_game(&mut self, s: u64) { self.gseed = s; self.normal.seed_game(s); self.stack.seed_game(s ^ 0x5151); self.renner.seed_game(s ^ 0x7373); self.clear_bg(); }
        fn choose_action(&mut self, v: &View) -> Option<v3core::game::Action> {
            self.picked_wait = None;
            let m = self.choose(v)?;
            Some(match self.picked_wait.take() {
                Some(p) if p.mv == m => v3core::game::Action::Wait(p),
                _ => v3core::game::Action::Lock { mv: m, lt: v.now + m.time_ms, base_time_ms: m.time_ms },
            })
        }
        fn on_wake(&mut self, v: &View, w: &v3core::game::WakeInfo) -> v3core::game::Action { self.wake_action(v, w) }
        fn choose(&mut self, v: &View) -> Option<Move> {
            if self.oatt.last().map_or(true, |l| l.0 != v.now) { self.oatt.push((v.now, v.opp.attack_total)); }
            if v3core::cfg::var("V3_SURV_DBG").is_ok() { eprintln!("SURVOBS now {} opp_pieces {} opp_atk {} opp_sent {} last_lock {}", v.now, v.opp.pieces, v.opp.attack_total, v.opp.sent, v.opp.last_lock); }
            self.oatt.retain(|l| l.0 + 20000 >= v.now);
            {
                let me = v.me;
                let now = (me.attack_total, me.cx_pend + me.cx_inc, me.sent);
                let mut i = self.info.lock().unwrap();
                if let Some(s0) = i.acct_snap {
                    let m = (i.mode_now as usize).min(3);
                    i.atk_mode[m][0] += now.0 - s0.0; i.atk_mode[m][1] += now.1 - s0.1; i.atk_mode[m][2] += now.2 - s0.2;
                }
                i.acct_snap = Some(now);
            }
            // Opt-in deterministic emulation of the browser worker's timed+background path
            // (V3_PACE="bg=N,fg=M"). Unset -> the original path, bit-identical to the production build.
            if let Some(p) = pace_cfg() {
                let m = self.choose_paced(v, p);
                self.record_mode();
                return m;
            }
            let m = self.choose_impl(v, None, None);
            self.record_mode();
            m
        }
    }
    impl Switch {
        pub fn fork(&self) -> Switch {
            Switch { normal: self.normal.box_clone(), stack: self.stack.clone(), renner: self.renner.clone(), ren_started: self.ren_started, ren_wait: self.ren_wait,
                     restarts: self.restarts, e_max: self.e_max, last_end: self.last_end, force_stop: self.force_stop, at: self.at, target: self.target, enforce_target: self.enforce_target,
                     max_pieces: self.max_pieces, max_h: self.max_h, max_h0: self.max_h0, mode: self.mode, n: self.n, info: Arc::new(Mutex::new(self.info.lock().unwrap().clone())),
                     gseed: self.gseed, rmax: self.rmax, fuel0: self.fuel0, sp: self.sp, force: self.force.clone(), abort_at: self.abort_at.clone(), pred_thr: self.pred_thr, skip_at: self.skip_at.clone(),
                     // background pre-searches are per-instance work in progress, never shared
                     bg_next: None, bg_stack: None, last_stack_seed_plan: None, cx_on: self.cx_on, cx_terms: self.cx_terms, oatt: self.oatt.clone(), otl: self.otl.clone(), surv_left: self.surv_left, surv_off: self.surv_off, quiet: true, chooser: self.chooser.as_ref().map(|c| c.box_clone()), wake_allow: None, wake_ctx: None, picked_wait: None, pre_stack: None, surv_pre: None, surv_bg: None, surv_bg_hit: false, surv_bg_miss: 0 }
        }
        /// Real position tools for the chooser net, with a precomputed PC plan (`pc` = None when no perfect clear
        /// was found / planned at this decision).
        pub fn encode_tools_with_pc(&self, v: &View, wake: v3core::encode::WakeFeat, pc: Option<&crate::pc::PcPlan>) -> v3core::encode::Tools {
            let fc_net = forecast_net_cached(v, 2500);
            let fc_lines: f32 = fc_net.iter().map(|&(_, l)| l as f32).sum();
            let my_ms = if v.me.last_base_ms.is_empty() { 250 } else { v.me.last_base_ms.iter().sum::<u32>() / v.me.last_base_ms.len() as u32 };
            let early_cut = v.now.saturating_add(my_ms);
            let fc_early: f32 = fc_net.iter().filter(|&&(t, _)| t <= early_cut).map(|&(_, l)| l as f32).sum();
            let (ren_vis, ren_exp, opp_burst) = v3core::encode::ren_tools_full(v.me, v.opp);
            let (pc_ok, pc_pieces) = match pc { Some(p) => (true, p.pieces as f32), None => (false, 0.0) };
            let mode = match self.mode { Mode::Normal | Mode::Done => 0, Mode::Stack => 1, Mode::Ren => 2 };
            let well = self.stack.w.st_well;
            let well1 = if self.mode != Mode::Normal && self.mode != Mode::Done && (0..10).contains(&well) { (well + 1) as u8 } else { 0 };
            v3core::encode::Tools { fc_lines, fc_early, opp_burst, ren_vis, ren_exp, pc_ok, pc_pieces,
                mode, stacked: self.sp as f32, well1, wake, ren_filled: true, ..Default::default() }
        }

        /// Real position tools for the chooser net (`pc::plan_now` supplies the PC fields).
        pub fn encode_tools(&self, v: &View, wake: v3core::encode::WakeFeat) -> v3core::encode::Tools {
            let pc = crate::pc::plan_now(v.me, v.now);
            self.encode_tools_with_pc(v, wake, pc.as_ref())
        }

        /// V3_SURV opponent timeline: the opponent is played on from its real board, hold and preview (unknown pieces
        /// from its 7-bag, V3_SURV_SAMPLES continuations, V3_SURV_NODES per move with the opponent-forecast weights) at
        /// its own speed: each move takes the rule time of its inputs scaled by the opponent's measured speed (its
        /// recent piece times against the rule times of the same number of simulated moves), a clearing move adds the
        /// 750 ms clear delay. Returns per sample every move as (lock time, lines cleared, lines sent after cancelling
        /// the garbage we had already sent it) up to `until`. Cached per position.
        pub fn opp_timeline(&mut self, v: &View, until: u32) -> Vec<Vec<(u32, u32, u32)>> {
            let o = v.opp;
            let key = {
                let mut k = (o.pieces as u64) ^ (o.total_incoming() as u64) << 20 ^ (o.ready_at as u64) << 32 ^ (o.current as u64) << 60;
                k ^= (o.b2b as u64) << 13 ^ ((o.ren + 2) as u64) << 15 ^ (o.last_lock as u64).rotate_left(41);
                for r in o.board.rows.iter() { k = k.rotate_left(5) ^ *r as u64; }
                for q in o.queue.iter().chain(o.hold.iter()) { k = k.rotate_left(3) ^ (*q as u64 + 1); }
                k
            };
            if let Some((k, u, ev)) = &self.otl { if *k == key && *u >= until { return ev.clone(); } }
            // V3_SURV_SPEC: the opponent's own spec for this simulation (default: the opponent-forecast weights with the
            // perfect-clear search off: in the learning phase the opponent is assumed never to take a PC)
            let w = match v3core::cfg::var("V3_SURV_SPEC") { Ok(sp) => crate::make_own(&sp).w.clone(), Err(_) => { let mut w = opp_forecast_weights().1; w.perfect_clear = 0; w } };
            let nodes: usize = v3core::cfg::var("V3_SURV_NODES").ok().and_then(|x| x.parse().ok()).unwrap_or(1000);
            let samples: usize = v3core::cfg::var("V3_SURV_SAMPLES").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
            let ov = View { me: o, opp: v.me, now: v.now };
            let root = v3core::ccsearch::root_from_view(&ov);
            let t0 = if o.ren >= 0 { o.ready_at.max(o.last_lock + v3core::rules::rules().line_clear_ms) } else { o.ready_at }.max(v.now);
            let seed = (o.pieces as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5u64;
            let mut out = Vec::new();
            for smp in 0..samples {
                let mut rng = v3core::game::Rng::new(seed ^ (smp as u64 * 0x1234_5678_9abc));
                let mut sb = root.clone();
                let mut bag = sb.bag;
                // first pass: the moves (rule times), then the time scale from the opponent's measured piece times
                let mut mv: Vec<(u32, u32, u32)> = Vec::new(); // (rule input time, lines, sent)
                let dbg = v3core::cfg::var("V3_SURV_DBG").is_ok();
                let mut raw: Vec<u32> = Vec::new();
                let mut tt = t0;
                for i in 0..200 {
                    while sb.queue.len() < 7 {
                        if bag == 0 { bag = 127; }
                        let opts: Vec<u8> = (0..7u8).filter(|b| bag >> b & 1 == 1).collect();
                        let b = opts[(rng.next_u64() % opts.len() as u64) as usize];
                        bag &= !(1 << b);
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
                // speed: the opponent's observed operation times against the mean rule input time of the simulated moves
                let obs = &o.last_base_ms;
                let scale = if obs.len() >= 3 && !mv.is_empty() {
                    let ob: f32 = obs.iter().map(|&x| x.max(50)).sum::<u32>() as f32 / obs.len() as f32;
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
        /// the garbage that has risen.
        /// Garbage: our pending/incoming at their confirm times plus the simulated opponent's attacks. Each REN step
        /// locks after our average piece time, sends REN_BONUS (cancelling our queued garbage oldest first), clears
        /// one row, and after the 750 ms clear delay every confirmed line rises.
        pub fn ren_survival_top(&mut self, v: &View, fuel: i32, delay_ms: u32, extra_h: i32, well: i32) -> i32 {
            let me = v.me;
            let hs = me.board.heights();
            let wfloor = v3core::features::well_floor(&me.board, well);
            let side_spawn: i32 = (3..=6).filter(|&c| c < well || c >= well + 4).map(|c| hs[c as usize] + extra_h).max().unwrap_or(0);
            let level = |k: i32| -> f32 { (side_spawn - k).max(wfloor + 1) as f32 };
            // every REN piece clears: operation time + clear delay (the old real-time average already had the delay in it)
            let piece_ms = if me.last_base_ms.is_empty() { 250 } else { me.last_base_ms.iter().sum::<u32>() / me.last_base_ms.len() as u32 };
            let until = v.now + delay_ms + fuel.max(0) as u32 * (piece_ms + v3core::rules::rules().line_clear_ms) + 500;
            let tl = self.opp_timeline(v, until);
            if v3core::cfg::var("V3_SURV_DBG").is_ok() { eprintln!("SURVTL now {} fuel {} delay {} top {} pend {} inc {:?} opp_ms {:?} tl {:?}", v.now, fuel, delay_ms, me.board.height_max(), me.pending, me.incoming.iter().map(|g| (g.confirm_at, g.lines)).collect::<Vec<_>>(), v.opp.last_pieces_ms, tl); }
            let grace = v3core::rules::rules().garbage_grace_ms;
            // V3_SURV_ASCALE: scale on the simulated opponent's sends (calibration against real games; default 1)
            let ascale: f32 = v3core::cfg::var("V3_SURV_ASCALE").ok().and_then(|x| x.parse().ok()).unwrap_or(1.0);
            let mut worst = i32::MIN;
            let mut tops: Vec<f32> = Vec::new();
            for evs in tl.iter() {
                // q: garbage on its way to us (confirm time, lines); credit: our attack sitting in the opponent's queue
                // (confirm time there, lines) — its sends cancel against it first, and once confirmed it rises on the
                // opponent's next non-clearing lock
                let mut q: Vec<(u32, f32)> = Vec::new();
                if me.pending > 0 { q.push((v.now, me.pending as f32)); }
                for g in &me.incoming { q.push((g.confirm_at, g.lines as f32)); }
                let mut credit: Vec<(u32, f32)> = Vec::new();
                let mut oi = 0usize;
                let mut opp_upto = |t: u32, q: &mut Vec<(u32, f32)>, credit: &mut Vec<(u32, f32)>, oi: &mut usize| {
                    while *oi < evs.len() && evs[*oi].0 <= t {
                        let (lock, lines, sent) = evs[*oi];
                        *oi += 1;
                        if lines == 0 { credit.retain(|c| c.0 > lock); continue; }
                        let mut a = sent as f32 * ascale;
                        for c in credit.iter_mut() { let x = a.min(c.1); c.1 -= x; a -= x; if a <= 0.0 { break; } }
                        credit.retain(|c| c.1 > 0.0);
                        if a > 0.0 { q.push((lock + grace, a)); }
                    }
                    q.sort_by_key(|g| g.0);
                };
                let rise = |q: &mut Vec<(u32, f32)>, t: u32| -> f32 { let r: f32 = q.iter().filter(|g| g.0 <= t).map(|g| g.1).sum(); q.retain(|g| g.0 > t); r };
                let mut t = v.now + delay_ms;
                opp_upto(t, &mut q, &mut credit, &mut oi);
                let mut risen = rise(&mut q, t);
                let mut max_top = level(0) + risen;
                for k in 0..fuel.max(0) {
                    t += piece_ms;
                    opp_upto(t, &mut q, &mut credit, &mut oi);
                    let mut a = v3core::rules::rules().ren_bonus_at(k as usize) as f32;
                    // our attack cancels garbage already on its way to us (sent before this lock), oldest first; the
                    // rest goes to the opponent's queue
                    for g in q.iter_mut() { if g.0 > t + grace { break; } let c = a.min(g.1); g.1 -= c; a -= c; if a <= 0.0 { break; } }
                    q.retain(|g| g.1 > 0.0);
                    if a > 0.0 { credit.push((t + grace, a)); }
                    t += v3core::rules::rules().line_clear_ms;
                    opp_upto(t, &mut q, &mut credit, &mut oi);
                    risen += rise(&mut q, t);
                    let top = level(k + 1) + risen;
                    if top > max_top { max_top = top; }
                }
                tops.push(max_top);
                worst = worst.max(max_top.ceil() as i32);
            }
            // V3_SURV_AGG=mean: the samples' mean instead of the worst
            if v3core::cfg::var("V3_SURV_AGG").map_or(false, |x| x == "mean") && !tops.is_empty() { return (tops.iter().sum::<f32>() / tops.len() as f32).ceil() as i32; }
            if worst == i32::MIN { level(0) as i32 } else { worst }
        }
        /// V3_NFORK=1: normal play checks its top V3_NFORK_K (3) root candidates by game forks: each candidate is
        /// played, then both players go on under the match rules for V3_NFORK_MS (6000) ms (unknown pieces from fresh
        /// 7-bags, V3_SURV_SAMPLES samples, opponent spec as in V3_SURV, our side the normal bot at V3_NFORK_NODES
        /// (3000) nodes per move, opponent V3_SURV_LEAD ms ahead). Danger = 99 if we die, else the highest
        /// spawn-area column (3..=6). The search's best move is kept unless its danger passes V3_NFORK_CAP (18);
        /// then the candidate with the least danger (ties: search order) is played. All forks run in parallel.
        fn nfork_pick(&mut self, v: &View, best: Option<Move>) -> Option<Move> {
            use v3core::game::{Bot, MatchConfig, MatchState, match_run};
            let best = best?;
            let k: usize = v3core::cfg::var("V3_NFORK_K").ok().and_then(|x| x.parse().ok()).unwrap_or(3);
            let horizon: u32 = v3core::cfg::var("V3_NFORK_MS").ok().and_then(|x| x.parse().ok()).unwrap_or(6000);
            let cap: i32 = v3core::cfg::var("V3_NFORK_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(18);
            let nodes: usize = v3core::cfg::var("V3_NFORK_NODES").ok().and_then(|x| x.parse().ok()).unwrap_or(3000);
            let samples: u64 = v3core::cfg::var("V3_SURV_SAMPLES").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
            let lead: u32 = v3core::cfg::var("V3_SURV_LEAD").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
            let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) else { return Some(best) };
            let mut cands: Vec<(Move, (i32, i32))> = match cc.keep.as_ref() { Some(b) => b.0.candidates().into_iter().map(|c| (c.0, (c.1, c.2))).collect(), None => Vec::new() };
            cands.sort_by(|a, b| b.1.cmp(&a.1));
            let mut list: Vec<Move> = vec![best];
            for c in cands { if list.len() >= k { break; } if c.0.pl != best.pl || c.0.hold != best.hold { list.push(c.0); } }
            let mut mybot = cc.clone(); mybot.nodes = nodes; mybot.keep = None;
            let opp = surv_opp_bot();
            struct MeN { first: Option<Move>, bot: CcStyleBot, top: i32 }
            impl Bot for MeN {
                fn name(&self) -> String { "nfork-me".into() }
                fn choose(&mut self, v: &View) -> Option<Move> {
                    let h = v.me.board.heights();
                    self.top = self.top.max((3..=6).map(|c| h[c]).max().unwrap_or(0));
                    if let Some(m) = self.first.take() { return Some(m); }
                    self.bot.choose(v)
                }
            }
            let jobs: Vec<(usize, u64)> = (0..list.len()).flat_map(|i| (0..samples).map(move |s| (i, s))).collect();
            let (a0, o0) = (v.me.attack_total as i32, v.opp.attack_total as i32);
            let res: Vec<(usize, i32, i32)> = std::thread::scope(|sc| {
                let hs: Vec<_> = jobs.iter().map(|&(i, smp)| {
                    let (m, mut b, o) = (list[i], mybot.clone(), opp.clone());
                    sc.spawn(move || {
                        let seed = (v.me.pieces as u64) << 20 ^ (v.opp.pieces as u64) << 40 ^ smp.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x77u64;
                        b.seed_game(seed ^ 0x55);
                        let mut me = v.me.clone(); me.ready_at = v.now;
                        let mut op = v.opp.clone();
                        if lead > 0 {
                            op.ready_at = op.ready_at.saturating_sub(lead).max(v.now.saturating_sub(lead));
                            op.last_lock = op.last_lock.saturating_sub(lead);
                            for g in me.incoming.iter_mut() { g.confirm_at = g.confirm_at.saturating_sub(lead); }
                        }
                        let mut rise_at = [None, None];
                        if op.ren >= 0 && op.last_lock + v3core::rules::rules().line_clear_ms > op.ready_at { rise_at[1] = Some((op.last_lock + v3core::rules::rules().line_clear_ms).max(v.now.saturating_sub(lead))); }
                        let mut ob: Box<dyn Bot> = Box::new(o); ob.seed_game(seed ^ 0x33);
                        let mut bots: [Box<dyn Bot>; 2] = [Box::new(MeN { first: Some(m), bot: b, top: 0 }), ob];
                        let mut st = MatchState { ps: [me, op], rng: v3core::game::Rng::new(seed ^ 0x44), planned: [None, None], rise_at, reseed: Some((0, seed ^ 0x11)), tl: None, wait: [None, None] }; // one shared hidden future for both players
                        let cfg = MatchConfig { preview: v.me.queue.len(), time_cap_ms: v.now + horizon, seed, start: None, reseed: None };
                        let r = match_run(&mut bots, &cfg, &mut st, None);
                        let dead = r.as_ref().map_or(false, |r| r.winner == Some(1)) || !st.ps[0].alive;
                        let top = bots[0].as_any_mut().and_then(|a| a.downcast_mut::<MeN>()).map_or(0, |m| m.top);
                        let odead = r.map_or(false, |r| r.winner == Some(0)) || !st.ps[1].alive;
                        let sc = (st.ps[0].attack_total as i32 - a0) - (st.ps[1].attack_total as i32 - o0) + if dead { -1000 } else if odead { 1000 } else { 0 };
                        (i, if dead { 99 } else { top.max((3..=6).map(|c| st.ps[0].board.heights()[c]).max().unwrap_or(0)) }, sc)
                    })
                }).collect();
                hs.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let mut danger = vec![0i32; list.len()];
            let mut score = vec![0i32; list.len()];
            for (i, d, s) in res { danger[i] = danger[i].max(d); score[i] += s; }
            if v3core::cfg::var("V3_NFORK_DBG").is_ok() { eprintln!("NFORK n{} now {} danger {:?} score {:?}", self.n, v.now, danger, score); }
            // V3_NFORK_ATK=1: among the candidates within the cap, play the one with the best forked outcome
            // (our attack minus the opponent's over the horizon, summed over samples; death -1000, kill +1000)
            if v3core::cfg::var("V3_NFORK_ATK").as_deref() == Ok("1") {
                let mut bi = 0;
                for i in 1..list.len() {
                    let ok = |j: usize| danger[j] <= cap;
                    if (ok(i) && !ok(bi)) || (ok(i) && ok(bi) && score[i] > score[bi]) || (!ok(i) && !ok(bi) && danger[i] < danger[bi]) { bi = i; }
                }
                if bi != 0 { self.info.lock().unwrap().nfork_swaps += 1; cc.keep = None; }
                return Some(list[bi]);
            }
            if danger[0] <= cap { return Some(best); }
            let mut bi = 0;
            for i in 1..list.len() { if danger[i] < danger[bi] { bi = i; } }
            if bi != 0 { self.info.lock().unwrap().nfork_swaps += 1; cc.keep = None; }
            Some(list[bi])
        }
        /// V3_SURV=2: the REN survival check as a real game fork. Both players are played on under the match rules
        /// (cancelling, grace, clear delay, rising garbage) from the current position, the unknown pieces of both
        /// drawn from fresh 7-bags (V3_SURV_SAMPLES continuations): we place `stack_first` more stacking moves with
        /// the stacker, then run the REN with the real REN executor (then normal play), the opponent plays with the
        /// opponent spec (V3_SURV_SPEC, PC search off, V3_SURV_NODES per move). The game runs until our REN has ended
        /// plus V3_SURV_POST ms (default 3000). Returns the highest spawn-area column (columns 3..=6) we reached
        /// over the samples, or 99 if we died in any sample.
        pub fn surv_fork(&self, v: &View, stack_first: u32) -> i32 {
            use v3core::game::{Bot, MatchConfig, MatchState, match_run};
            struct Me { trace: bool, sw: Switch, started: bool, ended: bool, top: std::sync::Arc<std::sync::atomic::AtomicI32>, end_t: std::sync::Arc<std::sync::atomic::AtomicU32> }
            impl Bot for Me {
                fn name(&self) -> String { "surv-me".into() }
                fn choose(&mut self, v: &View) -> Option<Move> {
                    let h = v.me.board.heights();
                    let t = (3..=6).map(|c| h[c]).max().unwrap_or(0);
                    if self.trace { eprintln!("  FORKME t {} ren {} inc {:?} pend {} oinc {} cur {:?} ready {} last_lock {} h {:?}", v.now, v.me.ren, v.me.incoming.iter().map(|g| (g.confirm_at, g.lines)).collect::<Vec<_>>(), v.me.pending, v.opp.total_incoming(), v.me.current, v.me.ready_at, v.me.last_lock, h); }
                    self.top.fetch_max(t, std::sync::atomic::Ordering::Relaxed);
                    if !self.ended {
                        if v.me.ren >= 0 && self.sw.mode == Mode::Ren { self.started = true; }
                        if self.started && (v.me.ren < 0 || self.sw.mode != Mode::Ren) { self.ended = true; self.end_t.store(v.now, std::sync::atomic::Ordering::Relaxed); }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if v3core::cfg::var("V3_SURV_PROF").is_ok() {
                        let m0 = self.sw.mode; let t0 = std::time::Instant::now();
                        let r = self.sw.choose(v);
                        eprintln!("SURVPROF mode {:?} ms {:.2}", m0, t0.elapsed().as_secs_f64() * 1000.0);
                        return r;
                    }
                    self.sw.choose(v)
                }
            }
            let ob = &surv_opp_bot();
            let samples: u64 = v3core::cfg::var("V3_SURV_SAMPLES").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
            let post: u32 = v3core::cfg::var("V3_SURV_POST").ok().and_then(|x| x.parse().ok()).unwrap_or(3000);
            let mut worst = 0;
            #[cfg(not(target_arch = "wasm32"))]
            let t_fork = std::time::Instant::now();
            for smp in 0..samples {
                let seed = (v.me.pieces as u64) << 20 ^ (v.opp.pieces as u64) << 40 ^ smp.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5u64;
                let truth = v3core::cfg::var("V3_SURV_TRUE").is_ok(); // debug: keep the real future pieces
                let mut me = v.me.clone(); me.ready_at = v.now;
                let mut op = v.opp.clone();
                // V3_SURV_LEAD (ms): the opponent runs that much ahead (its next moves and the garbage already on its
                // way to us come earlier): a safety margin for its timing
                let lead: u32 = v3core::cfg::var("V3_SURV_LEAD").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                if lead > 0 {
                    op.ready_at = op.ready_at.saturating_sub(lead).max(v.now.saturating_sub(lead));
                    op.last_lock = op.last_lock.saturating_sub(lead);
                    for g in me.incoming.iter_mut() { g.confirm_at = g.confirm_at.saturating_sub(lead); }
                }
                let mut rise_at = [None, None];
                if op.ren >= 0 && op.last_lock + v3core::rules::rules().line_clear_ms > op.ready_at { rise_at[1] = Some((op.last_lock + v3core::rules::rules().line_clear_ms).max(v.now.saturating_sub(lead))); }
                let top = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
                let end_t = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX));
                let mut sw = self.fork(); sw.clear_bg(); sw.surv_left = stack_first as i32; sw.surv_off = true;
                // the survival fork measures the RULE outcome of the REN (production behavior): the candidate
                // chooser must not change moves inside the fork (and its candidate searches would be a large cost)
                sw.chooser = None;
                // V3_SURV_ME_NODES: our side's node budget inside the fork (normal, stacker, REN executor); default = ours
                if let Some(n) = v3core::cfg::var("V3_SURV_ME_NODES").ok().and_then(|x| x.parse::<usize>().ok()) {
                    sw.stack.nodes = n; sw.renner.nodes = n;
                    if let Some(c) = sw.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) { c.nodes = n; c.keep = None; }
                }
                let mut bots: [Box<dyn Bot>; 2] = [
                    Box::new(Me { trace: v3core::cfg::var("V3_SURV_TRACE").ok().and_then(|x| x.parse::<u32>().ok()) == Some(v.now), sw, started: false, ended: false, top: top.clone(), end_t: end_t.clone() }),
                    Box::new(ob.clone()),
                ];
                bots[1].seed_game(seed ^ 0x33);
                let mut st = MatchState { ps: [me, op], rng: v3core::game::Rng::new(seed ^ 0x44), planned: [None, None], rise_at, reseed: if truth { None } else { Some((0, seed ^ 0x11)) }, tl: None, wait: [None, None] }; // one shared hidden future for both players
                // play in slices until our REN has ended + post (or 40 s at most)
                let cap = v.now + 40_000;
                let mut t = v.now;
                let mut dead = false;
                loop {
                    t += 500;
                    let cfg = MatchConfig { preview: v.me.queue.len(), time_cap_ms: cap, seed, start: None, reseed: None };
                    match match_run(&mut bots, &cfg, &mut st, Some(t)) {
                        Some(r) => { dead = r.winner == Some(1) || !st.ps[0].alive; break; }
                        None => {}
                    }
                    let e = end_t.load(std::sync::atomic::Ordering::Relaxed);
                    if e != u32::MAX && t >= e.saturating_add(post) { break; }
                    if t >= cap { break; }
                }
                let mx = if dead { 99 } else { top.load(std::sync::atomic::Ordering::Relaxed) };
                if v3core::cfg::var("V3_SURV_DBG").is_ok() {
                    #[cfg(not(target_arch = "wasm32"))]
                    let ms = t_fork.elapsed().as_secs_f64() * 1000.0;
                    #[cfg(target_arch = "wasm32")]
                    let ms = 0.0;
                    eprintln!("SURVFORK now {} first {} smp {} dead {} top {} ren_end {:?} maxren {} played_ms {} wall_ms {ms:.0}", v.now, stack_first, smp, dead, mx, end_t.load(std::sync::atomic::Ordering::Relaxed), st.ps[0].max_ren, t - v.now);
                }
                worst = worst.max(mx);
            }
            worst
        }
        /// The well the stack would use now (V3_WELLS, V3_WCHOOSE, ...).
        fn pick_well(&self, me: &v3core::game::PlayerState) -> i8 {
                        // choose among the allowed wells (V3_WELLS, default "3"): most room = height cap - well floor
                        let wells: Vec<i32> = v3core::cfg::var("V3_WELLS").unwrap_or("3".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
                        let edge_cap: i32 = v3core::cfg::var("V3_MAXH_EDGE").ok().and_then(|x| x.parse().ok()).unwrap_or(18);
                        let cap = |w: i32| if (2..=4).contains(&w) { self.max_h } else { edge_cap.min(self.max_h) };
                        let hfw = |w: i32| if v3core::cfg::var("V3_TRIG_HF").is_ok() { v3core::features::plan_floor(&me.board, 4, Some(w)).hf } else { 0 };
                        // V3_WCHOOSE=1: pick the well by terrain: standing fuel rows, then how far the sides tower over the 4 well columns
                        let wch = v3core::cfg::var("V3_WCHOOSE").map_or(false, |x| x == "1");
                        let soft = |w: i32| if wch { let h = me.board.heights(); let top = (w..w + 4).map(|x| h[x as usize]).max().unwrap_or(0);
                            (0..10).filter(|&x| x < w || x >= w + 4).map(|x| (h[x as usize] - top).clamp(0, 8)).sum::<i32>() } else { 0 };
                        let hfw2 = |w: i32| if wch { v3core::features::plan_floor(&me.board, 4, Some(w)).hf } else { hfw(w) };
                        // V3_WELLHOLE=1: first prefer a well that contains the latest garbage hole (the REN then runs on through the garbage)
                        let wh = v3core::cfg::var("V3_WELLHOLE").map_or(false, |x| x == "1");
                        let gh = v3core::features::garbage_hole(&me.board, me.gmask, -10).unwrap_or(-10);
                        let inw = |w: i32| wh && gh >= w && gh < w + 4;
                        let best = wells.iter().copied().max_by_key(|&w| (inw(w), hfw2(w), soft(w), cap(w) - v3core::features::well_floor(&me.board, w), -(w - 3).abs())).unwrap_or(3);
                        best as i8
        }
        /// Decision features of starting the stack now in well w: [xf (8)] as recorded with V3_XF.
        #[allow(dead_code)]
        fn xf_now(v: &View, w: i32) -> Vec<f32> {
            Self::xf_now_ofc(v, w, None)
        }
        /// [`Switch::xf_now`] with an optional precomputed `opp_forecast(v, 15, 2, v.now ^ 0x0ff5)`
        /// (bit-identical: the value comes from the same two samples).
        fn xf_now_ofc(v: &View, w: i32, precomputed_ofc: Option<f32>) -> Vec<f32> {
            let me = v.me;
            let h = me.board.heights();
            let top = (w..w + 4).map(|x| h[x as usize]).max().unwrap_or(0);
            let soft: i32 = (0..10).filter(|&x| x < w || x >= w + 4).map(|x| (h[x as usize] - top).clamp(0, 8)).sum();
            let ofc = precomputed_ofc.unwrap_or_else(|| opp_forecast(v, 15, 2, v.now as u64 ^ 0x0ff5));
            vec![w as f32, plan_floor(&me.board, 4, Some(w)).hf as f32, soft as f32, ofc, v.opp.board.height_max() as f32,
                 me.total_incoming() as f32, v.opp.total_incoming() as f32, v3core::features::well_floor(&me.board, w) as f32]
        }
        /// Features of an abort decision (V3_PLAN stacking): [t, n, sp, well, fuel, side_max, spawn_h, hole_col_excess,
        /// known hole, pending, incoming, plan rise within 2/4/8/16 slots, moves alive, stop value - best, fire_now,
        /// opponent height, opponent incoming] + side_now (NF).
        fn abort_feats(&self, v: &View, p: &v3core::features::Plan) -> Vec<f32> {
            let me = v.me;
            let wl = self.stack.w.st_well as i32;
            let h = me.board.heights();
            let side_max = (0..10).filter(|&x| x < wl || x >= wl + 4).map(|x| h[x as usize]).max().unwrap_or(0);
            let spawn_h = (3..=6).map(|x| h[x as usize]).max().unwrap_or(0);
            let hc = v3core::features::garbage_hole(&me.board, me.gmask, wl);
            let hcx = v3core::features::hole_col_excess(&me.board, wl, hc);
            let rise = |k: u8| self.stack.plan.as_ref().map_or(0u32, |pl| pl.ev.iter().filter(|e| e.0 <= k).map(|e| e.1 as u32).sum()) as f32;
            let (alive, rf, best) = self.stack.pdiag;
            let gap = if best <= v3core::ccsearch::NO_FIRE || rf <= v3core::ccsearch::NO_FIRE { -30.0 } else { ((rf - best) as f32 / 1000.0).clamp(-30.0, 30.0) };
            let mut x = vec![v.now as f32 / 1000.0, self.n as f32, self.sp as f32, wl as f32, p.hf as f32, side_max as f32, spawn_h as f32, hcx as f32,
                             hc.is_some() as u8 as f32, me.pending as f32, me.total_incoming() as f32, rise(2), rise(4), rise(8), rise(16),
                             (alive as f32).min(50.0), gap, self.stack.fire_now as u8 as f32, v.opp.board.height_max() as f32, v.opp.total_incoming() as f32];
            x.extend(Self::side_now(v));
            x
        }
        fn side_now(v: &View) -> Vec<f32> {
            let me = v.me;
            let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
            let mut f = [0f32; NF];
            let bag = v3core::ccsearch::root_from_view(v).bag;
            features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
            f.to_vec()
        }
        /// True when this decision will run the Normal bot *and* compute `opp_forecast(v, 15, 2)`
        /// for the start predictor, so the forecast can be precomputed on helper workers.
        ///
        /// This mirrors the guard of the candidate block in [`Switch::choose_impl`]: mode Normal,
        /// the rule/ridge triggers disabled (they are not part of the deployed settings), no forced
        /// stack decision (`at`/`force`), and the V3_CANDTHR candidate condition true.
        pub fn can_speculate_normal(&self, v: &View) -> bool {
            if self.mode != Mode::Normal { return false; }
            if pred_model().is_none() { return false; }
            // cancel-dodge mode: the Normal search needs this decision's garbage schedule (built in normal_move)
            if self.cx_on && !self.cx_rise_only() { return false; }
            // a rule trigger (V3_TRIG) or the ridge model (V3_TMODEL) may start stacking on a
            // different schedule and would make the precomputed forecast ambiguous
            if v3core::cfg::var("V3_TRIG").is_ok() || tmodel().is_some() { return false; }
            if self.at == Some(self.n) || self.force.contains(&self.n) { return false; }
            let me = v.me;
            let Some(thr) = v3core::cfg::var("V3_CANDTHR").ok().and_then(|x| x.parse::<i32>().ok()) else { return false; };
            let wells: Vec<i32> = v3core::cfg::var("V3_WELLS").unwrap_or("3".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
            let max_inc: u32 = v3core::cfg::var("V3_CAND_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
            let cmin: u32 = v3core::cfg::var("V3_CAND_MIN").ok().and_then(|x| x.parse().ok()).unwrap_or(15);
            let cgap: u32 = v3core::cfg::var("V3_CAND_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
            let rgap: u32 = v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
            let last_c = self.info.lock().unwrap().cand.last().map(|c| c.0);
            let spaced = last_c.map_or(true, |c| self.n >= c + cgap) && (self.last_end == 0 || self.n >= self.last_end + rgap);
            self.n >= cmin && spaced && me.pending + me.total_incoming() <= max_inc
                && wells.iter().any(|&w| v3core::features::well_floor(&me.board, w) <= thr)
        }

        /// Prepare the Normal search without mutating the switch (that is `choose_with_ofc`'s job).
        pub fn spec_normal_begin(&mut self, v: &View) -> Option<NormalSpec> {
            if !self.can_speculate_normal(v) { return None; }
            self.set_normal_cancel(v);
            let cc = self.normal.as_any_mut()?.downcast_mut::<CcStyleBot>()?;
            Some(cc.spec_begin(v))
        }

        /// [`Switch::choose_with_ofc`] with a precomputed opponent forecast and an optional speculative Normal
        /// search. Identical to `choose` when `precomputed_ofc` is the same value `xf_now` would
        /// compute and `spec` is the search `normal.choose` would run. If the stack trigger fires,
        /// the speculative search is simply dropped (the normal bot is not called, exactly as in
        /// `choose`) and the switch enters Stack mode with the already-known forecast.
        pub fn choose_with_ofc(&mut self, v: &View, precomputed_ofc: Option<f32>, spec: Option<NormalSpec>) -> Option<Move> {
            let m = self.choose_impl(v, precomputed_ofc, spec);
            self.record_mode();
            m
        }

        /// [`Switch::choose_with_ofc`] for a Normal decision whose speculative search was stopped at
        /// a time budget (`thinkTimeMs`): it finishes with `CcStyleBot::spec_finish_now` instead of
        /// topping the search up to the node limit, so the move reflects the nodes actually searched.
        /// Everything else (trigger, predictor, stack mode) is byte-for-byte the same code.
        pub fn choose_with_ofc_now(&mut self, v: &View, precomputed_ofc: Option<f32>, spec: Option<NormalSpec>) -> Option<Move> {
            let m = self.choose_impl_mode(v, precomputed_ofc, spec, true);
            self.record_mode();
            m
        }

        /// P2-3/P5: the candidate list at this decision, using the clean mode-appropriate generators:
        /// Normal/Done -> Normal moves + (Normal) top StartStack + Pc + waits; Stack -> Stack + Fire + Abort (never
        /// Normal); Ren -> Ren + 1 Normal; all plain candidates get `fill_all_plain`. Does not mutate the switch.
        pub fn candidates(&mut self, v: &View) -> Vec<(Move, CandInfo)> {
            let mut out = Vec::new();
            let mut tree_opt: Option<CcSearch> = None;
            let scope = CandScope::parse(&v3core::cfg::var("V3_VNET_SCOPE").unwrap_or_default()).unwrap_or(CandScope::All);
            match self.mode {
                Mode::Normal | Mode::Done => {
                    let (mut norm, tree) = self.cand_normal_list_tree(v);
                    if scope.is_mode_like() && norm.len() > 1 { norm.truncate(1); }
                    out.append(&mut norm);
                    tree_opt = tree;
                    if self.mode == Mode::Normal && scope != CandScope::Normal {
                        let k = if scope.is_mode_like() { 1 } else { cand_env_usize("V3_CAND_STACK_K", 2) };
                        let well = self.cand_start_well(v);
                        let cap = cand_env_usize("V3_CAND_STACK_NODES", 6000);
                        if let Some((s, plan, chosen)) = self.stack_search_capped(v, well, cap) {
                            out.extend(self.stack_cands_from_tree(v, &s, plan.as_ref(), CandMode::StartStack, k, chosen, crate::cands::CAND_STACK_SCALE));
                        }
                        if let Some(pl) = crate::pc::plan_now(v.me, v.now) {
                            out.push(crate::cands::move_cand(v, &pl.first, CandMode::Pc, None, None, 1.0 / pl.pieces.max(1) as f32));
                        }
                    }
                }
                Mode::Stack => {
                    let mut well = self.stack.w.st_well as i32;
                    if !(0..=6).contains(&well) { well = self.cand_start_well(v); }
                    let k = if scope.is_mode_like() { 1 } else { cand_env_usize("V3_CAND_STACK_K", 4) };
                    let cap = cand_env_usize("V3_CAND_STACK_NODES", 6000);
                    let st = self.stack_search_capped(v, well, cap);
                    if let Some((s, plan, chosen)) = st.as_ref() {
                        out.extend(self.stack_cands_from_tree(v, s, plan.as_ref(), CandMode::Stack, k, *chosen, crate::cands::CAND_STACK_SCALE));
                        if let Some(c) = self.fire_cand(v, well, Some(s), plan.as_ref()) { out.push(c); }
                    } else if let Some(c) = self.fire_cand(v, well, None, None) { out.push(c); }
                    if let Some(c) = self.normal_one_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Abort) { out.push(c); }
                }
                Mode::Ren => {
                    let mut well = self.stack.w.st_well as i32;
                    if !(0..=6).contains(&well) { well = self.cand_start_well(v); }
                    if let Some((mv, val)) = self.cand_ren_move(v, well) {
                        let plan = if v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1") { Some(build_plan(v, well)) } else { None };
                        out.push(crate::cands::move_cand(v, &mv, CandMode::Ren, plan.as_ref(), None, val / crate::cands::CAND_REN_SCALE));
                    }
                    if let Some(c) = self.normal_one_from_keep_or_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Normal) { out.push(c); }
                }
            }
            // WAIT-THEORY 5, 8: wait candidates after all other candidates, then fill every plain candidate
            let wait_on = self.wake_ctx.is_some() || v3core::cfg::var("V3_VNET_WAIT").map_or(true, |x| x.trim() != "0");
            match self.wake_ctx.clone() {
                None => if wait_on { crate::waitcand::add_turn_waits(v, tree_opt.as_ref(), &mut out); },
                Some((w, r)) => {
                    crate::waitcand::restrict_to_r(v, &r, &mut out);
                    crate::waitcand::add_wake_waits(v, &w, &r, tree_opt.as_ref(), &mut out);
                }
            }
            crate::waitcand::fill_all_plain(v, &mut out);
            out
        }

        /// Well a stack start would choose now (the same rule as the start block).
        fn cand_start_well(&self, v: &View) -> i32 {
            match v3core::cfg::var("V3_WELL").ok().and_then(|x| x.parse::<i8>().ok()) {
                Some(w) => w as i32,
                None => self.pick_well(v.me) as i32,
            }
        }

        /// Normal candidates from a search tree (top `k` with diversity), the production move first.
        fn normal_list_from_tree(&self, v: &View, s: &CcSearch, cp: Option<&v3core::ccsearch::CancelPlan>, m_prod: Option<Move>, k: usize) -> Vec<Cand> {
            let scale = crate::cands::CAND_SCALE;
            let mut out = crate::cands::normal_cands(v, 0, s, cp, k.max(1), scale);
            if let Some(m) = m_prod {
                if let Some(pos) = out.iter().position(|c| c.0 == m) {
                    let c = out.remove(pos); out.insert(0, c);
                } else if let Some(c) = crate::cands::cand_for_move(s, cp, &m, CandMode::Normal, scale) {
                    out.insert(0, c);
                }
                if out.first().map_or(true, |c| c.0 != m) {
                    out.insert(0, crate::cands::move_cand(v, &m, CandMode::Normal, None, cp, 0.0));
                }
            }
            out
        }

        /// Stack candidates from a stacker search tree, production/rule move first, top `k`.
        fn stack_cands_from_tree(&self, v: &View, s: &CcSearch, plan: Option<&StackPlan>, mode: CandMode, k: usize, m_prod: Option<Move>, scale: f32) -> Vec<Cand> {
            let k = k.max(1);
            let mut out = crate::cands::search_cands(s, None, k, scale, mode, false);
            if let Some(m) = m_prod {
                if let Some(pos) = out.iter().position(|c| c.0 == m) {
                    let c = out.remove(pos); out.insert(0, c);
                } else if let Some(c) = crate::cands::cand_for_move(s, None, &m, mode, scale) {
                    out.insert(0, c);
                    if out.len() > k { out.truncate(k); }
                } else {
                    out.insert(0, crate::cands::move_cand(v, &m, mode, plan, None, 0.0));
                    if out.len() > k { out.truncate(k); }
                }
            }
            out
        }

        /// Stacker search on a clone (non-mutating), capped at `cap` nodes. Returns (tree, plan, chosen move).
        fn stack_search_capped(&self, v: &View, well: i32, cap: usize) -> Option<(CcSearch, Option<StackPlan>, Option<Move>)> {
            let me = v.me;
            let plan_on = v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1");
            let plan = if plan_on { Some(build_plan(v, well)) } else { None };
            let g0 = v3core::features::well_floor(&me.board, well);
            let h0 = v3core::features::side_holes_from(&me.board, well, g0);
            let hc = v3core::features::garbage_hole(&me.board, me.gmask, well).map_or(-1, |x| x as i8);
            let mut w = self.stack.w.clone();
            w.st_well = well as i8;
            let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
            w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
            w.st_h0 = h0; w.st_hc = hc; w.st_g0 = g0;
            let next_seed = self.stack.seed.wrapping_add(1);
            let target = cap.max(1).min(1 << 17);
            if plan_on {
                if let Some(bg) = self.bg_stack.as_ref().filter(|_| self.wake_allow.is_none()) {
                    let shape_ok = bg.well == well && bg.w.st_h0 == h0 && bg.w.st_hc == hc && bg.w.st_g0 == g0;
                    let plan_ok = matches!(&plan, Some(p) if plan_compatible(&bg.plan, p)) && self.stack.mlp.is_none();
                    if shape_ok && plan_ok {
                        let mut s = bg.s.clone();
                        let bg_plan = bg.plan.clone();
                        if s.specialize_new_piece(v3core::ccsearch::root_from_view(v), w.clone(), Some(bg_plan)) && s.node_count() > 1 {
                            s.plan = plan.clone();
                            let mut fails = 0;
                            while s.node_count() < target && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
                            let chosen = s.candidates().first().map(|c| c.0);
                            return Some((s, plan, chosen));
                        }
                    }
                }
                let mut s = CcSearch::new_with_cap(v3core::ccsearch::root_from_view(v), w, next_seed, target);
                s.plan = plan.clone();
                s.root_allow = self.wake_allow.clone();
                if let Some(m) = &self.stack.mlp {
                    let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                    s.nn = Some(v3core::ccsearch::NnCtx { mlp: m.clone(), scale: self.stack.nn_scale, opp, root_pending: me.pending });
                }
                let mut fails = 0;
                while s.node_count() < target && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
                let chosen = s.candidates().first().map(|c| c.0);
                Some((s, plan, chosen))
            } else {
                let mut b = self.stack.clone();
                b.w = w; b.plan = None; b.reuse = true; b.keep = None; b.nodes = target;
                let chosen = b.choose_capped(v, target);
                let tree = b.keep.take().map(|x| x.0);
                tree.map(|s| (s, None, chosen))
            }
        }

        /// Fire candidate from `cand_ren_move`, search value scaled by `CAND_REN_SCALE`.
        fn fire_cand(&self, v: &View, well: i32, tree: Option<&CcSearch>, plan: Option<&StackPlan>) -> Option<Cand> {
            let (mv, val) = self.cand_ren_move(v, well)?;
            let mut c = tree.and_then(|s| crate::cands::cand_for_move(s, None, &mv, CandMode::Fire, crate::cands::CAND_REN_SCALE))
                .unwrap_or_else(|| crate::cands::move_cand(v, &mv, CandMode::Fire, plan, None, val / crate::cands::CAND_REN_SCALE));
            c.1.search_value = val / crate::cands::CAND_REN_SCALE;
            Some(c)
        }

        /// Fresh non-mutating Normal search on a clone of the Normal bot, capped at `cap` nodes.
        fn normal_fresh_clone(&self, v: &View, cap: usize) -> Option<(Option<Move>, Option<CcSearch>, CcStyleBot)> {
            let mut cc = self.normal.as_any().and_then(|a| a.downcast_ref::<CcStyleBot>())?.clone();
            if self.cx_on {
                let cp = build_cancel_plan(v);
                let w = &cc.w;
                let rise_only = w.cx_own == 0 && w.cx_reach == 0 && w.cx_wait == 0 && w.cx_ocan == 0;
                cc.cancel = if rise_only && cp.ev.is_empty() { None } else { Some(cp) };
            }
            cc.reuse = true;
            cc.keep = None;
            cc.nodes = cc.nodes.min(cap.max(1));
            let (mut spec, _hit) = cc.spec_begin_with_bg(v, None);
            if let Some(a) = &self.wake_allow { spec.s.root_allow = Some(a.clone()); }
            let m = cc.spec_finish(v, spec);
            let tree = cc.keep.take().map(|b| b.0);
            Some((m, tree, cc))
        }

        /// One candidate for move `m` with mode `mode`, using the search tree for its board line when available.
        fn normal_single_cand(&self, v: &View, cc: &CcStyleBot, tree: Option<&CcSearch>, m: Move, mode: CandMode) -> Cand {
            let cp = cc.cancel.clone();
            if let Some(s) = tree {
                if let Some(c) = crate::cands::cand_for_move(s, cp.as_ref(), &m, mode, crate::cands::CAND_SCALE) { return c; }
            }
            crate::cands::move_cand(v, &m, mode, None, cp.as_ref(), 0.0)
        }

        /// One Normal-mode candidate from a fresh capped Normal search on a clone.
        fn normal_one_clone(&self, v: &View, cap: usize, mode: CandMode) -> Option<Cand> {
            let (m, tree, cc) = self.normal_fresh_clone(v, cap)?;
            let m = m?;
            Some(self.normal_single_cand(v, &cc, tree.as_ref(), m, mode))
        }

        /// One Normal-mode candidate reusing the retained Normal tree when its root matches `v`, else a fresh
        /// capped Normal search (never mutating the switch).
        fn normal_one_from_keep_or_clone(&self, v: &View, cap: usize, mode: CandMode) -> Option<Cand> {
            if let Some(cc) = self.normal.as_any().and_then(|a| a.downcast_ref::<CcStyleBot>()) {
                if let Some(kp) = cc.keep.as_ref() {
                    let r = kp.0.root();
                    if r.board == v.me.board && r.queue.first() == Some(&v.me.current) {
                        return Some(self.normal_single_cand(v, cc, Some(&kp.0), kp.1, mode));
                    }
                }
            }
            self.normal_one_clone(v, cap, mode)
        }

        /// Normal candidates from a clone of the Normal bot (production search setup and move selection),
        /// reusing `bg_next` when it specializes on this position. The production move is placed first.
        fn cand_normal_list_tree(&self, v: &View) -> (Vec<Cand>, Option<CcSearch>) {
            let mut cc = match self.normal.as_any().and_then(|a| a.downcast_ref::<CcStyleBot>()) {
                Some(b) => b.clone(),
                None => return (Vec::new(), None),
            };
            // the same garbage schedule `set_normal_cancel` installs before the production search
            if self.cx_on {
                let cp = build_cancel_plan(v);
                let w = &cc.w;
                let rise_only = w.cx_own == 0 && w.cx_reach == 0 && w.cx_wait == 0 && w.cx_ocan == 0;
                cc.cancel = if rise_only && cp.ev.is_empty() { None } else { Some(cp) };
            }
            cc.reuse = true; // retain the finished tree for the candidate list (does not change the search)
            let cp_info = cc.cancel.clone();
            // at a wake (WAIT-THEORY 8) the search is fresh and its root restricted to R (no reused / background tree)
            if self.wake_allow.is_some() { cc.keep = None; }
            let bg = if self.wake_allow.is_some() { None } else { self.bg_next.clone() };
            let (m_prod, tree) = {
                let (mut spec, hit) = cc.spec_begin_with_bg(v, bg);
                if let Some(a) = &self.wake_allow { spec.s.root_allow = Some(a.clone()); }
                let m = if hit { cc.spec_finish_now(v, spec) } else { cc.spec_finish(v, spec) };
                (m, cc.keep.take().map(|b| b.0))
            };
            let out = match tree.as_ref() {
                Some(s) => self.normal_list_from_tree(v, s, cp_info.as_ref(), m_prod, crate::cands::CAND_K),
                None => match m_prod {
                    Some(m) => vec![crate::cands::move_cand(v, &m, CandMode::Normal, None, cp_info.as_ref(), 0.0)],
                    None => Vec::new(),
                },
            };
            (out, tree)
        }

        /// Shared builder for `record_candidates` Normal/Done mode lists (does not mutate the switch).
        fn record_normal_like(&self, v: &View, mode_before: Mode, tree: Option<&CcSearch>, cp: Option<&v3core::ccsearch::CancelPlan>, m_prod: Option<Move>, k_normal: usize, include_waits: bool) -> Vec<Cand> {
            let k_normal = k_normal.max(1);
            let mut out = match tree {
                Some(s) => self.normal_list_from_tree(v, s, cp, m_prod, k_normal),
                None => match m_prod {
                    Some(m) => vec![crate::cands::move_cand(v, &m, CandMode::Normal, None, cp, 0.0)],
                    None => Vec::new(),
                },
            };
            if mode_before == Mode::Normal {
                let well = self.cand_start_well(v);
                let cap = cand_env_usize("V3_CAND_STACK_NODES", 6000);
                if let Some((s, plan, chosen)) = self.stack_search_capped(v, well, cap) {
                    out.extend(self.stack_cands_from_tree(v, &s, plan.as_ref(), CandMode::StartStack, 2, chosen, crate::cands::CAND_STACK_SCALE));
                }
                if let Some(pl) = crate::pc::plan_now(v.me, v.now) {
                    out.push(crate::cands::move_cand(v, &pl.first, CandMode::Pc, None, None, 1.0 / pl.pieces.max(1) as f32));
                }
            }
            if include_waits {
                match self.wake_ctx.clone() {
                    None => crate::waitcand::add_turn_waits(v, tree, &mut out),
                    Some((w, r)) => {
                        crate::waitcand::restrict_to_r(v, &r, &mut out);
                        crate::waitcand::add_wake_waits(v, &w, &r, tree, &mut out);
                    }
                }
            }
            crate::waitcand::fill_all_plain(v, &mut out);
            out
        }

        /// P5: build the exact candidate list of a decision (as `choose_with_candidates` would) plus the chosen
        /// candidate index, WITHOUT mutating the switch. Used by `actor.rs` / `modefork.rs` recorders.
        pub fn record_candidates(&self, v: &View, mode_before: Mode, well_before: i32, chosen_mv: &Move, chosen_mode: CandMode, k_normal: usize, include_waits: bool) -> (Vec<Cand>, u32) {
            let mut out: Vec<Cand> = match mode_before {
                Mode::Normal | Mode::Done => {
                    // Zero duplicate search: reuse the retained Normal tree when its root matches `v`.
                    let kept = self.normal.as_any().and_then(|a| a.downcast_ref::<CcStyleBot>()).and_then(|cc| {
                        cc.keep.as_ref().filter(|kp| {
                            let r = kp.0.root();
                            r.board == v.me.board && r.queue.first() == Some(&v.me.current)
                        }).map(|kp| self.record_normal_like(v, mode_before, Some(&kp.0), cc.cancel.as_ref(), Some(kp.1), k_normal, include_waits))
                    });
                    match kept {
                        Some(r) => r,
                        None => {
                            let cap = cand_env_usize("V3_CAND_ABORT_NODES", 6000);
                            match self.normal_fresh_clone(v, cap) {
                                Some((m, tree, cc)) => self.record_normal_like(v, mode_before, tree.as_ref(), cc.cancel.as_ref(), m, k_normal, include_waits),
                                None => Vec::new(),
                            }
                        }
                    }
                }
                Mode::Stack => {
                    let mut r = Vec::new();
                    let mut well = well_before;
                    if !(0..=6).contains(&well) { well = self.cand_start_well(v); }
                    let cap = cand_env_usize("V3_CAND_STACK_NODES", 6000);
                    let k = cand_env_usize("V3_CAND_STACK_K", 4);
                    let st = self.stack_search_capped(v, well, cap);
                    if let Some((s, plan, chosen)) = st.as_ref() {
                        r.extend(self.stack_cands_from_tree(v, s, plan.as_ref(), CandMode::Stack, k, *chosen, crate::cands::CAND_STACK_SCALE));
                        if let Some(c) = self.fire_cand(v, well, Some(s), plan.as_ref()) { r.push(c); }
                    } else if let Some(c) = self.fire_cand(v, well, None, None) { r.push(c); }
                    if let Some(c) = self.normal_one_from_keep_or_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Abort) { r.push(c); }
                    crate::waitcand::fill_all_plain(v, &mut r);
                    r
                }
                Mode::Ren => {
                    let mut r = Vec::new();
                    let mut well = well_before;
                    if !(0..=6).contains(&well) { well = self.cand_start_well(v); }
                    if let Some((mv, val)) = self.cand_ren_move(v, well) {
                        let plan = if v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1") { Some(build_plan(v, well)) } else { None };
                        r.push(crate::cands::move_cand(v, &mv, CandMode::Ren, plan.as_ref(), None, val / crate::cands::CAND_REN_SCALE));
                    }
                    if let Some(c) = self.normal_one_from_keep_or_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Normal) { r.push(c); }
                    crate::waitcand::fill_all_plain(v, &mut r);
                    r
                }
            };
            let idx = out.iter().position(|c| c.0 == *chosen_mv && c.1.mode == chosen_mode && c.1.plan.is_none());
            let idx = match idx {
                Some(i) => i,
                None => {
                    let c = crate::cands::move_cand(v, chosen_mv, chosen_mode, None, None, 0.0);
                    out.push(c);
                    crate::waitcand::fill_all_plain(v, &mut out);
                    out.len() - 1
                }
            };
            (out, idx as u32)
        }

        /// WAIT-THEORY 8: the turn of a woken waiting piece. R = what the piece can still lock from its state on the
        /// original route; the candidate searches are restricted to R (fresh trees), every candidate's time is its
        /// earliest lock from now, and "keep waiting" on the original placement is added. The chooser picks (the
        /// rule path: the restricted production move, i.e. the first candidate).
        pub fn wake_action(&mut self, v: &View, w: &v3core::game::WakeInfo) -> v3core::game::Action {
            let cands = self.wake_candidates(v, w);
            if cands.is_empty() { return v3core::game::Action::Wait(w.plan.clone()); }
            let feat = crate::waitcand::wake_feat(v, w, &crate::waitcand::stall_rules());
            let tools = self.encode_tools(v, feat);
            let i = self.chooser.as_mut().and_then(|c| c.choose_candidate(v, &tools, self.n, &cands, 0)).filter(|&i| i < cands.len()).unwrap_or(0);
            self.play_wake_candidate(v, &cands[i])
        }

        /// The candidates of a woken turn (empty when the piece's state cannot be rebuilt; then keep the plan).
        pub fn wake_candidates(&mut self, v: &View, w: &v3core::game::WakeInfo) -> Vec<(Move, CandInfo)> {
            let r = crate::waitcand::reachable(v, w, &crate::waitcand::stall_rules());
            if r.is_empty() { return Vec::new(); }
            self.wake_allow = Some(r.iter().map(|e| e.0).collect());
            self.wake_ctx = Some((w.clone(), r.clone()));
            let mut cands = self.candidates(v);
            self.wake_allow = None;
            self.wake_ctx = None;
            crate::waitcand::restrict_to_r(v, &r, &mut cands);
            cands
        }

        /// Play a woken turn's candidate: the mode bookkeeping of the candidate, then its action.
        pub fn play_wake_candidate(&mut self, v: &View, c: &(Move, CandInfo)) -> v3core::game::Action {
            let _ = self.apply_candidate(v, c.0, c.1.mode);
            crate::waitcand::action_of(v, c)
        }

        /// A stacker search at this position with the given well: reuse a matching `bg_stack` tree,
        /// otherwise run the stacker search the decision would run. Returns the tree and its StackPlan.
        fn cand_stack_search(&self, v: &View, well: i32) -> Option<(CcSearch, Option<StackPlan>)> {
            let me = v.me;
            let plan_on = v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1");
            let plan = if plan_on { Some(build_plan(v, well)) } else { None };
            let g0 = v3core::features::well_floor(&me.board, well);
            let h0 = v3core::features::side_holes_from(&me.board, well, g0);
            let hc = v3core::features::garbage_hole(&me.board, me.gmask, well).map_or(-1, |x| x as i8);
            let mut w = self.stack.w.clone();
            w.st_well = well as i8;
            let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
            w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
            w.st_h0 = h0; w.st_hc = hc; w.st_g0 = g0;
            let next_seed = self.stack.seed.wrapping_add(1);
            if let Some(bg) = self.bg_stack.as_ref().filter(|_| self.wake_allow.is_none()) {
                let shape_ok = bg.well == well && bg.w.st_h0 == h0 && bg.w.st_hc == hc && bg.w.st_g0 == g0;
                let plan_ok = matches!(&plan, Some(p) if plan_compatible(&bg.plan, p)) && self.stack.mlp.is_none();
                if shape_ok && plan_ok {
                    let mut s = bg.s.clone();
                    let bg_plan = bg.plan.clone();
                    if s.specialize_new_piece(v3core::ccsearch::root_from_view(v), w.clone(), Some(bg_plan)) && s.node_count() > 1 {
                        s.plan = plan.clone();
                        return Some((s, plan));
                    }
                }
            }
            let mut s = CcSearch::new_with_cap(v3core::ccsearch::root_from_view(v), w, next_seed, self.stack.nodes.min(1 << 17));
            s.plan = plan.clone();
            s.root_allow = self.wake_allow.clone();
            if let Some(m) = &self.stack.mlp {
                let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                s.nn = Some(v3core::ccsearch::NnCtx { mlp: m.clone(), scale: self.stack.nn_scale, opp, root_pending: me.pending });
            }
            let mut fails = 0;
            while s.node_count() < self.stack.nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
            Some((s, plan))
        }

        /// The REN executor's move at this position (same choice `ren_move` would make): its expected REN
        /// length and move. Falls back to the renner search when the executor has no clearing placement.
        fn cand_ren_move(&self, v: &View, well: i32) -> Option<(Move, f32)> {
            let rexec = v3core::cfg::var("V3_REXEC").map_or(true, |x| x != "0");
            if rexec {
                if let Some((val, m)) = ren_exec_best(v, well) { return Some((m, val)); }
            }
            let mut rn = self.renner.clone();
            rn.choose(v).map(|m| (m, 1.0))
        }

        /// Update the stacker's root shape terms / plan for the current position (bookkeeping after a
        /// candidate mode choice, mirroring the Stack branch).
        fn stack_shape_reset(&mut self, v: &View, well: i32) {
            let g0 = v3core::features::well_floor(&v.me.board, well);
            let h0 = v3core::features::side_holes_from(&v.me.board, well, g0);
            let hc = v3core::features::garbage_hole(&v.me.board, v.me.gmask, well).map_or(-1, |x| x as i8);
            self.stack.w.st_h0 = h0; self.stack.w.st_hc = hc; self.stack.w.st_g0 = g0;
            self.stack.plan = if v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1") { Some(build_plan(v, well)) } else { None };
            self.stack.keep = None;
        }

        /// P2-3: play a chosen candidate and apply its mode transition / bookkeeping.
        fn apply_candidate(&mut self, v: &View, mv: Move, cmode: CandMode) -> Option<Move> {
            let old = self.mode;
            match cmode {
                CandMode::Normal | CandMode::Pc => {
                    // Pc (perfect-clear first move) has no switch mode of its own here: it ends/keeps Normal
                    if old == Mode::Stack {
                        self.mode = Mode::Normal;
                        self.last_end = (self.n + 1).max(1);
                    } else {
                        self.mode = Mode::Normal;
                    }
                }
                CandMode::StartStack => {
                    self.mode = Mode::Stack; self.sp = 0;
                    {
                        let mut i = self.info.lock().unwrap();
                        i.starts += 1; i.stack_pieces += 1;
                        if let Some((b1, b2, bal)) = i.flat_save.take() {
                            self.stack.w.bumpiness = b1; self.stack.w.bumpiness_sq = b2; self.stack.w.st_balance = bal;
                        }
                    }
                    let well = self.cand_start_well(v);
                    self.stack.w.st_well = well as i8;
                    self.max_h = self.max_h0;
                    if !(2..=4).contains(&well) {
                        let edge_cap: i32 = v3core::cfg::var("V3_MAXH_EDGE").ok().and_then(|x| x.parse().ok()).unwrap_or(18);
                        self.max_h = self.max_h.min(edge_cap);
                    }
                    self.sp = 1;
                    self.stack.seed = self.stack.seed.wrapping_add(1);
                    self.stack_shape_reset(v, well);
                }
                CandMode::Stack => {
                    if old != Mode::Stack { self.mode = Mode::Stack; self.sp = 0; }
                    let mut well = self.stack.w.st_well as i32;
                    if !(0..=6).contains(&well) { well = self.cand_start_well(v); self.stack.w.st_well = well as i8; }
                    self.sp += 1;
                    self.info.lock().unwrap().stack_pieces += 1;
                    self.stack.seed = self.stack.seed.wrapping_add(1);
                    self.stack_shape_reset(v, well);
                }
                CandMode::Fire => {
                    if old == Mode::Stack {
                        let mut well = self.stack.w.st_well as i32;
                        if !(0..=6).contains(&well) { well = self.cand_start_well(v); }
                        let p = plan_floor(&v.me.board, 4, Some(well));
                        let mut i = self.info.lock().unwrap();
                        i.stack_pieces = i.stack_pieces.saturating_sub(1);
                        self.sp = self.sp.saturating_sub(1);
                        i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = 13;
                    }
                    self.mode = Mode::Ren;
                    if v.me.ren >= 0 { self.ren_started = true; }
                    self.ren_wait = self.ren_wait.saturating_add(1);
                }
                CandMode::Abort => {
                    if old == Mode::Stack {
                        self.info.lock().unwrap().aborts += 1;
                        self.last_end = (self.n + 1).max(1);
                    }
                    self.mode = Mode::Normal;
                }
                CandMode::Ren => {
                    self.mode = Mode::Ren;
                    if v.me.ren >= 0 { self.ren_started = true; }
                    self.ren_wait = self.ren_wait.saturating_add(1);
                }
            }
            self.n += 1;
            Some(mv)
        }

        /// Re-decide the current piece from its actual mid-board `state` (after an interrupted
        /// stall route): the normal search's root first-ply moves are restricted to the placements
        /// reachable from there. The switch's mode, decision counters and background trees are
        /// left untouched.
        pub fn choose_from_state(&mut self, v: &View, state: v3core::ccsearch::RootState) -> Option<Move> {
            let cc = self.normal.as_any_mut()?.downcast_mut::<v3core::ccsearch::CcStyleBot>()?;
            cc.choose_from_state(v, state)
        }

        // ------------------------------------------------------------------
        // Deterministic pace emulation: V3_PACE="bg=<N>,fg=<M>"
        //
        // Mirrors `simulator/workers/ren-ai-worker.js` with node budgets in place of wall-clock
        // time, reusing the same Rust functions the wasm worker calls:
        //   addNextPiece / reset -> `bg_add_next_piece` / `clear_bg`
        //   Normal  -> `spec_normal_begin_timed` (specializes `bg_next`) + nodes + `choose_with_ofc_now`
        //   Stack   -> `stack_step_begin(use_bg=1)` + nodes + `stack_step_finish(false)`
        //   REN/Done-> the blocking `choose_impl` path, exactly as the worker's `bridge.analyze`
        //   after every timed decision -> `capture_stack_seed` + `bg_think_step` for `bg` nodes
        // ------------------------------------------------------------------

        /// One decision of the worker's timed+background path with node budgets.
        fn choose_paced(&mut self, v: &View, p: Pace) -> Option<Move> {
            let mode0 = self.mode;
            let sn0 = self.info.lock().unwrap().stack_nodes;
            // --- the next real position arrives: worker's addNextPiece / soft-reset rule ---
            if self.pace_garbage_rose(v) {
                // the simulator sends `reset` on every garbage rise: v3_bg_clear (stale pre-search)
                if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("PACERESET n{} garbage rise -> clear bg", self.n); }
                self.clear_bg();
            } else {
                // the piece reveal during the animation: specialize the pre-search now
                self.pace_reveal(v);
            }
            let pre = self.bg_node_count(); // the worker's `job.timing.preNodes`
            let mut hit = false;
            let mut searched = 0usize;
            let m = match mode0 {
                Mode::Normal => match self.spec_normal_begin_timed(v) {
                    Some(mut spec) => {
                        hit = self.info.lock().unwrap().bg_hit_last;
                        let floor = PACE_NORMAL_MIN_NODES.min(p.total);
                        // M more nodes from the tree this decision actually starts with: on a hit
                        // that is the specialized pre-search, on a miss the fresh 1-node root (the
                        // worker's fresh search only has its own ~50 ms, not pre + 50 ms)
                        let start = spec.s.node_count();
                        let target = p.total.min((start + p.fg).max(floor));
                        // opening empty board: the worker deliberately spends no search slices
                        if !v.me.board.rows.iter().all(|r| *r == 0) {
                            v3core::ccsearch::step_to_nodes(&mut spec.s, target, &mut spec.fails);
                        }
                        searched = spec.s.node_count();
                        let m = self.choose_with_ofc_now(v, None, Some(spec));
                        // the worker's post_timed_decision: drop the consumed pre-searches, then
                        // capture the next Stack recipe (a no-op outside Stack mode)
                        if let Some(mv) = &m {
                            self.clear_bg();
                            self.capture_stack_seed(v, mv);
                        }
                        m
                    }
                    // not a speculatable Normal decision: the worker's blocking `analyze` path
                    None => self.choose_impl(v, None, None),
                },
                Mode::Stack => {
                    if self.chooser.as_ref().map_or(false, |c| c.wants_candidates_in(self.mode, self.n)) {
                        // chooser candidates: route through the same blocking candidate path as the native play
                        self.choose_impl_mode(v, None, None, true)
                    } else {
                        match self.stack_step_begin(v, true) {
                            Some(mut spec) => {
                                hit = self.info.lock().unwrap().bg_hit_last;
                                let floor = PACE_STACK_MIN_NODES.min(p.total);
                                let start = spec.s.node_count();
                                let target = p.total.min((start + p.fg).max(floor));
                                v3core::ccsearch::step_to_nodes(&mut spec.s, target, &mut spec.fails);
                                searched = spec.s.node_count();
                                let m = self.stack_step_finish(v, spec, false);
                                if let Some(mv) = &m {
                                    self.clear_bg();
                                    self.capture_stack_seed(v, mv);
                                }
                                m
                            }
                            // early Stack exit (broken stack, V3_SABORT, piece cap): blocking `analyze`
                            None => self.choose_impl(v, None, None),
                        }
                    }
                }
                // REN executor / after-REN: the worker stays blocking here
                Mode::Ren | Mode::Done => self.choose_impl(v, None, None),
            };
            // --- thinking ahead during the piece animation: `bg` nodes of the next position ---
            self.pace_background(p);
            if v3core::cfg::var("V3_PACEDBG").is_ok() {
                eprintln!("PACED n{} mode0 {:?} -> {:?} pre {} hit {} searched {}", self.n, mode0, self.mode, pre, hit, searched);
            }
            // --- per-mode diagnostics (V3_PACE only; zero on the bit-identical path) ---
            if matches!(mode0, Mode::Normal | Mode::Stack) {
                let sn1 = self.info.lock().unwrap().stack_nodes;
                let eff = if sn1 != sn0 { sn1 as usize }
                    else if mode0 == Mode::Normal && matches!(self.mode, Mode::Stack | Mode::Ren) {
                        // the predictor triggered a stack start inside the Normal decision: the
                        // capped `stack.choose_capped` search chose the move (no stepped count)
                        TIMED_STACK_NODES.min(self.stack.nodes).min(p.total)
                    } else if searched > 0 { searched }
                    else { self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()).map_or(0, |cc| cc.keep_node_count()) };
                let mut i = self.info.lock().unwrap();
                let k = mode0 as usize;
                i.pace[k][0] += 1;
                i.pace[k][1] += hit as u64;
                i.pace[k][2] += pre as u64;
                i.pace[k][3] += eff as u64;
                if hit {
                    i.pace[k][4] += pre as u64;
                    i.pace[k][5] += eff as u64;
                }
            } else {
                self.info.lock().unwrap().pace[mode0 as usize][0] += 1;
            }
            m
        }

        /// True when the board changed under the pre-search since the last decision: the simulator's
        /// garbage rise, which drops the pre-search (`v3_bg_clear`, a *soft* reset keeping the bot's
        /// mode/counters). The background tree's root is the post-move position, so any other board
        /// means the pre-search is stale.
        fn pace_garbage_rose(&self, v: &View) -> bool {
            if let Some(s) = self.bg_next.as_ref() { return s.root().board != v.me.board; }
            if let Some(bg) = self.bg_stack.as_ref() { return bg.s.root().board != v.me.board; }
            false
        }

        /// Feed the newly revealed piece into the pre-search, exactly the worker's `addNextPiece`:
        /// the real root queue must be a one-piece extension of the background tree's root queue
        /// (no append when it is not, e.g. a rejected hold-swap history or a tree that already
        /// carries the deterministic-bag piece).
        fn pace_reveal(&mut self, v: &View) -> bool {
            let real = v3core::ccsearch::root_from_view(v);
            let q = match self.bg_next.as_ref().map(|s| &s.root().queue).or_else(|| self.bg_stack.as_ref().map(|b| &b.s.root().queue)) {
                Some(q) => q.clone(),
                None => return false,
            };
            if real.queue.len() != q.len() + 1 || real.queue[..q.len()] != q[..] { return false; }
            self.bg_add_next_piece(real.queue[q.len()])
        }

        /// The worker's `startBackground`: keep expanding the next position's tree (`bg_next` or the
        /// captured `bg_stack` seed) for `bg` nodes, never past the node budget. Runs only in
        /// Normal/Done/Stack mode; a zero budget means "no thinking ahead".
        fn pace_background(&mut self, p: Pace) {
            if p.bg == 0 { return; }
            if !matches!(self.mode, Mode::Normal | Mode::Done | Mode::Stack) { return; }
            // the worker's first slice builds the lazy tree (rerooted Normal tree or Stack seed)
            self.bg_think_step(0, p.total);
            let mut added = 0usize;
            while added < p.bg {
                let cur = self.bg_node_count();
                if cur == 0 || cur >= p.total { break; }
                let target = p.total.min(cur + (p.bg - added));
                let n = self.bg_think_step(PACE_BG_STEP, target);
                if n == 0 { break; }
                added += n as usize;
            }
        }

        // ------------------------------------------------------------------
        // Thinking ahead (timed + background path only)
        // ------------------------------------------------------------------

        /// Clear every background pre-search (None on the untimed path).
        pub fn clear_bg(&mut self) {
            self.bg_next = None;
            self.bg_stack = None;
            self.last_stack_seed_plan = None;
            self.surv_bg = None;
        }

        /// Capture the next-turn recipe after a timed Stack decision. Called from the timed path
        /// only; builds no search (that happens lazily in [`Switch::bg_think_step`]).
        pub fn capture_stack_seed(&mut self, v: &View, m: &Move) {
            self.capture_surv_bg(v, m);
            if self.mode != Mode::Stack || !v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1") {
                if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("BGCAP n{} mode {:?} plan off", self.n, self.mode); }
                return;
            }
            if v.me.pending != 0 {
                if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("BGCAP n{} pending {}", self.n, v.me.pending); }
                return;
            }
            let well = self.stack.w.st_well as i32;
            let last_w = self.stack.w.clone();
            let last_plan = match self.stack.plan.clone() { Some(p) => p, None => return };
            let mut post = v3core::ccsearch::root_from_view(v);
            let (lines, _, _, _) = v3core::ccsearch::advance(&mut post, m);
            // a clearing Stack move changes the board by whole rows (and gmask): skip those (rare)
            if lines != 0 || post.queue.is_empty() || post.queue.len() >= 31 {
                if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("BGCAP n{} lines {} q {}", self.n, lines, post.queue.len()); }
                return;
            }
            let g0 = v3core::features::well_floor(&post.board, well);
            let h0 = v3core::features::side_holes_from(&post.board, well, g0);
            let hc = v3core::features::garbage_hole(&post.board, v.me.gmask, well).map_or(-1, |x| x as i8);
            let mut bg_w = last_w;
            bg_w.st_g0 = g0; bg_w.st_h0 = h0; bg_w.st_hc = hc;
            // the plan clock advances one slot per lock: shift the schedule by one
            let mut plan = last_plan;
            plan.ev = plan.ev.iter().filter_map(|&(ply, l)| if ply > 1 { Some((ply - 1, l)) } else { None }).collect();
            // deterministic bag: the only remaining piece is the real next piece
            if post.bag.count_ones() == 1 && post.queue.len() + 1 < 32 {
                let only_p = v3core::piece::ALL_PIECES[post.bag.trailing_zeros() as usize];
                post.queue.push(only_p);
                let full = if post.bag == 0 { 127u8 } else { post.bag };
                post.bag = full & !(1 << only_p as u8);
            }
            let seed = self.stack.seed.wrapping_add(1);
            self.last_stack_seed_plan = Some(BgStackSeed { root: post, w: bg_w, plan, well, seed });
        }

        /// V3_SURV_BG=1: keep the predicted next position for the survival fork after a timed Stack decision (the
        /// fork itself runs in [`Switch::bg_think_step`]). Only a plain non-clearing stack move with nothing pending.
        fn capture_surv_bg(&mut self, v: &View, m: &Move) {
            self.surv_bg = None;
            if !v3core::cfg::var("V3_SURV_BG").map_or(false, |x| x == "1") { return; }
            if !v3core::cfg::var("V3_SURV").map_or(false, |x| x == "2") { return; }
            if self.mode != Mode::Stack || self.surv_left >= 0 || self.surv_off || v.me.pending != 0 { return; }
            let mut me = v.me.clone();
            let t_lock = v.now + m.time_ms;
            let (info, _) = v3core::game::apply_move_at(&mut me, m, t_lock, m.time_ms);
            if info.lines != 0 || me.queue.is_empty() { return; }
            // `advance_piece` drew a guessed reveal: the real one is not known yet (the fork samples it)
            me.queue.pop();
            me.ready_at = t_lock;
            self.surv_bg = Some(SurvBg { me, opp: v.opp.clone(), now: t_lock, result: None });
        }

        /// Background thinking between moves (Cold Clear's thinking ahead).
        ///
        /// Normal/Done: pre-reroot the retained tree of the last decision onto `child(move)` once
        /// (before the next piece is known) and keep expanding it toward the node budget.
        /// Stack: lazily build the search from the captured next-turn recipe and expand it.
        /// Returns the nodes added during this call (0 = nothing to do / budget reached).
        pub fn bg_think_step(&mut self, max_steps: u32, max_nodes: usize) -> u32 {
            match self.mode {
                Mode::Normal | Mode::Done => {
                    if self.bg_next.is_none() {
                        let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) else { return 0; };
                        let Some(b) = cc.keep.as_ref() else { return 0; };
                        let (tree, mv) = &**b;
                        self.bg_next = tree.reroot_to_child_cloned(mv);
                        if self.bg_next.is_none() { return 0; }
                    }
                    match self.bg_next.as_mut() {
                        Some(s) => v3core::ccsearch::step_search(s, max_steps, max_nodes),
                        None => 0,
                    }
                }
                Mode::Stack => {
                    // V3_SURV_BG: the next decision's survival fork first (it is what the decision would wait for)
                    if let Some(sb) = self.surv_bg.as_ref() {
                        if sb.result.is_none() {
                            let first = v3core::cfg::var("V3_SURV_FIRST").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
                            let r = self.surv_fork(&View { me: &sb.me, opp: &sb.opp, now: sb.now }, first);
                            if let Some(sb) = self.surv_bg.as_mut() { sb.result = Some(r); }
                            return 1;
                        }
                    }
                    if self.bg_stack.is_none() {
                        let Some(seed) = self.last_stack_seed_plan.take() else { return 0; };
                        let mut s = CcSearch::new_with_cap(seed.root, seed.w.clone(), seed.seed, max_nodes.min(1 << 17));
                        s.plan = Some(seed.plan.clone());
                        self.bg_stack = Some(BgStack { s, w: seed.w, plan: seed.plan, well: seed.well });
                    }
                    match self.bg_stack.as_mut() {
                        Some(bg) => v3core::ccsearch::step_search(&mut bg.s, max_steps, max_nodes),
                        None => 0,
                    }
                }
                Mode::Ren => 0,
            }
        }

        /// Node count of the tree the background loop is deepening (0 = nothing pre-searched).
        pub fn bg_node_count(&mut self) -> usize {
            match self.mode {
                Mode::Normal | Mode::Done => match self.bg_next.as_ref() {
                    Some(s) => s.node_count(),
                    None => self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()).map_or(0, |cc| cc.keep_node_count()),
                },
                Mode::Stack => self.bg_stack.as_ref().map_or(0, |bg| bg.s.node_count()),
                Mode::Ren => 0,
            }
        }

        /// Feed the `addNextPiece` reveal into the active background tree (specializes it on the
        /// real next position immediately). Returns true on success; a no-op false on the untimed path.
        pub fn bg_add_next_piece(&mut self, piece: v3core::piece::Piece) -> bool {
            if let Some(s) = self.bg_next.as_mut() { return s.specialize_append_piece(piece); }
            if let Some(bg) = self.bg_stack.as_mut() { return bg.s.specialize_append_piece(piece); }
            false
        }

        /// Prepare a stepped Stack decision (V3_PLAN stacking): the garbage plan, the root shape
        /// terms and the search object are built here; `stack_spec_step` then expands the search
        /// in slices and [`Switch::stack_step_finish`] commits it.
        ///
        /// Non-mutating on purpose: nothing the game can observe changes until the finish, so a
        /// cancel is a no-op. Returns None when this is not a plain V3_PLAN stacking decision (mode
        /// is not Stack, V3_PLAN is off, or one of the Stack branch's early exits triggers: a broken
        /// stack via `V3_DEADMAX`, a `V3_SABORT` abort, or the stacked-pieces cap). The caller then
        /// runs `choose`, which handles those paths exactly as before.
        pub fn stack_step_begin(&mut self, v: &View, use_bg: bool) -> Option<StackSpec> {
            if self.mode != Mode::Stack { return None; }
            if !v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1") { return None; }
            let me = v.me;
            let well = self.stack.w.st_well as i32;
            let p = plan_floor(&me.board, 4, Some(well));
            if self.enforce_target && p.hf >= self.target { return None; }
            if let Some(dk) = v3core::cfg::var("V3_DEADMAX").ok().and_then(|x| x.parse::<i32>().ok()) {
                let dead = me.board.height_max() as i32 - p.ftop;
                if dead > dk { return None; }
            }
            // V3_SURV=2 (the same check as `choose_impl_mode`): when the survival fork says fire now, leave the
            // stepped path; the blocking path then runs the same (deterministic) fork and starts the REN
            if self.surv_left < 0 && !self.surv_off && p.hf >= 1 && v3core::cfg::var("V3_SURV").map_or(false, |x| x == "2") {
                let cap: i32 = v3core::cfg::var("V3_SURV_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                let mut miss = 0u32;
                let pre = match self.surv_bg.take() {
                    None => { miss = 1; None }
                    Some(sb) => {
                        // our side is exactly the predicted one (same board, current, hold, queue head, garbage): the
                        // opponent may have moved since, as it may during any decision's think time. Not the piece
                        // count: the browser sends 0 for our own side
                        if sb.result.is_none() { miss |= 2; }
                        if sb.me.board != me.board { miss |= 8; }
                        if sb.me.current != me.current { miss |= 16; }
                        if sb.me.hold != me.hold { miss |= 32; }
                        if sb.me.total_incoming() != me.total_incoming() { miss |= 64; }
                        if me.pending != 0 { miss |= 128; }
                        if !me.queue.starts_with(&sb.me.queue) { miss |= 256; }
                        if miss == 0 { sb.result } else { None }
                    }
                };
                self.surv_bg_miss = miss;
                self.surv_bg_hit = pre.is_some();
                let next = match pre { Some(r) => r, None => self.surv_fork(v, v3core::cfg::var("V3_SURV_FIRST").ok().and_then(|x| x.parse().ok()).unwrap_or(1)) };
                self.surv_pre = Some((self.n, next));
                if next > cap { return None; }
            }
            if let Some(ab) = v3core::cfg::var("V3_SABORT").ok().and_then(|x| x.parse::<f32>().ok()) {
                if self.sp >= 2 && self.sp % 2 == 0 {
                    let k: f32 = v3core::cfg::var("V3_OSIM_K").ok().and_then(|x| x.parse().ok()).unwrap_or(15.0);
                    let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                    let ko = ((k - self.sp as f32).max(4.0) * avg(me) / avg(v.opp).max(1.0)).round().clamp(4.0, 40.0) as usize;
                    let smp: usize = v3core::cfg::var("V3_OSIM_S").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
                    let threat = opp_forecast(v, ko, smp, v.now as u64 ^ 0xab07) + (me.total_incoming() + me.pending) as f32;
                    if threat > ab { return None; }
                }
            }
            if self.sp >= self.max_pieces { return None; }
            // the search exactly as `CcStyleBot::choose` would run it in plan mode
            let plan = build_plan(v, well);
            let mut w = self.stack.w.clone();
            let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
            w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
            let next_seed = self.stack.seed.wrapping_add(1);
            let g0 = v3core::features::well_floor(&me.board, well);
            let h0 = v3core::features::side_holes_from(&me.board, well, g0);
            let hc = v3core::features::garbage_hole(&me.board, me.gmask, well).map_or(-1, |x| x as i8);
            // the root shape terms are written before the search by `choose_impl`; the search must
            // score with them, so the (uncommitted) local weights carry them too
            w.st_h0 = h0; w.st_hc = hc; w.st_g0 = g0;
            // ---- background pre-search: specialize it on the real position (or fall back) ----
            if use_bg {
                if let Some(bg) = self.bg_stack.take() {
                    self.last_stack_seed_plan = None;
                    let shape_ok = bg.well == well && bg.w.st_h0 == w.st_h0 && bg.w.st_hc == w.st_hc && bg.w.st_g0 == w.st_g0;
                    let plan_ok = plan_compatible(&bg.plan, &plan);
                    if shape_ok && plan_ok && self.stack.mlp.is_none() {
                        // specialize with the plan the tree was scored with, then adopt the fresh
                        // (compatible) plan for the top-up / diagnostics
                        let bg_plan = bg.plan.clone();
                        let mut s = bg.s;
                        if s.specialize_new_piece(v3core::ccsearch::root_from_view(v), w.clone(), Some(bg_plan)) && s.node_count() > 1 {
                            s.plan = Some(plan.clone());
                            self.info.lock().unwrap().bg_hit_last = true;
                            if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("BGSTACK n{} HIT {} nodes", self.n, s.node_count()); }
                            return Some(StackSpec { s, fails: 0, target_nodes: self.stack.nodes, next_seed, p, g0, h0, hc, plan });
                        }
                        if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("BGSTACK n{} specialization failed", self.n); }
                    } else if v3core::cfg::var("V3_BGDBG").is_ok() {
                        eprintln!("BGSTACK n{} miss shape={shape_ok} plan={plan_ok} well {} vs {} g0 {} vs {} h0 {} vs {} hc {} vs {} opp {:.2} vs {:.2}\n  bg ev {:?} slots {} vs new ev {:?} slots {}",
                            self.n, bg.well, well, bg.w.st_g0, w.st_g0, bg.w.st_h0, w.st_h0, bg.w.st_hc, w.st_hc,
                            bg.w.opp_danger, w.opp_danger, bg.plan.ev, bg.plan.clear_slots, plan.ev, plan.clear_slots);
                    }
                } else if v3core::cfg::var("V3_BGDBG").is_ok() {
                    eprintln!("BGSTACK n{} no seed", self.n);
                }
            } else {
                self.bg_stack = None;
                self.last_stack_seed_plan = None;
            }
            self.info.lock().unwrap().bg_hit_last = false;
            let mut s = CcSearch::new_with_cap(v3core::ccsearch::root_from_view(v), w, next_seed, self.stack.nodes.min(1 << 17));
            s.plan = Some(plan.clone());
            if let Some(m) = &self.stack.mlp {
                let opp = v3core::features::side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                s.nn = Some(v3core::ccsearch::NnCtx { mlp: m.clone(), scale: self.stack.nn_scale, opp, root_pending: me.pending });
            }
            Some(StackSpec { s, fails: 0, target_nodes: self.stack.nodes, next_seed, p, g0, h0, hc, plan })
        }

        /// Commit a stepped Stack decision: finish the search (`finish_to_target` = the exact
        /// `stack.choose` node budget, used by the bit-identity test; false = stop at the nodes
        /// already searched, the timed path), compute the plan-mode move exactly like
        /// `CcStyleBot::finish_search`, then run the exact tail of the Stack branch of
        /// `choose_impl_mode`: abort model, plan fire -> REN, `V3_STRICT` stop, REN/normal hand-off.
        pub fn stack_step_finish(&mut self, v: &View, spec: StackSpec, finish_to_target: bool) -> Option<Move> {
            // a chooser that picks Stack/Fire/Abort candidates: finish the stepped search, then decide on the chooser
            // path with that tree (`pre_stack`) instead of applying the rule's move
            if self.chooser.as_ref().map_or(false, |c| c.wants_candidates_in(self.mode, self.n)) {
                let mut spec = spec;
                if finish_to_target {
                    while spec.s.node_count() < spec.target_nodes && spec.fails < 200 {
                        if spec.s.think_once() { spec.fails = 0 } else { spec.fails += 1; }
                    }
                } else if spec.s.node_count() <= 1 {
                    spec.s.think_once();
                }
                self.pre_stack = Some(spec.s);
                let m = self.choose_impl_mode(v, None, None, !finish_to_target);
                self.pre_stack = None;
                self.record_mode();
                return m;
            }
            let m = self.stack_step_finish_inner(v, spec, finish_to_target);
            self.record_mode();
            m
        }

        fn stack_step_finish_inner(&mut self, v: &View, mut spec: StackSpec, finish_to_target: bool) -> Option<Move> {
            let me = v.me;
            if finish_to_target {
                let target = spec.target_nodes;
                while spec.s.node_count() < target && spec.fails < 200 {
                    if spec.s.think_once() { spec.fails = 0 } else { spec.fails += 1; }
                }
            } else if spec.s.node_count() <= 1 {
                spec.s.think_once();
            }
            self.info.lock().unwrap().stack_nodes = spec.s.node_count() as u32;
            // the state `CcStyleBot::choose` writes before its search: root shape terms, plan, seed
            let changed = spec.h0 != self.stack.w.st_h0 || spec.hc != self.stack.w.st_hc || spec.g0 != self.stack.w.st_g0;
            if changed { self.stack.keep = None; }
            self.stack.w.st_h0 = spec.h0; self.stack.w.st_hc = spec.hc; self.stack.w.st_g0 = spec.g0;
            self.stack.seed = spec.next_seed;
            self.stack.plan = Some(spec.plan);
            // the plan-mode half of `CcStyleBot::finish_search`
            self.stack.fire_now = false;
            let cands = spec.s.candidates();
            let rf = spec.s.root_fire();
            if self.stack.plan.as_ref().map_or(false, |p| p.fire) {
                self.stack.fire_now = cands.is_empty() || (rf > v3core::ccsearch::NO_FIRE && rf >= cands[0].1);
                self.stack.pdiag = (cands.len() as u32, rf, cands.first().map_or(v3core::ccsearch::NO_FIRE, |c| c.1));
            }
            // a plan-mode search is never retained (the garbage schedule changes every move)
            self.stack.keep = None;
            let m = cands.first().map(|c| c.0);
            self.n += 1;
            // ---- exact copy of the post-`stack.choose` tail of `choose_impl_mode` ----
            {
                let mut i = self.info.lock().unwrap();
                i.stack_pieces += 1; self.sp += 1;
            }
            // (the abort features read `self.stack.pdiag` / `plan` / `fire_now`, all set above);
            // the same decision code as the untimed path (`stack_tail`)
            let p = spec.p;
            if self.stack_tail(v, &p, &m, true) == Mode::Normal {
                let mut none: Option<NormalSpec> = None;
                return self.normal_move(v, &mut none, false);
            }
            if self.mode == Mode::Ren {
                let mut none: Option<NormalSpec> = None;
                return self.ren_move(v, &mut none);
            }
            m
        }

        /// Prepare the Normal search for a *timed* decision, consuming the background pre-search
        /// (`bg_next`) when it specializes cleanly on this position. Returns None when this is not
        /// a speculatable Normal decision (the caller then uses `analyze`).
        pub fn spec_normal_begin_timed(&mut self, v: &View) -> Option<NormalSpec> {
            if !self.can_speculate_normal(v) {
                if v3core::cfg::var("V3_BGDBG").is_ok() { eprintln!("BGNORMAL n{} not speculatable (mode {:?})", self.n, self.mode); }
                return None;
            }
            let bg = self.bg_next.take();
            self.bg_stack = None;
            self.last_stack_seed_plan = None;
            self.set_normal_cancel(v);
            let cc = self.normal.as_any_mut()?.downcast_mut::<CcStyleBot>()?;
            let (spec, hit) = cc.spec_begin_with_bg(v, bg);
            self.info.lock().unwrap().bg_hit_last = hit;
            if v3core::cfg::var("V3_BGDBG").is_ok() {
                eprintln!("BGNORMAL n{} hit {} nodes {}", self.n, hit, spec.s.node_count());
            }
            Some(spec)
        }

        /// Publish the current mode for `v3_mode` (the same bookkeeping `Bot::choose` does).
        fn record_mode(&mut self) {
            let code = match self.mode { Mode::Normal => 0, Mode::Stack => 1, Mode::Ren => 2, Mode::Done => 3 };
            self.info.lock().unwrap().mode_now = code;
        }

        pub fn choose_inner(&mut self, v: &View) -> Option<Move> { self.choose_impl(v, None, None) }

        /// Run `self.normal.choose` (or the speculative equivalent, which is bit-identical).
        /// `timed` selects `spec_finish_now` (stop at the nodes searched) over `spec_finish`.
        fn normal_move(&mut self, v: &View, spec: &mut Option<NormalSpec>, timed: bool) -> Option<Move> {
            let m = self.normal_move_raw(v, spec, timed);
            // V3_PC=1: follow a perfect clear that completes before any garbage rises (experiment; off by default)
            if self.mode == Mode::Normal && !self.surv_off && v3core::cfg::var("V3_PC").map_or(false, |x| x == "1") {
                if let Some(pl) = crate::pc::plan_now(v.me, v.now) { return Some(pl.first); }
            }
            if self.mode == Mode::Normal && !self.surv_off && v3core::cfg::var("V3_NFORK").map_or(false, |x| x == "1") { return self.nfork_pick(v, m); }
            m
        }

        /// The Normal search's garbage schedule for this decision (cancel-dodge / rise mode only). Set before a
        /// speculative search begins too, so the stepped (browser) search runs on the same schedule.
        fn set_normal_cancel(&mut self, v: &View) {
            if !self.cx_on { return; }
            let cp = build_cancel_plan(v);
            if let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                // rise only (no cx_* terms) and nothing scheduled: search exactly as without a plan (keeps the
                // tree reuse and the background pre-search)
                let w = &cc.w;
                let rise_only = w.cx_own == 0 && w.cx_reach == 0 && w.cx_wait == 0 && w.cx_ocan == 0;
                cc.cancel = if rise_only && cp.ev.is_empty() { None } else { Some(cp) };
            }
        }

        /// Rise-only mode (cx_rise without the cx_* value terms): the browser may speculate (adversarial review 2 #7).
        fn cx_rise_only(&self) -> bool { self.cx_on && !self.cx_terms }

        fn normal_move_raw(&mut self, v: &View, spec: &mut Option<NormalSpec>, timed: bool) -> Option<Move> {
            self.set_normal_cancel(v);
            if let Some(sp) = spec.take() {
                if let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                    return if timed { cc.spec_finish_now(v, sp) } else { cc.spec_finish(v, sp) };
                }
            }
            self.normal.choose(v)
        }

        /// Exact copy of the rule-trigger block of `choose_impl_mode` (V3_TRIG / V3_TMODEL / V3_PRED / V3_SVETO),
        /// including its side effects on `BranchInfo`; returns (rule_start, cached predictor inputs).
        fn eval_normal_trigger(&mut self, v: &View, precomputed_ofc: Option<f32>) -> (bool, Option<(i32, Vec<f32>, Vec<f32>)>) {
            let me = v.me;
            let skip_g: Option<u32> = v3core::cfg::var("V3_ATSKIP").ok().and_then(|x| x.parse().ok());
            let skipping = matches!((skip_g, self.at), (Some(g), Some(a)) if self.n >= a && self.n < a + g);
            let trig = self.mode == Mode::Normal && !skipping && v3core::cfg::var("V3_TRIG").ok().and_then(|x| x.parse::<i32>().ok()).map_or(false, |thr| {
                let min_n: u32 = v3core::cfg::var("V3_TRIG_MIN").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                let wells: Vec<i32> = v3core::cfg::var("V3_WELLS").unwrap_or("3".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
                let gap: u32 = v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
                let open_n: u32 = v3core::cfg::var("V3_OPEN_N").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
                let need_hf: Option<i32> = v3core::cfg::var("V3_TRIG_HF").ok().and_then(|x| x.parse().ok());
                let valley_ok = |w: i32| match need_hf { Some(k) if self.n >= open_n => v3core::features::plan_floor(&me.board, 4, Some(w)).hf >= k, _ => true };
                self.n >= min_n && (self.last_end == 0 || self.n >= self.last_end + gap) && me.pending + me.total_incoming() == 0
                    && wells.iter().any(|&w| v3core::features::well_floor(&me.board, w) <= thr && valley_ok(w))
                    && v3core::cfg::var("V3_OSIM_MAX").ok().and_then(|x| x.parse::<f32>().ok()).map_or(true, |mx| {
                        let k: f32 = v3core::cfg::var("V3_OSIM_K").ok().and_then(|x| x.parse().ok()).unwrap_or(15.0);
                        let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                        let ko = (k * avg(me) / avg(v.opp).max(1.0)).round().clamp(4.0, 40.0) as usize;
                        let smp: usize = v3core::cfg::var("V3_OSIM_S").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
                        let fc = match precomputed_ofc {
                            Some(o) if ko == 15 && smp == 2 => o,
                            _ => opp_forecast(v, ko, smp, v.now as u64 ^ 0x0ff5),
                        };
                        self.info.lock().unwrap().ofc = fc;
                        fc <= mx
                    })
            });
            let mut trig = trig || (self.mode == Mode::Normal && self.at.is_none() && self.n >= 15 && (self.last_end == 0 || self.n >= self.last_end + v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10))
                && tmodel().map_or(false, |m| {
                    let fl: i32 = v3core::cfg::var("V3_TMODEL_FLOOR").ok().and_then(|x| x.parse().ok()).unwrap_or(6);
                    let inc: u32 = v3core::cfg::var("V3_TMODEL_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(4);
                    let thr: f32 = v3core::cfg::var("V3_TMODEL_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                    if me.pending + me.total_incoming() > inc || v3core::features::well_floor(&me.board, 3) > fl { return false; }
                    let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                    let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                    let mut f = [0f32; NF];
                    let bag = v3core::ccsearch::root_from_view(v).bag;
                    features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                    let mut x: Vec<f32> = f.to_vec(); x.push(v.now as f32 / 100000.0);
                    let mut s = m.3;
                    for i in 0..x.len().min(m.0.len()) { s += (x[i] - m.0[i]) / m.1[i] * m.2[i]; }
                    s > thr
                }));
            let mut cached_pred: Option<(i32, Vec<f32>, Vec<f32>)> = None;
            if self.mode == Mode::Normal && !trig && !self.surv_off {
                if let Some(thr) = v3core::cfg::var("V3_CANDTHR").ok().and_then(|x| x.parse::<i32>().ok()) {
                    let wells: Vec<i32> = v3core::cfg::var("V3_WELLS").unwrap_or("3".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    let max_inc: u32 = v3core::cfg::var("V3_CAND_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let cmin: u32 = v3core::cfg::var("V3_CAND_MIN").ok().and_then(|x| x.parse().ok()).unwrap_or(15);
                    let cgap: u32 = v3core::cfg::var("V3_CAND_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let rgap: u32 = v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
                    let last_c = self.info.lock().unwrap().cand.last().map(|c| c.0);
                    let spaced = last_c.map_or(true, |c| self.n >= c + cgap) && (self.last_end == 0 || self.n >= self.last_end + rgap);
                    if self.n >= cmin && spaced && me.pending + me.total_incoming() <= max_inc && wells.iter().any(|&w| v3core::features::well_floor(&me.board, w) <= thr) {
                        self.info.lock().unwrap().cand.push((self.n, v.now));
                        if let Some(m) = pred_model() {
                            let mut thr: f32 = self.pred_thr.unwrap_or_else(|| v3core::cfg::var("V3_PRED_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(2.0));
                            let re_win: u32 = v3core::cfg::var("V3_RE_WIN").ok().and_then(|x| x.parse().ok()).unwrap_or(u32::MAX);
                            if self.info.lock().unwrap().starts > 0 && self.last_end > 0 && self.n < self.last_end.saturating_add(re_win) {
                                if let Some(t) = v3core::cfg::var("V3_PRED_THR_RE").ok().and_then(|x| x.parse::<f32>().ok()) { thr = t; }
                            } else if self.info.lock().unwrap().starts > 0 {
                                if let Some(t) = v3core::cfg::var("V3_PRED_THR_LATE").ok().and_then(|x| x.parse::<f32>().ok()) { thr = t; }
                            }
                            let w = self.pick_well(me) as i32;
                            let xf = Self::xf_now_ofc(v, w, precomputed_ofc);
                            let side = Self::side_now(v);
                            let mut x = vec![v.now as f32 / 1000.0, self.n as f32];
                            x.extend_from_slice(&xf); x.extend_from_slice(&side);
                            cached_pred = Some((w, xf, side));
                            let e = m.predict(&x);
                            if v3core::cfg::var("V3_PREDLOG").is_ok() { eprintln!("PRED g{} n{} t{} well {} -> {:+.2}", self.gseed, self.n, v.now, w, e); }
                            let cmin: Option<f32> = v3core::cfg::var("V3_CANDX").ok().and_then(|x| x.parse().ok());
                            let need = (e >= thr && sveto_model().is_some()) || cmin.map_or(false, |c| e >= c);
                            let mut veto = false;
                            if need {
                                let mut sx = vec![e]; sx.extend_from_slice(&x);
                                let pl = build_plan(v, w);
                                for k in [4u8, 8, 16] { sx.push(pl.ev.iter().filter(|q| q.0 <= k).map(|q| q.1 as u32).sum::<u32>() as f32); }
                                veto = e >= thr && sveto_model().map_or(false, |vm| {
                                    let vt: f32 = v3core::cfg::var("V3_SVETO_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                                    vm.predict(&sx) < vt
                                });
                                let mut i = self.info.lock().unwrap();
                                if cmin.map_or(false, |c| e >= c) { i.cand_x.push((self.n, v.now, sx)); }
                                if veto { i.vetoes += 1; }
                            }
                            if e >= thr && !veto { trig = true; }
                        }
                    }
                }
            }
            if self.mode == Mode::Normal && trig && v3core::cfg::var("V3_CANDRULE").ok().and_then(|x| x.parse::<u32>().ok()).map_or(false, |mn| self.n >= mn) { self.info.lock().unwrap().cand.push((self.n, v.now)); }
            if skipping && self.at == Some(self.n) {
                let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                let mut f = [0f32; NF];
                let bag = v3core::ccsearch::root_from_view(v).bag;
                features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                let mut i = self.info.lock().unwrap(); i.t = v.now; i.f = f.to_vec();
            }
            if self.skip_at.contains(&self.n) { trig = false; }
            let rule_start = self.mode == Mode::Normal && ((self.at == Some(self.n) && skip_g.is_none()) || self.force.contains(&self.n) || trig);
            (rule_start, cached_pred)
        }

        /// Chooser path of `choose_impl_mode` (only when `chooser.wants_candidates()`): runs the active mode's
        /// primary search once directly on `self.normal` / `self.stack`, builds the mode-appropriate candidate list,
        /// asks the chooser with the real `Tools`, and applies the chosen candidate. Never re-searches.
        fn choose_with_candidates(&mut self, v: &View, precomputed_ofc: Option<f32>, spec: &mut Option<NormalSpec>, timed: bool) -> Option<Move> {
            enum Br { Normal, Stack, Ren }
            let scope = self.chooser.as_ref().map_or(CandScope::All, |c| c.candidate_scope());
            let wait_on = v3core::cfg::var("V3_VNET_WAIT").map_or(false, |x| x == "1") || self.wake_ctx.is_some();
            let mut pc_checked = false;
            let mut todo = match self.mode { Mode::Normal | Mode::Done => Br::Normal, Mode::Stack => Br::Stack, Mode::Ren => Br::Ren };
            let mut allow_trigger = self.mode == Mode::Normal;
            let mut normal_timed = timed;
            let mut out: Vec<Cand> = Vec::new();
            let mut pc_plan: Option<crate::pc::PcPlan> = None;
            let mut rule: usize = 0;
            // post-apply bookkeeping adjustments (see the Stack/Ren branches)
            let mut stack_kind: u8 = 0; // 0 none, 1 direct reason==0 search, 2 pre-search fire, 3 stack->normal early
            let sp_before = self.sp;
            let pieces_before = self.info.lock().unwrap().stack_pieces;
            let aborts_before = self.info.lock().unwrap().aborts;
            let mut fire_keep_stacked = false;
            let mut abort_keep_stacked = false;
            let mut suppress_aborts = false;
            let mut stack_next_seed: Option<u64> = None;
            let mut stop_restore_fire: Option<(i32, i32, i32, u32, u8)> = None;
            let mut ren_extra_for_normal = false;
            let mut restore_mode: Option<Mode> = None;
            let mut start_fire_stats: Option<(bool, (u32, i32, i32))> = None;
            loop {
                match todo {
                    Br::Normal => {
                        let me = v.me;
                        let mut rule_start = false;
                        if allow_trigger {
                            let (rs, _cpred) = self.eval_normal_trigger(v, precomputed_ofc);
                            rule_start = rs;
                        }
                        let mut norm: Vec<Cand>;
                        let mut tree_clone: Option<CcSearch> = None;
                        let mut normal_keep: Option<Box<(CcSearch, Move)>> = None;
                        let mut normal_old_reuse = true;
                        let mut cp_opt: Option<v3core::ccsearch::CancelPlan> = None;
                        if rule_start {
                            // production starts the stack here and does NOT run the Normal search: use a clone so
                            // the Normal bot's seed / retained tree stay exactly as production left them.
                            let (nc, tr) = self.cand_normal_list_tree(v);
                            norm = nc; tree_clone = tr;
                        } else {
                            // Run the Normal search ONCE directly on self.normal (no clone), keeping its tree.
                            if let (Some(sp), Some(a)) = (spec.as_mut(), &self.wake_allow) { sp.s.root_allow = Some(a.clone()); }
                            if let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                                normal_old_reuse = cc.reuse; cc.reuse = true;
                            }
                            let m_prod = self.normal_move(v, spec, normal_timed);
                            let tree_tmp = match self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                                Some(cc) => { cp_opt = cc.cancel.clone(); cc.keep.take() }
                                None => None,
                            };
                            normal_keep = tree_tmp;
                            norm = match normal_keep.as_ref() {
                                Some(k) if scope.is_mode_like() => {
                                    let c = match self.normal.as_any().and_then(|a| a.downcast_ref::<CcStyleBot>()) {
                                        Some(cc) => self.normal_single_cand(v, cc, Some(&k.0), k.1, CandMode::Normal),
                                        None => crate::cands::move_cand(v, &k.1, CandMode::Normal, None, cp_opt.as_ref(), 0.0),
                                    };
                                    vec![c]
                                }
                                Some(k) => self.normal_list_from_tree(v, &k.0, cp_opt.as_ref(), Some(k.1), crate::cands::CAND_K),
                                None => match m_prod { Some(m) => vec![crate::cands::move_cand(v, &m, CandMode::Normal, None, cp_opt.as_ref(), 0.0)], None => Vec::new() },
                            };
                        }
                        let tree_ref = if rule_start { tree_clone.as_ref() } else { normal_keep.as_ref().map(|b| &b.0) };
                        if scope.is_mode_like() && norm.len() > 1 { norm.truncate(1); }
                        out.append(&mut norm);
                        if self.mode == Mode::Normal && allow_trigger && scope != CandScope::Normal {
                            let k = if scope.is_mode_like() { 1 } else { cand_env_usize("V3_CAND_STACK_K", 2) };
                            let well = self.cand_start_well(v);
                            let budget = if rule_start { if timed { self.stack.nodes.min(TIMED_STACK_NODES) } else { self.stack.nodes } } else { cand_env_usize("V3_CAND_STACK_NODES", 6000) };
                            if let Some((s, plan, chosen)) = self.stack_search_capped(v, well, budget) {
                                if rule_start && plan.as_ref().map_or(false, |pl| pl.fire) {
                                    let raw = s.candidates();
                                    let rf = s.root_fire();
                                    let fire_now = raw.is_empty() || (rf > v3core::ccsearch::NO_FIRE && rf >= raw[0].1);
                                    start_fire_stats = Some((fire_now, (raw.len() as u32, rf, raw.first().map_or(v3core::ccsearch::NO_FIRE, |c| c.1))));
                                }
                                out.extend(self.stack_cands_from_tree(v, &s, plan.as_ref(), CandMode::StartStack, k, chosen, crate::cands::CAND_STACK_SCALE));
                            }
                            pc_checked = true;
                            if let Some(pl) = crate::pc::plan_now(v.me, v.now) {
                                out.push(crate::cands::move_cand(v, &pl.first, CandMode::Pc, None, None, 1.0 / pl.pieces.max(1) as f32));
                                pc_plan = Some(pl);
                            }
                        }
                        if wait_on {
                            match self.wake_ctx.clone() {
                                None => crate::waitcand::add_turn_waits(v, tree_ref, &mut out),
                                Some((w, r)) => {
                                    crate::waitcand::restrict_to_r(v, &r, &mut out);
                                    crate::waitcand::add_wake_waits(v, &w, &r, tree_ref, &mut out);
                                }
                            }
                        }
                        // restore the retained Normal tree (only the non-rule-start direct path touched self.normal)
                        if !rule_start {
                            if let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                                cc.reuse = normal_old_reuse;
                                cc.keep = if normal_old_reuse { normal_keep.take() } else { None };
                            }
                        }
                        crate::waitcand::fill_all_plain(v, &mut out);
                        if rule_start {
                            rule = out.iter().position(|c| c.1.mode == CandMode::StartStack).unwrap_or(0);
                        } else {
                            rule = 0;
                        }
                        if self.mode == Mode::Done { restore_mode = Some(Mode::Done); }
                        let _ = me;
                        break;
                    }
                    Br::Stack => {
                        let me = v.me;
                        let raw_well = self.stack.w.st_well as i32;
                        let well = if (0..=6).contains(&raw_well) { raw_well } else { self.cand_start_well(v) };
                        let stack_k = if scope.is_mode_like() { 1 } else { cand_env_usize("V3_CAND_STACK_K", 4) };
                        let p = v3core::features::plan_floor(&me.board, 4, Some(well));
                        // V3_DEADMAX: broken stack -> Normal play (no start trigger on this decision)
                        if let Some(dk) = v3core::cfg::var("V3_DEADMAX").ok().and_then(|x| x.parse::<i32>().ok()) {
                            let dead = me.board.height_max() as i32 - p.ftop;
                            if dead > dk {
                                self.mode = Mode::Normal; self.last_end = (self.n + 1).max(1);
                                stack_kind = 3; allow_trigger = false; normal_timed = timed; todo = Br::Normal;
                                continue;
                            }
                        }
                        // piece cap reached -> transition to REN
                        if self.sp >= self.max_pieces {
                            let mut i = self.info.lock().unwrap();
                            i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = 3;
                            drop(i);
                            self.mode = Mode::Ren;
                            stack_kind = 2;
                            if scope.is_mode_like() {
                                self.n += 1;
                                return self.ren_move(v, spec);
                            }
                            todo = Br::Ren;
                            continue;
                        }
                        // V3_SABORT: abort to normal play if too little fuel, else fire
                        let mut abort_ren = false;
                        if let Some(ab) = v3core::cfg::var("V3_SABORT").ok().and_then(|x| x.parse::<f32>().ok()) {
                            if self.sp >= 2 && self.sp % 2 == 0 {
                                let k: f32 = v3core::cfg::var("V3_OSIM_K").ok().and_then(|x| x.parse().ok()).unwrap_or(15.0);
                                let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                                let ko = ((k - self.sp as f32).max(4.0) * avg(me) / avg(v.opp).max(1.0)).round().clamp(4.0, 40.0) as usize;
                                let smp: usize = v3core::cfg::var("V3_OSIM_S").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
                                let threat = opp_forecast(v, ko, smp, v.now as u64 ^ 0xab07) + (me.total_incoming() + me.pending) as f32;
                                if threat > ab {
                                    let fmin: i32 = v3core::cfg::var("V3_SABORT_FUEL").ok().and_then(|x| x.parse().ok()).unwrap_or(6);
                                    if p.hf >= fmin { abort_ren = true; } else {
                                        self.mode = Mode::Normal; self.last_end = (self.n + 1).max(1);
                                        stack_kind = 3; allow_trigger = false; normal_timed = timed; todo = Br::Normal;
                                        continue;
                                    }
                                }
                            }
                        }
                        // V3_SURV=2 / V3_SURV=1 / survival fork
                        let mut surv_fire = false;
                        if self.surv_left >= 0 {
                            surv_fire = self.surv_left == 0;
                            self.surv_left -= 1;
                        } else if self.surv_off {
                        } else if v3core::cfg::var("V3_SURV").map_or(false, |x| x == "2") && p.hf >= 1 {
                            let cap: i32 = v3core::cfg::var("V3_SURV_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                            let next = match self.surv_pre.take() {
                                Some((n, x)) if n == self.n => x,
                                _ => self.surv_fork(v, v3core::cfg::var("V3_SURV_FIRST").ok().and_then(|x| x.parse().ok()).unwrap_or(1)),
                            };
                            surv_fire = next > cap;
                            let mut now_d = -1;
                            if surv_fire && v3core::cfg::var("V3_SURV_CMP").map_or(false, |x| x == "1") {
                                now_d = self.surv_fork(v, 0);
                                surv_fire = now_d <= next;
                            }
                            if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("SURV2 n{} well {} fuel {} top {} next {} now {} cap {} fire {}", self.n, self.stack.w.st_well, p.hf, me.board.height_max(), next, now_d, cap, surv_fire); }
                        }
                        if !self.surv_off && self.surv_left < 0 && v3core::cfg::var("V3_SURV").map_or(false, |x| x == "1") && p.hf >= 1 {
                            let cap: i32 = v3core::cfg::var("V3_SURV_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                            let pm = if me.last_pieces_ms.is_empty() { 250 } else { me.last_pieces_ms.iter().sum::<u32>() / me.last_pieces_ms.len() as u32 };
                            let next = self.ren_survival_top(v, p.hf + 1, pm, 1, self.stack.w.st_well as i32);
                            surv_fire = next > cap;
                            if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("SURV n{} well {} fuel {} top {} next {} cap {} fire {}", self.n, self.stack.w.st_well, p.hf, me.board.height_max(), next, cap, surv_fire); }
                        }
                        let h = me.board.height_max() as i32 + if v3core::cfg::var("V3_STOPALL").map_or(false, |x| x == "1") { me.total_incoming() } else { me.pending } as i32;
                        let stop_inc: u32 = v3core::cfg::var("V3_STOP_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(u32::MAX);
                        let floor_max: i32 = v3core::cfg::var("V3_FLOORMAX").ok().and_then(|x| x.parse().ok()).unwrap_or(99);
                        let min_fuel: i32 = v3core::cfg::var("V3_MIN_FUEL").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                        let egoal: f32 = v3core::cfg::var("V3_EGOAL").ok().and_then(|x| x.parse().ok()).unwrap_or(99.0);
                        let edrop: f32 = v3core::cfg::var("V3_EDROP").ok().and_then(|x| x.parse().ok()).unwrap_or(99.0);
                        let emin: f32 = v3core::cfg::var("V3_EMIN").ok().and_then(|x| x.parse().ok()).unwrap_or(8.0);
                        let e = if egoal < 99.0 || edrop < 99.0 || v3core::cfg::var("V3_ELOG").is_ok() { ren_exec_best(v, well).map_or(0.0, |b| b.0) } else { 0.0 };
                        if e > self.e_max { self.e_max = e; }
                        let fire_on = v3core::cfg::var("V3_FIRE").map_or(false, |x| x == "1");
                        let mut fire = false;
                        let mut flat_restore: Option<(i32, i32, i32)> = None;
                        if fire_on {
                            let gap: f32 = v3core::cfg::var("V3_FIREGAP").ok().and_then(|x| x.parse().ok()).unwrap_or(3.0);
                            let margin: f32 = v3core::cfg::var("V3_FLATMARGIN").ok().and_then(|x| x.parse().ok()).unwrap_or(3.0);
                            let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                            let ko = (gap * avg(me) / avg(v.opp).max(1.0)).round().clamp(1.0, 40.0) as usize;
                            let fc = opp_forecast(v, ko, 2, v.now as u64 ^ 0xf17e);
                            let hh = me.board.heights();
                            let side_max = (0..10).filter(|&x| x < well || x >= well + 4).map(|x| hh[x as usize]).max().unwrap_or(0);
                            let proj = side_max as f32 + me.total_incoming() as f32 + fc + (gap * 4.0 / 6.0).ceil();
                            let hc = v3core::features::garbage_hole(&me.board, me.gmask, well);
                            let flat = v3core::features::sides_flat_rule_kept(&me.board, well, hc);
                            let flatten = proj >= self.max_h as f32 - margin;
                            if flatten && self.info.lock().unwrap().flat_save.is_none() {
                                let fs = (self.stack.w.bumpiness, self.stack.w.bumpiness_sq, self.stack.w.st_balance);
                                self.info.lock().unwrap().flat_save = Some(fs);
                                let fb: i32 = v3core::cfg::var("V3_FLATW").ok().and_then(|x| x.parse().ok()).unwrap_or(4);
                                self.stack.w.bumpiness *= fb; self.stack.w.bumpiness_sq *= fb;
                                self.stack.w.st_balance = -v3core::cfg::var("V3_FLATBAL").ok().and_then(|x| x.parse().ok()).unwrap_or(300);
                                self.stack.keep = None;
                            }
                            fire = p.hf >= 1 && flat && proj >= self.max_h as f32;
                        }
                        let _ = flat_restore.take();
                        let mut reason = if abort_ren { 10 } else if surv_fire { 12 } else if fire { 11 } else if e >= egoal { 8 } else if self.e_max >= emin && self.e_max - e >= edrop { 9 } else if p.hf >= self.target { 1 } else if h >= self.max_h { 2 } else if self.sp >= self.max_pieces { 3 }
                            else if me.total_incoming() + me.pending >= stop_inc && p.hf >= min_fuel { 4 }
                            else if p.g + (me.total_incoming() + me.pending) as i32 >= floor_max { 5 }
                            else if self.force_stop == Some(self.info.lock().unwrap().stack_pieces) { 7 } else { 0 };
                        let plan_on = v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1");
                        reason = if plan_on {
                            if reason == 3 || reason == 12 || (self.enforce_target && reason == 1) { reason } else { 0 }
                        } else {
                            reason
                        };
                        let mut stack_tree: Option<CcSearch> = None;
                        let mut stack_plan_opt: Option<StackPlan> = None;
                        let mut chosen: Option<Move> = None;
                        if reason != 0 {
                            // production transitions to REN without a stacker search; evaluation state matches production
                            if let Some((b1, b2, bal)) = self.info.lock().unwrap().flat_save.take() {
                                self.stack.w.bumpiness = b1; self.stack.w.bumpiness_sq = b2; self.stack.w.st_balance = bal; self.stack.keep = None;
                            }
                            {
                                let mut i = self.info.lock().unwrap();
                                i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = reason;
                                let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                                let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                                let mut f = [0f32; NF];
                                let bag = v3core::ccsearch::root_from_view(v).bag;
                                features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                                i.stop_f = f.to_vec();
                            }
                            stack_kind = 2;
                            stop_restore_fire = Some((p.hf, p.hf, 0, v.now, reason));
                            // stacker search for the non-rule Stack alternatives (clone: production runs no stack search here)
                            let cap = cand_env_usize("V3_CAND_STACK_NODES", 6000)
                                .min(if timed { self.stack.nodes.min(TIMED_STACK_NODES) } else { self.stack.nodes });
                            if let Some((s, pl, ch)) = self.stack_search_capped(v, well, cap) {
                                stack_plan_opt = pl.clone();
                                chosen = ch;
                                stack_tree = Some(s);
                            }
                            let mut stack_cands = match stack_tree.as_ref() {
                                Some(s) => self.stack_cands_from_tree(v, s, stack_plan_opt.as_ref(), CandMode::Stack, stack_k, chosen, crate::cands::CAND_STACK_SCALE),
                                None => Vec::new(),
                            };
                            if surv_fire { for c in stack_cands.iter_mut() { c.1.dies = true; } }
                            out.extend(stack_cands);
                            if let Some(c) = self.fire_cand(v, well, stack_tree.as_ref(), stack_plan_opt.as_ref()) { out.push(c); }
                            if let Some(c) = self.normal_one_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Abort) { out.push(c); }
                            crate::waitcand::fill_all_plain(v, &mut out);
                            rule = out.iter().position(|c| c.1.mode == CandMode::Fire).unwrap_or(0);
                            break;
                        }
                        // reason == 0: count the stacking piece and run the stacker search directly on self.stack
                        let next_seed = self.stack.seed.wrapping_add(1);
                        let g0 = v3core::features::well_floor(&me.board, well);
                        let h0 = v3core::features::side_holes_from(&me.board, well, g0);
                        let hc = v3core::features::garbage_hole(&me.board, me.gmask, well).map_or(-1, |x| x as i8);
                        if h0 != self.stack.w.st_h0 || hc != self.stack.w.st_hc || g0 != self.stack.w.st_g0 { self.stack.keep = None; }
                        self.stack.w.st_well = well as i8;
                        self.stack.w.st_h0 = h0; self.stack.w.st_hc = hc; self.stack.w.st_g0 = g0;
                        self.stack.plan = if plan_on { Some(build_plan(v, well)) } else { None };
                        let cap = if timed { self.stack.nodes.min(TIMED_STACK_NODES) } else { self.stack.nodes };
                        let stack_old_reuse = self.stack.reuse;
                        let mut stack_keep_saved: Option<Box<(CcSearch, Move)>> = None;
                        if plan_on {
                            let mut w = self.stack.w.clone();
                            let oh = v.opp.board.height_max() as f32 + v.opp.total_incoming() as f32;
                            w.opp_danger = ((oh - 8.0) / 10.0).clamp(0.0, 1.0);
                            // the stepped search of this decision (stack_step_finish) when there is one; else search here
                            let s = match self.pre_stack.take() {
                                Some(pre) => pre,
                                None => {
                                    let mut s = CcSearch::new_with_cap(v3core::ccsearch::root_from_view(v), w, next_seed, cap.min(1 << 17));
                                    s.plan = self.stack.plan.clone();
                                    s.root_allow = self.wake_allow.clone();
                                    if let Some(m) = &self.stack.mlp {
                                        let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                                        s.nn = Some(v3core::ccsearch::NnCtx { mlp: m.clone(), scale: self.stack.nn_scale, opp, root_pending: me.pending });
                                    }
                                    let mut fails = 0;
                                    while s.node_count() < cap.min(1 << 17) && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
                                    s
                                }
                            };
                            let raw = s.candidates();
                            let rf = s.root_fire();
                            self.stack.seed = next_seed;
                            self.stack.fire_now = false;
                            if self.stack.plan.as_ref().map_or(false, |pl| pl.fire) {
                                self.stack.fire_now = raw.is_empty() || (rf > v3core::ccsearch::NO_FIRE && rf >= raw[0].1);
                                self.stack.pdiag = (raw.len() as u32, rf, raw.first().map_or(v3core::ccsearch::NO_FIRE, |c| c.1));
                            }
                            self.stack.keep = None;
                            self.stack.last = None;
                            chosen = raw.first().map(|c| c.0);
                            stack_tree = Some(s);
                        } else {
                            self.stack.reuse = true;
                            let m = if timed { self.stack.choose_capped(v, TIMED_STACK_NODES) } else { self.stack.choose(v) };
                            self.stack.reuse = stack_old_reuse;
                            chosen = m;
                            stack_keep_saved = self.stack.keep.take();
                            stack_tree = stack_keep_saved.as_ref().map(|b| b.0.clone());
                        }
                        stack_next_seed = Some(next_seed);
                        stack_kind = 1;
                        stack_plan_opt = self.stack.plan.clone();
                        let mut stack_cands = match stack_tree.as_ref() {
                            Some(s) => self.stack_cands_from_tree(v, s, stack_plan_opt.as_ref(), CandMode::Stack, stack_k, chosen, crate::cands::CAND_STACK_SCALE),
                            None => Vec::new(),
                        };
                        out.extend(std::mem::take(&mut stack_cands));
                        if let Some(c) = self.fire_cand(v, well, stack_tree.as_ref(), stack_plan_opt.as_ref()) { out.push(c); }
                        self.stack.keep = if stack_old_reuse { stack_keep_saved.take() } else { None };
                        let mut rule_mode = CandMode::Stack;
                        // production stack_tail: V3_ABORT model / abort_at, plan.fire_now, V3_STRICT
                        if plan_on {
                            let d = self.n;
                            let mut af = self.abort_feats(v, &p);
                            if af.len() > 2 { af[1] += 1.0; af[2] += 1.0; } // production n and sp are one higher here
                            let model_abort = abort_model().map_or(false, |am| {
                                let thr: f32 = v3core::cfg::var("V3_ABORT_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                                am.predict(&af) >= thr
                            });
                            let forced = self.abort_at.contains(&d);
                            self.info.lock().unwrap().sdec.push((d, v.now, af));
                            if forced || model_abort {
                                rule_mode = CandMode::Abort;
                            } else if self.stack.fire_now {
                                rule_mode = CandMode::Fire;
                            }
                        }
                        if rule_mode != CandMode::Abort && v3core::cfg::var("V3_STRICT").map_or(false, |x| x == "1") {
                            if let Some(mv) = &chosen {
                                let mut st = me.clone();
                                v3core::game::apply_move(&mut st, mv, v.now);
                                if self.stack.strict_fail {
                                    let can = ren_exec_best(v, well).map_or(false, |b| b.0 >= 1.0);
                                    if can {
                                        rule_mode = CandMode::Fire; fire_keep_stacked = true;
                                        stop_restore_fire = Some((p.hf, p.hf, 0, v.now, 12));
                                    } else {
                                        rule_mode = CandMode::Abort; abort_keep_stacked = true; suppress_aborts = true;
                                    }
                                }
                            }
                        }
                        if rule_mode == CandMode::Abort {
                            // production normal_move on this decision: full nodes directly on self.normal
                            let m_ab = self.normal_move(v, spec, timed);
                            let (cp_ab, tree_ab) = match self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                                Some(cc) => { let cp = cc.cancel.clone(); let k = cc.keep.take(); (cp, k) }
                                None => (None, None),
                            };
                            if let Some(m) = m_ab {
                                let tree_ref = tree_ab.as_ref().map(|b| &b.0);
                                let c_ab = tree_ref.and_then(|s| crate::cands::cand_for_move(s, cp_ab.as_ref(), &m, CandMode::Abort, crate::cands::CAND_SCALE))
                                    .unwrap_or_else(|| crate::cands::move_cand(v, &m, CandMode::Abort, None, cp_ab.as_ref(), 0.0));
                                out.push(c_ab);
                            }
                            if let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) { cc.keep = tree_ab; }
                            rule = out.iter().position(|c| c.1.mode == CandMode::Abort).unwrap_or(0);
                        } else {
                            if !out.iter().any(|x| x.1.mode == CandMode::Abort) {
                                if let Some(c) = self.normal_one_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Abort) { out.push(c); }
                            }
                            rule = match rule_mode {
                                CandMode::Fire => out.iter().position(|c| c.1.mode == CandMode::Fire).unwrap_or(0),
                                _ => out.iter().position(|c| c.1.mode == CandMode::Stack).unwrap_or(0),
                            };
                        }
                        crate::waitcand::fill_all_plain(v, &mut out);
                        break;
                    }
                    Br::Ren => {
                        let me = v.me;
                        let well = { let w = self.stack.w.st_well as i32; if (0..=6).contains(&w) { w } else { self.cand_start_well(v) } };
                        if me.ren > self.rmax { self.rmax = me.ren; }
                        if me.ren >= 0 { self.ren_started = true; }
                        let max_restarts: u32 = v3core::cfg::var("V3_RESTARTS").ok().and_then(|x| x.parse().ok()).unwrap_or(3);
                        if self.ren_started && me.ren < 0 && self.restarts < max_restarts
                            && v3core::features::plan_floor(&me.board, 4, Some(self.stack.w.st_well as i32)).hf >= 3 {
                            self.restarts += 1; self.ren_started = false; self.ren_wait = 0;
                        }
                        if (self.ren_started && me.ren < 0) || (!self.ren_started && self.ren_wait >= 6) {
                            self.mode = Mode::Done;
                            { let mut i = self.info.lock().unwrap(); i.ren_end_t = v.now; i.ren_end_max = self.rmax; }
                            if v3core::cfg::var("V3_RETRIG").is_ok() {
                                self.mode = Mode::Normal; self.ren_started = false; self.ren_wait = 0; self.restarts = 0; self.e_max = 0.0;
                                self.last_end = (self.n + 1).max(1);
                                restore_mode = None;
                            } else {
                                restore_mode = Some(Mode::Done);
                            }
                            allow_trigger = false; normal_timed = false; todo = Br::Normal;
                            if stack_kind == 2 { stack_kind = 0; stop_restore_fire = None; }
                            continue;
                        }
                        // still REN: production ren_wait is incremented in ren_move; the apply step does it for a Ren
                        // candidate, and we add it for a Normal candidate. A V3_REND exit plays a Normal move without
                        // leaving Mode::Ren in production, so keep the mode Ren after applying a Normal candidate.
                        ren_extra_for_normal = true;
                        restore_mode = Some(Mode::Ren);
                        let rexec = v3core::cfg::var("V3_REXEC").map_or(true, |x| x != "0");
                        let rend: Option<f32> = v3core::cfg::var("V3_REND").ok().and_then(|x| x.parse().ok());
                        let mut exiting = false;
                        let mut ren_choice: Option<(Move, f32)> = None;
                        if rexec {
                            match ren_exec_best(v, well) {
                                Some((val, m)) => {
                                    if let (Some(th), true) = (rend, me.ren >= 0) {
                                        if val - 1.0 < th { exiting = true; } else { ren_choice = Some((m, val)); }
                                    } else { ren_choice = Some((m, val)); }
                                }
                                None => if rend.is_some() && me.ren >= 0 { exiting = true; }
                            }
                        }
                        if !exiting && ren_choice.is_none() {
                            let mut rn = self.renner.clone();
                            if let Some(m) = rn.choose(v) { ren_choice = Some((m, 1.0)); }
                        }
                        if !exiting {
                            if let Some((mv, val)) = ren_choice {
                                let plan = if v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1") { Some(build_plan(v, well)) } else { None };
                                out.push(crate::cands::move_cand(v, &mv, CandMode::Ren, plan.as_ref(), None, val / crate::cands::CAND_REN_SCALE));
                            }
                        }
                        if exiting {
                            // V3_REND: production plays normal_move (timed = false) directly
                            let m_n = self.normal_move(v, spec, false);
                            let (cp_n, tree_n) = match self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) {
                                Some(cc) => { let cp = cc.cancel.clone(); let k = cc.keep.take(); (cp, k) }
                                None => (None, None),
                            };
                            if let Some(m) = m_n {
                                let tree_ref = tree_n.as_ref().map(|b| &b.0);
                                let c = match self.normal.as_any().and_then(|a| a.downcast_ref::<CcStyleBot>()) {
                                    Some(cc) => self.normal_single_cand(v, cc, tree_ref, m, CandMode::Normal),
                                    None => crate::cands::move_cand(v, &m, CandMode::Normal, None, cp_n.as_ref(), 0.0),
                                };
                                out.push(c);
                            }
                            if let Some(cc) = self.normal.as_any_mut().and_then(|a| a.downcast_mut::<CcStyleBot>()) { cc.keep = tree_n; }
                        } else if let Some(c) = self.normal_one_clone(v, cand_env_usize("V3_CAND_ABORT_NODES", 6000), CandMode::Normal) {
                            out.push(c);
                        }
                        crate::waitcand::fill_all_plain(v, &mut out);
                        if exiting {
                            rule = out.iter().position(|c| c.1.mode == CandMode::Normal).unwrap_or(0);
                        } else {
                            rule = out.iter().position(|c| c.1.mode == CandMode::Ren).unwrap_or(0);
                        }
                        break;
                    }
                }
            }
            let forced = self.chooser.as_ref().and_then(|c| c.force_candidate(self.n));
            if out.is_empty() && forced.is_none() {
                self.n += 1;
                return None;
            }
            let idx = if let Some((fm, fcm)) = forced {
                if let Some(i) = out.iter().position(|c| c.0 == fm && c.1.mode == fcm && c.1.plan.is_none()) {
                    i
                } else {
                    let c = crate::cands::move_cand(v, &fm, fcm, None, None, 0.0);
                    out.push(c);
                    out.len() - 1
                }
            } else if out.len() == 1 && rule == 0 {
                0
            } else {
                let wake_feat = v3core::encode::WakeFeat::default();
                let tools = if pc_checked { self.encode_tools_with_pc(v, wake_feat, pc_plan.as_ref()) } else { self.encode_tools(v, wake_feat) };
                self.chooser.as_mut().and_then(|c| c.choose_candidate(v, &tools, self.n, &out, rule)).filter(|&i| i < out.len()).unwrap_or(rule)
            };
            let chosen_mode = out[idx].1.mode;
            let chosen_mv = out[idx].0;
            if forced.is_none() && idx != rule && rule < out.len() && idx < out.len() {
                let rm = out[rule].1.mode as usize;
                let cm = chosen_mode as usize;
                if rm < 7 && cm < 7 {
                    self.info.lock().unwrap().ov[rm][cm] += 1;
                }
            }
            if ren_extra_for_normal && chosen_mode != CandMode::Ren { self.ren_wait = self.ren_wait.saturating_add(1); }
            let keep_saved = if stack_kind == 1 && chosen_mode == CandMode::Stack { self.stack.keep.take() } else { None };
            self.picked_wait = out[idx].1.plan.clone();
            let r = self.apply_candidate(v, chosen_mv, chosen_mode);
            if stack_kind == 1 && chosen_mode == CandMode::Stack {
                if let Some(seed) = stack_next_seed { self.stack.seed = seed; }
                if keep_saved.is_some() { self.stack.keep = keep_saved; }
            }
            if chosen_mode == CandMode::StartStack {
                if let Some((fire_now, pdiag)) = start_fire_stats {
                    self.stack.fire_now = fire_now; self.stack.pdiag = pdiag; self.stack.last = None;
                }
            }
            if chosen_mode == CandMode::Fire {
                if stack_kind == 1 {
                    let inc = if fire_keep_stacked { 1u32 } else { 0u32 };
                    self.sp = sp_before + inc;
                    self.info.lock().unwrap().stack_pieces = pieces_before + inc;
                    if let Some(stop) = stop_restore_fire {
                        let mut i = self.info.lock().unwrap();
                        i.fuel_reached = stop.0; self.fuel0 = stop.1; self.rmax = stop.2; i.stack_end_t = stop.3; i.stop_reason = stop.4;
                    }
                } else if stack_kind == 2 {
                    self.sp = sp_before;
                    self.info.lock().unwrap().stack_pieces = pieces_before;
                    if let Some(stop) = stop_restore_fire {
                        let mut i = self.info.lock().unwrap();
                        i.fuel_reached = stop.0; self.fuel0 = stop.1; self.rmax = stop.2; i.stack_end_t = stop.3; i.stop_reason = stop.4;
                    }
                }
            }
            if chosen_mode == CandMode::Abort && stack_kind == 1 {
                let inc = if abort_keep_stacked { 1u32 } else { 0u32 };
                self.sp = sp_before + inc;
                self.info.lock().unwrap().stack_pieces = pieces_before + inc;
                if suppress_aborts { self.info.lock().unwrap().aborts = aborts_before; }
            }
            if let Some(mode) = restore_mode { self.mode = mode; }
            r
        }

        fn choose_impl(&mut self, v: &View, precomputed_ofc: Option<f32>, spec: Option<NormalSpec>) -> Option<Move> {
            let pm = self.mode;
            let r = self.choose_impl_mode(v, precomputed_ofc, spec, false);
            // V3_STARTLOG: one line per mode change (stack start, fire, REN end) with the state at that decision
            if self.mode != pm && !self.quiet && v3core::cfg::var("V3_STARTLOG").is_ok() {
                let (me, op) = (v.me, v.opp);
                let h = me.board.heights();
                let holes: i32 = (0..10).map(|x| (0..h[x]).filter(|&y| !me.board.occupied(x as i32, y as i32)).count() as i32).sum();
                eprintln!("MODE g{} t{} n{} {:?}->{:?} well {} fuel {} h {:?} holes {} inc {} pend {} ren {} | oh {} oinc {} oren {} oatk20 {} | atk {} oatk {}",
                    self.gseed, v.now, self.n, pm, self.mode, self.stack.w.st_well, self.fuel0, h, holes, me.total_incoming(), me.pending, me.ren,
                    op.board.height_max(), op.total_incoming(), op.ren, op.attack_total - self.oatt.first().map_or(op.attack_total, |l| l.1), me.attack_total, op.attack_total);
            }
            r
        }

        fn choose_impl_mode(&mut self, v: &View, precomputed_ofc: Option<f32>, mut spec: Option<NormalSpec>, timed: bool) -> Option<Move> {
            // P2-3/P5: a chooser that wants candidate indices picks from the full candidate list at this decision.
            // With wants_candidates() == false (production!) the original code path below runs untouched.
            if self.chooser.as_ref().map_or(false, |c| c.wants_candidates_in(self.mode, self.n)) {
                return self.choose_with_candidates(v, precomputed_ofc, &mut spec, timed);
            }
            let me = v.me;
            // trigger (V3_TRIG = max well floor): start stacking at a low, quiet moment instead of a fixed decision
            let skip_g: Option<u32> = v3core::cfg::var("V3_ATSKIP").ok().and_then(|x| x.parse().ok());
            let skipping = matches!((skip_g, self.at), (Some(g), Some(a)) if self.n >= a && self.n < a + g);
            let trig = self.mode == Mode::Normal && !skipping && v3core::cfg::var("V3_TRIG").ok().and_then(|x| x.parse::<i32>().ok()).map_or(false, |thr| {
                let min_n: u32 = v3core::cfg::var("V3_TRIG_MIN").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                let wells: Vec<i32> = v3core::cfg::var("V3_WELLS").unwrap_or("3".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
                let gap: u32 = v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
                // V3_TRIG_HF: after the opening (first V3_OPEN_N pieces), start only on a valley: some allowed well already has
                // that many fuel rows standing (sides full, well empty); the well floor limit is then V3_TRIG
                let open_n: u32 = v3core::cfg::var("V3_OPEN_N").ok().and_then(|x| x.parse().ok()).unwrap_or(1);
                let need_hf: Option<i32> = v3core::cfg::var("V3_TRIG_HF").ok().and_then(|x| x.parse().ok());
                let valley_ok = |w: i32| match need_hf { Some(k) if self.n >= open_n => v3core::features::plan_floor(&me.board, 4, Some(w)).hf >= k, _ => true };
                self.n >= min_n && (self.last_end == 0 || self.n >= self.last_end + gap) && me.pending + me.total_incoming() == 0
                    && wells.iter().any(|&w| v3core::features::well_floor(&me.board, w) <= thr && valley_ok(w))
                    // V3_OSIM_MAX: start only if the opponent is expected to send at most that many lines while we stack
                    // (V3_OSIM_K of our pieces, scaled by the two players' recent piece times)
                    && v3core::cfg::var("V3_OSIM_MAX").ok().and_then(|x| x.parse::<f32>().ok()).map_or(true, |mx| {
                        let k: f32 = v3core::cfg::var("V3_OSIM_K").ok().and_then(|x| x.parse().ok()).unwrap_or(15.0);
                        let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                        let ko = (k * avg(me) / avg(v.opp).max(1.0)).round().clamp(4.0, 40.0) as usize;
                        let smp: usize = v3core::cfg::var("V3_OSIM_S").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
                        // reuse the speculative forecast only for the exact parameters xf_now uses
                        let fc = match precomputed_ofc {
                            Some(o) if ko == 15 && smp == 2 => o,
                            _ => opp_forecast(v, ko, smp, v.now as u64 ^ 0x0ff5),
                        };
                        self.info.lock().unwrap().ofc = fc;
                        fc <= mx
                    })
            });
            // model trigger (V3_TMODEL = ridge model from situ_export.py): in the wider set (floor <= V3_TMODEL_FLOOR, incoming <= V3_TMODEL_INC)
            // start stacking when the predicted win gain over normal play is above V3_TMODEL_THR
            let mut trig = trig || (self.mode == Mode::Normal && self.at.is_none() && self.n >= 15 && (self.last_end == 0 || self.n >= self.last_end + v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10))
                && tmodel().map_or(false, |m| {
                    let fl: i32 = v3core::cfg::var("V3_TMODEL_FLOOR").ok().and_then(|x| x.parse().ok()).unwrap_or(6);
                    let inc: u32 = v3core::cfg::var("V3_TMODEL_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(4);
                    let thr: f32 = v3core::cfg::var("V3_TMODEL_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                    if me.pending + me.total_incoming() > inc || v3core::features::well_floor(&me.board, 3) > fl { return false; }
                    let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                    let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                    let mut f = [0f32; NF];
                    let bag = v3core::ccsearch::root_from_view(v).bag;
                    features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                    let mut x: Vec<f32> = f.to_vec(); x.push(v.now as f32 / 100000.0);
                    let mut s = m.3;
                    for i in 0..x.len().min(m.0.len()) { s += (x[i] - m.0[i]) / m.1[i] * m.2[i]; }
                    s > thr
                }));
            // candidate moments (V3_CANDTHR): low well floor, nothing incoming; recorded for the start-decision data
            // cache of the predictor's start features (well, xf, side) so the start block below does not run
            // the opponent forecast and the 4 REN rollouts of `features_full` a second time for the same position
            let mut cached_pred: Option<(i32, Vec<f32>, Vec<f32>)> = None;
            // inside a survival fork (surv_off) no new stack starts: the fork only measures the REN it was forked for,
            // and the start candidates (opponent forecast + 4 REN rollouts each move) were 90% of its time (2026-12-17)
            if self.mode == Mode::Normal && !trig && !self.surv_off {
                if let Some(thr) = v3core::cfg::var("V3_CANDTHR").ok().and_then(|x| x.parse::<i32>().ok()) {
                    let wells: Vec<i32> = v3core::cfg::var("V3_WELLS").unwrap_or("3".into()).split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    let max_inc: u32 = v3core::cfg::var("V3_CAND_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let cmin: u32 = v3core::cfg::var("V3_CAND_MIN").ok().and_then(|x| x.parse().ok()).unwrap_or(15);
                    let cgap: u32 = v3core::cfg::var("V3_CAND_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let rgap: u32 = v3core::cfg::var("V3_TRIG_GAP").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
                    let last_c = self.info.lock().unwrap().cand.last().map(|c| c.0);
                    let spaced = last_c.map_or(true, |c| self.n >= c + cgap) && (self.last_end == 0 || self.n >= self.last_end + rgap);
                    if self.n >= cmin && spaced && me.pending + me.total_incoming() <= max_inc && wells.iter().any(|&w| v3core::features::well_floor(&me.board, w) <= thr) {
                        self.info.lock().unwrap().cand.push((self.n, v.now));
                        // V3_PRED: start the stack at this candidate when the predicted 12 * (p_win - p_loss) >= V3_PRED_THR
                        if let Some(m) = pred_model() {
                            let mut thr: f32 = self.pred_thr.unwrap_or_else(|| v3core::cfg::var("V3_PRED_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(2.0));
                            // V3_PRED_THR_RE: start threshold for re-stacking = a stack started within V3_RE_WIN pieces after
                            // the previous REN/stack ended (default: any later stack of the game). After the bot has been back
                            // in normal play longer than that, a new REN is judged like the first one (V3_PRED_THR).
                            let re_win: u32 = v3core::cfg::var("V3_RE_WIN").ok().and_then(|x| x.parse().ok()).unwrap_or(u32::MAX);
                            if self.info.lock().unwrap().starts > 0 && self.last_end > 0 && self.n < self.last_end.saturating_add(re_win) {
                                if let Some(t) = v3core::cfg::var("V3_PRED_THR_RE").ok().and_then(|x| x.parse::<f32>().ok()) { thr = t; }
                            } else if self.info.lock().unwrap().starts > 0 {
                                // V3_PRED_THR_LATE: threshold for a fresh later REN (bot back in normal play; default = V3_PRED_THR)
                                if let Some(t) = v3core::cfg::var("V3_PRED_THR_LATE").ok().and_then(|x| x.parse::<f32>().ok()) { thr = t; }
                            }
                            let w = self.pick_well(me) as i32;
                            let xf = Self::xf_now_ofc(v, w, precomputed_ofc);
                            let side = Self::side_now(v);
                            let mut x = vec![v.now as f32 / 1000.0, self.n as f32];
                            x.extend_from_slice(&xf); x.extend_from_slice(&side);
                            cached_pred = Some((w, xf, side));
                            let e = m.predict(&x);
                            if v3core::cfg::var("V3_PREDLOG").is_ok() { eprintln!("PRED g{} n{} t{} well {} -> {:+.2}", self.gseed, self.n, v.now, w, e); }
                            // start-veto features: [r1 score, r1 input..., forecast rise within 4/8/16 slots of a stack in well w]
                            // (computed only where needed: a start the veto model judges, or V3_CANDX=min score for the data)
                            let cmin: Option<f32> = v3core::cfg::var("V3_CANDX").ok().and_then(|x| x.parse().ok());
                            let need = (e >= thr && sveto_model().is_some()) || cmin.map_or(false, |c| e >= c);
                            let mut veto = false;
                            if need {
                                let mut sx = vec![e]; sx.extend_from_slice(&x);
                                let pl = build_plan(v, w);
                                for k in [4u8, 8, 16] { sx.push(pl.ev.iter().filter(|q| q.0 <= k).map(|q| q.1 as u32).sum::<u32>() as f32); }
                                // V3_SVETO: model of the start branch's outcome (12 * (p_win - p_loss)); veto when below V3_SVETO_THR
                                veto = e >= thr && sveto_model().map_or(false, |vm| {
                                    let vt: f32 = v3core::cfg::var("V3_SVETO_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                                    vm.predict(&sx) < vt
                                });
                                let mut i = self.info.lock().unwrap();
                                if cmin.map_or(false, |c| e >= c) { i.cand_x.push((self.n, v.now, sx)); }
                                if veto { i.vetoes += 1; }
                            }
                            if e >= thr && !veto { trig = true; }
                        }
                    }
                }
            }
            // V3_CANDRULE: record the rule-trigger moments as candidates (decision: take this rule moment or skip it)
            if self.mode == Mode::Normal && trig && v3core::cfg::var("V3_CANDRULE").ok().and_then(|x| x.parse::<u32>().ok()).map_or(false, |mn| self.n >= mn) { self.info.lock().unwrap().cand.push((self.n, v.now)); }
            if skipping && self.at == Some(self.n) {
                let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                let mut f = [0f32; NF];
                let bag = v3core::ccsearch::root_from_view(v).bag;
                features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                let mut i = self.info.lock().unwrap(); i.t = v.now; i.f = f.to_vec();
            }
            if self.skip_at.contains(&self.n) { trig = false; }
            let rule_start = self.mode == Mode::Normal && ((self.at == Some(self.n) && skip_g.is_none()) || self.force.contains(&self.n) || trig);
            // the mode chooser (if any) sees every Normal decision with the rule's answer (start or not)
            let start = match self.chooser.as_mut() {
                Some(c) if self.mode == Mode::Normal => c.choose_mode(v, ModeAt::Start, self.n, if rule_start { Mode::Stack } else { Mode::Normal }) == Mode::Stack,
                _ => rule_start,
            };
            if start {
                // the predictor already computed exactly these side features on this position: reuse them
                let mut f = [0f32; NF];
                match cached_pred.as_ref() {
                    Some((_, _, side)) => f.copy_from_slice(side),
                    None => {
                        let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                        let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                        let bag = v3core::ccsearch::root_from_view(v).bag;
                        features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                    }
                }
                let mut i = self.info.lock().unwrap();
                if self.at.map_or(true, |a| a == self.n) { i.t = v.now; i.f = f.to_vec(); }
                drop(i);
                self.mode = Mode::Stack; self.sp = 0; self.info.lock().unwrap().starts += 1;
                { let mut i = self.info.lock().unwrap(); if let Some((b1, b2, bal)) = i.flat_save.take() { self.stack.w.bumpiness = b1; self.stack.w.bumpiness_sq = b2; self.stack.w.st_balance = bal; self.stack.keep = None; } }
                self.stack.w.st_well = match v3core::cfg::var("V3_WELL").ok().and_then(|x| x.parse::<i8>().ok()) {
                    Some(w) => w,
                    None => self.pick_well(me),
                };
                // the cap is per stack: an edge well lowers it for this stack only
                self.max_h = self.max_h0;
                if !(2..=4).contains(&(self.stack.w.st_well as i32)) {
                    let edge_cap: i32 = v3core::cfg::var("V3_MAXH_EDGE").ok().and_then(|x| x.parse().ok()).unwrap_or(18);
                    self.max_h = self.max_h.min(edge_cap);
                }
                if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("STACK START n{} well {}", self.n, self.stack.w.st_well); }
                if v3core::cfg::var("V3_XF").is_ok() {
                    // extra decision features: chosen well, its standing fuel rows, how far the sides tower over it,
                    // opponent attack forecast over 15 of our pieces, opponent max height, garbage on its way to each side
                    // the predictor already ran this exact forecast for the same well: do not search it again (60k nodes)
                    let well = self.stack.w.st_well as i32;
                    let xf = match cached_pred.as_ref() {
                        Some((cw, xf, _)) if *cw == well => xf.clone(),
                        _ => Self::xf_now_ofc(v, well, precomputed_ofc),
                    };
                    self.info.lock().unwrap().xf = xf;
                }
            }
            self.n += 1;
            if self.mode == Mode::Stack {
                let p = plan_floor(&me.board, 4, Some(self.stack.w.st_well as i32));
                // V3_STOPALL=1: the height stop also counts garbage still on its way (not yet confirmed)
                let h = me.board.height_max() as i32 + if v3core::cfg::var("V3_STOPALL").map_or(false, |x| x == "1") { me.total_incoming() } else { me.pending } as i32;
                // V3_SABORT=x: every 2 stacked pieces, forecast the opponent's attack over the rest of the stack
                // (V3_OSIM_K minus pieces stacked, at least 4); with the garbage already on its way, if it is above x
                // the stack is abandoned: start the REN now if at least V3_SABORT_FUEL rows stand, else back to normal play
                let mut abort_ren = false;
                // V3_DEADMAX=k: the stack is broken when more than k rows stand above the fuel block (rows whose sides
                // are not full: a side column left empty, holes) -> give up the REN plan and play normally
                if let Some(dk) = v3core::cfg::var("V3_DEADMAX").ok().and_then(|x| x.parse::<i32>().ok()) {
                    let dead = me.board.height_max() as i32 - p.ftop;
                    if dead > dk {
                        if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("STACK BROKEN n{} sp {} fuel {} dead {} -> normal", self.n, self.sp, p.hf, dead); }
                        self.mode = Mode::Normal; self.last_end = self.n.max(1);
                        return self.normal_move(v, &mut spec, timed);
                    }
                }
                if let Some(ab) = v3core::cfg::var("V3_SABORT").ok().and_then(|x| x.parse::<f32>().ok()) {
                    if self.sp >= 2 && self.sp % 2 == 0 {
                        let k: f32 = v3core::cfg::var("V3_OSIM_K").ok().and_then(|x| x.parse().ok()).unwrap_or(15.0);
                        let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                        let ko = ((k - self.sp as f32).max(4.0) * avg(me) / avg(v.opp).max(1.0)).round().clamp(4.0, 40.0) as usize;
                        let smp: usize = v3core::cfg::var("V3_OSIM_S").ok().and_then(|x| x.parse().ok()).unwrap_or(2);
                        let threat = opp_forecast(v, ko, smp, v.now as u64 ^ 0xab07) + (me.total_incoming() + me.pending) as f32;
                        if threat > ab {
                            let fmin: i32 = v3core::cfg::var("V3_SABORT_FUEL").ok().and_then(|x| x.parse().ok()).unwrap_or(6);
                            if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("STACK ABORT n{} sp {} fuel {} threat {:.1} -> {}", self.n, self.sp, p.hf, threat, if p.hf >= fmin { "ren" } else { "normal" }); }
                            if p.hf >= fmin { abort_ren = true; } else {
                                self.mode = Mode::Normal; self.last_end = self.n.max(1);
                                return self.normal_move(v, &mut spec, timed);
                            }
                        }
                    }
                }
                // V3_SURV=1: fire at the last moment the whole REN still stays under the cap (V3_SURV_CAP, default
                // 20, the row where spawn is blocked or a lock is a lock out): if one more stacking piece would push the projected REN level over it, fire now (stack mode, before
                // the stacker's own fire decision)
                let mut surv_fire = false;
                if self.surv_left >= 0 {
                    // inside a survival fork: stack surv_left more moves, then fire
                    surv_fire = self.surv_left == 0;
                    self.surv_left -= 1;
                } else if self.surv_off {
                } else if v3core::cfg::var("V3_SURV").map_or(false, |x| x == "2") && p.hf >= 1 {
                    // V3_SURV=2: real game fork: one more stacking move, then the REN; fire now if we would die or
                    // a spawn-area column would pass the cap
                    let cap: i32 = v3core::cfg::var("V3_SURV_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                    let next = self.surv_fork(v, v3core::cfg::var("V3_SURV_FIRST").ok().and_then(|x| x.parse().ok()).unwrap_or(1));
                    surv_fire = next > cap;
                    // V3_SURV_CMP=1: also fork "fire now" and fire only when that is not worse than stacking on
                    let mut now_d = -1;
                    if surv_fire && v3core::cfg::var("V3_SURV_CMP").map_or(false, |x| x == "1") {
                        now_d = self.surv_fork(v, 0);
                        surv_fire = now_d <= next;
                    }
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("SURV2 n{} well {} fuel {} top {} next {} now {} cap {} fire {}", self.n, self.stack.w.st_well, p.hf, me.board.height_max(), next, now_d, cap, surv_fire); }
                }
                if !self.surv_off && self.surv_left < 0 && v3core::cfg::var("V3_SURV").map_or(false, |x| x == "1") && p.hf >= 1 {
                    let cap: i32 = v3core::cfg::var("V3_SURV_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
                    let pm = if me.last_pieces_ms.is_empty() { 250 } else { me.last_pieces_ms.iter().sum::<u32>() / me.last_pieces_ms.len() as u32 };
                    let next = self.ren_survival_top(v, p.hf + 1, pm, 1, self.stack.w.st_well as i32);
                    surv_fire = next > cap;
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("SURV n{} well {} fuel {} top {} next {} cap {} fire {}", self.n, self.stack.w.st_well, p.hf, me.board.height_max(), next, cap, surv_fire); }
                }
                let mut i = self.info.lock().unwrap();
                let stop_inc: u32 = v3core::cfg::var("V3_STOP_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(u32::MAX);
                let floor_max: i32 = v3core::cfg::var("V3_FLOORMAX").ok().and_then(|x| x.parse().ok()).unwrap_or(99);
                let min_fuel: i32 = v3core::cfg::var("V3_MIN_FUEL").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                // REN expectation if the REN started now (executor's own evaluation, seed building included)
                let egoal: f32 = v3core::cfg::var("V3_EGOAL").ok().and_then(|x| x.parse().ok()).unwrap_or(99.0);
                let edrop: f32 = v3core::cfg::var("V3_EDROP").ok().and_then(|x| x.parse().ok()).unwrap_or(99.0);
                let emin: f32 = v3core::cfg::var("V3_EMIN").ok().and_then(|x| x.parse().ok()).unwrap_or(8.0);
                let e = if egoal < 99.0 || edrop < 99.0 || v3core::cfg::var("V3_ELOG").is_ok() { ren_exec_best(v, self.stack.w.st_well as i32).map_or(0.0, |b| b.0) } else { 0.0 };
                if e > self.e_max { self.e_max = e; }
                if v3core::cfg::var("V3_ELOG").is_ok() { eprintln!("ELOG n{} fuel {} h {} e {:.2} emax {:.2} inc {}", self.n, p.hf, h, e, self.e_max, me.total_incoming() + me.pending); }
                // V3_FIRE=1: forecast the height V3_FIREGAP pieces ahead (our stacking + garbage on its way + the opponent's
                // forecast attack). While that is below the cap minus V3_FLATMARGIN rows, keep stacking normally. Inside the
                // margin the stacker switches to flattening (side tops level, both sides even); fire at the first flat
                // moment (garbage-hole column rule kept when V3_STRICT) once the forecast reaches the cap.
                let fire_on = v3core::cfg::var("V3_FIRE").map_or(false, |x| x == "1");
                let mut fire = false;
                if fire_on {
                    let gap: f32 = v3core::cfg::var("V3_FIREGAP").ok().and_then(|x| x.parse().ok()).unwrap_or(3.0);
                    let margin: f32 = v3core::cfg::var("V3_FLATMARGIN").ok().and_then(|x| x.parse().ok()).unwrap_or(3.0);
                    let avg = |p: &v3core::game::PlayerState| if p.last_pieces_ms.is_empty() { 250.0 } else { p.last_pieces_ms.iter().sum::<u32>() as f32 / p.last_pieces_ms.len() as f32 };
                    let ko = (gap * avg(me) / avg(v.opp).max(1.0)).round().clamp(1.0, 40.0) as usize;
                    let fc = opp_forecast(v, ko, 2, v.now as u64 ^ 0xf17e);
                    let wl = self.stack.w.st_well as i32;
                    let hh = me.board.heights();
                    let side_max = (0..10).filter(|&x| x < wl || x >= wl + 4).map(|x| hh[x as usize]).max().unwrap_or(0);
                    let proj = side_max as f32 + me.total_incoming() as f32 + fc + (gap * 4.0 / 6.0).ceil();
                    let hc = v3core::features::garbage_hole(&me.board, me.gmask, wl);
                    let flat = v3core::features::sides_flat_rule_kept(&me.board, wl, hc);
                    let flatten = proj >= self.max_h as f32 - margin;
                    if flatten && i.flat_save.is_none() {
                        i.flat_save = Some((self.stack.w.bumpiness, self.stack.w.bumpiness_sq, self.stack.w.st_balance));
                        let fb: i32 = v3core::cfg::var("V3_FLATW").ok().and_then(|x| x.parse().ok()).unwrap_or(4);
                        self.stack.w.bumpiness *= fb; self.stack.w.bumpiness_sq *= fb;
                        self.stack.w.st_balance = -v3core::cfg::var("V3_FLATBAL").ok().and_then(|x| x.parse().ok()).unwrap_or(300);
                        self.stack.keep = None;
                    }
                    fire = p.hf >= 1 && flat && proj >= self.max_h as f32;
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("FIRECHK n{} fuel {} side_max {} inc {} fc {:.1} proj {:.1} cap {} flat {} flatten {} fire {}", self.n, p.hf, side_max, me.total_incoming(), fc, proj, self.max_h, flat, flatten, fire); }
                }
                let reason = if abort_ren { 10 } else if surv_fire { 12 } else if fire { 11 } else if e >= egoal { 8 } else if self.e_max >= emin && self.e_max - e >= edrop { 9 } else if p.hf >= self.target { 1 } else if h >= self.max_h { 2 } else if self.sp >= self.max_pieces { 3 }
                    else if me.total_incoming() + me.pending >= stop_inc && p.hf >= min_fuel { 4 }
                    else if p.g + (me.total_incoming() + me.pending) as i32 >= floor_max { 5 }
                    else if self.force_stop == Some(i.stack_pieces) { 7 } else { 0 };
                // V3_PLAN=1: the stacker's own search decides when to fire (only the piece cap stays)
                let plan_on = v3core::cfg::var("V3_PLAN").map_or(false, |x| x == "1");
                let reason = if plan_on {
                    if reason == 3 || reason == 12 || (self.enforce_target && reason == 1) { reason } else { 0 }
                } else {
                    reason
                };
                if reason != 0 {
                    if let Some((b1, b2, bal)) = i.flat_save.take() { self.stack.w.bumpiness = b1; self.stack.w.bumpiness_sq = b2; self.stack.w.st_balance = bal; self.stack.keep = None; }
                    i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = reason;
                    {
                        let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                        let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                        let mut f = [0f32; NF];
                        let bag = v3core::ccsearch::root_from_view(v).bag;
                        features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                        i.stop_f = f.to_vec();
                    }
                    self.mode = Mode::Ren;
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("STACK END reason {} n{} fuel {} well {} seeds {} intrude {} pending {} incoming {}
{:?}", reason, self.n, p.hf, p.s, p.seeds, p.intrude, me.pending, me.total_incoming(), me.board); }
                } else {
                    i.stack_pieces += 1; self.sp += 1;
                    drop(i);
                    // root values of the shape terms; a reused search tree was scored with the old ones
                    let g0 = v3core::features::well_floor(&me.board, self.stack.w.st_well as i32);
                    let h0 = v3core::features::side_holes_from(&me.board, self.stack.w.st_well as i32, g0);
                    let hc = v3core::features::garbage_hole(&me.board, me.gmask, self.stack.w.st_well as i32).map_or(-1, |x| x as i8);
                    if h0 != self.stack.w.st_h0 || hc != self.stack.w.st_hc || g0 != self.stack.w.st_g0 { self.stack.keep = None; }
                    self.stack.w.st_h0 = h0; self.stack.w.st_hc = hc; self.stack.w.st_g0 = g0;
                    self.stack.plan = if plan_on { Some(build_plan(v, self.stack.w.st_well as i32)) } else { None };
                    // The trigger decision enters Stack mode here, so the worker cannot step this
                    // search; the timed path caps it (the plan path is stepped from the next
                    // decision on, `stack_step_begin`). 30k is the budget the stacker was tuned at.
                    let m = if timed { self.stack.choose_capped(v, TIMED_STACK_NODES) } else { self.stack.choose(v) };
                    // V3_PACE diagnostics: this search cannot be stepped, so its node count is the
                    // budget it was capped at (the timed path only; zero effect on the untimed path)
                    if timed { self.info.lock().unwrap().stack_nodes = self.stack.nodes.min(TIMED_STACK_NODES) as u32; }
                    match self.stack_tail(v, &p, &m, plan_on) {
                        Mode::Normal => return self.normal_move(v, &mut spec, timed),
                        Mode::Ren => {}
                        _ => return m,
                    }
                }
            }
            if self.mode == Mode::Ren {
                return self.ren_move(v, &mut spec);
            }
            self.normal_move(v, &mut spec, timed)
        }

        /// One stacking decision after the stack search (both the untimed path and the stepped/timed path call this, so
        /// they cannot drift apart): the abort check (V3_ABORT model or `abort_at`), the plan's fire, V3_STRICT. Returns
        /// the mode the decision ends in (Normal = hand the game to the normal bot now, Ren = this piece starts the REN,
        /// Stack = play `m`); the mode chooser (`Switch::chooser`) sees the rule's answer and may replace it.
        fn stack_tail(&mut self, v: &View, p: &v3core::features::Plan, m: &Option<Move>, plan_on: bool) -> Mode {
            let me = v.me;
                if plan_on {
                    // abort features for this decision (the stacker's own diagnostics included), then the abort itself
                    let d = self.n - 1;
                    let af = self.abort_feats(v, &p);
                    let model_abort = abort_model().map_or(false, |am| {
                        let thr: f32 = v3core::cfg::var("V3_ABORT_THR").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                        am.predict(&af) >= thr
                    });
                    let forced = self.abort_at.contains(&d);
                    self.info.lock().unwrap().sdec.push((d, v.now, af));
                    if forced || model_abort {
                        let mut i = self.info.lock().unwrap();
                        i.stack_pieces -= 1; self.sp -= 1; i.aborts += 1;
                        drop(i);
                        if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("STACK ABORT n{} fuel {} -> normal", self.n, p.hf); }
                        let prev_end = self.last_end;
                        self.mode = Mode::Normal; self.last_end = self.n.max(1);
                        let r = self.mode_override(v, ModeAt::StackStep, Mode::Normal, p, m.is_some());
                        // overridden to stack on: no abort happened
                        if r == Mode::Stack { self.info.lock().unwrap().aborts -= 1; self.last_end = prev_end; }
                        return r;
                    }
                }
                if plan_on && self.stack.fire_now {
                    let mut i = self.info.lock().unwrap();
                    i.stack_pieces -= 1; self.sp -= 1; // this piece starts the REN instead
                    i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = 13;
                    drop(i);
                    self.mode = Mode::Ren;
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("PLAN FIRE n{} fuel {} pending {} incoming {}\n{:?}", self.n, p.hf, me.pending, me.total_incoming(), me.board); }
                }
                // V3_STRICT=1: no hollow-free move that keeps the garbage-hole column lowest -> do not stack on:
                // start the REN if one can start, else back to normal play
                if v3core::cfg::var("V3_STRICT").map_or(false, |x| x == "1") {
                    if let Some(mv) = &m {
                        let mut st = me.clone();
                        v3core::game::apply_move(&mut st, mv, v.now);
                        let wl = self.stack.w.st_well as i32;
                        // the stacker found no move whose best line ends clean within the known pieces
                        if self.stack.strict_fail {
                            let can = ren_exec_best(v, wl).map_or(false, |b| b.0 >= 1.0);
                            if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("STRICT STOP n{} fuel {} -> {} hollow {}->{} excess {}->{} cur {:?} hold {:?} q {:?} hole {:?}
{:?}", self.n, p.hf, if can { "ren" } else { "normal" },
                                v3core::features::hollows(&me.board), v3core::features::hollows(&st.board), v3core::features::hole_col_excess(&me.board, wl, v3core::features::garbage_hole(&me.board, me.gmask, wl)), v3core::features::hole_col_excess(&st.board, wl, v3core::features::garbage_hole(&me.board, me.gmask, wl)),
                                me.current, me.hold, &me.queue, v3core::features::garbage_hole(&me.board, me.gmask, wl), me.board); }
                            if can {
                                let mut i = self.info.lock().unwrap();
                                i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = 12;
                                drop(i);
                                self.mode = Mode::Ren;
                            } else {
                                let prev_end = self.last_end;
                                self.mode = Mode::Normal; self.last_end = self.n.max(1);
                                let r = self.mode_override(v, ModeAt::StackStep, Mode::Normal, p, true);
                                if r == Mode::Stack { self.last_end = prev_end; }
                                return r;
                            }
                        }
                    }
                }
            let rule = self.mode;
            self.mode_override(v, ModeAt::StackStep, rule, p, m.is_some())
        }

        /// Ask the mode chooser (if any) about a decision whose rule answer is `rule` (already applied to `self.mode`);
        /// an override sets the mode and the bookkeeping the rule path would have done for it. Returns the final mode.
        /// Called after `self.n` was counted for this decision, so the decision index is `self.n - 1`. The stack-piece
        /// counters follow the final answer: a stacking piece counts only when the decision stays Stack (the rule's
        /// abort / fire already took it back; V3_STRICT's stops do not count it either way).
        /// `stack_ok`: a stacking move exists (else an override to Stack is refused: no move = a top-out).
        fn mode_override(&mut self, v: &View, at: ModeAt, rule: Mode, p: &v3core::features::Plan, stack_ok: bool) -> Mode {
            let Some(c) = self.chooser.as_mut() else { return rule };
            let pick = c.choose_mode(v, at, self.n.saturating_sub(1), rule);
            if pick == rule || (pick == Mode::Stack && !stack_ok) { return rule; }
            self.mode = pick;
            {
                let mut i = self.info.lock().unwrap();
                if rule == Mode::Stack { i.stack_pieces = i.stack_pieces.saturating_sub(1); self.sp = self.sp.saturating_sub(1); }
                if pick == Mode::Stack { i.stack_pieces += 1; self.sp += 1; }
            }
            match pick {
                Mode::Normal => { self.last_end = self.n.max(1); }
                Mode::Ren => { let mut i = self.info.lock().unwrap(); i.fuel_reached = p.hf; self.fuel0 = p.hf; self.rmax = 0; i.stack_end_t = v.now; i.stop_reason = 14; }
                _ => {}
            }
            pick
        }

        /// The `Mode::Ren` branch of [`Switch::choose_impl_mode`], extracted so the stepped Stack
        /// finish (`stack_step_finish`, which can start a REN by firing the plan) runs the exact
        /// same executor / RETRIG bookkeeping. Always returns.
        fn ren_move(&mut self, v: &View, spec: &mut Option<NormalSpec>) -> Option<Move> {
            let me = v.me;
            {
                if me.ren > self.rmax { self.rmax = me.ren; }
                // REN executor: runs while the REN continues; gives up if it has not started within 6 pieces
                if me.ren >= 0 { self.ren_started = true; }
                // REN broke but the well still holds fuel: start again (the executor may rebuild a seed first)
                let max_restarts: u32 = v3core::cfg::var("V3_RESTARTS").ok().and_then(|x| x.parse().ok()).unwrap_or(3);
                if self.ren_started && me.ren < 0 && self.restarts < max_restarts
                    && plan_floor(&me.board, 4, Some(self.stack.w.st_well as i32)).hf >= 3 {
                    self.restarts += 1; self.ren_started = false; self.ren_wait = 0;
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("REN RESTART n{}", self.n); }
                }
                if (self.ren_started && me.ren < 0) || (!self.ren_started && self.ren_wait >= 6) {
                    self.mode = Mode::Done;
                    { let mut i = self.info.lock().unwrap(); i.ren_end_t = v.now; i.ren_end_max = self.rmax; }
                    if v3core::cfg::var("V3_RETRIG").is_ok() {
                        // back to normal play; the trigger may start another REN later
                        self.mode = Mode::Normal; self.ren_started = false; self.ren_wait = 0; self.restarts = 0; self.e_max = 0.0;
                        self.last_end = self.n.max(1);
                    }
                    if v3core::cfg::var("V3_RENLOG").is_ok() { eprintln!("RENLOG g{} n{} well {} fuel {} maxren {} ofc {:.1}", self.gseed, self.n, self.stack.w.st_well, self.fuel0, self.rmax, self.info.lock().unwrap().ofc); }
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("REN END n{} pieces-in-ren {} pending {} incoming {} cur {:?} q {:?} hold {:?}
{:?}", self.n, self.ren_wait, me.pending, me.total_incoming(), me.current, &me.queue, me.hold, me.board); }
                }
                else {
                    self.ren_wait += 1;
                    if v3core::cfg::var("V3_DUMP").is_ok() { eprintln!("  ren-mode n{} ren {} cur {:?} q {:?} hold {:?} pend {}", self.n, me.ren, me.current, &me.queue, me.hold, me.pending); }
                    if v3core::cfg::var("V3_REXEC").map_or(true, |x| x != "0") {
                        // V3_REND: once the REN has started and the best clear expects fewer than V3_REND further clears
                        // (the REN is about to end anyway), or no clear exists, let normal play pick the move (terrain first)
                        let rend: Option<f32> = v3core::cfg::var("V3_REND").ok().and_then(|x| x.parse().ok());
                        match ren_exec_best(v, self.stack.w.st_well as i32) {
                            Some((val, m)) => {
                                if let (Some(th), true) = (rend, me.ren >= 0) { if val - 1.0 < th { return self.normal_move(v, spec, false); } }
                                return Some(m);
                            }
                            None => if rend.is_some() && me.ren >= 0 { return self.normal_move(v, spec, false); }
                        }
                    }
                    return self.renner.choose(v);
                }
            }
            self.normal_move(v, spec, false)
        }
    }

    /// REN executor: among the clearing placements now, the one with the most expected further
    /// clears (exact DFS over the visible window, then virtual-next rollouts), ties by attack.
    /// None = no clearing placement.
    pub fn ren_exec(v: &View, well: i32) -> Option<Move> { ren_exec_best(v, well).map(|b| b.1) }

    /// `ren_exec` with its value: expected REN length (clears) if the REN is started from this position now.
    pub fn ren_exec_best(v: &View, well: i32) -> Option<(f32, Move)> {
        let me = v.me;
        let e = |k: &str| v3core::cfg::var(k).ok();
        let samples: usize = e("V3_RSAMP").and_then(|x| x.parse().ok()).unwrap_or(12);
        let delay: f32 = e("V3_RSEED_COST").and_then(|x| x.parse().ok()).unwrap_or(0.3);
        let seed_ok = e("V3_RSEED").map_or(true, |x| x != "0");
        let bag = v3core::ccsearch::root_from_view(v).bag;
        let mut seq = vec![me.current]; seq.extend_from_slice(&me.queue);
        v3core::ren::start_best(&me.board, &seq, me.hold, me.b2b, me.ren, bag, if seed_ok { Some(well) } else { None }, delay, samples, v.now as u64 ^ 0x9e37)
    }

    /// Switch bot for `me` (an ownK... spec): stacks from decision `at` to `target` fuel rows, then RENs.
    pub fn make_switch(me: &str, k: i32, target: i32, at: Option<u32>, max_h: i32) -> (Switch, Arc<Mutex<BranchInfo>>) {
        let base = crate::make_own(me.strip_prefix("own").expect("me must be ownK..."));
        let cx_on = base.w.cx_on();
        let cx_terms = base.w.cx_own != 0 || base.w.cx_reach != 0 || base.w.cx_wait != 0 || base.w.cx_ocan != 0;
        let st = stacker(&base, k);
        let rn = renner(&base);
        // V3_NORMAL_NODES: search budget of normal play only (the stacker and the REN executor keep the spec's)
        let mut base = base;
        if let Some(n) = v3core::cfg::var("V3_NORMAL_NODES").ok().and_then(|x| x.parse().ok()) { base.nodes = n; }
        let info = Arc::new(Mutex::new(BranchInfo::default()));
        // V3_VNET: install the net chooser (unset -> no chooser, the switch plays exactly as before)
        let chooser: Option<Box<dyn ModeChooser>> = match v3core::cfg::var("V3_VNET") {
            Ok(p) if !p.trim().is_empty() => Some(Box::new(crate::chooser::VNetChooser::from_env())),
            _ => None,
        };
        (Switch { normal: Box::new(base), stack: st, renner: rn, ren_started: false, ren_wait: 0, restarts: 0, e_max: 0.0, last_end: 0, force_stop: None, at, target, enforce_target: false, max_pieces: 60, max_h, max_h0: max_h,
                  mode: Mode::Normal, n: 0, gseed: 0, rmax: 0, fuel0: 0, sp: 0, force: Vec::new(), abort_at: Vec::new(), pred_thr: None, skip_at: Vec::new(), info: info.clone(),
                  bg_next: None, bg_stack: None, last_stack_seed_plan: None, cx_on, cx_terms, oatt: Vec::new(), otl: None, surv_left: -1, surv_off: false, quiet: false, chooser, wake_allow: None, wake_ctx: None, picked_wait: None, pre_stack: None, surv_pre: None, surv_bg: None, surv_bg_hit: false, surv_bg_miss: 0 }, info)
    }

    /// REN executor weights (tested on tall 4-wide starts: longest RENs).
    pub fn renner(base: &CcStyleBot) -> CcStyleBot {
        let mut r = CcStyleBot::new(base.nodes);
        let e = |k: &str, d: i32| v3core::cfg::var(k).ok().and_then(|x| x.parse().ok()).unwrap_or(d);
        r.w = base.w.clone(); r.w.valley = 0; r.w.wcol = 0; r.w.combo_garbage = e("V3_RCOMBO", 500); r.w.ren_root = e("V3_RREN", 60); r.w.ren_k = e("V3_RK", 5) as u8; r.w.tall_ok = true; r.label = "renner".into();
        r
    }
}

#[cfg(test)]
mod cancel_plan_tests {
    use super::switch::{build_cancel_plan, build_cancel_plan_at, shift_cancel_plan};
    use v3core::game::{Incoming, PlayerState, View};

    #[test]
    fn cancel_plan_shift_and_candidate_view() {
        crate::test_theta();
        let mut me = PlayerState::new(1, 5);
        me.last_pieces_ms = vec![200]; me.last_base_ms = vec![200];
        me.pending = 2;
        me.incoming = vec![Incoming { lines: 1, confirm_at: 400 }, Incoming { lines: 3, confirm_at: 1000 }];
        let mut op = PlayerState::new(2, 5);
        op.last_pieces_ms = vec![200]; op.last_base_ms = vec![200];
        let v = View { me: &me, opp: &op, now: 0 };

        let cp = build_cancel_plan(&v);
        // slots of 200 ms: pending -> 1, incoming at 400 ms -> 2, at 1000 ms -> 5
        assert_eq!(cp.ev, vec![(1, 2), (2, 1), (5, 3)]);
        assert_eq!(build_cancel_plan_at(&v, 0), cp);

        // one lock later: pending has risen; the 400 ms packet is due after the next lock; 1000 ms -> slot 4
        let s1 = build_cancel_plan_at(&v, 1);
        assert_eq!(s1.ev, vec![(1, 1), (4, 3)]);
        assert_eq!(s1.opp, shift_cancel_plan(&cp, 1).opp);
        assert_eq!(s1.clear_slots, cp.clear_slots);
        assert_eq!(s1.vuln_slots, cp.vuln_slots);

        // two slots later: only the 1000 ms packet remains (slot 3)
        assert_eq!(shift_cancel_plan(&cp, 2).ev, vec![(3, 3)]);
        // five slots later everything has come due
        assert!(build_cancel_plan_at(&v, 5).ev.is_empty());
    }
}

#[cfg(test)]
mod fc_cache_tests {
    use super::switch::{build_cancel_plan, build_plan, fc_searches, fc_searches_reset, OppFc};
    use v3core::game::{Incoming, PlayerState, View};
    use v3core::piece::Piece;

    fn theta_path() -> String { concat!(env!("CARGO_MANIFEST_DIR"), "/../runs/tune5/theta_snap_0850.json").to_string() }

    /// The pre-cache implementation of `OppFc::forecast` (incoming in the root and in the key), as the reference.
    fn reference_forecast(fc: &OppFc, v: &View, horizon_ms: u32) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
        let o = v.opp;
        let ov = View { me: o, opp: v.me, now: v.now };
        let root = v3core::ccsearch::root_from_view(&ov);
        let seed = (o.pieces as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (o.board.rows.iter().fold(0u64, |a, r| a.rotate_left(7) ^ *r as u64));
        let mut s = v3core::ccsearch::CcSearch::new_with_cap(root.clone(), fc.w.clone(), seed, fc.nodes.min(1 << 16));
        let mut fails = 0;
        while s.node_count() < fc.nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
        let mut sb = root;
        let mut t = if o.ren >= 0 { o.ready_at.max(o.last_lock + v3core::rules::rules().line_clear_ms) } else { o.ready_at };
        let t_end = t + 8000;
        let mut ev = Vec::new();
        let mut evg = Vec::new();
        for m in s.pv_moves() {
            let t_lock = t + m.time_ms;
            if t_lock + v3core::rules::rules().garbage_grace_ms > t_end { break; }
            let before = sb.inc;
            let (lines, atk, _, _) = v3core::ccsearch::advance(&mut sb, &m);
            let sent = atk.saturating_sub(before - sb.inc);
            if sent > 0 { ev.push((t_lock + v3core::rules::rules().garbage_grace_ms, sent)); }
            if atk > 0 { evg.push((t_lock, atk)); }
            t = t_lock + if lines > 0 { v3core::rules::rules().line_clear_ms } else { 0 };
        }
        let pick = |e: &Vec<(u32, u32)>| e.iter().copied().filter(|x| x.0 > v.now && x.0 <= v.now + horizon_ms).collect::<Vec<_>>();
        let gpick = |e: &Vec<(u32, u32)>| e.iter().copied().filter(|x| x.0 >= v.now && x.0 <= v.now + horizon_ms).collect::<Vec<_>>();
        (pick(&ev), gpick(&evg))
    }

    fn fuel_view(now: u32) -> (PlayerState, PlayerState) {
        let me = PlayerState::new(11, 5);
        let mut opp = PlayerState::new(12, 5);
        // a 1-wide well on column 3 (bottom four rows full except that column): the I piece clears four rows
        for y in 0..4 { opp.board.rows[y] = 1023 ^ (1 << 3); }
        opp.current = Piece::I;
        opp.queue = vec![Piece::O, Piece::T, Piece::L, Piece::J, Piece::S];
        opp.seen = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
        opp.hold = None;
        opp.b2b = false;
        opp.ren = -1;
        opp.pieces = 20;
        opp.ready_at = now;
        opp.last_lock = now;
        (me, opp)
    }

    #[test]
    fn oppfc_cache_ignores_incoming_and_matches_old_search() {
        let spec = format!("2#theta={};ren=20;pc=0", theta_path());
        let now = 12_000;
        let (me, mut opp) = fuel_view(now);
        let mut fc = OppFc::new(&spec);
        let ref_in = OppFc::new(&spec);
        let mut ev_nonempty = false;
        for (i, inc) in [(0u32, 0u32), (1, 3), (2, 30), (3, 0)].iter().enumerate() {
            opp.pending = inc.0;
            opp.incoming = if inc.1 > 0 { vec![Incoming { lines: inc.1, confirm_at: now + 500 }] } else { Vec::new() };
            let v = View { me: &me, opp: &opp, now };
            fc_searches_reset();
            let got = fc.forecast(&v, 2500);
            assert_eq!(fc_searches(), if i == 0 { 1 } else { 0 }, "iteration {i}: same position must reuse the search");
            let got_g = fc.forecast_gross(&v, 4000);
            let (want, _) = reference_forecast(&ref_in, &v, 2500);
            let (_, want_g) = reference_forecast(&ref_in, &v, 4000);
            assert_eq!(got, want, "net forecast with incoming {} differs (iteration {i})", opp.total_incoming());
            assert_eq!(got_g, want_g, "gross forecast with incoming {} differs (iteration {i})", opp.total_incoming());
            if !got.is_empty() { ev_nonempty = true; }
            // same opponent position again: no new search
            fc_searches_reset();
            let got2 = fc.forecast(&v, 2500);
            assert_eq!(got2, got);
            assert_eq!(fc_searches(), 0, "same position must hit the cache");
        }
        assert!(ev_nonempty, "fuel position must produce forecast events");
    }

    #[test]
    fn plan_and_cancel_share_one_cache() {
        let _g = crate::cfg_lock();
        let saved: Vec<(&str, Option<String>)> = ["V3_FC_THETA", "V3_CX_FC"].iter().map(|k| (*k, v3core::cfg::var(k).ok())).collect();
        let theta = std::fs::read_to_string(theta_path()).unwrap();
        v3core::cfg::set("V3_FC_THETA", Some(theta.trim()));
        v3core::cfg::set("V3_CX_FC", Some("1"));
        let now = 12_000;
        let (me, mut opp) = fuel_view(now);
        let v = View { me: &me, opp: &opp, now };
        fc_searches_reset();
        let _p = build_plan(&v, 3);
        let _c = build_cancel_plan(&v);
        assert_eq!(fc_searches(), 1, "build_plan and build_cancel_plan must share one search");
        // our attack adds incoming to the opponent: still the same opponent position, still one search
        opp.pending += 2;
        let v2 = View { me: &me, opp: &opp, now };
        let _p2 = build_plan(&v2, 3);
        let _c2 = build_cancel_plan(&v2);
        assert_eq!(fc_searches(), 1, "incoming-only change must reuse the cached search");
        for (k, v) in saved { v3core::cfg::set(k, v.as_deref()); }
    }
}
