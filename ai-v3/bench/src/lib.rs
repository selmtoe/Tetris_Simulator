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
    if let Ok(t) = std::env::var("V3_THETA") { apply_theta(&mut b.w, &t); }
    for kv in wspec.split(';') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == "theta" { apply_theta(&mut b.w, v); continue; }
            let v: i32 = v.parse().unwrap_or(0);
            match k { "st_hf" => b.w.st_hf = v, "st_intrude" => b.w.st_intrude = v, "st_seed3" => b.w.st_seed3 = v,
                      "combo" => b.w.combo_garbage = v, "top_half" => b.w.top_half = v, "height" => b.w.height = v,
                      "well" => b.w.well_depth = v, "ren" => b.w.ren_root = v, "renk" => b.w.ren_k = v as u8, _ => eprintln!("unknown {k}") }
        }
    }
    static S: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(11);
    b.seed = S.fetch_add(1000, std::sync::atomic::Ordering::SeqCst);
    b
}

pub fn make_bot(spec: &str) -> Box<dyn Bot> {
    if let Some(r) = spec.strip_prefix("cc") {
        let k: u32 = r.parse().unwrap_or(50);
        return Box::new(ccbridge::CcBot::new(k * 1000));
    }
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
    let s = std::fs::read_to_string(path).unwrap_or_default();
    let t: Vec<f64> = s.split(|c: char| c == '[' || c == ']' || c == ',').filter_map(|x| x.trim().parse().ok()).collect();
    if t.len() < 25 { eprintln!("theta file too short"); return; }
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
        let Ok(p) = std::env::var("V3_STARTS") else { return Vec::new() };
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
    use v3core::ccsearch::CcStyleBot;
    use v3core::features::{features_full, plan_floor, side_summary, NF};
    use v3core::game::{Bot, View};
    use v3core::movegen::Move;

    /// Stacking weights on top of `base`: reward fuel rows of the best 4-wide well, punish cells in the well
    /// above the fuel and punish line clears, so the bot builds fuel instead of clearing.
    pub fn stacker(base: &CcStyleBot, k: i32) -> CcStyleBot {
        let mut s = CcStyleBot::new(base.nodes);
        s.w = base.w.clone();
        s.w.st_hf = k; s.w.st_intrude = -k; s.w.st_seed3 = k;
        for i in 1..5 { s.w.clear[i] -= 3 * k; }
        s.w.tspin = [0, s.w.tspin[1] - 3 * k, s.w.tspin[2] - 3 * k, s.w.tspin[3] - 3 * k];
        s.w.combo_garbage = 0; s.w.st_floor = true; s.w.tall_ok = true;
        let e = |k: &str, d: i32| std::env::var(k).ok().and_then(|x| x.parse().ok()).unwrap_or(d);
        s.w.st_holecol = -e("V3_HOLECOL", k / 2);          // per cell above the fuel top over a buried hole
        s.w.ren_root = e("V3_SREN", 0); s.w.ren_k = e("V3_SRENK", 8) as u8; // REN-expectation rerank while stacking
        // a tall stack is the point: soften the height terms
        // building high on the sides is the point of stacking (danger is handled by the stop rules):
        // keep only a small share of the height terms (V3_TOPDIV, default 10)
        let td: i32 = std::env::var("V3_TOPDIV").ok().and_then(|x| x.parse().ok()).unwrap_or(10);
        s.w.top_half /= td; s.w.top_quarter /= td; s.w.height /= td; s.w.jeopardy /= td;
        // holes inside the fuel stack ruin the REN: make them very expensive (V3_HOLEX, default 5x)
        let hx: i32 = std::env::var("V3_HOLEX").ok().and_then(|x| x.parse().ok()).unwrap_or(5);
        s.w.cavity_cells *= hx; s.w.overhang_cells *= hx; s.w.covered_cells *= hx;
        if std::env::var("V3_FLAT").is_ok() { s.w.bumpiness /= 4; s.w.bumpiness_sq /= 4; s.w.well_depth = 0; s.w.row_transitions /= 2; }
        s.label = format!("stack{k}");
        s
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Mode { Normal, Stack, Ren, Done }

    /// What happened at the branch point (side features) and during stacking.
    #[derive(Clone, Default)]
    pub struct BranchInfo { pub mode_now: u8, pub stop_f: Vec<f32>, pub t: u32, pub f: Vec<f32>, pub stack_pieces: u32, pub fuel_reached: i32, pub stack_end_t: u32, pub stop_reason: u8 }

    /// Plays `normal`; from decision `at` on (if Some) it stacks with `stack` until the 4-wide fuel reaches
    /// `target` rows, the stack gets too high, or `max_pieces` were stacked; then `normal` again.
    pub struct Switch {
        pub normal: Box<dyn Bot>, pub stack: CcStyleBot, pub renner: CcStyleBot, pub ren_started: bool, pub ren_wait: u32, pub restarts: u32, pub e_max: f32, pub force_stop: Option<u32>, pub at: Option<u32>, pub target: i32, pub max_pieces: u32, pub max_h: i32,
        pub mode: Mode, pub n: u32, pub info: Arc<Mutex<BranchInfo>>,
    }
    impl Bot for Switch {
        fn name(&self) -> String { format!("switch({})", self.normal.name()) }
        fn reset(&mut self) { self.normal.reset(); self.stack.reset(); self.renner.reset(); self.mode = Mode::Normal; self.n = 0; self.ren_started = false; self.ren_wait = 0; self.restarts = 0; self.e_max = 0.0; }
        fn seed_game(&mut self, s: u64) { self.normal.seed_game(s); self.stack.seed_game(s ^ 0x5151); self.renner.seed_game(s ^ 0x7373); }
        fn choose(&mut self, v: &View) -> Option<Move> {
            let m = self.choose_inner(v);
            let code = match self.mode { Mode::Normal => 0, Mode::Stack => 1, Mode::Ren => 2, Mode::Done => 3 };
            self.info.lock().unwrap().mode_now = code;
            m
        }
    }
    impl Switch {
        fn choose_inner(&mut self, v: &View) -> Option<Move> {
            let me = v.me;
            if self.mode == Mode::Normal && self.at == Some(self.n) {
                let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                let mut f = [0f32; NF];
                let bag = v3core::ccsearch::root_from_view(v).bag;
                features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                let mut i = self.info.lock().unwrap();
                i.t = v.now; i.f = f.to_vec();
                self.mode = Mode::Stack;
                self.stack.w.st_well = match std::env::var("V3_WELL").ok().and_then(|x| x.parse::<i8>().ok()) { Some(w) => w, None => plan_floor(&me.board, 4, None).s as i8 };
            }
            self.n += 1;
            if self.mode == Mode::Stack {
                let p = plan_floor(&me.board, 4, Some(self.stack.w.st_well as i32));
                let h = me.board.height_max() as i32 + me.pending as i32;
                let mut i = self.info.lock().unwrap();
                let stop_inc: u32 = std::env::var("V3_STOP_INC").ok().and_then(|x| x.parse().ok()).unwrap_or(u32::MAX);
                let floor_max: i32 = std::env::var("V3_FLOORMAX").ok().and_then(|x| x.parse().ok()).unwrap_or(99);
                let min_fuel: i32 = std::env::var("V3_MIN_FUEL").ok().and_then(|x| x.parse().ok()).unwrap_or(0);
                // REN expectation if the REN started now (executor's own evaluation, seed building included)
                let egoal: f32 = std::env::var("V3_EGOAL").ok().and_then(|x| x.parse().ok()).unwrap_or(99.0);
                let edrop: f32 = std::env::var("V3_EDROP").ok().and_then(|x| x.parse().ok()).unwrap_or(99.0);
                let emin: f32 = std::env::var("V3_EMIN").ok().and_then(|x| x.parse().ok()).unwrap_or(8.0);
                let e = if egoal < 99.0 || edrop < 99.0 || std::env::var("V3_ELOG").is_ok() { ren_exec_best(v).map_or(0.0, |b| b.0) } else { 0.0 };
                if e > self.e_max { self.e_max = e; }
                if std::env::var("V3_ELOG").is_ok() { eprintln!("ELOG n{} fuel {} h {} e {:.2} emax {:.2} inc {}", self.n, p.hf, h, e, self.e_max, me.total_incoming() + me.pending); }
                let reason = if e >= egoal { 8 } else if self.e_max >= emin && self.e_max - e >= edrop { 9 } else if p.hf >= self.target { 1 } else if h >= self.max_h { 2 } else if i.stack_pieces >= self.max_pieces { 3 }
                    else if me.total_incoming() + me.pending >= stop_inc && p.hf >= min_fuel { 4 }
                    else if p.g + (me.total_incoming() + me.pending) as i32 >= floor_max { 5 }
                    else if self.force_stop == Some(i.stack_pieces) { 7 } else { 0 };
                if reason != 0 {
                    i.fuel_reached = p.hf; i.stack_end_t = v.now; i.stop_reason = reason;
                    {
                        let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
                        let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
                        let mut f = [0f32; NF];
                        let bag = v3core::ccsearch::root_from_view(v).bag;
                        features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
                        i.stop_f = f.to_vec();
                    }
                    self.mode = Mode::Ren;
                    if std::env::var("V3_DUMP").is_ok() { eprintln!("STACK END n{} fuel {} well {} seeds {} intrude {} pending {} incoming {}
{:?}", self.n, p.hf, p.s, p.seeds, p.intrude, me.pending, me.total_incoming(), me.board); }
                } else {
                    i.stack_pieces += 1;
                    drop(i);
                    let m = self.stack.choose(v);
                    // keep the normal bot's per-move seed stream in step is not needed after the branch
                    return m;
                }
            }
            if self.mode == Mode::Ren {
                // REN executor: runs while the REN continues; gives up if it has not started within 6 pieces
                if me.ren >= 0 { self.ren_started = true; }
                // REN broke but the well still holds fuel: start again (the executor may rebuild a seed first)
                let max_restarts: u32 = std::env::var("V3_RESTARTS").ok().and_then(|x| x.parse().ok()).unwrap_or(3);
                if self.ren_started && me.ren < 0 && self.restarts < max_restarts
                    && plan_floor(&me.board, 4, Some(self.stack.w.st_well as i32)).hf >= 3 {
                    self.restarts += 1; self.ren_started = false; self.ren_wait = 0;
                    if std::env::var("V3_DUMP").is_ok() { eprintln!("REN RESTART n{}", self.n); }
                }
                if (self.ren_started && me.ren < 0) || (!self.ren_started && self.ren_wait >= 6) {
                    self.mode = Mode::Done;
                    if std::env::var("V3_DUMP").is_ok() { eprintln!("REN END n{} pieces-in-ren {} pending {} incoming {} cur {:?} q {:?} hold {:?}
{:?}", self.n, self.ren_wait, me.pending, me.total_incoming(), me.current, &me.queue, me.hold, me.board); }
                }
                else {
                    self.ren_wait += 1;
                    if std::env::var("V3_DUMP").is_ok() { eprintln!("  ren-mode n{} ren {} cur {:?} q {:?} hold {:?} pend {}", self.n, me.ren, me.current, &me.queue, me.hold, me.pending); }
                    if std::env::var("V3_REXEC").map_or(true, |x| x != "0") {
                        if let Some(m) = ren_exec(v) { return Some(m); }
                    }
                    return self.renner.choose(v);
                }
            }
            self.normal.choose(v)
        }
    }

    /// REN executor: among the clearing placements now, the one with the most expected further
    /// clears (exact DFS over the visible window, then virtual-next rollouts), ties by attack.
    /// None = no clearing placement.
    pub fn ren_exec(v: &View) -> Option<Move> { ren_exec_best(v).map(|b| b.1) }

    /// `ren_exec` with its value: expected REN length (clears) if the REN is started from this position now.
    pub fn ren_exec_best(v: &View) -> Option<(f32, Move)> {
        use v3core::ren::{RenSearch, ren_expect_with};
        let me = v.me;
        let samples: usize = std::env::var("V3_RSAMP").ok().and_then(|x| x.parse().ok()).unwrap_or(12);
        let bag = v3core::ccsearch::root_from_view(v).bag;
        let mut seq = vec![me.current]; seq.extend_from_slice(&me.queue);
        let mut s = RenSearch::new();
        let kids = s.root_children(&me.board, &seq, me.hold, me.b2b, me.ren);
        let mut rng = v3core::game::Rng::new(v.now as u64 ^ 0x9e37);
        let mut best: Option<(f32, Move)> = None;
        for c in &kids {
            if v3core::rules::lock_out(&c.mv.pl) { continue; }
            let rest = &seq[c.consumed as usize..];
            let val = if rest.is_empty() { 1.0 } else {
                s.clear();
                let (cl, at) = ren_expect_with(&mut s, &c.board, rest[0], &rest[1..], c.hold, c.ren, c.b2b, bag, samples, &mut rng);
                1.0 + cl + 0.01 * (at + c.attack as f32)
            };
            if best.as_ref().map_or(true, |(b, _)| val > *b) { best = Some((val, c.mv)); }
        }
        // Before the REN has started: a non-clearing placement inside the well (building the seed)
        // competes on the same scale (expected REN from here), minus a small cost for the delay.
        if me.ren < 0 && std::env::var("V3_RSEED").map_or(true, |x| x != "0") {
            let well = std::env::var("V3_WELL").ok().and_then(|x| x.parse::<i32>().ok()).unwrap_or(3);
            let delay: f32 = std::env::var("V3_RSEED_COST").ok().and_then(|x| x.parse().ok()).unwrap_or(0.3);
            let opts: Vec<(v3core::piece::Piece, bool, Option<v3core::piece::Piece>, usize)> = {
                let mut o = vec![(me.current, false, me.hold, 1usize)];
                match me.hold { Some(h) if h != me.current => o.push((h, true, Some(me.current), 1)), None if seq.len() >= 2 => o.push((seq[1], true, Some(me.current), 2)), _ => {} }
                o
            };
            let mut moves = Vec::new();
            for (p, used_hold, nh, consumed) in opts {
                moves.clear();
                v3core::movegen::gen_piece(&me.board, p, false, &mut moves);
                for m in &moves {
                    if v3core::rules::lock_out(&m.pl) { continue; }
                    let cells = v3core::piece::CELLS.get(m.pl.piece, m.pl.rot);
                    if !cells.iter().all(|&(dx, _)| { let x = m.pl.x as i32 + dx as i32; x >= well && x < well + 4 }) { continue; }
                    let mut nb = me.board;
                    if nb.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) != 0 { continue; }
                    let rest = &seq[consumed..];
                    if rest.is_empty() { continue; }
                    s.clear();
                    let (cl, at) = ren_expect_with(&mut s, &nb, rest[0], &rest[1..], nh, -1, me.b2b, bag, samples, &mut rng);
                    let val = cl + 0.01 * at - delay;
                    if best.as_ref().map_or(true, |(b, _)| val > *b) { let mut mv = *m; mv.hold = used_hold; best = Some((val, mv)); }
                }
            }
        }
        best
    }

    /// Switch bot for `me` (an ownK... spec): stacks from decision `at` to `target` fuel rows, then RENs.
    pub fn make_switch(me: &str, k: i32, target: i32, at: Option<u32>, max_h: i32) -> (Switch, Arc<Mutex<BranchInfo>>) {
        let base = crate::make_own(me.strip_prefix("own").expect("me must be ownK..."));
        let st = stacker(&base, k);
        let rn = renner(&base);
        let info = Arc::new(Mutex::new(BranchInfo::default()));
        (Switch { normal: Box::new(base), stack: st, renner: rn, ren_started: false, ren_wait: 0, restarts: 0, e_max: 0.0, force_stop: None, at, target, max_pieces: 60, max_h,
                  mode: Mode::Normal, n: 0, info: info.clone() }, info)
    }

    /// REN executor weights (tested on tall 4-wide starts: longest RENs).
    pub fn renner(base: &CcStyleBot) -> CcStyleBot {
        let mut r = CcStyleBot::new(base.nodes);
        let e = |k: &str, d: i32| std::env::var(k).ok().and_then(|x| x.parse().ok()).unwrap_or(d);
        r.w = base.w.clone(); r.w.combo_garbage = e("V3_RCOMBO", 500); r.w.ren_root = e("V3_RREN", 60); r.w.ren_k = e("V3_RK", 5) as u8; r.w.tall_ok = true; r.label = "renner".into();
        r
    }
}
