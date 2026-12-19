//! Named opponent pool specs for `bench::make_bot` (`pool:prod`, `pool:atk`, `pool:openren`,
//! `pool:pc`, `pool:fast`, `pool:strong`, `pool:mix:<seed>`).
//!
//! The production opponent is `OPP` from `runs/long1/env.sh`; the theta is embedded so the
//! specs work from any working directory (and in the wasm build, where there is no file system).

use v3core::game::{Bot, View};
use v3core::movegen::Move;

/// `runs/tune5/theta_snap_0850.json` (the production theta, embedded like ds-v3wasm does).
pub const THETA: &str = include_str!("../../runs/tune5/theta_snap_0850.json");

/// The six base pool members, in `pool:mix` selection order.
pub const MEMBERS: [&str; 6] = ["prod", "atk", "openren", "pc", "fast", "strong"];

/// `ownK#theta=<prod theta>;ren=20;pc=0` body (without the leading `own`).
pub fn prod_body(nodes_k: u32) -> String {
    format!("{nodes_k}#theta={};ren=20;pc=0", THETA.trim())
}

/// The production opponent spec (`OPP` in `runs/long1/env.sh`).
pub fn prod_spec() -> String { format!("own{}", prod_body(30)) }

/// Higher attack / T-spin weights, lower defensive (height / holes / bumpiness) weights.
pub fn attack_heavy(w: &mut v3core::cceval::StdW) {
    let hi = |x: i32| x * 3 / 2;
    let lo = |x: i32| x * 3 / 5;
    w.b2b_clear = hi(w.b2b_clear);
    w.back_to_back = hi(w.back_to_back);
    w.clear[4] = hi(w.clear[4]);
    w.tspin[1] = hi(w.tspin[1]);
    w.tspin[2] = hi(w.tspin[2]);
    w.tspin[3] = hi(w.tspin[3]);
    w.combo_garbage = hi(w.combo_garbage);
    w.tslot[1] = hi(w.tslot[1]); w.tslot[2] = hi(w.tslot[2]); w.tslot[3] = hi(w.tslot[3]);
    w.ren_root = hi(w.ren_root);
    w.bumpiness = lo(w.bumpiness); w.bumpiness_sq = lo(w.bumpiness_sq);
    w.row_transitions = lo(w.row_transitions);
    w.height = lo(w.height); w.top_half = lo(w.top_half); w.top_quarter = lo(w.top_quarter);
    w.jeopardy = lo(w.jeopardy);
    w.cavity_cells = lo(w.cavity_cells); w.cavity_cells_sq = lo(w.cavity_cells_sq);
    w.overhang_cells = lo(w.overhang_cells); w.overhang_cells_sq = lo(w.overhang_cells_sq);
    w.covered_cells = lo(w.covered_cells); w.covered_cells_sq = lo(w.covered_cells_sq);
    w.wasted_t = lo(w.wasted_t);
}

/// PC-leaning wrapper: follow `bench::pc::PcPlanner` whenever it finds a perfect clear,
/// otherwise play the wrapped bot.
pub struct PcBot { pub inner: Box<dyn Bot> }

impl Bot for PcBot {
    fn name(&self) -> String { format!("pc({})", self.inner.name()) }
    fn reset(&mut self) { self.inner.reset(); }
    fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
    fn choose(&mut self, v: &View) -> Option<Move> {
        if let Some(pl) = crate::pc::plan_now(v.me, v.now) { return Some(pl.first); }
        self.inner.choose(v)
    }
    fn box_clone(&self) -> Box<dyn Bot> { Box::new(PcBot { inner: self.inner.box_clone() }) }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> { Some(self) }
}

/// The game key used by `pool:mix`: the visible opening piece stream (current + preview),
/// which is the same for both sides of a paired seed and independent of the side offset in
/// `seed_game`.
pub fn game_key(v: &View) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |x: u64| { h ^= x; h = h.wrapping_mul(0x100_0000_01b3); };
    mix(v.me.current as u64 + 1);
    for &p in v.me.seen.iter() { mix(p as u64 + 1); }
    for &p in v.me.queue.iter() { mix(p as u64 + 1); }
    for &r in v.me.board.rows.iter() { mix(r as u64); }
    h
}

/// Deterministic `pool:mix` member index from the mix seed and a game key.
pub fn mix_index(seed: u64, key: u64) -> usize {
    let mut x = seed ^ key.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x % MEMBERS.len() as u64) as usize
}

/// `pool:mix:<seed>`: picks one member per game deterministically from the game's opening
/// pieces, then plays that member for the whole game.
pub struct MixBot { pub seed: u64, gseed: u64, inner: Option<Box<dyn Bot>>, picked: Option<usize> }

impl MixBot {
    pub fn new(seed: u64) -> MixBot { MixBot { seed, gseed: 0, inner: None, picked: None } }
    pub fn picked(&self) -> Option<usize> { self.picked }
    fn ensure(&mut self, v: &View) {
        if self.inner.is_some() { return; }
        let idx = mix_index(self.seed, game_key(v));
        let mut b = crate::make_bot(&format!("pool:{}", MEMBERS[idx]));
        b.reset(); b.seed_game(self.gseed);
        self.inner = Some(b); self.picked = Some(idx);
    }
}

impl Bot for MixBot {
    fn name(&self) -> String {
        match &self.inner { Some(b) => format!("pool:mix:{}", b.name().replace("pool:", "")), None => format!("pool:mix:{}", self.seed) }
    }
    fn reset(&mut self) { self.inner = None; self.picked = None; }
    fn seed_game(&mut self, s: u64) { self.gseed = s; self.inner = None; self.picked = None; }
    fn choose(&mut self, v: &View) -> Option<Move> {
        self.ensure(v);
        self.inner.as_mut().unwrap().choose(v)
    }
    fn box_clone(&self) -> Box<dyn Bot> {
        Box::new(MixBot { seed: self.seed, gseed: self.gseed, inner: self.inner.as_ref().map(|b| b.box_clone()), picked: self.picked })
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> { Some(self) }
}

/// Production `Switch` for the benchmark opponent at a given node budget (k nodes): same spec as the
/// production opponent (`own<nodes_k>#theta=...;ren=20;pc=0`) and explicitly `chooser = None` so `V3_VNET`
/// never leaks onto the benchmark opponent.
pub fn make_prod_switch_nodes(nodes_k: u32) -> crate::switch::Switch {
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let spec = format!("own{}", prod_body(nodes_k));
    let (mut sw, _info) = crate::switch::make_switch(&spec, 600, 99, None, max_h);
    sw.chooser = None;
    sw
}

/// Production `Switch` for the benchmark opponent: same spec/budget as the production opponent, and explicitly
/// `chooser = None` so `V3_VNET` never leaks onto the benchmark opponent.
pub fn make_prod_switch() -> crate::switch::Switch { make_prod_switch_nodes(30) }

/// Forced early REN: the production base in a Switch that starts stacking at decision 0
/// (bypassing the predictor veto) and fires when the stacker's rules stop it. `enforce_target = true`
/// makes the target stop (8 fuel rows) fire even under `V3_PLAN=1`, distinguishing it from `pool:switch`.
pub fn make_openren() -> Box<dyn Bot> {
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let (mut sw, _info) = crate::switch::make_switch(&prod_spec(), 600, 8, Some(0), max_h);
    sw.enforce_target = true;
    sw.pred_thr = None;
    sw.skip_at.clear();
    sw.chooser = None;
    Box::new(sw)
}

/// Build a `pool:<tail>` bot (`tail` is the part after `pool:`).
pub fn make(tail: &str) -> Box<dyn Bot> {
    match tail {
        "prod" => Box::new(crate::make_own(&prod_body(30))),
        "atk" => {
            let mut b = crate::make_own(&prod_body(30));
            attack_heavy(&mut b.w);
            Box::new(b)
        }
        "openren" => make_openren(),
        "switch" => Box::new(make_prod_switch()),
        "switch120" => Box::new(make_prod_switch_nodes(120)),
        "pc" => Box::new(PcBot { inner: Box::new(crate::make_own(&prod_body(30))) }),
        "fast" => Box::new(crate::make_own(&prod_body(2))),
        "strong" => Box::new(crate::make_own(&prod_body(120))),
        _ => match tail.strip_prefix("mix:") {
            Some(s) => Box::new(MixBot::new(s.trim().parse().unwrap_or_else(|_| panic!("pool:mix:<seed>: bad seed {s:?}")))),
            None => panic!("unknown bot pool:{tail}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::game::PlayerState;

    fn cc(spec: &str) -> v3core::ccsearch::CcStyleBot {
        let mut b = crate::make_bot(spec);
        b.as_any_mut().and_then(|a| a.downcast_mut::<v3core::ccsearch::CcStyleBot>()).unwrap_or_else(|| panic!("not a CcStyleBot: {spec}")).clone()
    }

    #[test]
    fn members_have_expected_configuration() {
        let prod = cc("pool:prod");
        assert_eq!(prod.nodes, 30_000);
        assert_eq!(prod.w.ren_root, 20);
        assert_eq!(prod.w.perfect_clear, 0);
        let atk = cc("pool:atk");
        assert_eq!(atk.nodes, 30_000);
        assert!(atk.w.b2b_clear > prod.w.b2b_clear);
        assert!(atk.w.tspin[2] > prod.w.tspin[2] && atk.w.tspin[3] > prod.w.tspin[3]);
        assert!(atk.w.clear[4] > prod.w.clear[4]);
        assert!(atk.w.bumpiness > prod.w.bumpiness && atk.w.height > prod.w.height && atk.w.cavity_cells > prod.w.cavity_cells);
        assert_eq!(cc("pool:fast").nodes, 2_000);
        assert_eq!(cc("pool:strong").nodes, 120_000);
        let mut pc = crate::make_bot("pool:pc");
        let p = pc.as_any_mut().and_then(|a| a.downcast_mut::<PcBot>()).expect("PcBot");
        let inner = p.inner.as_mut().as_any_mut().and_then(|a| a.downcast_mut::<v3core::ccsearch::CcStyleBot>()).expect("inner own");
        assert_eq!(inner.nodes, 30_000);
        let mut sw = crate::make_bot("pool:openren");
        let s = sw.as_any_mut().and_then(|a| a.downcast_mut::<crate::switch::Switch>()).expect("Switch");
        assert_eq!(s.at, Some(0));
        assert!(s.chooser.is_none());
        assert!(s.skip_at.is_empty());
    }

    #[test]
    fn pool_switch_ignores_vnet_env() {
        let _g = crate::cfg_lock();
        let saved = v3core::cfg::var("V3_VNET").ok();
        let dir = std::env::temp_dir().join(format!("v3az_pool_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random.az");
        std::fs::write(&path, crate::chooser::random_weights_bytes(13)).unwrap();
        v3core::cfg::set("V3_VNET", Some(path.to_str().unwrap()));
        let sw = make_prod_switch();
        assert!(sw.chooser.is_none(), "pool:switch must never install a V3_VNET chooser");
        let mut b = make("switch");
        let s = b.as_any_mut().and_then(|a| a.downcast_mut::<crate::switch::Switch>()).expect("pool:switch is a Switch");
        assert!(s.chooser.is_none());
        v3core::cfg::set("V3_VNET", saved.as_deref());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pc_bot_takes_an_easy_perfect_clear() {
        let mut me = PlayerState::new(7, 5);
        me.board.rows[0] = 0x3ff ^ 0b0111100000; // one row with a 4-cell gap (x=5..8): horizontal I
        me.current = v3core::piece::Piece::I;
        let op = PlayerState::new(8, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let plan = crate::pc::plan_now(&me, 0).expect("easy PC plan");
        let mut b = crate::make_bot("pool:pc");
        let m = b.choose(&v).expect("pc move");
        assert_eq!((m.pl.piece, m.pl.rot, m.pl.x, m.pl.y, m.hold), (plan.first.pl.piece, plan.first.pl.rot, plan.first.pl.x, plan.first.pl.y, plan.first.hold));
        let mut after = me.clone();
        v3core::game::apply_move(&mut after, &m, 0);
        assert_eq!(after.board.height_max(), 0, "PC should empty the board");
    }

    #[test]
    fn mix_is_deterministic_per_game_and_varies_over_seeds() {
        let view = |seed: u64| {
            let mut me = PlayerState::new(seed, 5);
            me.seen.clear();
            me.seen.push(me.current);
            me.seen.extend_from_slice(&me.queue);
            let op = PlayerState::new(seed, 5);
            (me, op)
        };
        let idx_of = |mix_seed: u64, game_seed: u64| {
            let (me, op) = view(game_seed);
            mix_index(mix_seed, game_key(&View { me: &me, opp: &op, now: 0 }))
        };
        assert_eq!(idx_of(42, 1001), idx_of(42, 1001));
        let mut seen = [false; MEMBERS.len()];
        for g in 0..80u64 { seen[idx_of(42, 1000 + g)] = true; }
        assert!(seen.iter().all(|&x| x), "mix should cover every member");
        // the lazy MixBot picks the same member for the same opening
        let (me, op) = view(1001);
        let mut b1 = MixBot::new(42);
        let mut b2 = MixBot::new(42);
        b1.seed_game(11); b2.seed_game(11);
        // only check selection, do not run the search itself
        b1.ensure(&View { me: &me, opp: &op, now: 0 });
        b2.ensure(&View { me: &me, opp: &op, now: 0 });
        assert_eq!(b1.picked(), b2.picked());
        assert_eq!(b1.picked(), Some(idx_of(42, 1001)));
    }

    #[test]
    fn openren_differs_from_switch_under_v3_plan() {
        let _g = crate::cfg_lock();
        let zero_theta = format!("[{}]", std::iter::repeat("0").take(26).collect::<Vec<_>>().join(","));
        let keys = [
            "V3_PLAN", "V3_PLANW", "V3_PRED", "V3_PRED_THR", "V3_TRIG", "V3_RETRIG", "V3_SURV", "V3_SURV_LEAD",
            "V3_FIRE", "V3_DEADMAX", "V3_SABORT", "V3_MAXH", "V3_FC_THETA", "V3_CX_FC", "V3_VNET", "V3_THETA",
            "V3_CAND_STACK_K", "V3_CAND_STACK_NODES", "V3_CAND_ABORT_NODES", "V3_STOPALL", "V3_STRICT", "V3_RSAMP",
        ];
        let saved: Vec<(String, Option<String>)> =
            keys.iter().map(|k| (k.to_string(), v3core::cfg::var(k).ok())).collect();
        for k in keys {
            v3core::cfg::set(k, None);
        }
        v3core::cfg::set("V3_PLAN", Some("1"));
        v3core::cfg::set("V3_FC_THETA", Some(&zero_theta));
        v3core::cfg::set("V3_CX_FC", Some("0"));
        v3core::cfg::set("V3_MAXH", Some("20"));
        v3core::cfg::set("V3_RSAMP", Some("1"));

        // 8 fuel rows standing on both sides of the empty 4-wide well 3..7: hf = 8
        let mut me = PlayerState::new(33, 5);
        let side_mask: u16 = (0..3).fold(0u16, |m, x| m | (1 << x)) | (0b111u16 << 7);
        for y in 0..8 {
            me.board.rows[y] = side_mask;
        }
        me.current = v3core::piece::Piece::T;
        me.queue = vec![v3core::piece::Piece::I, v3core::piece::Piece::O, v3core::piece::Piece::T, v3core::piece::Piece::L];
        let op = PlayerState::new(34, 5);
        let v = View { me: &me, opp: &op, now: 1000 };
        assert_eq!(
            v3core::features::plan_floor(&me.board, 4, Some(3)).hf,
            8,
            "test board must have 8 fuel rows"
        );

        let mut open = crate::make_bot("pool:openren");
        {
            let sw = open
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<crate::switch::Switch>())
                .expect("pool:openren is a Switch");
            assert!(sw.enforce_target);
            assert_eq!(sw.target, 8);
            sw.seed_game(4242);
            sw.mode = crate::switch::Mode::Stack;
            sw.sp = 4;
            sw.stack.w.st_well = 3;
        }
        let _ = open.choose(&v);
        {
            let sw = open
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<crate::switch::Switch>())
                .expect("pool:openren is a Switch");
            assert_eq!(sw.mode, crate::switch::Mode::Ren, "openren must fire at hf >= 8 under V3_PLAN=1");
            assert_eq!(sw.info.lock().unwrap().stop_reason, 1, "openren stop reason must be the target stop (1)");
        }

        let mut sw_switch = crate::make_bot("pool:switch");
        {
            let sw = sw_switch
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<crate::switch::Switch>())
                .expect("pool:switch is a Switch");
            assert!(!sw.enforce_target);
            assert_eq!(sw.target, 99);
            sw.seed_game(4242);
            sw.mode = crate::switch::Mode::Stack;
            sw.sp = 4;
            sw.stack.w.st_well = 3;
        }
        let _ = sw_switch.choose(&v);
        {
            let sw = sw_switch
                .as_any_mut()
                .and_then(|a| a.downcast_mut::<crate::switch::Switch>())
                .expect("pool:switch is a Switch");
            assert_ne!(
                sw.info.lock().unwrap().stop_reason,
                1,
                "pool:switch must not take the target stop under V3_PLAN=1 (enforce_target=false)"
            );
        }

        for (k, val) in saved {
            v3core::cfg::set(&k, val.as_deref());
        }
    }

    #[test]
    fn pool_switch120_config_and_ignores_vnet() {
        let _g = crate::cfg_lock();
        let saved_vnet = v3core::cfg::var("V3_VNET").ok();
        let dir = std::env::temp_dir().join(format!("v3az_pool120_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("random.az");
        std::fs::write(&path, crate::chooser::random_weights_bytes(19)).unwrap();
        v3core::cfg::set("V3_VNET", Some(path.to_str().unwrap()));

        let mut b = make("switch120");
        let sw = b
            .as_any_mut()
            .and_then(|a| a.downcast_mut::<crate::switch::Switch>())
            .expect("pool:switch120 is a Switch");
        assert!(sw.chooser.is_none(), "pool:switch120 must never install a V3_VNET chooser");
        assert!(!sw.enforce_target);
        let normal = sw
            .normal
            .as_ref()
            .as_any()
            .and_then(|a| a.downcast_ref::<v3core::ccsearch::CcStyleBot>())
            .expect("normal is CcStyleBot");
        assert_eq!(normal.nodes, 120_000);
        assert_eq!(sw.stack.nodes, 120_000);
        assert_eq!(sw.renner.nodes, 120_000);
        let direct = make_prod_switch_nodes(120);
        assert!(direct.chooser.is_none());
        assert_eq!(direct.stack.nodes, 120_000);

        v3core::cfg::set("V3_VNET", saved_vnet.as_deref());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
