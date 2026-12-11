# Design brief: REN stacking under opponent pressure (round 1)

You are a design partner, not a coder. Read the code if useful (read-only); do not edit files or run heavy jobs.
Repo: `C:\Users\hirom\Documents\tetris ai\ai-v3` (Rust). Key files: `bench/src/lib.rs` (module `switch`: Switch bot,
`stacker()`, `opp_forecast()`, stop/fire logic ~lines 450-545), `core/src/ccsearch.rs` (Cold-Clear-style DAG search,
`SB` root state, `advance`), `core/src/cceval.rs` (StdW eval weights incl. `st_*` stacking terms), `core/src/features.rs`
(`garbage_hole`, `hole_col_excess`, `sides_flat_rule_kept`, `side_holes_from`, `well_floor`), `core/src/game.rs`
(match engine), `bench/src/bin/drill.rs` (new drill, see below).

## Game facts (simulator = PPT-like versus)
- 10x40 board, preview 5 + hold, 7-bag. Our bot and an attack-type opponent bot (`own30#theta=runs/tune5/theta_snap_0850.json;ren=20;pc=0`).
- Attack sent → opponent's `incoming` (unconfirmed) → confirmed 1000 ms later (`pending`) → rises at the receiver's next
  lock **without** a line clear (if the lock clears lines, it rises after the 750 ms clear delay). Our attacks cancel
  pending first, then incoming. Garbage rows: one hole per row; the hole column changes between rows with p=0.3
  (so a 4-line chunk is usually one column, sometimes 2).
- REN (combo) garbage table: long REN is the win plan; ~13 REN usually kills. While clearing every piece, garbage does
  not rise (every lock clears), but pending accumulates and rises when the REN ends.

## Goal and the user's rules (owner of the project; priorities in order)
1. Never create hollows above the garbage on the side columns (temporary S/Z overhangs are OK if the search resolves them).
2. "下穴 rule": the side column directly above the latest garbage hole must be the lowest of all side columns
   (so garbage that rises keeps the stack fillable / the hole stays open). If the hole is inside the 4-wide well: no constraint.
3. Predict the opponent's attack with an opponent AI.
4. Fire (start the REN) at the last moment before the predicted attack would push the stack over the cap; keep stacking while there is margin.

## Current system (production "b6")
- Switch bot: Normal → Stack → Ren. In the drill stacking is forced from piece 1.
- Stacker = CC-style DAG search (600k nodes) with the base eval + stacking terms (fuel row +600, intrusion into the
  well −600, clears −1800, generic hole terms ×5, height /10, bumpiness /4; optional new shape terms st_hollow/st_step/st_hcx).
- Stop rule: `board height_max + confirmed pending >= cap (20)` → REN executor. **The opponent forecast is not used in
  production.** The search tracks incoming only as a number `inc` (decreased by our attack); it never simulates garbage
  rising inside the search.
- `opp_forecast(v, k, samples)`: runs the opponent's position forward k pieces with our own CC bot (2k nodes, theta 0850),
  queue beyond preview filled from random bags, `samples` (2) rollouts, returns mean lines sent (minus self-cancel). No
  model of the opponent's garbage receipt, timing only via piece-count ratio (avg ms per piece).
- An experiment `V3_FIRE` (projection = side max + incoming + forecast over 3 pieces + our growth; inside a margin switch
  the stacker to a "flatten" weight set; fire at first flat moment once projection ≥ cap) lost slightly (150-47 vs 154-43
  over 200 games). Forecast accuracy was never measured.

## What the user now wants (this round's input; take it seriously)
A. Training = **REN stacking under real opponent attack**: start from the opening or from 2 garbage rows with scattered
   holes, opponent attacking normally, episode until our first REN ends. Score = REN length, and **death must be worse than
   0 REN** (negative score). (Drill code exists: `bench/src/bin/drill.rs`; untested.)
B. **No separate "flatten" mode.** Instead: there are board states that satisfy the 下穴 rule and states that do not;
   temporarily breaking it in order to reach a rule-satisfying state later is fine. The opponent forecast should decide
   how much of that is allowed (how soon garbage will arrive).
C. **Use the forecast as simulated garbage rise**: rather than a scalar, predict the attack as garbage rows rising into our
   board ("just raise the board somewhat") — because rising garbage makes certain placements impossible; the search should
   see that.
D. Fire timing threshold(s) should also be learned / tuned, not hand-set.
E. GA/SPSA should tune many parameters (all ~40 stacker weights + forecast/fire parameters).
F. Plan carefully first; the system is complex.

Constraints: one heavy CPU job at a time (12 threads); full drill episode ~0.5–1 s CPU; search budget per move matters
(the PPT target has real time limits but the sim does not cap think time; still keep it reasonable). No hand-written
narrow rule filters for the stack-start decision (that is learned elsewhere).

## Your task (round 1)
Propose a concrete design for B, C, D and the training/evaluation loop (A, E). Specifically:
1. How to represent the forecast: distribution vs point estimate; per-time arrival (which of our future pieces it lands
   on, given 1000 ms confirm + rise-on-non-clearing-lock); how to model hole columns of predicted garbage (unknown — random
   with 0.3 change? worst case? several samples?); how to include already-known incoming/pending exactly.
2. Where it enters the search: rising garbage inside the CC search tree at the predicted ply (per node? per sampled
   scenario?), vs evaluating leaf boards after a hypothetical rise, vs an eval term. Cost and correctness trade-offs.
   How the 下穴 rule state and "temporary violation" are scored so the search plans back into compliance before the rise.
3. Fire decision: what quantity decides fire vs keep stacking (e.g. REN-executor expectation on the current board vs on
   the board after predicted rise, risk of topping out within N pieces), and which thresholds to tune.
4. Score for training (death penalty size, partial credit, cancel/attack terms?) and how to avoid the optimizer gaming it.
5. Order of work and checks (e.g. measure forecast calibration first), what can go wrong, and what you would NOT do.
Be concrete and critical. Point out anything in the user's ideas that is risky or wrong, with reasons.
Write your answer as markdown.

NOTE: you cannot read files in this mode; the relevant code excerpts follow.
## bench/src/lib.rs opp_forecast
```rust
    pub fn opp_forecast(v: &View, k: usize, samples: usize, seed: u64) -> f32 {
        static W: std::sync::OnceLock<(usize, v3core::cceval::StdW)> = std::sync::OnceLock::new();
        let (nodes, w) = W.get_or_init(|| {
            let spec = v3core::cfg::var("V3_OSIM_SPEC").unwrap_or("2#theta=runs/tune5/theta_snap_0850.json".into());
            let b = crate::make_own(&spec); (b.nodes, b.w.clone())
        }).clone();
        let ov = View { me: v.opp, opp: v.me, now: v.now };
        let root = v3core::ccsearch::root_from_view(&ov);
        let mut rng = v3core::game::Rng::new(seed);
        let mut tot = 0.0f32;
        for smp in 0..samples {
            let mut sb = root.clone();
            let mut bag = sb.bag;
            let mut sent = 0u32;
            for i in 0..k {
                while sb.queue.len() < 7 {
                    if bag == 0 { bag = 127; }
                    let opts: Vec<u8> = (0..7u8).filter(|b| bag >> b & 1 == 1).collect();
                    let b = opts[(rng.next_u64() % opts.len() as u64) as usize];
                    bag &= !(1 << b);
                    sb.queue.push(v3core::piece::Piece::from_index(b as usize));
                }
                let mut s = v3core::ccsearch::CcSearch::new(sb.clone(), w.clone(), seed ^ (smp * 977 + i) as u64);
                let mut fails = 0;
                while s.node_count() < nodes && fails < 200 { if s.think_once() { fails = 0 } else { fails += 1; } }
                let c = s.candidates();
                let Some(m) = c.first().map(|c| c.0) else { break };
                let before = sb.inc;
                let (_, atk, _, _) = v3core::ccsearch::advance(&mut sb, &m);
                sent += atk.saturating_sub(before - sb.inc);
            }
            tot += sent as f32;
        }
        tot / samples.max(1) as f32
    }
```
## bench/src/lib.rs stop / fire logic in Stack mode
```rust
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
                        return self.normal.choose(v);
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
                                return self.normal.choose(v);
                            }
                        }
                    }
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
                let reason = if abort_ren { 10 } else if fire { 11 } else if e >= egoal { 8 } else if self.e_max >= emin && self.e_max - e >= edrop { 9 } else if p.hf >= self.target { 1 } else if h >= self.max_h { 2 } else if self.sp >= self.max_pieces { 3 }
                    else if me.total_incoming() + me.pending >= stop_inc && p.hf >= min_fuel { 4 }
                    else if p.g + (me.total_incoming() + me.pending) as i32 >= floor_max { 5 }
                    else if self.force_stop == Some(i.stack_pieces) { 7 } else { 0 };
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
```
## core/src/game.rs garbage handling
```rust
    fn confirm(&mut self, t: u32) {
        let mut add = 0;
        self.incoming.retain(|g| if g.confirm_at <= t { add += g.lines; false } else { true });
        self.pending += add;
    }
    /// Cancel with attack a; returns what remains to send.
    fn cancel(&mut self, mut a: u32) -> u32 {
        let c = self.pending.min(a); self.pending -= c; a -= c;
        for g in self.incoming.iter_mut() { if a == 0 { break; } let c = g.lines.min(a); g.lines -= c; a -= c; }
        self.incoming.retain(|g| g.lines > 0);
        a
    }
    fn rise(&mut self, rng: &mut Rng) {
        let n = self.pending;
        if n == 0 { return; }
        let mut holes = Vec::with_capacity(n as usize);
        let mut h = rng.below(10) as u8;
        for k in 0..n { if k > 0 && rng.chance(rules::HOLE_CHANGE) { h = rng.below(10) as u8; } holes.push(h); }
        self.received += n;
        self.pending = 0;
        let n64 = (n as u64).min(40);
        self.gmask = ((self.gmask << n64) | ((1u64 << n64) - 1)) & ((1u64 << 40) - 1);
        if !self.board.rise(&holes) { self.alive = false; }
                ps[i].rise(rng);
                rise_at[i] = None;
                ps[i].ready_at = t_next;
            }
        }
        // locks at t_next (same-time locks are batched: cancel first, then deliver)
        let mut sends = [0u32; 2];
        let mut locked = [false; 2];
        for i in 0..2 {
            if let Some((t, mv)) = planned[i] {
                if t == t_next {
                    let st = &mut ps[i];
                    let t_start = t - mv.time_ms;
                    let (info, _) = apply_move(st, &mv, t_start);
                    st.confirm(t_next);
                    if info.attack > 0 { sends[i] = st.cancel(info.attack); st.sent += sends[i]; }
                    planned[i] = None;
                    locked[i] = true;
                    if info.lines > 0 { rise_at[i] = Some(t_next + LINE_CLEAR_MS); }
                    else { st.rise(rng); st.ready_at = t_next; }
                }
            }
        }
        for i in 0..2 {
            if sends[i] > 0 { ps[1 - i].incoming.push(Incoming { lines: sends[i], confirm_at: t_next + GARBAGE_GRACE_MS }); }
        }
        let _ = locked;
```
## core/src/ccsearch.rs root state
```rust

#[derive(Clone)]
pub struct SB { pub board: Board, pub queue: Vec<Piece>, pub hold: Option<Piece>, pub b2b: bool, pub ren: i32, pub bag: u8, pub inc: u32 }

#[derive(Clone, Copy)]
struct Edge { mv: Move, rv: i32, atk: i32, child: u32 }

    }
    let p = mv.pl;
    // a board produced by a placement never holds a full row, so only rows touched
    // by the piece need checking (same result as Board::place)
    let lines = if sb.clean { sb.board.place_clean(p.piece, p.rot, p.x as i32, p.y as i32) } else { sb.board.place(p.piece, p.rot, p.x as i32, p.y as i32) };
    sb.clean = true;
    let info = score_lock(lines, p.spin, &sb.board, &mut sb.b2b, &mut sb.ren);
    sb.inc = sb.inc.saturating_sub(info.attack);
    (lines, info.attack, info.b2b_bonus, info.pc)
}

```
