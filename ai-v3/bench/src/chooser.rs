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
use v3core::encode::{encode_cand, encode_state, Tools, CAND, STATE};
use v3core::game::View;
use v3core::vnet::{wdl_probs, Scratch, VNet};

/// The scoring/candidate count constant used by `cands::normal_cands` for the search-value scale (the eval's
/// k = 600, as in the other candidate tools).
pub const SEARCH_SCALE: f32 = 600.0;

/// A valid random-weights VNet file with the default model shape (`train/az_model.py` defaults), for smoke
/// tests (`azcheck rand <out> [seed]`): every weight in [-0.01, 0.01), deterministic for a seed.
pub fn random_weights_bytes(seed: u32) -> Vec<u8> {
    let (c1, c2, hs, hc, hj, naux) = (32usize, 32usize, 256usize, 128usize, 128usize, 4usize);
    let col_in = v3core::encode::ROWS + v3core::encode::COL_FEATS;
    let cols = v3core::encode::COLS;
    let tr = c2 * cols;
    let side_scalars = v3core::encode::SIDE - v3core::encode::PLANE - v3core::encode::COLSUM;
    let state_rest = v3core::encode::STATE - 2 * v3core::encode::SIDE;
    let cand_pre = v3core::encode::CAND_MODES + 1 + 1 + 5 + 1;
    let cand_post = v3core::encode::CAND - cand_pre - v3core::encode::PLANE - v3core::encode::COLSUM;
    let in_s = 2 * tr + 2 * side_scalars + state_rest;
    let in_c = tr + cand_pre + cand_post;
    let mut b = Vec::new();
    b.extend_from_slice(b"V3AZ");
    for x in [1u32, v3core::encode::ENCODE_VERSION, v3core::encode::STATE as u32, v3core::encode::CAND as u32,
              c1 as u32, c2 as u32, hs as u32, hc as u32, hj as u32, naux as u32] {
        b.extend_from_slice(&x.to_le_bytes());
    }
    let n = c1 * col_in * 3 + c1 + c2 * c1 * 3 + c2 + hs * in_s + hs + hc * in_c + hc
        + hj * (hs + hc) + hj + 3 * hj + 3 + naux * hj + naux + hj + 1;
    let mut r = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    for _ in 0..n {
        r = r.wrapping_mul(1664525).wrapping_add(1013904223);
        let x = ((r >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.02;
        b.extend_from_slice(&x.to_le_bytes());
    }
    b
}

pub struct VNetChooser {
    net: VNet,
    scratch: Scratch,
    lambda: f32,
    eps: f32,
}

impl Clone for VNetChooser {
    fn clone(&self) -> Self { VNetChooser { net: self.net.clone(), scratch: Scratch::default(), lambda: self.lambda, eps: self.eps } }
}

fn env_f32(k: &str, d: f32) -> f32 {
    match v3core::cfg::var(k) {
        Ok(s) => s.trim().parse().unwrap_or_else(|_| panic!("{k}: bad value {s:?}")),
        Err(_) => d,
    }
}

impl VNetChooser {
    pub fn new(net: VNet, lambda: f32, eps: f32) -> VNetChooser {
        VNetChooser { net, scratch: Scratch::default(), lambda, eps }
    }

    /// Load from `V3_VNET` and read `V3_VNET_LAMBDA` / `V3_VNET_EPS` (same defaults as above).
    pub fn from_env() -> VNetChooser {
        let path = v3core::cfg::var("V3_VNET").unwrap_or_else(|_| panic!("V3_VNET: no weights file"));
        let net = VNet::load(path.trim()).unwrap_or_else(|e| panic!("V3_VNET: {e}"));
        VNetChooser::new(net, env_f32("V3_VNET_LAMBDA", 3.0), env_f32("V3_VNET_EPS", 0.0))
    }

    /// Net value score of every candidate (`P(win) - lambda * P(loss)`), in candidate order.
    pub fn scores(&mut self, v: &View, cands: &[Cand]) -> Vec<f32> {
        let mut st = Vec::with_capacity(STATE);
        encode_state(v.me, v.opp, v.now, &Tools::default(), &mut st);
        let mut ca = Vec::with_capacity(cands.len() * CAND);
        for (_, info) in cands { encode_cand(info, &mut ca); }
        let outs = self.net.eval(&st, &ca, &mut self.scratch);
        outs.iter().map(|o| {
            let p = wdl_probs(&o.wdl);
            p[0] - self.lambda * p[2]
        }).collect()
    }
}

impl VNetChooser {
    /// The chooser's pick (an index into `cands`); `rule` when the net does not beat the rule choice by eps.
    pub fn pick(&mut self, v: &View, _n: u32, cands: &[Cand], rule: usize) -> usize {
        if cands.is_empty() || rule >= cands.len() { return rule; }
        let scores = self.scores(v, cands);
        // safety gate: a candidate whose line dies is out while some candidate survives
        let any_survives = cands.iter().any(|(_, c)| !c.dies);
        let eligible = |i: usize| !any_survives || !cands[i].1.dies;
        let mut best: Option<usize> = None;
        for i in 0..cands.len() {
            if !eligible(i) { continue; }
            match best {
                None => best = Some(i),
                // strict >: ties keep the earlier candidate (the list order is deterministic)
                Some(b) => if scores[i] > scores[b] { best = Some(i); },
            }
        }
        let Some(b) = best else { return rule; };
        if b == rule || !(scores[b] > scores[rule] + self.eps) { return rule; }
        b
    }

}

impl ModeChooser for VNetChooser {
    /// V3_VNET only replaces the move selection for now; the mode decisions stay with the rules (mode candidates
    /// are added to the candidate list by a later job, through `choose_candidate`).
    fn choose_mode(&mut self, _v: &View, _at: ModeAt, _n: u32, rule: Mode) -> Mode { rule }

    fn wants_candidates(&self) -> bool { true }

    fn choose_candidate(&mut self, v: &View, n: u32, cands: &[Cand], rule: usize) -> Option<usize> {
        // the rule's own choice goes through the unchanged production path
        let p = self.pick(v, n, cands, rule);
        if p == rule { None } else { Some(p) }
    }

    fn box_clone(&self) -> Box<dyn ModeChooser> { Box::new(self.clone()) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::switch::make_switch;
    use v3core::encode::CandMode;
    use v3core::game::{Bot, PlayerState};
    use v3core::movegen::Move;
    use v3core::board::Board;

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
        // eps huge: always the rule candidate
        ch.eps = 1e9;
        for r in 0..c.len() { assert_eq!(ch.pick(&v, 0, &c, r), r); }
        // eps 0: the choice is the best-scoring eligible candidate (recompute independently)
        ch.eps = 0.0;
        let sc = ch.scores(&v, &c);
        let mut best = 0usize;
        for i in 1..c.len() { if sc[i] > sc[best] { best = i; } }
        assert!(sc.iter().any(|&x| x != sc[best]), "random weights should give distinct scores: {sc:?}");
        // rule = the worst-scoring candidate, so the net's best must override it
        let mut rule = 0usize;
        for i in 1..c.len() { if sc[i] < sc[rule] { rule = i; } }
        let expected = if best != rule { best } else { rule };
        assert_eq!(ch.pick(&v, 0, &c, rule), expected);
        // safety gate: the net's best candidate dies; the best survivor must be picked instead
        let mut g = c.clone();
        g[best].1.dies = true;
        let mut best_surv = None;
        for i in 0..g.len() {
            if g[i].1.dies { continue; }
            match best_surv { None => best_surv = Some(i), Some(b) => if sc[i] > sc[b] { best_surv = Some(i); } }
        }
        let pick = ch.pick(&v, 0, &g, rule);
        assert!(!g[pick].1.dies);
        assert_eq!(pick, if best_surv.unwrap() != rule && sc[best_surv.unwrap()] > sc[rule] { best_surv.unwrap() } else { rule });
        // if every line dies, a dying candidate is allowed (no survivor exists)
        for x in g.iter_mut() { x.1.dies = true; }
        let pick_all_die = ch.pick(&v, 0, &g, rule);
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
        for (k, val) in saved { v3core::cfg::set(&k, val.as_deref()); }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
