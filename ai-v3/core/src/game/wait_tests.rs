//! `match_run` with waits (WAIT-THEORY 7; tests 6, 8, 9, 10). Waits here use dummy routes: the match only keeps them.
use super::*;
use crate::ccsearch::CcStyleBot;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
enum Ev { Choose(u32), Plan(u32), Wake { t: u32, opp_locked: bool, opp_rose: bool, confirmed: u32, t_b: u32 } }

/// Plays `inner`'s moves, but every `every`-th piece waits: t_b = now + `win`, lt = t_b + `tail`, deadline = lt.
/// On a wake it keeps waiting `keep` times (same plan), then locks as fast as possible.
struct WaitBot { inner: CcStyleBot, every: u32, win: u32, tail: u32, keep: u32, n: u32, left: u32, log: Arc<Mutex<Vec<Ev>>> }
impl WaitBot {
    fn new(nodes: usize, every: u32, win: u32, tail: u32, keep: u32) -> (WaitBot, Arc<Mutex<Vec<Ev>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        (WaitBot { inner: CcStyleBot::new(nodes), every, win, tail, keep, n: 0, left: 0, log: log.clone() }, log)
    }
}
impl Bot for WaitBot {
    fn name(&self) -> String { "waitbot".into() }
    fn choose(&mut self, v: &View) -> Option<Move> { self.inner.choose(v) }
    fn reset(&mut self) { self.inner.reset(); self.n = 0; }
    fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
    fn choose_action(&mut self, v: &View) -> Option<Action> {
        let mv = self.inner.choose(v)?;
        self.n += 1;
        self.log.lock().unwrap().push(Ev::Choose(v.now));
        if self.every > 0 && self.n % self.every == 0 {
            let t_b = v.now + mv.time_ms + self.win;
            let lt = t_b + self.tail;
            self.left = self.keep;
            self.log.lock().unwrap().push(Ev::Plan(lt));
            Some(Action::Wait(WaitPlan { mv, deadline: lt, t_b, lt, base_time_ms: mv.time_ms, max_route: vec![(1, 0), (5, 6)], finish: None }))
        } else {
            Some(Action::Lock { mv, lt: v.now + mv.time_ms, base_time_ms: mv.time_ms })
        }
    }
    fn on_wake(&mut self, v: &View, w: &WakeInfo) -> Action {
        self.log.lock().unwrap().push(Ev::Wake { t: v.now, opp_locked: w.opp_locked, opp_rose: w.opp_rose, confirmed: w.confirmed, t_b: w.plan.t_b });
        assert!(v.now < w.plan.t_b, "woken at {} at or after t_b {}", v.now, w.plan.t_b);
        if self.left > 0 { self.left -= 1; return Action::Wait(w.plan.clone()); }
        Action::Lock { mv: w.plan.mv, lt: v.now + w.plan.mv.time_ms.max(1), base_time_ms: w.plan.base_time_ms }
    }
}

fn play(b0: WaitBot, b1: WaitBot, seed: u64, cap: u32) -> MatchResult {
    let mut bots: [Box<dyn Bot>; 2] = [Box::new(b0), Box::new(b1)];
    run_match(&mut bots, &MatchConfig { seed, time_cap_ms: cap, ..Default::default() })
}

/// Waiting players are only woken before t_b, never twice at one time, and wakes always have a reason.
#[test]
fn wakes_are_well_formed() {
    let mut woke = 0;
    let mut kinds = [0u32; 3];
    for seed in 0..6u64 {
        let (b0, l0) = WaitBot::new(300, 2, 1500, 300, 1);
        let (b1, l1) = WaitBot::new(300, 3, 1200, 0, 0);
        let r = play(b0, b1, 500 + seed, 40_000);
        assert!(r.pieces[0] > 10 && r.pieces[1] > 10);
        for l in [l0, l1] {
            let l = l.lock().unwrap();
            let mut last = None;
            for e in l.iter() {
                if let Ev::Wake { t, opp_locked, opp_rose, confirmed, t_b } = e {
                    woke += 1;
                    assert!(t < t_b);
                    assert!(*opp_locked || *opp_rose || *confirmed > 0, "wake without a reason at {t}");
                    assert_ne!(last, Some(*t), "woken twice at {t}");
                    last = Some(*t);
                    if *opp_locked { kinds[0] += 1; } if *opp_rose { kinds[1] += 1; } if *confirmed > 0 { kinds[2] += 1; }
                }
            }
        }
    }
    eprintln!("wakes {woke}, by kind (opp lock, opp clear end, confirm) {kinds:?}");
    assert!(kinds[0] > 0 && kinds[1] > 0);
}

/// Test 6: when both wait, the earlier lt locks first and wakes the other one (if before its t_b).
#[test]
fn both_waiting() {
    for seed in 0..4u64 {
        // side 0 waits on every piece with a short window, side 1 on every piece with a long one
        let (b0, _l0) = WaitBot::new(200, 1, 200, 0, 0);
        let (b1, l1) = WaitBot::new(200, 1, 3000, 0, 0);
        let r = play(b0, b1, 900 + seed, 30_000);
        assert!(r.pieces[0] > 5);
        let l = l1.lock().unwrap();
        assert!(l.iter().any(|e| matches!(e, Ev::Wake { opp_locked: true, .. })), "side 1 never woken by side 0's lock");
    }
}

/// Test 8: without opponent events a wait is never woken and locks exactly at lt (the next piece comes at lt, or
/// lt + line clear); the opponent here holds its first piece in one long wait (no locks, no attacks).
#[test]
fn wait_without_events_locks_at_lt() {
    struct Sleeper;
    impl Bot for Sleeper {
        fn name(&self) -> String { "sleeper".into() }
        fn choose(&mut self, _v: &View) -> Option<Move> { unreachable!() }
        fn choose_action(&mut self, v: &View) -> Option<Action> {
            let mut ms = Vec::new();
            movegen::gen_moves(&v.me.board, v.me.current, None, None, false, &mut ms);
            let mv = ms[0];
            Some(Action::Wait(WaitPlan { mv, deadline: 60_000, t_b: 59_000, lt: 60_000, base_time_ms: mv.time_ms, max_route: vec![], finish: None }))
        }
        fn on_wake(&mut self, _v: &View, w: &WakeInfo) -> Action { assert!(w.opp_locked || w.opp_rose || w.confirmed > 0); Action::Wait(w.plan.clone()) }
    }
    let (b0, l0) = WaitBot::new(200, 1, 300, 120, 0);
    let mut bots: [Box<dyn Bot>; 2] = [Box::new(b0), Box::new(Sleeper)];
    let r = run_match(&mut bots, &MatchConfig { seed: 77, time_cap_ms: 20_000, ..Default::default() });
    assert_eq!(r.pieces[1], 0);
    let l = l0.lock().unwrap();
    assert!(!l.iter().any(|e| matches!(e, Ev::Wake { .. })), "woken without events");
    let lc = game_rules().line_clear_ms;
    let mut n = 0;
    for w in l.windows(3) {
        if let (Ev::Plan(lt), Ev::Choose(next)) = (&w[0], &w[1]) { n += 1; assert!(*next == *lt || *next == *lt + lc, "planned lock {lt}, next piece at {next}"); }
        let _ = &w[2];
    }
    assert!(n > 10, "{n} waits checked");
}

/// Test 9: a confirm wakes once; after "keep waiting" the same confirm does not wake again.
#[test]
fn confirm_wakes_once() {
    let mut confirm_wakes = 0;
    for seed in 0..8u64 {
        let (b0, l0) = WaitBot::new(300, 1, 2500, 0, 3);
        let (b1, _) = WaitBot::new(500, 0, 0, 0, 0);
        play(b0, b1, 1300 + seed, 40_000);
        let l = l0.lock().unwrap();
        let mut seen = std::collections::HashSet::new();
        for e in l.iter() { if let Ev::Wake { t, confirmed, .. } = e { if *confirmed > 0 { confirm_wakes += 1; assert!(seen.insert(*t)); } } }
    }
    assert!(confirm_wakes > 0, "no confirm wake in 8 games");
}

/// Test 10: save / restore while a player is waiting continues identically.
#[test]
fn save_restore_mid_wait() {
    let cfg = MatchConfig { seed: 4243, time_cap_ms: 40_000, ..Default::default() };
    let mk = || -> [Box<dyn Bot>; 2] { [Box::new(WaitBot::new(300, 2, 1500, 200, 1).0), Box::new(WaitBot::new(300, 3, 900, 0, 0).0)] };
    let mut b0 = mk();
    let mut s0 = match_start(&mut b0, &cfg);
    let r0 = match_run(&mut b0, &cfg, &mut s0, None).unwrap();
    let mut saved_waiting = 0;
    for pt in [3_000u32, 7_000, 12_000, 18_000] {
        let mut b1 = mk();
        let mut s1 = match_start(&mut b1, &cfg);
        assert!(match_run(&mut b1, &cfg, &mut s1, Some(pt)).is_none());
        if s1.wait.iter().any(|w| w.is_some()) { saved_waiting += 1; }
        let bytes = s1.to_bytes();
        let mut s2 = MatchState::from_bytes(&bytes).unwrap();
        assert_eq!(s2.to_bytes(), bytes);
        let r1 = match_run(&mut b1, &cfg, &mut s2, None).unwrap();
        assert_eq!((r0.winner, r0.time_ms, r0.pieces, r0.sent, r0.attack), (r1.winner, r1.time_ms, r1.pieces, r1.sent, r1.attack), "pause {pt}");
    }
    assert!(saved_waiting > 0, "no pause point fell inside a wait");
}
