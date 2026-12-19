//! VNet chooser for the Switch (AZ-PREP-TASKS P5-1).
//!
//! The chooser receives the candidate list built by the switch (Normal moves from `cands::normal_cands`; mode
//! candidates can be appended to the same list by another generator) and picks one candidate by the net's value:
//! `score = P(win) - lambda * P(loss)` from `encode_state` + `encode_cand`. It only overrides the rule's choice
//! when the net's best eligible candidate beats the rule candidate by `V3_VNET_EPS`; a candidate whose line
//! `dies` is never picked while a surviving candidate exists.
//!
//! Settings: `V3_VNET` = weights file (enables the chooser), `V3_VNET_LAMBDA` (default 3.0),
//! `V3_VNET_EPS` (default 0.0). Without `V3_VNET` `make_switch` installs no chooser and nothing changes.
use crate::switch::{Cand, Mode, ModeAt, ModeChooser};
pub use crate::switch::CandScope;
/// Alias for [`CandScope`] (the chooser's `V3_VNET_SCOPE` setting).
pub type VNetScope = CandScope;
use v3core::encode::{encode_cand, encode_state, Tools, CAND, STATE};
use v3core::game::View;
use v3core::vnet::{wdl_probs, Scratch, VNet};

/// The scoring/candidate count constant used by `cands::normal_cands` for the search-value scale (the eval's
/// k = 600, as in the other candidate tools).
pub const SEARCH_SCALE: f32 = 600.0;

/// A valid random-weights VNet file with the default v3 Conv2d model shape, for smoke tests: delegates to
/// `v3core::vnet::random_v3_bytes` (deterministic for a seed, weights in [-0.02, 0.02)).
pub fn random_weights_bytes(seed: u32) -> Vec<u8> {
    v3core::vnet::random_v3_bytes(seed)
}

/// A net built into the program (the browser build has no file system): `V3_VNET=embedded:<name>` uses it.
static EMBEDDED_NET: std::sync::OnceLock<VNet> = std::sync::OnceLock::new();

/// Register the embedded net (first call wins).
pub fn register_embedded_net(net: VNet) { let _ = EMBEDDED_NET.set(net); }

pub struct VNetChooser {
    net: VNet,
    scratch: Scratch,
    lambda: f32,
    eps: f32,
    /// weight of the policy log-probability in the score (`V3_VNET_POL_W`, default 0.0)
    pub pol_w: f32,
    /// loss-rate safety guard (`V3_VNET_MAX_DLOSS`, default 0.02)
    pub max_dloss: f32,
    /// candidate scope (`V3_VNET_SCOPE`: all | mode | mode_start | mode_stack | normal)
    pub scope: CandScope,
    /// allow non-rule `CandMode::Pc` candidates (`V3_VNET_PC`, default true)
    pub allow_pc: bool,
}

impl Clone for VNetChooser {
    fn clone(&self) -> Self { VNetChooser { net: self.net.clone(), scratch: Scratch::default(), lambda: self.lambda, eps: self.eps, pol_w: self.pol_w, max_dloss: self.max_dloss, scope: self.scope, allow_pc: self.allow_pc } }
}

/// Per-candidate evaluation of the chooser net (real `Tools` state input).
#[derive(Clone, Copy, Debug)]
pub struct CandEval { pub score: f32, pub wdl: [f32; 3], pub log_pi: f32 }

fn env_f32(k: &str, d: f32) -> f32 {
    match v3core::cfg::var(k) {
        Ok(s) => s.trim().parse().unwrap_or_else(|_| panic!("{k}: bad value {s:?}")),
        Err(_) => d,
    }
}

impl VNetChooser {
    pub fn new(net: VNet, lambda: f32, eps: f32) -> VNetChooser {
        VNetChooser { net, scratch: Scratch::default(), lambda, eps, pol_w: 0.0, max_dloss: 0.02, scope: CandScope::All, allow_pc: true }
    }

    /// Load from `V3_VNET` and read `V3_VNET_LAMBDA` / `V3_VNET_EPS` / `V3_VNET_POL_W` / `V3_VNET_MAX_DLOSS` /
    /// `V3_VNET_SCOPE` / `V3_VNET_PC` (default `all` / `1`; invalid values panic).
    pub fn from_env() -> VNetChooser {
        let path = v3core::cfg::var("V3_VNET").unwrap_or_else(|_| panic!("V3_VNET: no weights file"));
        let net = if path.trim().starts_with("embedded:") {
            EMBEDDED_NET.get().unwrap_or_else(|| panic!("V3_VNET={path}: no embedded net registered")).clone()
        } else {
            VNet::load(path.trim()).unwrap_or_else(|e| panic!("V3_VNET: {e}"))
        };
        VNetChooser::from_env_with_net(net)
    }

    /// [`VNetChooser::from_env`] with an already loaded net (the browser build embeds the weights; there is no
    /// file system): reads the same `V3_VNET_*` settings.
    pub fn from_env_with_net(net: VNet) -> VNetChooser {
        let mut ch = VNetChooser::new(net, env_f32("V3_VNET_LAMBDA", 3.0), env_f32("V3_VNET_EPS", 0.0));
        ch.pol_w = env_f32("V3_VNET_POL_W", 0.0);
        ch.max_dloss = env_f32("V3_VNET_MAX_DLOSS", 0.02);
        ch.scope = CandScope::parse(&v3core::cfg::var("V3_VNET_SCOPE").unwrap_or_else(|_| "all".into()))
            .unwrap_or_else(|e| panic!("{e}"));
        ch.allow_pc = match v3core::cfg::var("V3_VNET_PC") {
            Err(_) => true,
            Ok(s) => {
                let lc = s.trim().to_ascii_lowercase();
                match lc.as_str() {
                    "" | "1" | "true" | "yes" => true,
                    "0" | "false" | "no" => false,
                    _ => panic!("V3_VNET_PC: bad value {s:?}"),
                }
            }
        };
        ch
    }

    /// Evaluate every candidate with the real state `Tools`: WDL probabilities, policy log-probability and
    /// `score = P(win) - lambda * P(loss) + pol_w * log_pi`.
    pub fn eval_cands(&mut self, v: &View, tools: &Tools, cands: &[Cand]) -> Vec<CandEval> {
        let mut st = Vec::with_capacity(STATE);
        encode_state(v.me, v.opp, v.now, tools, &mut st);
        let mut ca = Vec::with_capacity(cands.len() * CAND);
        for (_, info) in cands { encode_cand(info, &mut ca); }
        let outs = self.net.eval(&st, &ca, &mut self.scratch);
        if outs.is_empty() { return Vec::new(); }
        // log_softmax over the policy logits of the allowed candidates (V3_VNET_PC=0 excludes non-rule Pc).
        let allowed = |i: usize| {
            self.allow_pc
                || cands
                    .get(i)
                    .map_or(false, |(_, c)| c.mode != v3core::encode::CandMode::Pc)
        };
        let any_allowed = (0..outs.len()).any(|i| allowed(i));
        let m = outs
            .iter()
            .enumerate()
            .filter(|(i, _)| !any_allowed || allowed(*i))
            .map(|(_, o)| o.logit)
            .fold(f32::NEG_INFINITY, f32::max);
        let z: f32 = outs
            .iter()
            .enumerate()
            .filter(|(i, _)| !any_allowed || allowed(*i))
            .map(|(_, o)| (o.logit - m).exp())
            .sum();
        let lse = m + z.ln();
        let (lambda, pol_w) = (self.lambda, self.pol_w);
        outs.iter().map(|o| {
            let p = wdl_probs(&o.wdl);
            let log_pi = o.logit - lse;
            CandEval { score: p[0] - lambda * p[2] + pol_w * log_pi, wdl: p, log_pi }
        }).collect()
    }

    /// Net value score of every candidate (`P(win) - lambda * P(loss) + pol_w * log_pi`), in candidate order.
    pub fn scores(&mut self, v: &View, tools: &Tools, cands: &[Cand]) -> Vec<f32> {
        self.eval_cands(v, tools, cands).into_iter().map(|e| e.score).collect()
    }
}

impl VNetChooser {
    /// The chooser's pick (an index into `cands`); `rule` when the net does not beat the rule choice by eps.
    pub fn pick(&mut self, v: &View, tools: &Tools, _n: u32, cands: &[Cand], rule: usize) -> usize {
        if cands.len() <= 1 || rule >= cands.len() { return rule; }
        let evals = self.eval_cands(v, tools, cands);
        let allowed = |i: usize| {
            self.allow_pc || i == rule || cands[i].1.mode != v3core::encode::CandMode::Pc
        };
        // safety gate 1: a candidate whose line dies is out while some allowed candidate survives
        let any_survives = cands
            .iter()
            .enumerate()
            .any(|(i, (_, c))| allowed(i) && !c.dies);
        // safety gate 2: never accept a candidate with a much higher loss rate than a surviving rule move
        let rule_dies = cands[rule].1.dies;
        let rule_loss = evals[rule].wdl[2];
        let eligible = |i: usize| {
            if !allowed(i) { return false; }
            if any_survives && cands[i].1.dies { return false; }
            if !rule_dies && i != rule && evals[i].wdl[2] > rule_loss + self.max_dloss { return false; }
            true
        };
        let mut best: Option<usize> = None;
        for i in 0..cands.len() {
            if !eligible(i) { continue; }
            match best {
                None => best = Some(i),
                // strict >: ties keep the earlier candidate (the list order is deterministic)
                Some(b) => if evals[i].score > evals[b].score { best = Some(i); },
            }
        }
        let Some(b) = best else { return rule; };
        if b == rule || !(evals[b].score > evals[rule].score + self.eps) { return rule; }
        b
    }

}

impl ModeChooser for VNetChooser {
    /// V3_VNET only replaces the move selection for now; the mode decisions stay with the rules (mode candidates
    /// are added to the candidate list by a later job, through `choose_candidate`).
    fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode { rule }

    fn wants_candidates(&self) -> bool { true }

    fn candidate_scope(&self) -> CandScope { self.scope }

    fn wants_candidates_in(&self, mode: Mode, _n: u32) -> bool {
        match self.scope {
            CandScope::All => true,
            CandScope::Mode => matches!(mode, Mode::Normal | Mode::Stack),
            CandScope::ModeStart => mode == Mode::Normal,
            CandScope::ModeStack => mode == Mode::Stack,
            CandScope::Normal => matches!(mode, Mode::Normal | Mode::Done),
        }
    }

    fn choose_candidate(&mut self, v: &View, tools: &Tools, n: u32, cands: &[Cand], rule: usize) -> Option<usize> {
        // the rule's own choice goes through the unchanged production path
        let p = self.pick(v, tools, n, cands, rule);
        if p == rule { None } else { Some(p) }
    }

    fn box_clone(&self) -> Box<dyn ModeChooser> { Box::new(self.clone()) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::switch::{make_switch, Mode, ModeAt, Switch};
    use v3core::encode::CandMode;
    use v3core::game::{Bot, PlayerState};
    use v3core::movegen::Move;
    use v3core::board::Board;
    use v3core::piece::Piece;

    fn cand(mv: Move, dies: bool) -> Cand {
        (mv, v3core::encode::CandInfo { mode: CandMode::Normal, hold: false, time_ms: 100, lines: 0, attack: 0,
            after: Board::default(), line_len: 1, rose: 0, dies, search_value: 0.0,
            wait: v3core::encode::WaitKind::None, tb_ms: 0, confirm_by_lock: 0, opp_wait_attack: 0.0, plan: None })
    }

    #[test]
    fn safety_gate_and_eps() {
        let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(7)).unwrap(), 3.0, 0.0);
        let me = PlayerState::new(5, 5);
        let op = PlayerState::new(6, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        // a few legal moves from the empty board (movegen is deterministic)
        let mut ms = Vec::new();
        v3core::movegen::gen_moves(&me.board, me.current, None, None, true, &mut ms);
        let c: Vec<Cand> = ms.iter().take(6).enumerate().map(|(i, &m)| {
            let mut x = cand(m, false);
            x.1.time_ms = 50 + 37 * i as u32;
            x.1.attack = i as u32;
            x.1.search_value = i as f32 * 0.1;
            x
        }).collect();
        let tools = Tools::default();
        // eps huge: always the rule candidate
        ch.eps = 1e9;
        for r in 0..c.len() { assert_eq!(ch.pick(&v, &tools, 0, &c, r), r); }
        // eps 0: the choice is the best-scoring eligible candidate (recompute independently)
        ch.eps = 0.0;
        let sc = ch.scores(&v, &tools, &c);
        let mut best = 0usize;
        for i in 1..c.len() { if sc[i] > sc[best] { best = i; } }
        assert!(sc.iter().any(|&x| x != sc[best]), "random weights should give distinct scores: {sc:?}");
        // rule = the worst-scoring candidate, so the net's best must override it
        let mut rule = 0usize;
        for i in 1..c.len() { if sc[i] < sc[rule] { rule = i; } }
        let expected = if best != rule { best } else { rule };
        assert_eq!(ch.pick(&v, &tools, 0, &c, rule), expected);
        // pol_w contribution: score = P(win) - lambda*P(loss) + pol_w * log_pi
        let ev0 = ch.eval_cands(&v, &tools, &c);
        let mut chp = ch.clone();
        chp.pol_w = 0.5;
        let evp = chp.eval_cands(&v, &tools, &c);
        for i in 0..c.len() {
            assert!((evp[i].log_pi - ev0[i].log_pi).abs() < 1e-6);
            assert!((evp[i].score - (ev0[i].score + 0.5 * ev0[i].log_pi)).abs() < 1e-5, "pol_w score mismatch at {i}");
        }
        assert!(ev0.iter().any(|e| e.log_pi != 0.0), "policy log-probs should be non-trivial");
        // max_dloss guard: with the rule surviving, candidates whose loss probability is above the rule's
        // plus max_dloss are refused
        let mut rule_low = 0usize;
        for i in 1..c.len() { if ev0[i].wdl[2] < ev0[rule_low].wdl[2] { rule_low = i; } }
        let mut best = 0usize;
        for i in 1..c.len() { if ev0[i].score > ev0[best].score { best = i; } }
        let mut chg = ch.clone();
        chg.max_dloss = 0.02;
        let p_guard = chg.pick(&v, &tools, 0, &c, rule_low);
        if best != rule_low && ev0[best].wdl[2] > ev0[rule_low].wdl[2] + chg.max_dloss {
            assert_ne!(p_guard, best, "loss-rate guard must refuse the high-loss candidate");
        }
        // a very negative max_dloss refuses every non-rule candidate with a higher loss than rule - 1
        let mut chn = ch.clone();
        chn.max_dloss = -1.0;
        assert_eq!(chn.pick(&v, &tools, 0, &c, rule_low), rule_low, "all non-rule candidates have higher loss than rule-1");
        // a huge max_dloss disables the guard: the net's best candidate can override the rule
        let mut chh = ch.clone();
        chh.max_dloss = 1e9;
        let p_noguard = chh.pick(&v, &tools, 0, &c, rule_low);
        assert_eq!(p_noguard, if best != rule_low { best } else { rule_low });
        // safety gate: the net's best candidate dies; the best survivor must be picked instead
        let mut g = c.clone();
        g[best].1.dies = true;
        let mut best_surv = None;
        for i in 0..g.len() {
            if g[i].1.dies { continue; }
            match best_surv { None => best_surv = Some(i), Some(b) => if ev0[i].score > ev0[b].score { best_surv = Some(i); } }
        }
        let pick = ch.pick(&v, &tools, 0, &g, rule);
        assert!(!g[pick].1.dies);
        assert_eq!(pick, if best_surv.unwrap() != rule && ev0[best_surv.unwrap()].score > ev0[rule].score + ch.eps { best_surv.unwrap() } else { rule });
        // if every line dies, a dying candidate is allowed (no survivor exists)
        for x in g.iter_mut() { x.1.dies = true; }
        let pick_all_die = ch.pick(&v, &tools, 0, &g, rule);
        assert!(pick_all_die < g.len());
    }

    #[test]
    fn switch_vnet_eps_huge_matches_production_and_picks_legal() {
        // weights file for the env-driven path (same random net as above)
        let dir = std::env::temp_dir().join(format!("v3az_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random.az");
        std::fs::write(&path, random_weights_bytes(11)).unwrap();
        let _g = crate::cfg_lock();
        let old = |k: &str| v3core::cfg::var(k).ok();
        let saved: Vec<(String, Option<String>)> = ["V3_VNET", "V3_VNET_EPS", "V3_REUSE", "V3_SURV", "V3_PLAN", "V3_PRED", "V3_TIMECAP", "V3_FC_THETA", "V3_THETA"]
            .iter().map(|k| (k.to_string(), old(k))).collect();
        let zero_theta = format!("[{}]", std::iter::repeat("0").take(26).collect::<Vec<_>>().join(","));
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_THETA", None);
        for k in ["V3_SURV", "V3_PLAN", "V3_PRED"] { v3core::cfg::set(k, None); }
        v3core::cfg::set("V3_TIMECAP", Some("2000"));
        v3core::cfg::set("V3_REUSE", Some("1"));
        let me_spec = "own1#ren=20";
        let play = |vnet: Option<&str>, eps: Option<&str>| -> Vec<Option<Move>> {
            v3core::cfg::set("V3_VNET", vnet);
            v3core::cfg::set("V3_VNET_EPS", eps);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            let mut opp = crate::make_bot("own1#ren=20;pc=0");
            // the bot's own make_own seed counter advances per construction: pin the seeds so the two runs
            // (production and V3_VNET) search the same trees
            sw.seed_game(4242);
            opp.seed_game(4243);
            let mut bots: [Box<dyn Bot>; 2] = [Box::new(sw), opp];
            let mut ms = Vec::new();
            // a hand-driven short sequence: same deterministic views for both runs
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            for t in 0..8u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = bots[0].choose(&view);
                ms.push(m);
                if let Some(mv) = m {
                    // legality: the move's placement fits the board and pieces
                    assert!(st[0].board.fits(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32), "illegal move {mv:?}");
                    let (_, lock) = v3core::game::apply_move(&mut st[0], &mv, t * 400);
                    let mut om = Vec::new();
                    v3core::movegen::gen_moves(&st[1].board, st[1].current, st[1].hold, st[1].queue.first().copied(), true, &mut om);
                    if let Some(&o) = om.first() { v3core::game::apply_move(&mut st[1], &o, t * 400); }
                    st[0].ready_at = lock; st[1].ready_at = lock;
                    st[0].last_lock = lock; st[1].last_lock = lock;
                }
            }
            ms
        };
        let prod = play(None, None);
        let huge = play(Some(path.to_str().unwrap()), Some("1000000"));
        assert_eq!(huge, prod, "eps = huge must match production");
        let net = play(Some(path.to_str().unwrap()), Some("0"));
        assert!(net.iter().all(|m| m.is_some()), "the net chooser must always return a legal move");
        // eps very negative forces the net's best over the rule: the chooser must actually be able to override
        let forced = play(Some(path.to_str().unwrap()), Some("-1000000"));
        assert_ne!(forced, prod, "the V3_VNET chooser never overrode the rule choice");

        // ---- Stack turns: eps huge matches production move-for-move and mode-for-mode ----
        let stack_run = |vnet: Option<&str>, eps: Option<&str>| -> (Vec<Option<Move>>, Vec<Mode>) {
            v3core::cfg::set("V3_VNET", vnet);
            v3core::cfg::set("V3_VNET_EPS", eps);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = 0; sw.stack.w.st_well = 3;
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..6u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                if let Some(mv) = m {
                    assert!(st[0].board.fits(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32), "illegal Stack move {mv:?}");
                    let (_, lock) = v3core::game::apply_move(&mut st[0], &mv, t * 400);
                    let mut om = Vec::new();
                    v3core::movegen::gen_moves(&st[1].board, st[1].current, st[1].hold, st[1].queue.first().copied(), true, &mut om);
                    if let Some(&o) = om.first() { v3core::game::apply_move(&mut st[1], &o, t * 400); }
                    st[0].ready_at = lock; st[1].ready_at = lock; st[0].last_lock = lock; st[1].last_lock = lock;
                }
            }
            (ms, modes)
        };
        let sprod = stack_run(None, None);
        let shuge = stack_run(Some(path.to_str().unwrap()), Some("1000000"));
        assert_eq!(shuge.0, sprod.0, "eps = huge must match production in Stack mode");
        assert_eq!(shuge.1, sprod.1, "Stack mode sequence must match production");
        assert!(sprod.1.iter().any(|m| *m == Mode::Stack), "Stack scenario must exercise Stack mode: {:?}", sprod.1);

        // ---- Ren turns: eps huge matches production and never drops Ren to Normal ----
        let ren_run = |vnet: Option<&str>, eps: Option<&str>| -> (Vec<Option<Move>>, Vec<Mode>) {
            v3core::cfg::set("V3_VNET", vnet);
            v3core::cfg::set("V3_VNET_EPS", eps);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Ren; sw.ren_started = false; sw.ren_wait = 0; sw.stack.w.st_well = 3;
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            for y in 0..4 { st[0].board.rows[y] = 1023 ^ (1 << 3); }
            st[0].current = Piece::I;
            st[0].queue = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J];
            st[0].seen = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..6u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                if let Some(mv) = m {
                    assert!(st[0].board.fits(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32), "illegal Ren move {mv:?}");
                    let (_, lock) = v3core::game::apply_move(&mut st[0], &mv, t * 400);
                    let mut om = Vec::new();
                    v3core::movegen::gen_moves(&st[1].board, st[1].current, st[1].hold, st[1].queue.first().copied(), true, &mut om);
                    if let Some(&o) = om.first() { v3core::game::apply_move(&mut st[1], &o, t * 400); }
                    st[0].ready_at = lock; st[1].ready_at = lock; st[0].last_lock = lock; st[1].last_lock = lock;
                }
            }
            (ms, modes)
        };
        let rprod = ren_run(None, None);
        let rhuge = ren_run(Some(path.to_str().unwrap()), Some("1000000"));
        assert_eq!(rhuge.0, rprod.0, "eps = huge must match production in Ren mode");
        assert_eq!(rhuge.1, rprod.1, "Ren mode sequence must match production (prod {:?}, vnet {:?})", rprod.1, rhuge.1);
        assert!(rhuge.1.iter().all(|m| *m != Mode::Normal), "eps = huge in Ren mode must never drop to Mode::Normal: {:?}", rhuge.1);
        assert!(rhuge.1.iter().any(|m| *m == Mode::Ren || *m == Mode::Done), "Ren scenario must exercise Ren mode: {:?}", rhuge.1);
        for (k, val) in saved { v3core::cfg::set(&k, val.as_deref()); }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spy chooser: captures the `Tools` passed to `choose_candidate` (and optionally the candidate modes/dies).
    struct Spy {
        tools: std::sync::Arc<std::sync::Mutex<Option<Tools>>>,
        cands: std::sync::Arc<std::sync::Mutex<Vec<(CandMode, bool, bool)>>>,
        rule: std::sync::Arc<std::sync::Mutex<usize>>,
        pick: Option<fn(&[Cand]) -> Option<usize>>,
        scope: CandScope,
    }
    impl ModeChooser for Spy {
        fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode { rule }
        fn wants_candidates(&self) -> bool { true }
        fn candidate_scope(&self) -> CandScope { self.scope }
        fn wants_candidates_in(&self, mode: Mode, _n: u32) -> bool {
            match self.scope {
                CandScope::All => true,
                CandScope::Mode => matches!(mode, Mode::Normal | Mode::Stack),
                CandScope::ModeStart => mode == Mode::Normal,
                CandScope::ModeStack => mode == Mode::Stack,
                CandScope::Normal => matches!(mode, Mode::Normal | Mode::Done),
            }
        }
        fn choose_candidate(&mut self, _v: &View, tools: &Tools, _n: u32, cands: &[Cand], rule: usize) -> Option<usize> {
            *self.tools.lock().unwrap() = Some(tools.clone());
            *self.cands.lock().unwrap() = cands.iter().map(|c| (c.1.mode, c.1.dies, c.1.plan.is_some())).collect();
            *self.rule.lock().unwrap() = rule;
            (self.pick.unwrap())(cands)
        }
        fn box_clone(&self) -> Box<dyn ModeChooser> {
            Box::new(Spy { tools: self.tools.clone(), cands: self.cands.clone(), rule: self.rule.clone(), pick: self.pick, scope: self.scope })
        }
    }

    #[test]
    fn wake_action_passes_real_wake_feat() {
        crate::test_theta();
        let _g = crate::cfg_lock();
        let saved: Vec<(String, Option<String>)> = ["V3_FC_THETA", "V3_VNET", "V3_PLAN", "V3_SURV", "V3_PRED", "V3_TRIG"].iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect();
        v3core::cfg::set("V3_FC_THETA", Some(include_str!("../../runs/tune5/theta_snap_0850.json").trim()));
        v3core::cfg::set("V3_VNET", None);
        for k in ["V3_PLAN", "V3_SURV", "V3_PRED", "V3_TRIG"] { v3core::cfg::set(k, None); }
        let me = PlayerState::new(11, 5);
        let op = PlayerState::new(12, 5);
        let rules = crate::waitcand::stall_rules();
        let routes = stall_algo::stall_routes(&me.board, me.current, me.hold, me.queue.first().copied(), &rules);
        let v0 = View { me: &me, opp: &op, now: 0 };
        let mut plan = None;
        let mut ms = Vec::new();
        v3core::movegen::gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
        'outer: for m in &ms {
            let Some(r) = crate::waitcand::route_for(&routes, m) else { continue };
            for (p, _k) in crate::waitcand::make_waits(&v0, 0, r, m, m.time_ms, &rules) {
                if p.t_b > 1 { plan = Some(p); break 'outer; }
            }
        }
        let plan = plan.expect("a wait plan from the empty board");
        let now = plan.t_b - 1;
        let v = View { me: &me, opp: &op, now };
        let w = v3core::game::WakeInfo { plan: plan.clone(), started_at: 0, opp_locked: true, opp_rose: false, confirmed: 0 };
        let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
        let tools = std::sync::Arc::new(std::sync::Mutex::new(None));
        sw.chooser = Some(Box::new(Spy { tools: tools.clone(), cands: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())), rule: std::sync::Arc::new(std::sync::Mutex::new(0)), pick: Some(|c| Some(0.min(c.len().saturating_sub(1)))), scope: CandScope::All }));
        let _a = sw.wake_action(&v, &w);
        let got = tools.lock().unwrap().clone().expect("wake_action must call choose_candidate with Tools");
        assert!(got.wake.woken, "tools.wake.woken must be true at a wake");
        assert!(got.ren_filled, "tools.ren_filled must be true");
        for (k, val) in saved { v3core::cfg::set(&k, val.as_deref()); }
    }

    #[test]
    fn surv2_is_not_bypassed_by_vnet() {
        let zero_theta = format!("[{}]", std::iter::repeat("0").take(26).collect::<Vec<_>>().join(","));
        let _g = crate::cfg_lock();
        let keys = ["V3_FC_THETA", "V3_VNET", "V3_PLAN", "V3_PLANW", "V3_SURV", "V3_SURV_CAP", "V3_SURV_FIRST", "V3_SURV_SAMPLES", "V3_SURV_NODES", "V3_SURV_ME_NODES", "V3_SURV_POST", "V3_SURV_SPEC", "V3_SURV_LEAD", "V3_PRED", "V3_TRIG", "V3_RETRIG", "V3_DEADMAX"];
        let saved: Vec<(String, Option<String>)> = keys.iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect();
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_VNET", None);
        for k in ["V3_PLAN", "V3_PLANW", "V3_PRED", "V3_TRIG", "V3_RETRIG", "V3_DEADMAX", "V3_SURV_LEAD"] { v3core::cfg::set(k, None); }
        v3core::cfg::set("V3_SURV", Some("2"));
        v3core::cfg::set("V3_SURV_CAP", Some("10"));
        v3core::cfg::set("V3_SURV_FIRST", Some("1"));
        v3core::cfg::set("V3_SURV_SAMPLES", Some("1"));
        v3core::cfg::set("V3_SURV_NODES", Some("50"));
        v3core::cfg::set("V3_SURV_ME_NODES", Some("100"));
        v3core::cfg::set("V3_SURV_POST", Some("100"));
        v3core::cfg::set("V3_SURV_SPEC", Some(&format!("2#theta={};pc=0", zero_theta)));
        // high 4-wide-well stack with heavy pending garbage: V3_SURV=2 fires, stacking on would die
        let mut me = PlayerState::new(31, 5);
        let side_mask: u16 = (0..3).fold(0u16, |m, x| m | (1 << x)) | (0b111u16 << 7);
        for y in 0..14 { me.board.rows[y] = side_mask; }
        me.pending = 10;
        me.current = Piece::O;
        me.queue = vec![Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
        let op = PlayerState::new(32, 5);
        let v = View { me: &me, opp: &op, now: 1000 };
        let make = || {
            let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = 4; sw.stack.w.st_well = 3;
            sw
        };
        // 1) spy chooser that tries to force CandMode::Stack: the list has Fire as rule and Stack all dies
        let sw1 = make();
        let cands_spy = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let rule_spy = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let mut sw1 = sw1;
        sw1.chooser = Some(Box::new(Spy {
            tools: std::sync::Arc::new(std::sync::Mutex::new(None)),
            cands: cands_spy.clone(), rule: rule_spy.clone(),
            pick: Some(|c| c.iter().position(|x| x.1.mode == CandMode::Stack)),
            scope: CandScope::All,
        }));
        let _ = sw1.choose(&v);
        let cands = cands_spy.lock().unwrap().clone();
        let rule = *rule_spy.lock().unwrap();
        assert!(cands.iter().any(|c| c.0 == CandMode::Stack), "Stack candidates exist: {cands:?}");
        assert!(cands.iter().filter(|c| c.0 == CandMode::Stack).all(|c| c.1), "every Stack candidate must have dies = true under V3_SURV=2: {cands:?}");
        assert_eq!(cands.get(rule).map(|c| c.0), Some(CandMode::Fire), "rule must be Fire under V3_SURV=2: {cands:?} rule {rule}");
        // 2) VNetChooser with eps very negative (tries to override the rule) selects Fire, not Stack
        let mut sw2 = make();
        let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(17)).unwrap(), 3.0, -1e6);
        ch.max_dloss = 1e9;
        sw2.chooser = Some(Box::new(ch));
        let m2 = sw2.choose(&v);
        assert!(m2.is_some(), "VNet must pick a legal move");
        assert_eq!(sw2.mode, Mode::Ren, "VNet must select the Fire candidate (mode -> Ren), not Stack");
        for (k, val) in saved { v3core::cfg::set(&k, val.as_deref()); }
    }

    #[test]
    fn tools_populated_with_fc_and_pc() {
        crate::test_theta();
        let _g = crate::cfg_lock();
        let saved: Vec<(String, Option<String>)> = ["V3_FC_THETA", "V3_VNET", "V3_PLAN", "V3_SURV", "V3_PRED", "V3_TRIG"].iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect();
        v3core::cfg::set("V3_FC_THETA", Some(include_str!("../../runs/tune5/theta_snap_0850.json").trim()));
        v3core::cfg::set("V3_VNET", None);
        for k in ["V3_PLAN", "V3_SURV", "V3_PRED", "V3_TRIG"] { v3core::cfg::set(k, None); }
        let now = 12_000u32;
        // me: a PC-able board (two rows with a 4-cell gap, O,O)
        let mut me = PlayerState::new(101, 5);
        me.board.rows[0] = 0b1111110000; me.board.rows[1] = 0b1111110000;
        me.current = Piece::O;
        me.queue = vec![Piece::O, Piece::T, Piece::I, Piece::L, Piece::J];
        me.seen = vec![Piece::O, Piece::O, Piece::T, Piece::I, Piece::L, Piece::J, Piece::S];
        me.ready_at = now; me.last_lock = now;
        // opponent: a 6-row 4-wide well with six I pieces (REN burst 14, forecast attack)
        let mut op = PlayerState::new(102, 5);
        op.board = Board::from_strings(&["###....###"; 6]);
        op.current = Piece::I;
        op.queue = vec![Piece::I; 5];
        op.seen = vec![Piece::I; 6];
        op.hold = None; op.b2b = false; op.ren = -1; op.pieces = 20; op.ready_at = now; op.last_lock = now;
        let v = View { me: &me, opp: &op, now };
        assert!(crate::pc::plan_now(&me, now).is_some(), "test board must be PC-able");
        let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
        let tools = sw.encode_tools(&v, v3core::encode::WakeFeat::default());
        assert!(tools.fc_lines > 0.0, "fc_lines must be populated on a threatened position: {}", tools.fc_lines);
        assert!(tools.opp_burst > 0.0, "opp_burst must be populated on a 4-wide opponent: {}", tools.opp_burst);
        assert!(tools.pc_ok && tools.pc_pieces > 0.0, "pc_ok/pc_pieces must be populated on a PC-able board: {} {}", tools.pc_ok, tools.pc_pieces);
        assert!(tools.ren_filled, "ren_filled must be true");
        let cands = sw.candidates(&v);
        assert!(cands.iter().any(|c| c.1.mode == CandMode::Pc), "CandMode::Pc candidate must be present on a PC-able board: {:?}", cands.iter().map(|c| c.1.mode).collect::<Vec<_>>());
        for (k, val) in saved { v3core::cfg::set(&k, val.as_deref()); }
    }

    fn zero_theta_json() -> String {
        format!("[{}]", std::iter::repeat("0").take(26).collect::<Vec<_>>().join(","))
    }

    fn save_cfg(keys: &[&str]) -> Vec<(String, Option<String>)> {
        keys.iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect()
    }

    fn restore_cfg(saved: Vec<(String, Option<String>)>) {
        for (k, v) in saved { v3core::cfg::set(&k, v.as_deref()); }
    }

    fn spy_cands(scope: CandScope, pick: fn(&[Cand]) -> Option<usize>, rule: std::sync::Arc<std::sync::Mutex<usize>>) -> (Box<dyn ModeChooser>, std::sync::Arc<std::sync::Mutex<Vec<(CandMode, bool, bool)>>>) {
        let cands = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s = Box::new(Spy {
            tools: std::sync::Arc::new(std::sync::Mutex::new(None)),
            cands: cands.clone(),
            rule,
            pick: Some(pick),
            scope,
        });
        (s, cands)
    }

    #[test]
    fn mode_scope_normal_and_stack_candidate_sets() {
        let zero_theta = zero_theta_json();
        let _g = crate::cfg_lock();
        let keys = ["V3_FC_THETA", "V3_CX_FC", "V3_VNET", "V3_VNET_EPS", "V3_VNET_SCOPE", "V3_VNET_WAIT",
            "V3_PLAN", "V3_PLANW", "V3_SURV", "V3_SURV_CAP", "V3_SURV_FIRST", "V3_SURV_SAMPLES", "V3_SURV_NODES",
            "V3_SURV_ME_NODES", "V3_SURV_POST", "V3_SURV_SPEC", "V3_SURV_LEAD", "V3_PRED", "V3_TRIG", "V3_RETRIG",
            "V3_DEADMAX", "V3_SABORT", "V3_FIRE", "V3_REUSE", "V3_TIMECAP", "V3_CAND_STACK_K", "V3_CAND_STACK_NODES",
            "V3_CAND_ABORT_NODES", "V3_PACE"];
        let saved = save_cfg(&keys);
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_CX_FC", Some("0"));
        v3core::cfg::set("V3_VNET", None);
        v3core::cfg::set("V3_VNET_EPS", None);
        v3core::cfg::set("V3_VNET_SCOPE", Some("mode"));
        v3core::cfg::set("V3_VNET_WAIT", Some("0"));
        v3core::cfg::set("V3_TIMECAP", Some("2000"));
        for k in ["V3_PLAN", "V3_PLANW", "V3_SURV", "V3_PRED", "V3_TRIG", "V3_RETRIG", "V3_DEADMAX", "V3_SABORT",
                  "V3_FIRE", "V3_PACE", "V3_CAND_STACK_K", "V3_CAND_STACK_NODES", "V3_CAND_ABORT_NODES"] {
            v3core::cfg::set(k, None);
        }
        let me = PlayerState::new(42, 5);
        let op = PlayerState::new(43, 5);

        // ---- Mode::Normal with V3_VNET_WAIT=0: 1 Normal, <=1 StartStack, <=1 Pc, no wait candidates ----
        {
            let v = View { me: &me, opp: &op, now: 0 };
            let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            let rule = std::sync::Arc::new(std::sync::Mutex::new(usize::MAX));
            let (spy, cands_spy) = spy_cands(CandScope::Mode, |c| Some(0.min(c.len().saturating_sub(1))), rule.clone());
            sw.chooser = Some(spy);
            let _ = sw.choose(&v);
            let cands = cands_spy.lock().unwrap().clone();
            assert!(!cands.is_empty(), "Spy must see the Mode-scope Normal candidate list");
            let count = |m: CandMode| cands.iter().filter(|c| c.0 == m).count();
            assert_eq!(count(CandMode::Normal), 1, "Mode scope Normal must have exactly 1 Normal candidate: {cands:?}");
            assert!(count(CandMode::StartStack) <= 1, "Mode scope Normal must have <=1 StartStack: {cands:?}");
            assert!(count(CandMode::Pc) <= 1, "Mode scope Normal must have <=1 Pc: {cands:?}");
            assert_eq!(cands.iter().filter(|c| c.2).count(), 0, "V3_VNET_WAIT=0 must produce no wait candidates: {cands:?}");
            assert_eq!(count(CandMode::Normal) + count(CandMode::StartStack) + count(CandMode::Pc), cands.len(),
                "Mode scope Normal must not contain other candidate modes: {cands:?}");
            // the same list through Switch::candidates reads the env scope and the wait knob
            let mut sw2 = make_switch("own1#ren=20", 600, 99, None, 20).0;
            sw2.seed_game(4242);
            let direct = sw2.candidates(&v);
            assert_eq!(direct.iter().filter(|c| c.1.mode == CandMode::Normal).count(), 1, "direct Normal list: {:?}", direct.iter().map(|c| c.1.mode).collect::<Vec<_>>());
            assert!(direct.iter().filter(|c| c.1.mode == CandMode::StartStack).count() <= 1);
            assert!(direct.iter().filter(|c| c.1.mode == CandMode::Pc).count() <= 1);
            assert_eq!(direct.iter().filter(|c| c.1.plan.is_some()).count(), 0, "V3_VNET_WAIT=0 must produce no waits in candidates()");
        }

        // ---- Mode::Stack: <=1 Stack, <=1 Fire, <=1 Abort, no Normal ----
        {
            let v = View { me: &me, opp: &op, now: 0 };
            let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = 0; sw.stack.w.st_well = 3;
            let rule = std::sync::Arc::new(std::sync::Mutex::new(usize::MAX));
            let (spy, cands_spy) = spy_cands(CandScope::Mode, |c| Some(0.min(c.len().saturating_sub(1))), rule.clone());
            sw.chooser = Some(spy);
            let _ = sw.choose(&v);
            let cands = cands_spy.lock().unwrap().clone();
            assert!(!cands.is_empty(), "Spy must see the Mode-scope Stack candidate list");
            let count = |m: CandMode| cands.iter().filter(|c| c.0 == m).count();
            assert!(count(CandMode::Stack) <= 1, "Mode scope Stack must have <=1 Stack candidate: {cands:?}");
            assert!(count(CandMode::Fire) <= 1, "Mode scope Stack must have <=1 Fire candidate: {cands:?}");
            assert!(count(CandMode::Abort) <= 1, "Mode scope Stack must have <=1 Abort candidate: {cands:?}");
            assert_eq!(count(CandMode::Normal), 0, "Mode scope Stack must have no Normal candidates: {cands:?}");
            assert_eq!(count(CandMode::Stack) + count(CandMode::Fire) + count(CandMode::Abort), cands.len(),
                "Mode scope Stack must not contain other candidate modes: {cands:?}");
        }

        // ---- Mode::Stack under V3_SURV=2 on the tall-danger board: Stack dies, rule = Fire, VNet still picks Fire ----
        {
            v3core::cfg::set("V3_SURV", Some("2"));
            v3core::cfg::set("V3_SURV_CAP", Some("10"));
            v3core::cfg::set("V3_SURV_FIRST", Some("1"));
            v3core::cfg::set("V3_SURV_SAMPLES", Some("1"));
            v3core::cfg::set("V3_SURV_NODES", Some("50"));
            v3core::cfg::set("V3_SURV_ME_NODES", Some("100"));
            v3core::cfg::set("V3_SURV_POST", Some("100"));
            v3core::cfg::set("V3_SURV_SPEC", Some(&format!("2#theta={};pc=0", zero_theta)));
            let mut md = PlayerState::new(31, 5);
            let side_mask: u16 = (0..3).fold(0u16, |m, x| m | (1 << x)) | (0b111u16 << 7);
            for y in 0..14 { md.board.rows[y] = side_mask; }
            md.pending = 10;
            md.current = Piece::O;
            md.queue = vec![Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
            let opd = PlayerState::new(32, 5);
            let v = View { me: &md, opp: &opd, now: 1000 };
            let make = || {
                let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
                sw.seed_game(4242);
                sw.mode = Mode::Stack; sw.sp = 4; sw.stack.w.st_well = 3;
                sw
            };
            let rule = std::sync::Arc::new(std::sync::Mutex::new(usize::MAX));
            let (spy, cands_spy) = spy_cands(CandScope::Mode, |c| Some(0.min(c.len().saturating_sub(1))), rule.clone());
            let mut sw1 = make();
            sw1.chooser = Some(spy);
            let _ = sw1.choose(&v);
            let cands = cands_spy.lock().unwrap().clone();
            let r = *rule.lock().unwrap();
            let stack: Vec<_> = cands.iter().filter(|c| c.0 == CandMode::Stack).collect();
            assert!(!stack.is_empty(), "Stack candidates must exist under V3_SURV=2: {cands:?}");
            assert!(stack.iter().all(|c| c.1), "every Stack candidate must die under V3_SURV=2: {cands:?}");
            assert!(stack.len() <= 1, "Mode scope must keep at most 1 Stack candidate: {cands:?}");
            assert_eq!(cands.get(r).map(|c| c.0), Some(CandMode::Fire), "rule must be Fire under V3_SURV=2: {cands:?} rule {r}");
            assert_eq!(cands.iter().filter(|c| c.0 == CandMode::Normal).count(), 0, "no Normal candidates in Mode-scope Stack: {cands:?}");
            let mut sw2 = make();
            let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(17)).unwrap(), 3.0, -1e6);
            ch.scope = CandScope::Mode;
            ch.max_dloss = 1e9;
            sw2.chooser = Some(Box::new(ch));
            let m2 = sw2.choose(&v);
            assert!(m2.is_some(), "VNet must pick a legal move");
            assert_eq!(sw2.mode, Mode::Ren, "Mode-scope VNet must select Fire (mode -> Ren), not Stack");
        }

        restore_cfg(saved);
    }

    #[test]
    fn mode_scope_skips_ren_and_done_and_eps_huge_matches_production() {
        // CandScope::parse
        assert_eq!(CandScope::parse("all"), Ok(CandScope::All));
        assert_eq!(CandScope::parse("mode"), Ok(CandScope::Mode));
        assert_eq!(CandScope::parse("normal"), Ok(CandScope::Normal));
        assert_eq!(CandScope::parse(""), Ok(CandScope::All));
        assert_eq!(CandScope::parse("  MODE "), Ok(CandScope::Mode));
        assert_eq!(CandScope::parse("Normal"), Ok(CandScope::Normal));
        assert!(CandScope::parse("typo").is_err(), "invalid scope must be rejected");
        assert_eq!(VNetScope::parse("mode"), Ok(VNetScope::Mode), "VNetScope alias must work");

        // wants_candidates_in for Mode vs Normal vs All
        let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(19)).unwrap(), 3.0, 0.0);
        ch.scope = CandScope::Mode;
        assert!(!ch.wants_candidates_in(Mode::Ren, 0), "Mode scope must skip Ren");
        assert!(!ch.wants_candidates_in(Mode::Done, 0), "Mode scope must skip Done");
        assert!(ch.wants_candidates_in(Mode::Normal, 0));
        assert!(ch.wants_candidates_in(Mode::Stack, 0));
        let mut chn = ch.clone();
        chn.scope = CandScope::Normal;
        assert!(chn.wants_candidates_in(Mode::Normal, 0));
        assert!(chn.wants_candidates_in(Mode::Done, 0));
        assert!(!chn.wants_candidates_in(Mode::Stack, 0));
        assert!(!chn.wants_candidates_in(Mode::Ren, 0));
        let mut cha = ch.clone();
        cha.scope = CandScope::All;
        for m in [Mode::Normal, Mode::Stack, Mode::Ren, Mode::Done] { assert!(cha.wants_candidates_in(m, 0)); }

        // weights file for the env-driven chooser path
        let dir = std::env::temp_dir().join(format!("v3az_mode_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random.az");
        std::fs::write(&path, random_weights_bytes(11)).unwrap();
        let path_s = path.to_str().unwrap().to_string();

        let _g = crate::cfg_lock();
        let keys = ["V3_VNET", "V3_VNET_EPS", "V3_VNET_SCOPE", "V3_VNET_WAIT", "V3_REUSE", "V3_SURV", "V3_PLAN",
            "V3_PLANW", "V3_PRED", "V3_TIMECAP", "V3_FC_THETA", "V3_THETA", "V3_CX_FC", "V3_TRIG", "V3_FIRE",
            "V3_DEADMAX", "V3_SABORT", "V3_RESTARTS", "V3_RETRIG", "V3_REND", "V3_REXEC", "V3_STRICT", "V3_PACE"];
        let saved = save_cfg(&keys);
        let zero_theta = zero_theta_json();
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_CX_FC", Some("0"));
        v3core::cfg::set("V3_THETA", None);
        for k in ["V3_SURV", "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_TRIG", "V3_FIRE", "V3_DEADMAX", "V3_SABORT",
                  "V3_RETRIG", "V3_REND", "V3_PACE", "V3_STRICT"] {
            v3core::cfg::set(k, None);
        }
        v3core::cfg::set("V3_TIMECAP", Some("2000"));
        v3core::cfg::set("V3_REUSE", Some("1"));
        v3core::cfg::set("V3_VNET_WAIT", Some("0"));

        // from_env reads V3_VNET_SCOPE (and defaults to all)
        v3core::cfg::set("V3_VNET", Some(&path_s));
        v3core::cfg::set("V3_VNET_SCOPE", Some("mode"));
        assert_eq!(VNetChooser::from_env().scope, CandScope::Mode, "from_env must parse V3_VNET_SCOPE=mode");
        v3core::cfg::set("V3_VNET_SCOPE", Some("normal"));
        assert_eq!(VNetChooser::from_env().scope, CandScope::Normal);
        v3core::cfg::set("V3_VNET_SCOPE", Some("all"));
        assert_eq!(VNetChooser::from_env().scope, CandScope::All);

        let me_spec = "own1#ren=20";
        let set_env = |vnet: Option<&str>| {
            v3core::cfg::set("V3_VNET", vnet);
            v3core::cfg::set("V3_VNET_EPS", if vnet.is_some() { Some("1000000") } else { None });
            v3core::cfg::set("V3_VNET_SCOPE", if vnet.is_some() { Some("mode") } else { None });
        };
        let step = |st: &mut [PlayerState; 2], m: Option<Move>, t: u32| {
            if let Some(mv) = m {
                assert!(st[0].board.fits(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32), "illegal move {mv:?}");
                let (_, lock) = v3core::game::apply_move(&mut st[0], &mv, t * 400);
                let mut om = Vec::new();
                v3core::movegen::gen_moves(&st[1].board, st[1].current, st[1].hold, st[1].queue.first().copied(), true, &mut om);
                if let Some(&o) = om.first() { v3core::game::apply_move(&mut st[1], &o, t * 400); }
                st[0].ready_at = lock; st[1].ready_at = lock; st[0].last_lock = lock; st[1].last_lock = lock;
            }
        };

        // ---- Normal sequence ----
        let play = |vnet: Option<&str>| -> (Vec<Option<Move>>, Vec<Mode>) {
            set_env(vnet);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            let mut opp = crate::make_bot("own1#ren=20;pc=0");
            sw.seed_game(4242);
            opp.seed_game(4243);
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..8u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                step(&mut st, m, t);
            }
            (ms, modes)
        };
        let (pm, pmodes) = play(None);
        let (vm, vmodes) = play(Some(&path_s));
        assert_eq!(vm, pm, "V3_VNET_SCOPE=mode + eps=1e6 must match production move-for-move in Normal mode");
        assert_eq!(vmodes, pmodes, "V3_VNET_SCOPE=mode + eps=1e6 must match production mode-for-mode in Normal mode");

        // ---- Stack sequence ----
        let stack_run = |vnet: Option<&str>| -> (Vec<Option<Move>>, Vec<Mode>) {
            set_env(vnet);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = 0; sw.stack.w.st_well = 3;
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..6u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                step(&mut st, m, t);
            }
            (ms, modes)
        };
        let (spm, spmodes) = stack_run(None);
        let (svm, svmodes) = stack_run(Some(&path_s));
        assert_eq!(svm, spm, "V3_VNET_SCOPE=mode + eps=1e6 must match production move-for-move in Stack mode");
        assert_eq!(svmodes, spmodes, "V3_VNET_SCOPE=mode + eps=1e6 must match production mode-for-mode in Stack mode");
        assert!(spmodes.iter().any(|m| *m == Mode::Stack), "Stack scenario must exercise Stack mode: {:?}", spmodes);

        // ---- Ren sequence ----
        let ren_run = |vnet: Option<&str>| -> (Vec<Option<Move>>, Vec<Mode>) {
            set_env(vnet);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Ren; sw.ren_started = false; sw.ren_wait = 0; sw.stack.w.st_well = 3;
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            for y in 0..4 { st[0].board.rows[y] = 1023 ^ (1 << 3); }
            st[0].current = Piece::I;
            st[0].queue = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J];
            st[0].seen = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..6u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                step(&mut st, m, t);
            }
            (ms, modes)
        };
        let (rpm, rpmodes) = ren_run(None);
        let (rvm, rvmodes) = ren_run(Some(&path_s));
        assert_eq!(rvm, rpm, "V3_VNET_SCOPE=mode + eps=1e6 must match production move-for-move in Ren mode");
        assert_eq!(rvmodes, rpmodes, "V3_VNET_SCOPE=mode + eps=1e6 must match production mode-for-mode in Ren mode");
        assert!(rvmodes.iter().all(|m| *m != Mode::Normal), "Ren scenario must never drop to Normal: {:?}", rvmodes);
        assert!(rvmodes.iter().any(|m| *m == Mode::Ren || *m == Mode::Done), "Ren scenario must exercise Ren mode: {:?}", rvmodes);

        // ---- Stack piece-cap transition (sp >= max_pieces) under Mode scope matches production n/mode/move ----
        let cap_run = |vnet: Option<&str>| -> (Option<Move>, Mode, u32) {
            set_env(vnet);
            let (mut sw, _) = make_switch(me_spec, 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = sw.max_pieces; sw.stack.w.st_well = 3;
            let st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let view = View { me: &st[0], opp: &st[1], now: 0 };
            let m = sw.choose(&view);
            (m, sw.mode, sw.n)
        };
        let cp = cap_run(None);
        let cv = cap_run(Some(&path_s));
        assert_eq!(cv, cp, "Stack piece-cap transition under Mode scope must match production (move, mode, n)");

        restore_cfg(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vnet_wait_zero_disables_waits_in_switch_candidates() {
        let zero_theta = zero_theta_json();
        let _g = crate::cfg_lock();
        let keys = ["V3_FC_THETA", "V3_CX_FC", "V3_VNET", "V3_VNET_SCOPE", "V3_VNET_WAIT", "V3_PLAN",
            "V3_SURV", "V3_PRED", "V3_TRIG", "V3_TIMECAP", "V3_REUSE", "V3_PACE"];
        let saved = save_cfg(&keys);
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_CX_FC", Some("0"));
        v3core::cfg::set("V3_VNET", None);
        v3core::cfg::set("V3_VNET_SCOPE", Some("all"));
        v3core::cfg::set("V3_TIMECAP", Some("2000"));
        for k in ["V3_PLAN", "V3_SURV", "V3_PRED", "V3_TRIG", "V3_PACE"] { v3core::cfg::set(k, None); }
        let me = PlayerState::new(41, 5);
        let op = PlayerState::new(42, 5);
        let v = View { me: &me, opp: &op, now: 0 };

        // V3_VNET_WAIT=0: no wait candidates (no candidate with a wait plan)
        v3core::cfg::set("V3_VNET_WAIT", Some("0"));
        let mut sw = make_switch("own1#ren=20", 600, 99, None, 20).0;
        sw.seed_game(4242);
        let cands = sw.candidates(&v);
        assert!(!cands.is_empty(), "candidates() must still return the plain candidate list");
        let waits: Vec<_> = cands.iter().filter(|c| c.1.plan.is_some()).collect();
        assert!(waits.is_empty(), "V3_VNET_WAIT=0 must produce zero wait candidates (plan Some), got {}", waits.len());

        // sanity: with V3_VNET_WAIT unset the same board does produce wait candidates (legacy behavior preserved)
        v3core::cfg::set("V3_VNET_WAIT", None);
        let mut sw_on = make_switch("own1#ren=20", 600, 99, None, 20).0;
        sw_on.seed_game(4242);
        let cands_on = sw_on.candidates(&v);
        assert!(cands_on.iter().any(|c| c.1.plan.is_some()), "with V3_VNET_WAIT unset the empty board should produce at least one wait candidate");
        assert!(cands_on.len() > cands.len() || cands_on.iter().filter(|c| c.1.plan.is_some()).count() > 0);

        restore_cfg(saved);
    }

    #[test]
    fn vnet_pc_env_parse_and_allow_pc_gate() {
        let dir = std::env::temp_dir().join(format!("v3az_pc_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random.az");
        std::fs::write(&path, random_weights_bytes(23)).unwrap();
        let path_s = path.to_str().unwrap().to_string();
        let _g = crate::cfg_lock();
        let keys = ["V3_VNET", "V3_VNET_PC", "V3_VNET_SCOPE", "V3_VNET_EPS", "V3_VNET_LAMBDA",
            "V3_VNET_POL_W", "V3_VNET_MAX_DLOSS"];
        let saved = save_cfg(&keys);
        for k in keys { v3core::cfg::set(k, None); }
        v3core::cfg::set("V3_VNET", Some(&path_s));
        // unset and the truthy spellings mean allow_pc = true
        assert!(VNetChooser::from_env().allow_pc, "unset V3_VNET_PC must default to true");
        for v in ["", "1", "true", "TRUE", "yes", " Yes "] {
            v3core::cfg::set("V3_VNET_PC", Some(v));
            assert!(VNetChooser::from_env().allow_pc, "V3_VNET_PC={v:?} must be true");
        }
        // falsey spellings disable non-rule Pc candidates
        for v in ["0", "false", "FALSE", "no", " No "] {
            v3core::cfg::set("V3_VNET_PC", Some(v));
            assert!(!VNetChooser::from_env().allow_pc, "V3_VNET_PC={v:?} must be false");
        }
        v3core::cfg::set("V3_VNET_PC", Some("maybe"));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| VNetChooser::from_env()));
        assert!(panicked.is_err(), "invalid V3_VNET_PC must panic");
        restore_cfg(saved);

        // Build [Normal (rule=0), Pc] where the Pc candidate scores strictly higher than Normal.
        let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(23)).unwrap(), 3.0, 0.0);
        let me = PlayerState::new(51, 5);
        let op = PlayerState::new(52, 5);
        let v = View { me: &me, opp: &op, now: 1000 };
        let tools = Tools::default();
        let mut ms = Vec::new();
        v3core::movegen::gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
        assert!(ms.len() >= 2, "need legal moves");
        let make_info = |mv: Move, mode: CandMode, i: usize| -> Cand {
            let mut c = cand(mv, false);
            c.1.mode = mode;
            c.1.time_ms = 50 + 37 * i as u32;
            c.1.attack = i as u32;
            c.1.search_value = (i as f32 - 2.0) * 0.4;
            c.1.lines = (i % 5) as u8;
            c.1.line_len = ((i * 3) % 9) as u8;
            c.1.rose = (i % 4) as u8;
            c
        };
        let mut best_pc: Option<(Cand, f32)> = None;
        let mut worst_normal: Option<(Cand, f32)> = None;
        let mut counter = 0usize;
        for &mv in ms.iter().take(16) {
            for _ in 0..6 {
                let i = counter;
                counter += 1;
                let c = make_info(mv, CandMode::Pc, i);
                let sc = ch.scores(&v, &tools, &[c.clone()])[0];
                if best_pc.as_ref().map_or(true, |(_, s)| sc > *s) {
                    best_pc = Some((c.clone(), sc));
                }
                let mut n = c;
                n.1.mode = CandMode::Normal;
                let nsc = ch.scores(&v, &tools, &[n.clone()])[0];
                if worst_normal.as_ref().map_or(true, |(_, s)| nsc < *s) {
                    worst_normal = Some((n, nsc));
                }
            }
        }
        let (pc_cand, pc_score) = best_pc.unwrap();
        let (normal_cand, normal_score) = worst_normal.unwrap();
        assert!(pc_score > normal_score, "need Pc score > Normal score (pc={pc_score}, normal={normal_score})");
        let cands = vec![normal_cand, pc_cand];

        let mut ch_pick = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(23)).unwrap(), 3.0, -1e6);
        ch_pick.max_dloss = 1e9;
        ch_pick.allow_pc = true;
        assert_eq!(ch_pick.pick(&v, &tools, 0, &cands, 0), 1,
            "allow_pc=true must select the higher-scoring Pc candidate");
        ch_pick.allow_pc = false;
        assert_eq!(ch_pick.pick(&v, &tools, 0, &cands, 0), 0,
            "allow_pc=false must refuse the non-rule Pc candidate and return the rule");

        // pol_w > 0: when allow_pc=false the Pc candidate is excluded from log_pi normalization.
        let mut ch_pol = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(23)).unwrap(), 3.0, 0.0);
        ch_pol.pol_w = 0.5;
        ch_pol.allow_pc = false;
        let ev_false = ch_pol.eval_cands(&v, &tools, &cands);
        ch_pol.allow_pc = true;
        let ev_true = ch_pol.eval_cands(&v, &tools, &cands);
        assert!(ev_false[0].log_pi.abs() < 1e-6,
            "Normal log_pi must be 0 when Pc is excluded from normalization: {}", ev_false[0].log_pi);
        assert!(ev_true[0].log_pi < 0.0, "with Pc included Normal log_pi must be negative");
        assert!(((ev_true[0].log_pi.exp() + ev_true[1].log_pi.exp()) - 1.0).abs() < 1e-5,
            "included policy log-probs must normalize to 1");
        let diff_false = ev_false[1].log_pi - ev_false[0].log_pi;
        let diff_true = ev_true[1].log_pi - ev_true[0].log_pi;
        assert!((diff_false - diff_true).abs() < 1e-5,
            "log_pi difference must be lse-shift invariant: {diff_false} vs {diff_true}");
        let wdl_score_false = ev_false[0].wdl[0] - 3.0 * ev_false[0].wdl[2];
        assert!((ev_false[0].score - wdl_score_false).abs() < 1e-5,
            "excluded Pc leaves the Normal score with zero policy term");
        ch_pol.allow_pc = false;
        let _ = ch_pol.scores(&v, &tools, &cands);
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct RecordingVNetChooser {
        inner: VNetChooser,
        seen: std::sync::Arc<std::sync::Mutex<Option<(usize, usize, CandMode, CandMode)>>>,
    }
    impl ModeChooser for RecordingVNetChooser {
        fn choose_mode(&mut self, v: &View, at: ModeAt, n: u32, rule: Mode) -> Mode {
            self.inner.choose_mode(v, at, n, rule)
        }
        fn wants_candidates(&self) -> bool {
            self.inner.wants_candidates()
        }
        fn candidate_scope(&self) -> CandScope {
            self.inner.candidate_scope()
        }
        fn wants_candidates_in(&self, mode: Mode, n: u32) -> bool {
            self.inner.wants_candidates_in(mode, n)
        }
        fn choose_candidate(&mut self, v: &View, tools: &Tools, n: u32, cands: &[Cand], rule: usize) -> Option<usize> {
            let p = self.inner.choose_candidate(v, tools, n, cands, rule);
            let idx = p.filter(|&i| i < cands.len()).unwrap_or(rule);
            *self.seen.lock().unwrap() = Some((rule, idx, cands[rule].1.mode, cands[idx].1.mode));
            p
        }
        fn box_clone(&self) -> Box<dyn ModeChooser> {
            Box::new(RecordingVNetChooser { inner: self.inner.clone(), seen: self.seen.clone() })
        }
    }

    #[test]
    fn mode_subscopes_production_parity_and_override_telemetry() {
        // ---- CandScope::parse / is_mode_like / wants_candidates_in ----
        assert_eq!(CandScope::parse("mode_start"), Ok(CandScope::ModeStart));
        assert_eq!(CandScope::parse("mode_stack"), Ok(CandScope::ModeStack));
        assert_eq!(CandScope::parse("  MODE_START "), Ok(CandScope::ModeStart));
        assert_eq!(CandScope::parse("Mode_Stack"), Ok(CandScope::ModeStack));
        let err = CandScope::parse("typo").unwrap_err().to_string();
        assert!(err.contains("all|mode|mode_start|mode_stack|normal"), "error message: {err}");
        assert!(CandScope::ModeStart.is_mode_like());
        assert!(CandScope::ModeStack.is_mode_like());
        assert!(CandScope::Mode.is_mode_like());
        assert!(!CandScope::All.is_mode_like());
        assert!(!CandScope::Normal.is_mode_like());

        let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(19)).unwrap(), 3.0, 0.0);
        ch.scope = CandScope::ModeStart;
        assert!(ch.wants_candidates_in(Mode::Normal, 0), "ModeStart must run in Normal");
        for m in [Mode::Stack, Mode::Ren, Mode::Done] {
            assert!(!ch.wants_candidates_in(m, 0), "ModeStart must skip {m:?}");
        }
        ch.scope = CandScope::ModeStack;
        assert!(ch.wants_candidates_in(Mode::Stack, 0), "ModeStack must run in Stack");
        for m in [Mode::Normal, Mode::Ren, Mode::Done] {
            assert!(!ch.wants_candidates_in(m, 0), "ModeStack must skip {m:?}");
        }

        // weights file for the env-driven chooser path
        let dir = std::env::temp_dir().join(format!("v3az_subscope_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random.az");
        std::fs::write(&path, random_weights_bytes(11)).unwrap();
        let path_s = path.to_str().unwrap().to_string();

        let _g = crate::cfg_lock();
        let keys = ["V3_FC_THETA", "V3_CX_FC", "V3_VNET", "V3_VNET_EPS", "V3_VNET_SCOPE", "V3_VNET_WAIT",
            "V3_REUSE", "V3_SURV", "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_TRIG", "V3_RETRIG", "V3_DEADMAX",
            "V3_SABORT", "V3_FIRE", "V3_TIMECAP", "V3_THETA", "V3_CAND_STACK_K", "V3_CAND_STACK_NODES",
            "V3_CAND_ABORT_NODES", "V3_PACE", "V3_RESTARTS", "V3_REND", "V3_REXEC", "V3_STRICT"];
        let saved = save_cfg(&keys);
        let zero_theta = zero_theta_json();
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_CX_FC", Some("0"));
        v3core::cfg::set("V3_THETA", None);
        v3core::cfg::set("V3_VNET", None);
        v3core::cfg::set("V3_VNET_EPS", None);
        v3core::cfg::set("V3_VNET_SCOPE", None);
        v3core::cfg::set("V3_VNET_WAIT", Some("0"));
        v3core::cfg::set("V3_TIMECAP", Some("2000"));
        v3core::cfg::set("V3_REUSE", Some("1"));
        for k in ["V3_SURV", "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_TRIG", "V3_FIRE", "V3_DEADMAX",
                  "V3_SABORT", "V3_RETRIG", "V3_REND", "V3_PACE", "V3_STRICT"] {
            v3core::cfg::set(k, None);
        }
        v3core::cfg::set("V3_CAND_STACK_NODES", Some("200"));
        v3core::cfg::set("V3_CAND_ABORT_NODES", Some("200"));

        // ---- Spy call gating for ModeStart / ModeStack in every mode ----
        let spy_called = |scope: CandScope, mode: Mode| -> bool {
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            if mode == Mode::Ren {
                for y in 0..4 { st[0].board.rows[y] = 1023 ^ (1 << 3); }
                st[0].current = Piece::I;
                st[0].queue = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J];
                st[0].seen = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
            }
            let (mut sw, _) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            match mode {
                Mode::Stack => { sw.mode = Mode::Stack; sw.sp = 0; sw.stack.w.st_well = 3; }
                Mode::Ren => { sw.mode = Mode::Ren; sw.ren_started = false; sw.ren_wait = 0; sw.stack.w.st_well = 3; }
                Mode::Done => { sw.mode = Mode::Done; }
                Mode::Normal => {}
            }
            let rule = std::sync::Arc::new(std::sync::Mutex::new(usize::MAX));
            let (spy, cands_spy) = spy_cands(scope, |c| Some(0.min(c.len().saturating_sub(1))), rule);
            sw.chooser = Some(spy);
            let v = View { me: &st[0], opp: &st[1], now: 0 };
            let _ = sw.choose(&v);
            let called = !cands_spy.lock().unwrap().is_empty();
            called
        };
        assert!(spy_called(CandScope::ModeStart, Mode::Normal), "ModeStart must call choose_candidate in Normal");
        assert!(!spy_called(CandScope::ModeStart, Mode::Stack), "ModeStart must skip Stack");
        assert!(!spy_called(CandScope::ModeStart, Mode::Ren), "ModeStart must skip Ren");
        assert!(!spy_called(CandScope::ModeStart, Mode::Done), "ModeStart must skip Done");
        assert!(!spy_called(CandScope::ModeStack, Mode::Normal), "ModeStack must skip Normal");
        assert!(spy_called(CandScope::ModeStack, Mode::Stack), "ModeStack must call choose_candidate in Stack");
        assert!(!spy_called(CandScope::ModeStack, Mode::Ren), "ModeStack must skip Ren");
        assert!(!spy_called(CandScope::ModeStack, Mode::Done), "ModeStack must skip Done");

        // ---- Production parity at V3_VNET_EPS=1e6 for both sub-scopes ----
        let set_env = |vnet: Option<&str>, scope: &str| {
            v3core::cfg::set("V3_VNET", vnet);
            v3core::cfg::set("V3_VNET_EPS", if vnet.is_some() { Some("1000000") } else { None });
            v3core::cfg::set("V3_VNET_SCOPE", if vnet.is_some() { Some(scope) } else { None });
        };
        let step = |st: &mut [PlayerState; 2], m: Option<Move>, t: u32| {
            if let Some(mv) = m {
                let (_, lock) = v3core::game::apply_move(&mut st[0], &mv, t * 400);
                let mut om = Vec::new();
                v3core::movegen::gen_moves(&st[1].board, st[1].current, st[1].hold, st[1].queue.first().copied(), true, &mut om);
                if let Some(&o) = om.first() { v3core::game::apply_move(&mut st[1], &o, t * 400); }
                st[0].ready_at = lock; st[1].ready_at = lock; st[0].last_lock = lock; st[1].last_lock = lock;
            }
        };
        // run_seq returns (moves, modes, ov_all_zero)
        let play = |vnet: Option<&str>, scope: &str| -> (Vec<Option<Move>>, Vec<Mode>, bool) {
            set_env(vnet, scope);
            let (mut sw, info) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..8u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                step(&mut st, m, t);
            }
            let i = info.lock().unwrap();
            let ov_zero = i.ov.iter().all(|row| row.iter().all(|&x| x == 0));
            (ms, modes, ov_zero)
        };
        let stack_run = |vnet: Option<&str>, scope: &str| -> (Vec<Option<Move>>, Vec<Mode>, bool) {
            set_env(vnet, scope);
            let (mut sw, info) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = 0; sw.stack.w.st_well = 3;
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..6u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                step(&mut st, m, t);
            }
            let i = info.lock().unwrap();
            let ov_zero = i.ov.iter().all(|row| row.iter().all(|&x| x == 0));
            (ms, modes, ov_zero)
        };
        let ren_run = |vnet: Option<&str>, scope: &str| -> (Vec<Option<Move>>, Vec<Mode>, bool) {
            set_env(vnet, scope);
            let (mut sw, info) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Ren; sw.ren_started = false; sw.ren_wait = 0; sw.stack.w.st_well = 3;
            let mut st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            for y in 0..4 { st[0].board.rows[y] = 1023 ^ (1 << 3); }
            st[0].current = Piece::I;
            st[0].queue = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J];
            st[0].seen = vec![Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];
            let (mut ms, mut modes) = (Vec::new(), Vec::new());
            for t in 0..6u32 {
                let view = View { me: &st[0], opp: &st[1], now: t * 400 };
                let m = sw.choose(&view);
                ms.push(m); modes.push(sw.mode);
                step(&mut st, m, t);
            }
            let i = info.lock().unwrap();
            let ov_zero = i.ov.iter().all(|row| row.iter().all(|&x| x == 0));
            (ms, modes, ov_zero)
        };
        let (n_prod, n_prod_modes, _) = play(None, "mode");
        for scope in ["mode_start", "mode_stack"] {
            let (m, modes, ov_zero) = play(Some(&path_s), scope);
            assert_eq!(m, n_prod, "Normal sequence with scope {scope} + eps=1e6 must match production");
            assert_eq!(modes, n_prod_modes, "Normal sequence modes with scope {scope} must match production");
            assert!(ov_zero, "Normal sequence with scope {scope} + eps=1e6 must not record overrides");
        }
        let (s_prod, s_prod_modes, _) = stack_run(None, "mode");
        for scope in ["mode_start", "mode_stack"] {
            let (m, modes, ov_zero) = stack_run(Some(&path_s), scope);
            assert_eq!(m, s_prod, "Stack sequence with scope {scope} + eps=1e6 must match production");
            assert_eq!(modes, s_prod_modes, "Stack sequence modes with scope {scope} must match production");
            assert!(ov_zero, "Stack sequence with scope {scope} + eps=1e6 must not record overrides");
        }
        assert!(s_prod_modes.iter().any(|m| *m == Mode::Stack), "Stack scenario must exercise Stack mode: {s_prod_modes:?}");
        let (r_prod, r_prod_modes, _) = ren_run(None, "mode");
        for scope in ["mode_start", "mode_stack"] {
            let (m, modes, ov_zero) = ren_run(Some(&path_s), scope);
            assert_eq!(m, r_prod, "Ren sequence with scope {scope} + eps=1e6 must match production");
            assert_eq!(modes, r_prod_modes, "Ren sequence modes with scope {scope} must match production");
            assert!(ov_zero, "Ren sequence with scope {scope} + eps=1e6 must not record overrides");
        }

        // ---- BranchInfo::ov exact slot on a forced override (V3_VNET_EPS=-1e6) ----
        // Pick a deterministic random-weight net seed that actually overrides the Stack rule on this board.
        let mut observed: Option<(usize, usize, CandMode, CandMode, [[u32; 7]; 7])> = None;
        for seed in 1..=64u32 {
            let (mut sw, info) = make_switch("own1#ren=20", 600, 99, None, 20);
            sw.seed_game(4242);
            sw.mode = Mode::Stack; sw.sp = 0; sw.stack.w.st_well = 3;
            let mut ch = VNetChooser::new(VNet::from_bytes(&random_weights_bytes(seed)).unwrap(), 3.0, -1e6);
            ch.max_dloss = 1e9;
            ch.scope = CandScope::Mode;
            let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
            sw.chooser = Some(Box::new(RecordingVNetChooser { inner: ch, seen: seen.clone() }));
            let st = [PlayerState::new(42, 5), PlayerState::new(43, 5)];
            let v = View { me: &st[0], opp: &st[1], now: 0 };
            let _ = sw.choose(&v);
            let rec = *seen.lock().unwrap();
            if let Some((rule, idx, rule_mode, chosen_mode)) = rec {
                if idx != rule {
                    observed = Some((rule, idx, rule_mode, chosen_mode, info.lock().unwrap().ov));
                    break;
                }
            }
        }
        let (rule_idx, chosen_idx, rule_mode, chosen_mode, ov) =
            observed.expect("no random-weight net overrode the Stack rule at eps=-1e6");
        assert_ne!(rule_idx, chosen_idx);
        assert_ne!(rule_mode, chosen_mode, "test scenario must change candidate mode");
        let rm = rule_mode as usize;
        let cm = chosen_mode as usize;
        assert_eq!(ov[rm][cm], 1, "override must increment ov[{rm}][{cm}] exactly once: {ov:?}");
        let total: u32 = ov.iter().flatten().sum();
        assert_eq!(total, 1, "exactly one override slot must be set: {ov:?}");
        let rule_names = [CandMode::Normal, CandMode::StartStack, CandMode::Stack, CandMode::Fire,
            CandMode::Ren, CandMode::Abort, CandMode::Pc];
        let mut tmp = ov;
        tmp[rm][cm] = 0;
        assert!(tmp.iter().all(|row| row.iter().all(|&x| x == 0)), "other slots must stay zero: {ov:?}");
        assert!(rm < 7 && cm < 7 && rule_names[rm] == rule_mode && rule_names[cm] == chosen_mode);

        restore_cfg(saved);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
