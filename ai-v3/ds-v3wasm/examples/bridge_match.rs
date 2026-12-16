//! Native match where our side sees only what the simulator worker sees (wire snapshot: merged incoming,
//! full preview window, history re-derived from the window), to separate bridge effects from engine play.
//! `bridge_match <seed> <preview> <opp_spec>` ; V3_RENLOG=1 / V3_DUMP=1 for the switch's internals.
use v3core::game::{run_match, Bot, MatchConfig, PlayerState, View};
use v3core::movegen::Move;

struct BridgeBot { bot: v3::V3Bot, seed: u32 }
fn snap_player(p: &PlayerState) -> v3::SnapPlayer {
    let mut rows = [0u16; 40];
    for (i, r) in p.board.rows.iter().take(40).enumerate() { rows[i] = *r; }
    v3::SnapPlayer { rows, current: Some(p.current), queue: p.queue.clone(), hold: p.hold, can_hold: true, b2b: p.b2b, ren: p.ren,
        incoming: p.total_incoming(), pieces: p.pieces,
        avg_piece_ms: if p.last_pieces_ms.is_empty() { 0 } else { p.last_pieces_ms.iter().sum::<u32>() / p.last_pieces_ms.len() as u32 }, gmask: p.gmask, ready_at: p.ready_at, last_lock: p.last_lock, packets: std::iter::once((p.pending, 0)).filter(|g| g.0 > 0).chain(p.incoming.iter().map(|g| (g.lines, g.confirm_at))).collect() }
}
impl Bot for BridgeBot {
    fn name(&self) -> String { "bridge".into() }
    fn reset(&mut self) { self.bot = v3::V3Bot::new(30000, self.seed); }
    fn seed_game(&mut self, _s: u64) {}
    fn choose(&mut self, v: &View) -> Option<Move> {
        let snap = v3::Snapshot { me: snap_player(v.me), opp: Some(snap_player(v.opp)), now: v.now, seed: self.seed };
        let m = self.bot.choose_native(&snap);
        if std::env::var("BR_LOG").is_ok() { eprintln!("BR n{} ren {} inc {} mode {}", v.me.pieces, v.me.ren, v.me.total_incoming(), unsafe { v3::v3_mode(&self.bot) }); }
        m
    }
    fn box_clone(&self) -> Box<dyn Bot> { unimplemented!() }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let seed: u64 = a[1].parse().unwrap();
    let preview: usize = a[2].parse().unwrap();
    let me: Box<dyn Bot> = Box::new(BridgeBot { bot: v3::V3Bot::new(30000, 0x5eed1234), seed: 0x5eed1234 });
    let o = bench::make_bot(&a[3]);
    let mut bots: [Box<dyn Bot>; 2] = [me, o];
    let cfg = MatchConfig { seed, preview, ..Default::default() };
    let r = run_match(&mut bots, &cfg);
    println!("seed {seed} preview {preview} winner {:?} t {} maxren {:?} pieces {:?}", r.winner, r.time_ms, r.max_ren, r.pieces);
}
