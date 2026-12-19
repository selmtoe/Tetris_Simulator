//! Abort-decision data ("compromise": stop the REN stack and hand the game to the normal bot) + full-match bench.
//! abortfork <me> <opp> <seeds> <seed0> <K> <threads> <stride> <max_per_stack> <rows.csv> <games.csv>
//! For each seed the main game is played with the production switch (V3_PLAN, V3_PRED start, optional V3_ABORT model).
//! Every V3_PLAN stacking decision is recorded (Switch::abort_feats). Moments are picked by what is known at the time
//! only: stacked pieces sp = 1, 1 + stride, 1 + 2 stride, ... (sp counts this piece), at most max_per_stack per stack (no selection on the outcome). At each moment
//! the game is forked K times with the unseen pieces and garbage holes redrawn (same redraw for both branches):
//!   A = abort here (normal bot from this decision on), B = continue the stack. Both are played to the game's end
//!   (cap V3_AF_CAP ms after the decision, default 90000).
//! K = 0 or max_per_stack = 0: bench only (games.csv).
//! V3_AF_DIV=1: seeds with i % 5 < 2 start with V3_PRED_THR 0 (wider start states); column `div`.
//! V3_AF_CHECK=1: also replay the first future of each moment from the start and assert it equals the fork.
//! rows: seed,side,d,t,sp,K,res  (res = K entries "a/b/ta/tb/bm" joined by ';': outcomes -1/0/1, end times (ms after the
//!       decision), mode of branch B at its end (0 normal,1 stack,2 ren,3 done)), then the abort features
//! games: seed,side,result,sent_diff,mode_end,starts,aborts,max_ren,time_ms,div,last_ren_end_ms,last_ren_len,vetoes
//! V3_CANCEL_CSV=<path>: also per-game cancel counters (see the header written into that file)
//! V3_AF_MODE=start: start-decision data instead (see the start_mode block; stride = min decisions between moments,
//! max_per_stack = max moments per game)
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use bench::make_bot;
use bench::switch::{make_switch, BranchInfo, Switch};
use v3core::game::{match_run, match_start, run_match, Bot, MatchConfig, MatchState, MatchResult};

type Pre = ([Box<dyn Bot>; 2], MatchState);

fn sw_of(b: &mut Box<dyn Bot>) -> &mut Switch { b.as_any_mut().and_then(|a| a.downcast_mut::<Switch>()).expect("switch") }

fn new_bots(me: &str, opp: &str, side: usize, thr: Option<f32>) -> ([Box<dyn Bot>; 2], Arc<Mutex<BranchInfo>>) {
    let max_h: i32 = v3core::cfg::var("V3_MAXH").ok().and_then(|x| x.parse().ok()).unwrap_or(20);
    let (mut sw, info) = make_switch(me, 600, 99, None, max_h);
    sw.pred_thr = thr;
    let o = make_bot(opp);
    (if side == 0 { [Box::new(sw), o] } else { [o, Box::new(sw)] }, info)
}
fn prefix(me: &str, opp: &str, seed: u64, side: usize, thr: Option<f32>, t: u32) -> Pre {
    let (mut bots, _) = new_bots(me, opp, side, thr);
    let cfg = MatchConfig { seed, ..Default::default() };
    let mut st = match_start(&mut bots, &cfg);
    assert!(match_run(&mut bots, &cfg, &mut st, Some(t)).is_none(), "game ended before the moment");
    (bots, st)
}
fn advance(mut pre: Pre, seed: u64, t: u32) -> Pre {
    let cfg = MatchConfig { seed, ..Default::default() };
    assert!(match_run(&mut pre.0, &cfg, &mut pre.1, Some(t)).is_none(), "game ended before the moment");
    pre
}
fn branch(pre: &Pre, seed: u64, side: usize, abort_at: Option<u32>, reseed: (u32, u64), cap: u32) -> (MatchResult, BranchInfo) {
    branch2(pre, seed, side, abort_at, None, None, reseed, cap)
}
/// `start_at`: force the stack to start at that decision (start-decision data)
fn branch2(pre: &Pre, seed: u64, side: usize, abort_at: Option<u32>, start_at: Option<u32>, skip_at: Option<u32>, reseed: (u32, u64), cap: u32) -> (MatchResult, BranchInfo) {
    let mut bots: [Box<dyn Bot>; 2] = [pre.0[0].box_clone(), pre.0[1].box_clone()];
    let info = { let sw = sw_of(&mut bots[side]); if let Some(d) = abort_at { sw.abort_at = vec![d]; } if let Some(d) = start_at { sw.force = vec![d]; } if let Some(d) = skip_at { sw.skip_at = vec![d]; } sw.info.clone() };
    let mut st = pre.1.clone();
    st.reseed = Some(reseed);
    let mut cfg = MatchConfig { seed, ..Default::default() };
    cfg.time_cap_ms = cfg.time_cap_ms.min(cap);
    let r = match_run(&mut bots, &cfg, &mut st, None).unwrap();
    let i = info.lock().unwrap().clone();
    (r, i)
}
fn play(me: &str, opp: &str, seed: u64, side: usize, thr: Option<f32>, abort_at: Option<u32>, reseed: Option<(u32, u64)>, cap: Option<u32>) -> (MatchResult, BranchInfo) {
    let (mut bots, info) = new_bots(me, opp, side, thr);
    if let Some(d) = abort_at { sw_of(&mut bots[side]).abort_at = vec![d]; }
    let mut cfg = MatchConfig { seed, reseed, ..Default::default() };
    if let Some(c) = cap { cfg.time_cap_ms = cfg.time_cap_ms.min(c); }
    let r = run_match(&mut bots, &cfg);
    let i = info.lock().unwrap().clone();
    (r, i)
}
fn outcome(r: &MatchResult, side: usize) -> i32 { match r.winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 } }

fn main() {
    let a: Vec<String> = std::env::args().collect();
    assert!(a.len() >= 11, "usage: abortfork <me> <opp> <seeds> <seed0> <K> <threads> <stride> <max_per_stack> <rows.csv> <games.csv>");
    let (me, opp) = (a[1].clone(), a[2].clone());
    let seeds: u64 = a[3].parse().unwrap(); let seed0: u64 = a[4].parse().unwrap();
    let k: u64 = a[5].parse().unwrap(); let threads: usize = a[6].parse().unwrap();
    let stride: u32 = a[7].parse::<u32>().unwrap().max(1); let max_ps: usize = a[8].parse().unwrap();
    let capms: u32 = v3core::cfg::var("V3_AF_CAP").ok().and_then(|x| x.parse().ok()).unwrap_or(90_000);
    let div = v3core::cfg::var("V3_AF_DIV").map_or(false, |x| x == "1");
    let check = v3core::cfg::var("V3_AF_CHECK").map_or(false, |x| x == "1");
    let start_mode = v3core::cfg::var("V3_AF_MODE").map_or(false, |x| x == "start");
    // resume: seeds already in games.csv are skipped (rows of an unfinished seed are dropped by the reader: a seed's
    // rows are written before its games line)
    let done: std::collections::HashSet<u64> = std::fs::read_to_string(&a[10]).unwrap_or_default().lines()
        .filter(|l| l.ends_with(|c: char| c.is_ascii_digit())).filter_map(|l| l.split(',').next()?.parse().ok()).collect();
    let rows = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[9]).unwrap()));
    let games = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&a[10]).unwrap()));
    let next = Arc::new(AtomicUsize::new(0));
    // V3_CANCEL_CSV=<path>: per-game cancel counters (measurement only; header written when the file is new)
    let cxf = v3core::cfg::var("V3_CANCEL_CSV").ok().map(|p| {
        let new = !std::path::Path::new(&p).exists();
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
        if new { f.write_all(b"seed,side,res,time_ms,atk,cxp,cxi,sent,landed,ocx,oleft,o_atk,o_cxp,o_cxi,o_sent,o_landed,o_ocx,o_oleft,n_atk,n_cx,n_sent,s_atk,s_cx,s_sent,r_atk,r_cx,r_sent,d_atk,d_cx,d_sent\n").unwrap(); }
        Arc::new(Mutex::new(f))
    });
    let done = Arc::new(done);
    // V3_PACE ("bg=N,fg=M"): per-mode [decisions, bg hits, pre/effective nodes (all), pre/effective
    // nodes (hits)], summed over every finished game of this run and printed to stderr at the end.
    let pace = bench::switch::pace_cfg();
    let pace_tot = Arc::new(Mutex::new([[0u64; 6]; 4]));
    let ov_tot = Arc::new(Mutex::new([[0u64; 7]; 7]));
    let mut hs = Vec::new();
    for _ in 0..threads {
        let (me, opp, next, rows, games, done, pace_tot, ov_tot) = (me.clone(), opp.clone(), next.clone(), rows.clone(), games.clone(), done.clone(), pace_tot.clone(), ov_tot.clone());
        let cxf = cxf.clone();
        hs.push(std::thread::spawn(move || loop {
            let i = next.fetch_add(1, Ordering::SeqCst) as u64;
            if i >= seeds { break; }
            let seed = seed0 + i;
            if done.contains(&seed) { continue; }
            let side = (i % 2) as usize;
            let dv = div && i % 5 < 2;
            let thr = if dv { Some(0.0) } else { None };
            let (r, info) = play(&me, &opp, seed, side, thr, None, None, v3core::cfg::var("V3_GAME_CAP").ok().and_then(|x| x.parse().ok()));
            {
                let mut tot = pace_tot.lock().unwrap();
                for m in 0..4 { for k in 0..6 { tot[m][k] += info.pace[m][k]; } }
            }
            {
                let mut tot = ov_tot.lock().unwrap();
                for rm in 0..7 { for cm in 0..7 { tot[rm][cm] += info.ov[rm][cm] as u64; } }
            }
            // moments: sp = 1, 1 + stride, ... (sp counts the piece being placed), at most max_ps per stack
            let mut moments: Vec<(u32, u32, u32, Vec<f32>)> = Vec::new();
            if k > 0 && max_ps > 0 {
                let mut in_stack = 0usize;
                for (d, t, f) in &info.sdec {
                    let sp = f[2] as u32;
                    if sp <= 1 { in_stack = 0; }
                    if (sp + stride - 1) % stride == 0 && in_stack < max_ps { moments.push((*d, *t, sp, f.clone())); in_stack += 1; }
                }
            }
            let mut out = String::new();
            let mut kept: Option<Pre> = None;
            // V3_AF_MODE=start: fork at start candidates (V3_CANDX = min predictor score, recorded by the switch) with the
            // stack forced to start there; K futures to the game's end. rows: seed,side,n,t,e,K,res(o/t/mode/aborts;...),features
            if start_mode {
                // candidates at least `stride` decisions apart; V3_AF_EVEN=1 thins them evenly over the whole game
                // (instead of the first max_ps) and V3_AF_PAIR=1 also plays B = "skip this candidate" with the same redraw
                let even = v3core::cfg::var("V3_AF_EVEN").is_ok();
                let pair = v3core::cfg::var("V3_AF_PAIR").is_ok();
                let mut elig: Vec<&(u32, u32, Vec<f32>)> = Vec::new();
                let mut last: Option<u32> = None;
                for c in &info.cand_x {
                    if last.map_or(false, |l| c.0 < l + stride) { continue; }
                    last = Some(c.0); elig.push(c);
                }
                let picked: Vec<&(u32, u32, Vec<f32>)> = if max_ps == 0 || elig.len() <= max_ps { elig } else if even {
                    (0..max_ps).map(|i| elig[i * elig.len() / max_ps]).collect()
                } else { elig[..max_ps].to_vec() };
                for (n, t, f) in picked {
                    let pre = match kept.take() { Some(p) => advance(p, seed, *t), None => prefix(&me, &opp, seed, side, thr, *t) };
                    let mut res: Vec<String> = Vec::new();
                    for fi in 0..k {
                        let rs = (*t + 1, seed.wrapping_mul(1_000_003) ^ (*n as u64) << 20 ^ fi ^ 0x57a7_0000_0000);
                        let (rr, ii) = branch2(&pre, seed, side, None, Some(*n), None, rs, *t + capms);
                        let mut e = format!("{}/{}/{}/{}", outcome(&rr, side), rr.time_ms.saturating_sub(*t), ii.mode_now, ii.aborts);
                        if pair {
                            let (rb, _) = branch2(&pre, seed, side, None, None, Some(*n), rs, *t + capms);
                            e.push_str(&format!("/{}/{}", outcome(&rb, side), rb.time_ms.saturating_sub(*t)));
                        }
                        res.push(e);
                    }
                    let fs: Vec<String> = f.iter().map(|x| format!("{x:.3}")).collect();
                    out.push_str(&format!("{seed},{side},{n},{t},{:.3},{k},{},{}\n", f[0], res.join(";"), fs.join(",")));
                    kept = Some(pre);
                }
                moments.clear();
            }
            for (d, t, sp, f) in &moments {
                let pre = match kept.take() { Some(p) => advance(p, seed, *t), None => prefix(&me, &opp, seed, side, thr, *t) };
                let mut res: Vec<String> = Vec::new();
                for fi in 0..k {
                    let rs = (*t + 1, seed.wrapping_mul(1_000_003) ^ (*d as u64) << 20 ^ fi ^ 0xab0e_0000_0000);
                    let cap = *t + capms;
                    let (ra, _) = branch(&pre, seed, side, Some(*d), rs, cap);
                    let (rb, ib) = branch(&pre, seed, side, None, rs, cap);
                    if check && fi == 0 {
                        let (ca, _) = play(&me, &opp, seed, side, thr, Some(*d), Some(rs), Some(cap));
                        let (cb, _) = play(&me, &opp, seed, side, thr, None, Some(rs), Some(cap));
                        assert!(ca.winner == ra.winner && ca.time_ms == ra.time_ms && ca.sent == ra.sent, "abort fork differs from replay: seed{seed} d{d}");
                        assert!(cb.winner == rb.winner && cb.time_ms == rb.time_ms && cb.sent == rb.sent, "continue fork differs from replay: seed{seed} d{d}");
                        eprintln!("CHECK ok seed{seed} d{d}");
                    }
                    res.push(format!("{}/{}/{}/{}/{}", outcome(&ra, side), outcome(&rb, side), ra.time_ms.saturating_sub(*t), rb.time_ms.saturating_sub(*t), ib.mode_now));
                }
                let fs: Vec<String> = f.iter().map(|x| format!("{x:.3}")).collect();
                out.push_str(&format!("{seed},{side},{d},{t},{sp},{k},{},{}\n", res.join(";"), fs.join(",")));
                kept = Some(pre);
            }
            rows.lock().unwrap().write_all(out.as_bytes()).unwrap();
            let sd = r.sent[side] as i32 - r.sent[1 - side] as i32;
            let line = format!("{seed},{side},{},{sd},{},{},{},{},{},{},{},{},{}\n", outcome(&r, side), info.mode_now, info.starts, info.aborts, r.max_ren[side], r.time_ms, dv as u8, info.ren_end_t, info.ren_end_max, info.vetoes);
            games.lock().unwrap().write_all(line.as_bytes()).unwrap();
            if let Some(cf) = &cxf {
                // per player (me first): attack, own-side cancel of confirmed / unconfirmed garbage, sent, landed on the
                // opponent (rose there), cancelled on the opponent's side, still waiting there at the end
                let pl = |i: usize| format!("{},{},{},{},{},{},{}", r.attack[i], r.cancel_pend[i], r.cancel_inc[i], r.sent[i], r.received[1 - i], r.cancel_pend[1 - i] + r.cancel_inc[1 - i], r.left_end[1 - i]);
                let am: Vec<String> = info.atk_mode.iter().map(|x| format!("{},{},{}", x[0], x[1], x[2])).collect();
                let l = format!("{seed},{side},{},{},{},{},{}\n", outcome(&r, side), r.time_ms, pl(side), pl(1 - side), am.join(","));
                cf.lock().unwrap().write_all(l.as_bytes()).unwrap();
            }
            eprintln!("GAME seed{seed} res {} mode_end {} starts {} aborts {} moments {}", outcome(&r, side), info.mode_now, info.starts, info.aborts, moments.len());
        }));
    }
    for h in hs { h.join().unwrap(); }
    {
        let ov = *ov_tot.lock().unwrap();
        let total: u64 = ov.iter().flatten().sum();
        if total > 0 {
            let named = ov[0][1] + ov[1][0] + ov[2][3] + ov[3][2] + ov[2][5] + ov[3][5] + ov[5][2] + ov[5][3];
            let other = total - named;
            eprintln!(
                "OVERRIDES total={total} N->SS={} SS->N={} St->Fi={} Fi->St={} St->Ab={} Fi->Ab={} Ab->St={} Ab->Fi={} other={}",
                ov[0][1], ov[1][0], ov[2][3], ov[3][2], ov[2][5], ov[3][5], ov[5][2], ov[5][3], other
            );
        }
    }
    if let Some(p) = pace {
        let tot = pace_tot.lock().unwrap();
        eprintln!("PACE bg={} fg={} total={} (node-budget emulation of the browser timed+background path)", p.bg, p.fg, p.total);
        eprintln!("PACE mode        decisions   bg hits   hit%   avg pre   avg eff |  pre(hit)  eff(hit)");
        let names = ["normal", "stack", "ren", "done"];
        let (mut dn, mut dh, mut dp, mut de, mut dph, mut deh) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        for m in 0..4 {
            let (n, h, s_pre, s_eff, s_ph, s_eh) = (tot[m][0], tot[m][1], tot[m][2], tot[m][3], tot[m][4], tot[m][5]);
            if n == 0 { continue; }
            let hitp = 100.0 * h as f64 / n as f64;
            if m <= 1 {
                let (ph, eh) = if h > 0 { (format!("{}", s_ph / h), format!("{}", s_eh / h)) } else { ("-".into(), "-".into()) };
                eprintln!("PACE {:<10} {:>10} {:>10} {:>6.1} {:>9} {:>9} | {:>9} {:>9}", names[m], n, h, hitp, s_pre / n, s_eff / n, ph, eh);
                dn += n; dh += h; dp += s_pre; de += s_eff; dph += s_ph; deh += s_eh;
            } else {
                eprintln!("PACE {:<10} {:>10} {:>10} {:>6.1} {:>9} {:>9} | {:>9} {:>9}", names[m], n, h, hitp, "-", "-", "-", "-");
            }
        }
        if dn > 0 {
            let (ph, eh) = if dh > 0 { (format!("{}", dph / dh), format!("{}", deh / dh)) } else { ("-".into(), "-".into()) };
            eprintln!("PACE {:<10} {:>10} {:>10} {:>6.1} {:>9} {:>9} | {:>9} {:>9}", "normal+stack", dn, dh, 100.0 * dh as f64 / dn as f64, dp / dn, de / dn, ph, eh);
        }
    }
}
