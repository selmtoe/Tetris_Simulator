//! Hidden-bag-leak-free 1-step V(s') wake policy for `waitfork` (WAIT-THEORY 8 / Phase-2B prep).
//!
//! When a waiting piece is woken, `Switch::wake_candidates` gives us the reachable set R (all placements of the
//! current piece, and of the hold piece when HOLD is still unused, that the piece can still lock from its state on
//! the original route) plus "keep waiting" candidates on the original placement. The old rule path played
//! `cands[0]` (the restricted production search move); this policy scores every plain lock `mv in R` with a trained
//! Phase-1 v3 `VNet` on the one-step successor `s'` after locking `mv` at its earliest lock time.
//!
//! Zero hidden-bag leak: the successor simulation never reads `me.bag` or `opp.bag`. The `me` state used for the
//! simulation gets a synthetic, public-information-only bag:
//!   `Bag::from_seen(&v.me.seen, 0)` (the known leftover of the current 7-bag from the visible `seen` history) followed
//!   by `hide_future(visible_seed(v))`, where `visible_seed` hashes only public fields (`now`, both boards, current,
//!   hold, queue, `seen.len()`, pending, incoming, b2b, ren, pieces). Everything else (`forecast_net_cached`,
//!   `ren_feat_player`, `plan_now`, `encode_state`, `Switch::wake_candidates`) also uses only public information
//!   (`seen` / `bag_left_kinds`), never `.bag`.
//!
//! One search per wake: `bench::switch::forecast_net_cached(&v_after, 2500)` reuses the thread-local `OppFc` cache.
//! `OppFc::key` deliberately ignores `opp.incoming` and recomputes the net cancels in O(1), so all candidates of the
//! wake share the same opponent board/hold/queue/current/b2b/ren and hit the cache that `Switch::wake_candidates`
//! already populated (`forecast_gross_cached`): ZERO extra opponent searches per candidate.
use std::sync::Arc;

use bench::switch::Switch;
use v3core::encode::{encode_state, CandMode, Tools, STATE};
use v3core::game::{Action, Bag, Incoming, PlayerState, View, WakeInfo};
use v3core::movegen::{place_key, Move};
use v3core::vnet::{wdl_probs, Scratch, VNet};

#[derive(Clone)]
pub struct WakeVPolicy {
    pub net: Option<Arc<VNet>>,
    pub lambda: f32,
    pub max_eval: usize, // default 8
}

fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn hash_feed(h: u64, x: u64) -> u64 {
    mix64(h ^ mix64(x.wrapping_add(0x9E37_79B9_7F4A_7C15)))
}

/// Deterministic hash of ONLY public / visible state. Never touches `PlayerState::bag`.
pub fn visible_seed(v: &View) -> u64 {
    let mut h = 0x5741_4954_464B_5631u64; // "WAITFKV1"
    h = hash_feed(h, v.now as u64);
    for p in [v.me, v.opp] {
        for &r in p.board.rows.iter() {
            h = hash_feed(h, r as u64);
        }
        h = hash_feed(h, p.current as u64 + 1);
        h = hash_feed(h, match p.hold {
            Some(x) => x as u64 + 1,
            None => 0,
        });
        for &q in p.queue.iter() {
            h = hash_feed(h, q as u64 + 0x100);
        }
        h = hash_feed(h, p.seen.len() as u64);
        h = hash_feed(h, p.pending as u64);
        for g in p.incoming.iter() {
            h = hash_feed(h, ((g.lines as u64) << 32) | g.confirm_at as u64);
        }
        h = hash_feed(h, p.b2b as u64);
        h = hash_feed(h, (p.ren + 2).max(0) as u64);
        h = hash_feed(h, p.pieces as u64);
    }
    h
}

/// One-step lock simulation of `mv` at absolute time `lt` on `me_visible`, whose `.bag` has already been replaced by
/// a public-information-only synthetic bag (`Bag::from_seen(&v.me.seen, 0)` + `hide_future(visible_seed(v))`).
/// Returns `None` when the lock dies (lock out, rising garbage tops out, or the next spawn is blocked).
pub fn simulate_one_step_lock(
    me_visible: &PlayerState,
    opp: &PlayerState,
    mv: &Move,
    lt: u32,
) -> Option<(PlayerState, PlayerState)> {
    // Fast exact death check first (lock out, known garbage rise, next spawn blocked).
    if bench::waitcand::dies_at(me_visible, mv, lt) {
        return None;
    }
    let mut me_after = me_visible.clone();
    let mut opp_after = opp.clone();
    let (info, _) = v3core::game::apply_move_at(&mut me_after, mv, lt, mv.time_ms);
    if !me_after.alive {
        return None;
    }
    // Confirm the packets due by the lock (earliest first), then cancel pending first, then unconfirmed packets.
    let mut incoming: Vec<Incoming> = me_after.incoming.clone();
    incoming.retain(|g| {
        if g.confirm_at <= lt {
            me_after.pending += g.lines;
            false
        } else {
            true
        }
    });
    incoming.sort_by_key(|g| g.confirm_at);
    let mut a = info.attack;
    let c = a.min(me_after.pending);
    me_after.pending -= c;
    a -= c;
    for g in incoming.iter_mut() {
        if a == 0 {
            break;
        }
        let c = g.lines.min(a);
        g.lines -= c;
        a -= c;
    }
    incoming.retain(|g| g.lines > 0);
    me_after.incoming = incoming;
    let sent = a;
    if sent > 0 {
        opp_after.incoming.push(Incoming {
            lines: sent,
            confirm_at: lt.saturating_add(v3core::rules::rules().garbage_grace_ms),
        });
    }
    if info.lines > 0 {
        let ell = v3core::rules::rules().line_clear_ms;
        me_after.clear_end = Some(lt.saturating_add(ell));
        me_after.ready_at = lt.saturating_add(ell);
    } else {
        me_after.clear_end = None;
        me_after.ready_at = lt;
        if me_after.pending > 0 {
            // Deterministic garbage hole: top garbage row's hole if any, else column 0 (cands.rs::replay_line_waited).
            let hole = {
                let top = (0..40).rev().find(|&y| (me_after.gmask >> y) & 1 == 1);
                top.and_then(|y| (0..10).find(|&x| (me_after.board.rows[y] >> x) & 1 == 0))
                    .unwrap_or(0) as u8
            };
            let n = me_after.pending.min(40);
            let n64 = n as u64;
            me_after.gmask = ((me_after.gmask << n64) | ((1u64 << n64) - 1)) & ((1u64 << 40) - 1);
            let alive = me_after.board.rise(&vec![hole; n as usize]);
            me_after.pending = 0;
            if !alive || v3core::movegen::spawn(&me_after.board, me_after.current).is_none() {
                return None;
            }
        }
    }
    Some((me_after, opp_after))
}

impl WakeVPolicy {
    /// Choose the action for a woken waiting piece: the best surviving immediate lock in R (or "keep waiting" when
    /// there is no plain lock / no net). Returns `(Action, chosen candidate index)`.
    pub fn choose_wake_action(
        &self,
        sw: &mut Switch,
        v: &View,
        w: &WakeInfo,
        scratch: &mut Scratch,
    ) -> (Action, usize) {
        let cands = sw.wake_candidates(v, w);
        if cands.is_empty() {
            return (Action::Wait(w.plan.clone()), 0);
        }
        if self.net.is_none() {
            return (sw.play_wake_candidate(v, &cands[0]), 0);
        }
        // Plain locking candidates in R, deduplicated by placement+hold, prioritizing the first plain move and the
        // original wait plan's placement p, up to max_eval.
        let mut plain_idxs: Vec<usize> = Vec::new();
        let mut keys: Vec<(u64, bool)> = Vec::new();
        let add = |i: usize, plain_idxs: &mut Vec<usize>, keys: &mut Vec<(u64, bool)>| {
            if plain_idxs.len() >= self.max_eval {
                return;
            }
            let k = (place_key(&cands[i].0.pl), cands[i].0.hold);
            if !keys.contains(&k) {
                keys.push(k);
                plain_idxs.push(i);
            }
        };
        if let Some(first_plain) = cands.iter().position(|c| c.1.plan.is_none()) {
            add(first_plain, &mut plain_idxs, &mut keys);
        }
        if let Some(pm) = cands
            .iter()
            .position(|c| c.1.plan.is_none() && c.0 == w.plan.mv)
        {
            add(pm, &mut plain_idxs, &mut keys);
        }
        for i in 0..cands.len() {
            if cands[i].1.plan.is_none() {
                add(i, &mut plain_idxs, &mut keys);
            }
        }
        if plain_idxs.len() <= 1 {
            let i = plain_idxs.first().copied().unwrap_or(0);
            return (sw.play_wake_candidate(v, &cands[i]), i);
        }
        // Precompute ONCE per wake: opponent REN features and the public-information-only synthetic bag.
        let opp_ren = v3core::renfeat::ren_feat_player(v.opp);
        let mut me_vis = v.me.clone();
        let mut bag = Bag::from_seen(&v.me.seen, 0);
        bag.hide_future(visible_seed(v));
        me_vis.bag = bag;
        let net = self.net.as_ref().unwrap();
        let mut st_buf: Vec<f32> = Vec::with_capacity(STATE);
        let mut best = plain_idxs[0];
        let mut best_score = f32::NEG_INFINITY;
        for &i in &plain_idxs {
            let c = &cands[i];
            let lt = v.now.saturating_add(c.1.time_ms.max(1));
            let score = match simulate_one_step_lock(&me_vis, v.opp, &c.0, lt) {
                None => f32::NEG_INFINITY,
                Some((me_after, opp_after)) => {
                    let v_after = View {
                        me: &me_after,
                        opp: &opp_after,
                        now: lt,
                    };
                    let fc_net = bench::switch::forecast_net_cached(&v_after, 2500);
                    let fc_lines: f32 = fc_net.iter().map(|&(_, l)| l as f32).sum();
                    let my_ms = if me_after.last_base_ms.is_empty() {
                        250
                    } else {
                        me_after.last_base_ms.iter().sum::<u32>() / me_after.last_base_ms.len() as u32
                    };
                    let early_cut = lt.saturating_add(my_ms);
                    let fc_early: f32 = fc_net
                        .iter()
                        .filter(|&&(t, _)| t <= early_cut)
                        .map(|&(_, l)| l as f32)
                        .sum();
                    let me_ren = v3core::renfeat::ren_feat_player(&me_after);
                    let pc = bench::pc::plan_now(&me_after, lt);
                    let (pc_ok, pc_pieces) = match pc {
                        Some(p) => (true, p.pieces as f32),
                        None => (false, 0.0),
                    };
                    let (mode, stacked) = match c.1.mode {
                        CandMode::Normal | CandMode::Pc | CandMode::Abort => (0u8, 0.0f32),
                        CandMode::StartStack => (1u8, 1.0f32),
                        CandMode::Stack => (1u8, (sw.sp + 1) as f32),
                        CandMode::Fire | CandMode::Ren => (2u8, 0.0f32),
                    };
                    let well = sw.stack.w.st_well;
                    let well1 = if mode != 0 && (0..10).contains(&well) {
                        (well + 1) as u8
                    } else {
                        0
                    };
                    let tools = Tools {
                        fc_lines,
                        fc_early,
                        opp_burst: opp_ren.exp_attack,
                        ren_vis: [me_ren.vis_len as f32, opp_ren.vis_len as f32],
                        ren_exp: [me_ren.exp_len, opp_ren.exp_len],
                        pc_ok,
                        pc_pieces,
                        mode,
                        stacked,
                        well1,
                        wake: Default::default(),
                        ren_filled: true,
                        ..Default::default()
                    };
                    st_buf.clear();
                    encode_state(&me_after, &opp_after, lt, &tools, &mut st_buf);
                    let so = net.eval_state(&st_buf, scratch);
                    let p = wdl_probs(&so.v_wdl);
                    p[0] - self.lambda * p[2]
                }
            };
            // Strict `>` keeps the deterministic earlier tie-break (first plain move / p first, then list order).
            if score > best_score {
                best_score = score;
                best = i;
            }
        }
        if !best_score.is_finite() {
            // All plain locks die: keep the first plain candidate (per spec).
            best = plain_idxs[0];
        }
        (sw.play_wake_candidate(v, &cands[best]), best)
    }
}
