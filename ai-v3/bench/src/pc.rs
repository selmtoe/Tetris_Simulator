//! Perfect-clear planner: the `pcfind` crate (Rust port of knewjade's sfinder-cpp, MIT) on the bot's state.
//!
//! `plan` looks for a perfect clear with the pieces in hand (current, hold, preview) on a low board and returns
//! the first move of it as a movegen `Move` (so it is reachable in our engine), with the plan's length. A plan is
//! dropped when garbage would rise before it completes (pending garbage rises at our next non-clearing lock; an
//! incoming packet confirming before the estimated finish time rises too).

use v3core::board::Board;
use v3core::game::PlayerState;
use v3core::movegen::{gen_moves, Move};
use v3core::piece::{Piece, CELLS};

/// sfinder numbering T=0 I=1 L=2 J=3 S=4 Z=5 O=6.
fn to_sf(p: Piece) -> u8 { match p { Piece::T => 0, Piece::I => 1, Piece::L => 2, Piece::J => 3, Piece::S => 4, Piece::Z => 5, Piece::O => 6 } }

pub struct PcPlan { pub first: Move, pub pieces: usize, pub lines: usize }

pub struct PcPlanner { finder: pcfind::Finder, pub node_limit: u64, pub max_lines: usize, pub calls: u64, pub found: u64, pub gave_up: u64 }

impl Default for PcPlanner { fn default() -> Self { Self::new() } }

fn cells_of(p: Piece, rot: u8, x: i32, y: i32) -> [(i32, i32); 4] {
    let mut c = [(0, 0); 4];
    for (o, &(dx, dy)) in c.iter_mut().zip(CELLS.get(p, rot)) { *o = (x + dx as i32, y + dy as i32); }
    c.sort();
    c
}

impl PcPlanner {
    pub fn new() -> Self {
        let node_limit = v3core::cfg::var("V3_PC_NODES").ok().and_then(|s| s.parse().ok()).unwrap_or(200_000);
        let max_lines = v3core::cfg::var("V3_PC_LINES").ok().and_then(|s| s.parse().ok()).unwrap_or(4);
        PcPlanner { finder: pcfind::Finder::new(), node_limit, max_lines, calls: 0, found: 0, gave_up: 0 }
    }

    /// The first move of a perfect clear that completes before any garbage rises, or None.
    /// `now` = the time the current piece is controllable, `piece_ms` = our expected time per piece.
    pub fn plan(&mut self, me: &PlayerState, now: u32, piece_ms: u32) -> Option<PcPlan> {
        if me.pending > 0 { return None; }
        let b = &me.board;
        let h = b.height_max().max(0) as usize;
        if h == 0 || h > self.max_lines { return None; }
        let cells: usize = b.rows[..h].iter().map(|r| r.count_ones() as usize).sum();
        // pieces in hand: the solver's hold slot comes first when it is full
        let mut pieces: Vec<u8> = Vec::with_capacity(2 + me.queue.len());
        if let Some(hp) = me.hold { pieces.push(to_sf(hp)); }
        pieces.push(to_sf(me.current));
        pieces.extend(me.queue.iter().map(|&p| to_sf(p)));
        let hold_empty = me.hold.is_none();
        // usable pieces: with a held piece one piece of the list always stays in hold
        let usable = if hold_empty { pieces.len() } else { pieces.len() - 1 };
        for lines in h..=self.max_lines {
            let need = lines * 10;
            if need < cells || (need - cells) % 4 != 0 { continue; }
            let k = (need - cells) / 4;
            if k == 0 || k > usable { continue; }
            // garbage confirming before the last piece locks would rise under the plan
            let finish = now.saturating_add(piece_ms.saturating_mul(k as u32));
            if me.incoming.iter().any(|g| g.confirm_at <= finish) { continue; }
            let rows: Vec<u16> = b.rows[..lines].to_vec();
            self.calls += 1;
            let (sol, gave_up) = self.finder.find_pc_capped(&rows, &pieces, k, lines, hold_empty, self.node_limit);
            if gave_up { self.gave_up += 1; }
            let Some(sol) = sol else { continue };
            let op = sol[0];
            let mut want = op.cells;
            want.sort();
            let mut ms = Vec::new();
            gen_moves(b, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
            let first = ms.into_iter().filter(|m| cells_of(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) == want)
                .min_by_key(|m| (m.time_ms, m.inputs));
            if let Some(first) = first { self.found += 1; return Some(PcPlan { first, pieces: k, lines }); }
        }
        None
    }
}

thread_local! { static PLANNER: std::cell::RefCell<Option<PcPlanner>> = const { std::cell::RefCell::new(None) }; }

/// `PcPlanner::plan` on this thread's planner (the bot is cloned for forks; the finder's tables are built once per thread).
/// The time per piece is our recent average (300 ms before any piece is recorded).
pub fn plan_now(me: &PlayerState, now: u32) -> Option<PcPlan> {
    let n = me.last_pieces_ms.len() as u32;
    let piece_ms = if n == 0 { 300 } else { me.last_pieces_ms.iter().sum::<u32>() / n };
    // the clock only for the debug line: std::time::Instant::now panics in the browser build (wasm32-unknown-unknown)
    let t0 = v3core::cfg::var("V3_PC_DBG").is_ok().then(std::time::Instant::now);
    let r = PLANNER.with(|c| c.borrow_mut().get_or_insert_with(PcPlanner::new).plan(me, now.max(me.ready_at), piece_ms));
    if let Some(t0) = t0 {
        eprintln!("PCDBG t{now} h{} us {} plan {}", me.board.height_max(), t0.elapsed().as_micros(), r.as_ref().map_or(0, |p| p.pieces));
    }
    r
}

/// (calls, found, gave_up) of this thread's planner.
pub fn stats() -> (u64, u64, u64) { PLANNER.with(|c| c.borrow().as_ref().map_or((0, 0, 0), |p| (p.calls, p.found, p.gave_up))) }

/// Replays a plan move by move on a copy of the board (test helper): true when the board ends empty.
pub fn board_after(b: &Board, m: &Move) -> Board { let mut c = *b; c.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32); c }

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::game::Bag;

    /// Boards carved from full rows by k random piece placements (so a PC with those pieces may exist): follow
    /// the planner move by move (re-planning each piece like the bot); every plan it starts must end on an empty
    /// board, using our own movegen, hold and line clears.
    #[test]
    fn plans_replay_to_an_empty_board() {
        let (mut started, mut finished) = (0, 0);
        let mut rng = 0x2545F4914F6CDD1Du64;
        let mut rnd = |n: u64| { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; (rng % n) as usize };
        for seed in 0..600u64 {
            let lines = 2 + rnd(3) as i32;
            let k = 2 + rnd(5);
            let mut rows = [0u16; 4];
            for r in rows.iter_mut().take(lines as usize) { *r = 0x3ff; }
            let mut carved: Vec<Piece> = Vec::new();
            for _ in 0..200 {
                if carved.len() == k { break; }
                let p = Piece::from_index(rnd(7)); let rot = rnd(4) as u8;
                let (x, y) = (rnd(10) as i32, rnd(lines as u64) as i32);
                let c = cells_of(p, rot, x, y);
                if c.iter().all(|&(cx, cy)| (0..10).contains(&cx) && (0..lines).contains(&cy) && rows[cy as usize] >> cx & 1 == 1) {
                    for &(cx, cy) in &c { rows[cy as usize] &= !(1 << cx); }
                    carved.push(p);
                }
            }
            if carved.len() < 2 || rows[..lines as usize].iter().any(|&r| r == 0x3ff) { continue; }
            let mut me = PlayerState::new(seed, 5);
            me.board = Board { rows: [0; 40] };
            me.board.rows[..4].copy_from_slice(&rows);
            for i in (1..carved.len()).rev() { carved.swap(i, rnd(i as u64 + 1)); }
            let mut bag = Bag::new(seed);
            let mut seq: std::collections::VecDeque<Piece> = carved.into_iter().collect();
            while seq.len() < 40 { seq.push_back(bag.next()); }
            me.current = seq.pop_front().unwrap();
            me.queue = (0..5).map(|_| seq.pop_front().unwrap()).collect();
            me.hold = None;
            let mut planner = PcPlanner::new();
            let Some(mut pl) = planner.plan(&me, 0, 300) else { continue };
            started += 1;
            let goal = pl.pieces;
            for step in 0..goal {
                let m = pl.first;
                if m.hold {
                    match me.hold {
                        Some(h) => { me.hold = Some(me.current); me.current = h; }
                        None => { me.hold = Some(me.current); me.current = me.queue.remove(0); me.queue.push(seq.pop_front().unwrap()); }
                    }
                }
                assert_eq!(m.pl.piece, me.current, "seed {seed} step {step}");
                me.board.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32);
                me.current = me.queue.remove(0); me.queue.push(seq.pop_front().unwrap());
                if step + 1 == goal { break; }
                pl = planner.plan(&me, 0, 300).unwrap_or_else(|| {
                    let rows: Vec<String> = (0..4).rev().map(|y| (0..10).map(|x| if me.board.occupied(x, y) { '#' } else { '.' }).collect()).collect();
                    panic!("seed {seed}: plan lost after step {step} (played {:?} rot {} x {} y {} hold {}); now {:?} hold {:?} q {:?}\n{}", m.pl.piece, m.pl.rot, m.pl.x, m.pl.y, m.hold, me.current, me.hold, me.queue, rows.join("\n"))
                });
                assert_eq!(pl.pieces, goal - step - 1, "seed {seed}: plan length changed");
            }
            assert_eq!(me.board.height_max(), 0, "seed {seed}: board not empty");
            finished += 1;
        }
        eprintln!("pc plans started {started} finished {finished}");
        assert!(started >= 50, "too few plans to test ({started})");
    }

    /// Pending garbage, or a packet confirming before the plan ends, blocks the plan.
    #[test]
    fn garbage_blocks_the_plan() {
        let mut me = PlayerState::new(3, 5);
        // 2-line PC with two pieces: an O-sized hole... use a board 8 cells short of 2 full rows (cols 0-3 open)
        me.board.rows[0] = 0b1111110000; me.board.rows[1] = 0b1111110000;
        me.current = Piece::O; me.queue = vec![Piece::O, Piece::T, Piece::I, Piece::L, Piece::J];
        let mut p = PcPlanner::new();
        assert!(p.plan(&me, 0, 300).is_some());
        me.pending = 1; assert!(p.plan(&me, 0, 300).is_none());
        me.pending = 0; me.incoming = vec![v3core::game::Incoming { lines: 2, confirm_at: 500 }];
        assert!(p.plan(&me, 0, 300).is_none(), "packet confirms at 500 < finish 600");
        me.incoming[0].confirm_at = 700; assert!(p.plan(&me, 0, 300).is_some());
    }
}
