//! ppt2bot: the ai-v3 production Switch bot (the simulator's settings, see `v3wasm::SETTINGS`)
//! as a line-based stdin/stdout server for the Puyo Puyo Tetris 2 driver (`ppt-re/ppt2_bot.py`).
//!
//! Coordinates are v3core's: board rows bottom-up (`rows[0]` = bottom, bit x = column x),
//! placements `(piece, rot, x, y)` with the SRS centre cell. PPT2's own piece position
//! (`piece.x`, raw byte at +16, rotation) is the same triple, so the driver passes it through
//! unchanged (worked out from Zetris' `piecedefs` + `fixInput`; see README).
//!
//! Commands (one per line, answers are one line):
//!
//! * `reset <seed>` -> `ok`
//! * `think <me> [opp <opp>] now <ms>` -> `move <hold> <piece> <rot> <x> <y> <spin> <ms> <mode>` or `none`
//!   where a player is `<rows> <cur> <queue> <hold> <canhold> <b2b> <ren> <incoming>`:
//!   `rows` = 40 comma-separated decimal row masks (bottom first), pieces as letters
//!   (`IOTLJSZ`), `queue` a string of letters (`-` for empty), `hold` a letter or `-`.
//!   `spin` is 0 none / 1 mini / 2 full; `ms` the thinking time.
//! * `path <rows> <piece> <x> <y> <rot> <tx> <ty> <trot> <tspin>` -> `path <ops...>` or `nopath`:
//!   cheapest input sequence (ops `L R CW CCW SD`, the hard drop is implied) from the piece's
//!   current state to the target placement with the requested spin status; each op is written
//!   `op:x,y,rot` with the piece state expected after it (the driver's closed loop checks it).
//!   When the target is unreachable from the piece's state (it fell past it), the answer is
//!   `alt <x> <y> <rot> <ops...>`: the path to the best reachable lock by a simple holes/height score.
//! * `quit`

use std::collections::BinaryHeap;
use std::cmp::Reverse;
use std::io::{BufRead, Write};

use v3core::board::Board;
use v3core::piece::{kicks, Piece, Spin, CELLS};
mod bot;
use bot::{SnapPlayer, Snapshot, V3Bot};

fn piece_of(s: &str) -> Option<Piece> {
    let c = s.chars().next()?;
    Piece::from_char(c)
}

fn parse_rows(s: &str) -> Option<[u16; 40]> {
    let mut rows = [0u16; 40];
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() > 40 {
        return None;
    }
    for (i, p) in parts.iter().enumerate() {
        rows[i] = p.trim().parse::<u16>().ok()? & 0x3ff;
    }
    Some(rows)
}

/// One player: 8 positional tokens, then optional `p=<pieces>` `a=<avg piece ms>` `g=<garbage row mask>`
/// (the simulator sends the opponent's piece count and average piece time). Returns the tokens used.
fn parse_player(t: &[&str]) -> Option<(SnapPlayer, usize)> {
    if t.len() < 8 {
        return None;
    }
    let mut used = 8;
    let (mut pieces, mut avg, mut gmask) = (0u32, 0u32, 0u64);
    while let Some((k, v)) = t.get(used).and_then(|x| x.split_once('=')) {
        match k {
            "p" => pieces = v.parse().ok()?,
            "a" => avg = v.parse().ok()?,
            "g" => gmask = v.parse().ok()?,
            _ => return None,
        }
        used += 1;
    }
    let rows = parse_rows(t[0])?;
    let current = Some(piece_of(t[1])?);
    let queue: Vec<Piece> = if t[2] == "-" { Vec::new() } else { t[2].chars().filter_map(Piece::from_char).collect() };
    let hold = if t[3] == "-" { None } else { Some(piece_of(t[3])?) };
    Some((SnapPlayer {
        rows,
        current,
        queue,
        hold,
        can_hold: t[4] != "0",
        b2b: t[5] != "0",
        ren: t[6].parse().ok()?,
        incoming: t[7].parse().ok()?,
        pieces,
        avg_piece_ms: avg,
        gmask,
    }, used))
}

fn cells_key(p: Piece, r: u8, x: i32, y: i32) -> [(i32, i32); 4] {
    let mut c = [(0, 0); 4];
    for (i, &(dx, dy)) in CELLS.get(p, r).iter().enumerate() {
        c[i] = (y + dy as i32, x + dx as i32);
    }
    c.sort_unstable();
    c
}

type Ops = Vec<(&'static str, i32, i32, u8)>;

/// Simple fallback evaluation (lower = better) for a lock when the bot's target is unreachable.
fn fallback_score(board: &Board, p: Piece, r: u8, x: i32, y: i32) -> i32 {
    let mut b = *board;
    let lines = b.place(p, r, x, y) as i32;
    let h = b.heights();
    let mut holes = 0;
    for c in 0..10 {
        for yy in 0..h[c as usize] {
            if !b.occupied(c, yy) {
                holes += 1;
            }
        }
    }
    let agg: i32 = h.iter().sum();
    let bump: i32 = h.windows(2).map(|w| (w[0] - w[1]).abs()).sum();
    let maxh = *h.iter().max().unwrap_or(&0);
    holes * 40 + agg + bump * 2 + maxh * 3 - lines * 10
}

#[cfg(test)]
fn find_path(board: &Board, p: Piece, x: i32, y: i32, r: u8, tx: i32, ty: i32, tr: u8, tspin: Spin) -> Option<Ops> {
    find_path_or_alt(board, p, x, y, r, tx, ty, tr, tspin).ok()
}

/// Cheapest input path (Dijkstra; soft drop costs more than a tap) from (x, y, r) to a lock with
/// the same cells as (tx, ty, tr) and the requested spin. Ops: L R CW CCW SD (hard drop implied).
/// `Ok(ops)` = path to the target; `Err(Some((ops, x, y, r)))` = target unreachable, path to the best
/// reachable lock by [`fallback_score`]; `Err(None)` = the piece does not fit where it is.
fn find_path_or_alt(board: &Board, p: Piece, x: i32, y: i32, r: u8, tx: i32, ty: i32, tr: u8, tspin: Spin) -> Result<Ops, Option<(Ops, i32, i32, u8)>> {
    if !board.fits(p, r, x, y) {
        return Err(None);
    }
    let mut alt: Option<(i32, usize, i32, i32, u8)> = None;
    let target = cells_key(p, tr, tx, ty);
    // state: (x, y, r, k) with k = 0 none, 1 rotation, 2 rotation using the 5th kick
    const OX: i32 = 3;
    const NX: usize = 16;
    const NY: usize = 46;
    let id = |x: i32, y: i32, r: u8, k: u8| -> usize { ((((y + 2) as usize * NX + (x + OX) as usize) * 4 + r as usize) * 3) + k as usize };
    let n = NX * NY * 4 * 3;
    let mut dist = vec![u32::MAX; n];
    let mut prev: Vec<(usize, &'static str)> = vec![(usize::MAX, ""); n];
    let mut state: Vec<(i32, i32, u8)> = vec![(0, 0, 0); n];
    let mut heap = BinaryHeap::new();
    let s0 = id(x, y, r, 0);
    dist[s0] = 0;
    heap.push(Reverse((0u32, x, y, r, 0u8)));
    while let Some(Reverse((d, x, y, r, k))) = heap.pop() {
        let si = id(x, y, r, k);
        if d > dist[si] {
            continue;
        }
        // hard drop from here?
        let fy = board.drop_y(p, r, x, y);
        let sc = fallback_score(board, p, r, x, fy) * 4 + (d / 10) as i32;
        if alt.map_or(true, |a| sc < a.0) {
            alt = Some((sc, si, x, fy, r));
        }
        if cells_key(p, r, x, fy) == target {
            let last_rot = k > 0 && fy == y;
            let spin = board.spin_status(p, r, x, fy, last_rot, k == 2 && fy == y);
            if spin == tspin {
                return Ok(backtrack(&prev, &state, si));
            }
        }
        let mut push = |nx: i32, ny: i32, nr: u8, nk: u8, cost: u32, op: &'static str, heap: &mut BinaryHeap<Reverse<(u32, i32, i32, u8, u8)>>| {
            if nx < -OX || nx >= NX as i32 - OX || ny < -2 || ny >= NY as i32 - 2 {
                return;
            }
            let ni = id(nx, ny, nr, nk);
            let nd = d + cost;
            if nd < dist[ni] {
                dist[ni] = nd;
                prev[ni] = (si, op);
                state[ni] = (nx, ny, nr);
                heap.push(Reverse((nd, nx, ny, nr, nk)));
            }
        };
        for (dx, op) in [(-1, "L"), (1, "R")] {
            if board.fits(p, r, x + dx, y) {
                push(x + dx, y, r, 0, 10, op, &mut heap);
            }
        }
        if p != Piece::O {
            for (dir, op) in [(1u8, "CW"), (3u8, "CCW")] {
                let to = (r + dir) % 4;
                let (ks, nk) = kicks(p, r, to);
                for (ki, &(kx, ky)) in ks[..nk].iter().enumerate() {
                    let (nx, ny) = (x + kx as i32, y + ky as i32);
                    if board.fits(p, to, nx, ny) {
                        push(nx, ny, to, if ki == 4 { 2 } else { 1 }, 10, op, &mut heap);
                        break;
                    }
                }
            }
        }
        if fy != y {
            push(x, fy, r, 0, 25 + (y - fy) as u32, "SD", &mut heap);
        }
    }
    Err(alt.map(|(_, si, ax, ay, ar)| (backtrack(&prev, &state, si), ax, ay, ar)))
}

fn backtrack(prev: &[(usize, &'static str)], state: &[(i32, i32, u8)], si: usize) -> Ops {
    let mut ops = Vec::new();
    let mut c = si;
    while prev[c].0 != usize::MAX {
        let (sx, sy, sr) = state[c];
        ops.push((prev[c].1, sx, sy, sr));
        c = prev[c].0;
    }
    ops.reverse();
    ops
}

/// `ppt2bot replay <file>`: feed recorded snapshots (one hex wire snapshot per line, `reset` starts a new
/// game; or ds-v3wasm corpus lines `gseed idx move ... hex`) to the bot in order, as the simulator's worker
/// does, and print `<line> <piece> <hold> <rot> <x> <y> <tspin> <ms> <mode>` (simulator coordinates).
fn replay(path: &str, nodes: u32, spec: &str) {
    let text = std::fs::read_to_string(path).expect("read replay file");
    let mut bot = V3Bot::new(nodes, 0x5EED_1234, spec).expect("bot");
    let mut game = String::new();
    let mut total = 0f64;
    let mut n = 0;
    for (i, line) in text.lines().enumerate() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() { continue; }
        if f[0] == "reset" { bot = V3Bot::new(nodes, 0x5EED_1234, spec).expect("bot"); println!("{i} reset"); continue; }
        let hex = if f.len() >= 5 {
            if f[0] != game { game = f[0].to_string(); bot = V3Bot::new(nodes, 0x5EED_1234, spec).expect("bot"); }
            f[4]
        } else { f[0] };
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|k| u8::from_str_radix(&hex[k..k + 2], 16).unwrap()).collect();
        let snap = bot::decode_snapshot(&bytes).expect("bad snapshot");
        let t0 = std::time::Instant::now();
        let mv = bot.choose_native(&snap);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        n += 1;
        match mv {
            Some(m) => { let (p, h, r, x, y, s) = bot::to_sim(&m); println!("{i} {p} {h} {r} {x} {y} {s} {ms:.1} {}", bot.mode()); }
            None => println!("{i} none {ms:.1}"),
        }
    }
    eprintln!("replay: {n} decisions, {:.1} ms/decision, nodes {nodes}", total / n.max(1) as f64);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("replay") {
        let nodes = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(120_000);
        replay(&args[2], nodes, args.get(4).map(|s| s.as_str()).unwrap_or("v3"));
        return;
    }
    let mut dump = std::env::var("PPT2BOT_DUMP").ok().and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let nodes: u32 = std::env::var("PPT2BOT_NODES").ok().and_then(|v| v.parse().ok()).unwrap_or(120_000);
    // PPT2BOT_BOT: "v3" (default, production ai-v3) or e.g. "cc30" (Cold Clear, --features cc)
    let spec = std::env::var("PPT2BOT_BOT").unwrap_or_default();
    let mut bot = match V3Bot::new(nodes, 0x5EED_1234, &spec) {
        Ok(b) => b,
        Err(e) => {
            let _ = writeln!(out, "error {e}");
            return;
        }
    };
    let _ = writeln!(out, "ready nodes={nodes} bot={}", bot.name());
    let _ = out.flush();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.is_empty() {
            continue;
        }
        let reply = match t[0] {
            "quit" => break,
            "reset" => {
                // a brand-new bot, like the simulator (every game gets a new Worker, seed 0x5eed1234):
                // `Switch::reset` keeps `info.starts`, so the next game's opening stack would be judged as a
                // re-stack (V3_PRED_THR_RE = 6 instead of V3_PRED_THR = 2) and the opening REN rarely starts
                let _ = t.get(1);
                bot = match V3Bot::new(nodes, 0x5EED_1234, &spec) {
                    Ok(b) => b,
                    Err(e) => { let _ = writeln!(out, "error {e}"); break; }
                };
                if let Some(f) = dump.as_mut() {
                    let _ = writeln!(f, "reset");
                }
                "ok".to_string()
            }
            "think" => think(&mut bot, &t[1..], &mut dump).unwrap_or_else(|| "none".to_string()),
            "path" => path_cmd(&t[1..]).unwrap_or_else(|| "nopath".to_string()),
            _ => "error unknown command".to_string(),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
}

fn think(bot: &mut V3Bot, t: &[&str], dump: &mut Option<std::fs::File>) -> Option<String> {
    let (me, n) = parse_player(t)?;
    let mut rest = &t[n..];
    let mut opp = None;
    if rest.first() == Some(&"opp") {
        let (o, n) = parse_player(&rest[1..])?;
        opp = Some(o);
        rest = &rest[1 + n..];
    }
    let mut now = 0u32;
    if rest.first() == Some(&"now") {
        now = rest.get(1)?.parse().ok()?;
    }
    let snap = Snapshot { me, opp, now, seed: 0x5EED_1234 };
    if let Some(f) = dump.as_mut() {
        let hex: String = bot::encode_snapshot(&snap).iter().map(|b| format!("{b:02x}")).collect();
        let _ = writeln!(f, "{hex}");
    }
    let t0 = std::time::Instant::now();
    let mv = bot.choose_native(&snap)?;
    let ms = t0.elapsed().as_millis();
    let pl = mv.pl;
    Some(format!("move {} {} {} {} {} {} {} {}", mv.hold as u8, pl.piece.to_char(), pl.rot, pl.x, pl.y, pl.spin as u8, ms, bot.mode()))
}

fn path_cmd(t: &[&str]) -> Option<String> {
    if t.len() < 9 {
        return None;
    }
    let board = Board { rows: parse_rows(t[0])? };
    let p = piece_of(t[1])?;
    let n = |i: usize| -> Option<i32> { t[i].parse().ok() };
    let spin = match n(8)? { 1 => Spin::Mini, 2 => Spin::Full, _ => Spin::None };
    let fmt = |ops: &Ops| ops.iter().map(|(o, x, y, r)| format!(" {o}:{x},{y},{r}")).collect::<String>();
    match find_path_or_alt(&board, p, n(2)?, n(3)?, n(4)? as u8, n(5)?, n(6)?, n(7)? as u8, spin) {
        Ok(ops) => Some(format!("path{}", fmt(&ops))),
        // the target cannot be reached any more (e.g. the piece fell past it): best reachable lock
        Err(Some((ops, x, y, r))) => Some(format!("alt {x} {y} {r}{}", fmt(&ops))),
        Err(None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tsd_path_ends_in_rotation() {
        let b = Board::from_strings(&["##........", "#...######", "##.#######"]);
        let ops = find_path(&b, Piece::T, 4, 19, 0, 2, 1, 2, Spin::Full).expect("tsd path");
        let last = ops.last().unwrap().0;
        assert!(last == "CW" || last == "CCW", "{ops:?}");
    }
    #[test]
    fn unreachable_target_gives_alt() {
        // piece already at the floor in column 4: a target in column 0 two rows up is unreachable
        let b = Board::from_strings(&["####..####"]);
        let r = find_path_or_alt(&b, Piece::O, 4, 1, 0, 0, 5, 0, Spin::None);
        match r { Err(Some((_, x, y, _))) => assert_eq!((x, y), (4, 0)), other => panic!("{other:?}") }
    }
    #[test]
    fn plain_drop() {
        let b = Board::default();
        let ops = find_path(&b, Piece::I, 4, 19, 0, 0, 2, 1, Spin::None).unwrap();
        assert!(ops.iter().any(|o| o.0 == "CW" || o.0 == "CCW"));
    }
}
