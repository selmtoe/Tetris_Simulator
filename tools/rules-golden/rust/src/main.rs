//! Golden-check driver for the Rust engine side (AZ-PREP-TASKS P0-4).
//!
//! Reads the simple line protocol written by ../run.js from stdin and runs the same cases through
//! v3core::game / Board / rules. Two modes:
//!   --default-rules   print Rules::default().to_json() (used by check_rules.js)
//!   (default)         read cases and print results
//!
//! This tool only observes the engine; it does not change either implementation.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use v3core::board::{Board, Placement};
use v3core::game::{
    apply_move, match_run, Bot, Incoming, MatchConfig, MatchState, PlayerState, Rng, View,
};
use v3core::movegen::Move;
use v3core::piece::{Piece, Spin, CELLS};
use v3core::rules::{lock_out, rules, Rules};

#[derive(Clone)]
struct PIn {
    board: [u16; 40],
    piece: Piece,
    rot: u8,
    last_rot: bool,
    kick5: bool,
    b2b: bool,
    ren: i32,
    pending: u32,
    incoming: Vec<(u32, u32)>,
    lock_time: u32,
    cells: [(i32, i32); 4],
}

#[derive(Default)]
struct Case {
    id: String,
    kind: String,
    p0: Option<PIn>,
    p1: Option<PIn>,
}

fn parse_piece(s: &str) -> Piece {
    Piece::from_char(s.chars().next().unwrap_or('I')).expect("bad piece")
}

fn parse_int<T: std::str::FromStr>(s: &str) -> T {
    s.parse().unwrap_or_else(|_| panic!("bad number {s}"))
}

fn parse_bool(s: &str) -> bool {
    s == "1" || s == "true"
}

fn parse_case(lines: &[String], start: &mut usize) -> Option<Case> {
    while *start < lines.len() && lines[*start].trim().is_empty() {
        *start += 1;
    }
    if *start >= lines.len() {
        return None;
    }
    let head: Vec<&str> = lines[*start].split_whitespace().collect();
    *start += 1;
    if head.first() != Some(&"CASE") {
        panic!("expected CASE at line {}", *start);
    }
    let mut c = Case { id: head[1].to_string(), kind: head[2].to_string(), p0: None, p1: None };
    let mut cur: Option<PIn> = None;
    while *start < lines.len() {
        let line = lines[*start].trim();
        *start += 1;
        if line.is_empty() {
            continue;
        }
        let tok: Vec<&str> = line.split_whitespace().collect();
        match tok[0] {
            "END" => {
                if let Some(p) = cur.take() {
                    if c.p0.is_none() {
                        c.p0 = Some(p);
                    } else {
                        c.p1 = Some(p);
                    }
                }
                return Some(c);
            }
            "P0" | "P1" => {
                if let Some(p) = cur.take() {
                    if c.p0.is_none() {
                        c.p0 = Some(p);
                    } else {
                        c.p1 = Some(p);
                    }
                }
                cur = Some(PIn {
                    board: [0; 40],
                    piece: Piece::I,
                    rot: 0,
                    last_rot: false,
                    kick5: false,
                    b2b: false,
                    ren: -1,
                    pending: 0,
                    incoming: Vec::new(),
                    lock_time: 0,
                    cells: [(0, 0); 4],
                });
            }
            "BOARD" => {
                let p = cur.as_mut().expect("BOARD before P");
                for i in 0..40 {
                    p.board[i] = parse_int(tok[1 + i]);
                }
            }
            "PLACE" => {
                let p = cur.as_mut().expect("PLACE before P");
                p.piece = parse_piece(tok[1]);
                p.rot = parse_int(tok[2]);
                p.last_rot = parse_bool(tok[5]);
                p.kick5 = parse_bool(tok[6]);
            }
            "CELLS" => {
                let p = cur.as_mut().expect("CELLS before P");
                for i in 0..4 {
                    p.cells[i] = (parse_int(tok[1 + 2 * i]), parse_int(tok[2 + 2 * i]));
                }
            }
            "STATE" => {
                let p = cur.as_mut().expect("STATE before P");
                p.b2b = parse_bool(tok[1]);
                p.ren = parse_int(tok[2]);
                p.pending = parse_int(tok[3]);
                p.lock_time = parse_int(tok[4]);
            }
            "INCOMING" => {
                let p = cur.as_mut().expect("INCOMING before P");
                let n: usize = parse_int(tok[1]);
                for i in 0..n {
                    p.incoming.push((parse_int(tok[2 + 2 * i]), parse_int(tok[3 + 2 * i])));
                }
            }
            other => panic!("unknown token {other}"),
        }
    }
    if let Some(p) = cur.take() {
        if c.p0.is_none() {
            c.p0 = Some(p);
        } else {
            c.p1 = Some(p);
        }
    }
    Some(c)
}

/// Recover the Rust placement origin from the same physical cells sent by the JS side.
fn placement_from_cells(piece: Piece, rot: u8, cells: &[(i32, i32); 4]) -> (i8, i8) {
    let base = CELLS.get(piece, rot);
    let min_bx = base.iter().map(|c| c.0 as i32).min().unwrap();
    let min_by = base.iter().map(|c| c.1 as i32).min().unwrap();
    let min_tx = cells.iter().map(|c| c.0).min().unwrap();
    let min_ty = cells.iter().map(|c| c.1).min().unwrap();
    let x = min_tx - min_bx;
    let y = min_ty - min_by;
    let mut want: Vec<(i32, i32)> = cells.to_vec();
    want.sort();
    let mut got: Vec<(i32, i32)> =
        base.iter().map(|&(dx, dy)| (x + dx as i32, y + dy as i32)).collect();
    got.sort();
    assert_eq!(want, got, "cell set does not match piece {piece:?} rot {rot}");
    (x as i8, y as i8)
}

fn make_move(p: &PIn, spin: Spin, time_ms: u32) -> Move {
    let (x, y) = placement_from_cells(p.piece, p.rot, &p.cells);
    Move {
        pl: Placement { piece: p.piece, rot: p.rot, x, y, spin },
        hold: false,
        inputs: 1,
        soft_rows: 0,
        time_ms,
    }
}

fn make_player(p: &PIn, seed: u64) -> PlayerState {
    let mut st = PlayerState::new(seed, 1);
    st.board = Board { rows: p.board };
    st.current = p.piece;
    st.queue = vec![Piece::I];
    st.b2b = p.b2b;
    st.ren = p.ren;
    st.pending = p.pending;
    st.incoming =
        p.incoming.iter().map(|&(lines, confirm_at)| Incoming { lines, confirm_at }).collect();
    st
}

fn board_line(prefix: &str, b: &Board) -> String {
    let mut s = String::from(prefix);
    for r in b.rows.iter() {
        s.push(' ');
        s.push_str(&r.to_string());
    }
    s
}

fn incoming_line(prefix: &str, incoming: &[Incoming]) -> String {
    let mut s = format!("{prefix} {}", incoming.len());
    for g in incoming {
        s.push_str(&format!(" {} {}", g.lines, g.confirm_at));
    }
    s
}

#[derive(Clone)]
struct Obs {
    time: u32,
    alive: bool,
}

/// Scripted bot: records every time it is asked for a move and returns a far-future parking move.
struct ObserverBot {
    obs: Arc<Mutex<Vec<Obs>>>,
}

impl ObserverBot {
    fn new(obs: Arc<Mutex<Vec<Obs>>>) -> ObserverBot {
        ObserverBot { obs }
    }
    fn park(v: &View) -> Move {
        let piece = v.me.current;
        Move {
            pl: Placement { piece, rot: 0, x: 4, y: 0, spin: Spin::None },
            hold: false,
            inputs: 1,
            soft_rows: 0,
            time_ms: 1_000_000,
        }
    }
}

impl Bot for ObserverBot {
    fn name(&self) -> String {
        "rules-golden-observer".to_string()
    }
    fn choose(&mut self, v: &View) -> Option<Move> {
        self.obs.lock().unwrap().push(Obs { time: v.now, alive: v.me.alive });
        Some(Self::park(v))
    }
}

fn run_single(c: &Case, out: &mut dyn Write) {
    let p = c.p0.as_ref().expect("single case needs P0");
    let mut st = make_player(p, 1);
    let (x, y) = placement_from_cells(p.piece, p.rot, &p.cells);
    let spin = st.board.spin_status(p.piece, p.rot, x as i32, y as i32, p.last_rot, p.kick5);
    let mv = make_move(p, spin, 0);
    let is_lock_out = lock_out(&mv.pl);
    let (info, _t) = apply_move(&mut st, &mv, p.lock_time);
    writeln!(out, "RES {}", c.id).unwrap();
    writeln!(out, "{}", board_line("BOARD", &st.board)).unwrap();
    writeln!(out, "SPIN {}", spin as u32).unwrap();
    writeln!(out, "LINES {}", info.lines).unwrap();
    writeln!(out, "ATTACK {}", info.attack).unwrap();
    writeln!(out, "PC {}", info.pc as u32).unwrap();
    writeln!(out, "BONUS {}", info.b2b_bonus as u32).unwrap();
    writeln!(out, "B2B {}", st.b2b as u32).unwrap();
    writeln!(out, "REN {}", st.ren).unwrap();
    writeln!(out, "ALIVE {}", st.alive as u32).unwrap();
    writeln!(out, "LOCKOUT {}", is_lock_out as u32).unwrap();
    writeln!(out, "END").unwrap();
}

fn run_cancel(c: &Case, out: &mut dyn Write) {
    let p0 = c.p0.as_ref().expect("cancel case needs P0");
    let p1 = c.p1.as_ref().expect("cancel case needs P1");
    let mut s = MatchState {
        ps: [make_player(p0, 1), make_player(p1, 2)],
        rng: Rng::new(0x1234_5678),
        planned: [None, None],
        rise_at: [None, None],
        reseed: None,
        tl: None,
    };
    for (i, p) in [p0, p1].iter().enumerate() {
        let (x, y) = placement_from_cells(p.piece, p.rot, &p.cells);
        let spin =
            s.ps[i].board.spin_status(p.piece, p.rot, x as i32, y as i32, p.last_rot, p.kick5);
        let mv = make_move(p, spin, 0);
        s.planned[i] = Some((p.lock_time, mv));
    }
    let obs = Arc::new(Mutex::new(Vec::new()));
    let mut bots: [Box<dyn Bot>; 2] =
        [Box::new(ObserverBot::new(obs.clone())), Box::new(ObserverBot::new(obs.clone()))];
    let lock_max = p0.lock_time.max(p1.lock_time);
    let cfg = MatchConfig { preview: 1, time_cap_ms: lock_max + 1, seed: 1, start: None, reseed: None };
    let result = match_run(&mut bots, &cfg, &mut s, None).expect("match_run returns at cap");
    writeln!(out, "RES {}", c.id).unwrap();
    writeln!(out, "TIME {}", result.time_ms).unwrap();
    for (i, ps) in s.ps.iter().enumerate() {
        writeln!(out, "{}", board_line(&format!("P{}_BOARD", i), &ps.board)).unwrap();
        writeln!(out, "P{}_B2B {}", i, ps.b2b as u32).unwrap();
        writeln!(out, "P{}_REN {}", i, ps.ren).unwrap();
        writeln!(out, "P{}_PENDING {}", i, ps.pending).unwrap();
        writeln!(out, "{}", incoming_line(&format!("P{}_INCOMING", i), &ps.incoming)).unwrap();
        writeln!(out, "P{}_SENT {}", i, ps.sent).unwrap();
        writeln!(out, "P{}_ATTACK {}", i, ps.attack_total).unwrap();
        writeln!(out, "P{}_RECEIVED {}", i, ps.received).unwrap();
        writeln!(out, "P{}_CX {}", i, ps.cx_pend + ps.cx_inc).unwrap();
        writeln!(out, "P{}_ALIVE {}", i, ps.alive as u32).unwrap();
    }
    writeln!(out, "END").unwrap();
}

fn run_rise(c: &Case, out: &mut dyn Write) {
    let p0 = c.p0.as_ref().expect("rise case needs P0");
    let mut s = MatchState {
        ps: [make_player(p0, 1), PlayerState::new(3, 1)],
        rng: Rng::new(0x2468_ACE0),
        planned: [None, None],
        rise_at: [None, None],
        reseed: None,
        tl: None,
    };
    let (x, y) = placement_from_cells(p0.piece, p0.rot, &p0.cells);
    let spin = s.ps[0].board.spin_status(p0.piece, p0.rot, x as i32, y as i32, p0.last_rot, p0.kick5);
    let mv = make_move(p0, spin, 0);
    s.planned[0] = Some((p0.lock_time, mv));
    let obs = Arc::new(Mutex::new(Vec::new()));
    let obs0 = Arc::new(Mutex::new(Vec::new()));
    let mut bots: [Box<dyn Bot>; 2] =
        [Box::new(ObserverBot::new(obs0.clone())), Box::new(ObserverBot::new(obs.clone()))];
    let horizon = p0.lock_time + rules().line_clear_ms + 1200;
    let cfg = MatchConfig { preview: 1, time_cap_ms: horizon, seed: 1, start: None, reseed: None };
    let result = match_run(&mut bots, &cfg, &mut s, None).expect("match_run returns at cap");
    let os = obs0.lock().unwrap();
    let ps = &s.ps[0];
    let received = ps.received;
    let (rise_time, alive) = if received > 0 {
        if !ps.alive {
            // died at the rise event: the match time is the death time
            (result.time_ms as i64, false)
        } else if let Some(o) = os.first() {
            (o.time as i64, o.alive)
        } else {
            (-1, ps.alive)
        }
    } else {
        (-1, ps.alive)
    };
    let _ = alive;
    writeln!(out, "RES {}", c.id).unwrap();
    writeln!(out, "RISE {}", rise_time).unwrap();
    writeln!(out, "ROWS {}", received).unwrap();
    writeln!(out, "ALIVE {}", ps.alive as u32).unwrap();
    writeln!(out, "PENDING {}", ps.pending).unwrap();
    writeln!(out, "INCOMING_TOTAL {}", ps.incoming.iter().map(|g| g.lines).sum::<u32>()).unwrap();
    writeln!(out, "{}", board_line("BOARD", &ps.board)).unwrap();
    writeln!(out, "END").unwrap();
}

fn write_out(out_path: &Option<String>, bytes: &[u8]) {
    match out_path {
        Some(p) => std::fs::write(p, bytes).expect("write --out"),
        None => {
            let mut out = io::stdout();
            out.write_all(bytes).unwrap();
            out.flush().unwrap();
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let default_rules = args.iter().any(|a| a == "--default-rules");
    let mut in_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut check_default: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--in" && i + 1 < args.len() {
            in_path = Some(args[i + 1].clone());
            i += 2;
        } else if args[i] == "--out" && i + 1 < args.len() {
            out_path = Some(args[i + 1].clone());
            i += 2;
        } else if args[i] == "--check-rules-default" && i + 1 < args.len() {
            check_default = Some(args[i + 1].clone());
            i += 2;
        } else {
            i += 1;
        }
    }
    if default_rules {
        write_out(&out_path, format!("{}\n", rules().to_json()).as_bytes());
        return;
    }
    if let Some(path) = check_default {
        let txt = std::fs::read_to_string(&path).expect("read --check-rules-default");
        match Rules::from_json(&txt) {
            Ok(r) if r == Rules::default() => {
                write_out(&out_path, b"ok\n");
            }
            Ok(r) => {
                write_out(&out_path, format!("different from default: {}\n", r.to_json()).as_bytes());
                std::process::exit(1);
            }
            Err(e) => {
                write_out(&out_path, format!("Rules::from_json error: {e}\n").as_bytes());
                std::process::exit(1);
            }
        }
        return;
    }
    let input = match &in_path {
        Some(p) => std::fs::read_to_string(p).expect("read --in"),
        None => {
            let mut s = String::new();
            io::stdin().read_to_string(&mut s).unwrap();
            s
        }
    };
    let lines: Vec<String> = input.lines().map(|s| s.to_string()).collect();
    let mut idx = 0usize;
    let mut out_buf: Vec<u8> = Vec::new();
    while let Some(c) = parse_case(&lines, &mut idx) {
        match c.kind.as_str() {
            "single" | "lockout" => run_single(&c, &mut out_buf),
            "cancel" => run_cancel(&c, &mut out_buf),
            "rise" => run_rise(&c, &mut out_buf),
            other => panic!("unknown case kind {other}"),
        }
    }
    write_out(&out_path, &out_buf);
}