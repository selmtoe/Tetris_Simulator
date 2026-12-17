//! Save / restore of a running match (AZ-PREP-TASKS P0-5): `MatchState` <-> bytes, everything needed to continue the
//! game exactly (both players' states with the rest of their current bags, the garbage-hole RNG, the planned moves,
//! the clear-delay ends, the pending reseed). Bots are not saved: a restored match continues with bots built and
//! seeded the same way (`match_start` / `seed_game`) or with clones of the bots at the save point.
//! Format: magic "V3MS", version u16, then fields little-endian in declaration order.
use super::*;
use crate::board::Placement;
use crate::piece::{Spin, ALL_PIECES};

const MAGIC: &[u8; 4] = b"V3MS";
/// 3 (2026-12-17): planned locks carry base_time_ms; waiting players (WAIT-THEORY 7)
/// 5 (2026-12-17, P1): timeline ticks carry tick_max_ren
const VERSION: u16 = 5;

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, x: u8) { self.0.push(x); }
    fn u16(&mut self, x: u16) { self.0.extend_from_slice(&x.to_le_bytes()); }
    fn u32(&mut self, x: u32) { self.0.extend_from_slice(&x.to_le_bytes()); }
    fn i32(&mut self, x: i32) { self.0.extend_from_slice(&x.to_le_bytes()); }
    fn u64(&mut self, x: u64) { self.0.extend_from_slice(&x.to_le_bytes()); }
    fn piece(&mut self, p: Piece) { self.u8(p as u8); }
    fn pieces(&mut self, v: &[Piece]) { self.u32(v.len() as u32); for &p in v { self.piece(p); } }
    fn u32s(&mut self, v: &[u32]) { self.u32(v.len() as u32); for &x in v { self.u32(x); } }
    fn mv(&mut self, m: &Move) {
        self.piece(m.pl.piece); self.u8(m.pl.rot); self.u8(m.pl.x as u8); self.u8(m.pl.y as u8); self.u8(m.pl.spin as u8);
        self.u8(m.hold as u8); self.u8(m.inputs); self.u8(m.soft_rows); self.u32(m.time_ms);
    }
    fn route(&mut self, r: &[(u32, u8)]) { self.u32(r.len() as u32); for &(f, a) in r { self.u32(f); self.u8(a); } }
    fn wait(&mut self, x: &WaitState) {
        let p = &x.plan;
        self.mv(&p.mv); self.u32(p.deadline); self.u32(p.t_b); self.u32(p.lt); self.u32(p.base_time_ms); self.route(&p.max_route);
        match &p.finish { Some(f) => { self.u8(1); self.route(f); } None => self.u8(0) }
        self.u32(x.started_at); self.u32(x.last_wake_at);
    }
}

struct R<'a>(&'a [u8], usize);
impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.1 + n > self.0.len() { return Err(format!("match save: truncated at byte {}", self.1)); }
        let s = &self.0[self.1..self.1 + n]; self.1 += n; Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Result<u16, String> { Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap())) }
    fn u32(&mut self) -> Result<u32, String> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn i32(&mut self) -> Result<i32, String> { Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> Result<u64, String> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn bool(&mut self) -> Result<bool, String> { match self.u8()? { 0 => Ok(false), 1 => Ok(true), x => Err(format!("match save: bad bool {x}")) } }
    fn piece(&mut self) -> Result<Piece, String> { let x = self.u8()?; ALL_PIECES.get(x as usize).copied().ok_or(format!("match save: bad piece {x}")) }
    fn len(&mut self) -> Result<usize, String> { let n = self.u32()? as usize; if n > 1 << 20 { return Err(format!("match save: bad length {n}")); } Ok(n) }
    fn pieces(&mut self) -> Result<Vec<Piece>, String> { let n = self.len()?; (0..n).map(|_| self.piece()).collect() }
    fn u32s(&mut self) -> Result<Vec<u32>, String> { let n = self.len()?; (0..n).map(|_| self.u32()).collect() }
    fn mv(&mut self) -> Result<Move, String> {
        let piece = self.piece()?; let rot = self.u8()?; let x = self.u8()? as i8; let y = self.u8()? as i8;
        let spin = match self.u8()? { 0 => Spin::None, 1 => Spin::Mini, 2 => Spin::Full, s => return Err(format!("match save: bad spin {s}")) };
        Ok(Move { pl: Placement { piece, rot, x, y, spin }, hold: self.bool()?, inputs: self.u8()?, soft_rows: self.u8()?, time_ms: self.u32()? })
    }
    fn route(&mut self) -> Result<Route, String> { let n = self.len()?; (0..n).map(|_| Ok((self.u32()?, self.u8()?))).collect() }
    fn wait(&mut self) -> Result<WaitState, String> {
        let mv = self.mv()?; let deadline = self.u32()?; let t_b = self.u32()?; let lt = self.u32()?; let base_time_ms = self.u32()?;
        let max_route = self.route()?; let finish = if self.bool()? { Some(self.route()?) } else { None };
        Ok(WaitState { plan: WaitPlan { mv, deadline, t_b, lt, base_time_ms, max_route, finish }, started_at: self.u32()?, last_wake_at: self.u32()? })
    }
}

fn put_player(w: &mut W, p: &PlayerState) {
    for &r in p.board.rows.iter() { w.u16(r); }
    w.piece(p.current); w.pieces(&p.queue);
    match p.hold { Some(h) => { w.u8(1); w.piece(h); } None => w.u8(0) }
    w.u8(p.b2b as u8); w.i32(p.ren); w.u32(p.pending);
    w.u32(p.incoming.len() as u32); for g in &p.incoming { w.u32(g.lines); w.u32(g.confirm_at); }
    w.u32(p.ready_at); w.u32(p.last_lock); w.u8(p.alive as u8);
    w.u32(p.pieces); w.u32(p.sent); w.u32(p.received); w.u32(p.cleared); w.u32(p.attack_total);
    w.i32(p.prev_ren); w.i32(p.max_ren); w.u32(p.tspins); w.u32(p.tetrises);
    for &x in p.ren_hist.iter() { w.u32(x); }
    w.u32s(&p.last_pieces_ms); w.u32s(&p.last_base_ms); w.pieces(&p.seen); w.u64(p.gmask); w.u32(p.cx_pend); w.u32(p.cx_inc);
    w.u64(p.bag.rng.0); w.pieces(&p.bag.buf); w.pieces(&p.bag.pre);
}

fn get_player(r: &mut R) -> Result<PlayerState, String> {
    let mut board = Board::default();
    for i in 0..board.rows.len() { board.rows[i] = r.u16()?; }
    let current = r.piece()?; let queue = r.pieces()?;
    let hold = if r.bool()? { Some(r.piece()?) } else { None };
    let b2b = r.bool()?; let ren = r.i32()?; let pending = r.u32()?;
    let n = r.len()?; let mut incoming = Vec::with_capacity(n);
    for _ in 0..n { incoming.push(Incoming { lines: r.u32()?, confirm_at: r.u32()? }); }
    let ready_at = r.u32()?; let last_lock = r.u32()?; let alive = r.bool()?;
    let pieces = r.u32()?; let sent = r.u32()?; let received = r.u32()?; let cleared = r.u32()?; let attack_total = r.u32()?;
    let prev_ren = r.i32()?; let max_ren = r.i32()?; let tspins = r.u32()?; let tetrises = r.u32()?;
    let mut ren_hist = [0u32; 16]; for x in ren_hist.iter_mut() { *x = r.u32()?; }
    let last_pieces_ms = r.u32s()?; let last_base_ms = r.u32s()?; let seen = r.pieces()?; let gmask = r.u64()?; let cx_pend = r.u32()?; let cx_inc = r.u32()?;
    let bag = Bag { rng: Rng(r.u64()?), buf: r.pieces()?, pre: r.pieces()? };
    Ok(PlayerState { board, current, queue, hold, b2b, ren, pending, incoming, ready_at, last_lock, alive, pieces, sent, received,
                     cleared, attack_total, prev_ren, max_ren, tspins, tetrises, ren_hist, last_pieces_ms, last_base_ms, seen, gmask, cx_pend, cx_inc, clear_end: None, bag })
}

impl MatchState {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = W(Vec::with_capacity(1024));
        w.0.extend_from_slice(MAGIC); w.u16(VERSION);
        for p in &self.ps { put_player(&mut w, p); }
        w.u64(self.rng.0);
        for pl in &self.planned { match pl { Some((t, m, b)) => { w.u8(1); w.u32(*t); w.mv(m); w.u32(*b); } None => w.u8(0) } }
        for ra in &self.rise_at { match ra { Some(t) => { w.u8(1); w.u32(*t); } None => w.u8(0) } }
        match self.reseed { Some((t, s)) => { w.u8(1); w.u32(t); w.u64(s); } None => w.u8(0) }
        for ws in &self.wait { match ws { Some(x) => { w.u8(1); w.wait(x); } None => w.u8(0) } }
        match &self.tl {
            Some(v) => { w.u8(1); w.u32(v.len() as u32); for t in v.iter().flatten() {
                w.u32(t.attack); w.u32(t.sent); w.u32(t.received); w.i32(t.max_ren); w.i32(t.ren); w.u32(t.incoming); w.u8(t.height); w.u8(t.alive as u8); w.i32(t.tick_max_ren); } }
            None => w.u8(0),
        }
        w.0
    }

    pub fn from_bytes(b: &[u8]) -> Result<MatchState, String> {
        let mut r = R(b, 0);
        if r.take(4)? != MAGIC { return Err("match save: bad magic".into()); }
        let v = r.u16()?; if v != VERSION { return Err(format!("match save: version {v}, expected {VERSION}")); }
        let ps = [get_player(&mut r)?, get_player(&mut r)?];
        let rng = Rng(r.u64()?);
        let mut planned = [None, None];
        for p in planned.iter_mut() { if r.bool()? { *p = Some((r.u32()?, r.mv()?, r.u32()?)); } }
        let mut rise_at = [None, None];
        for p in rise_at.iter_mut() { if r.bool()? { *p = Some(r.u32()?); } }
        let reseed = if r.bool()? { Some((r.u32()?, r.u64()?)) } else { None };
        let mut wait = [None, None];
        for x in wait.iter_mut() { if r.bool()? { *x = Some(r.wait()?); } }
        let tl = if r.bool()? {
            let n = r.len()?;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                let mut k = [Tick::default(); 2];
                for t in k.iter_mut() { *t = Tick { attack: r.u32()?, sent: r.u32()?, received: r.u32()?, max_ren: r.i32()?, ren: r.i32()?, incoming: r.u32()?, height: r.u8()?, alive: r.bool()?, tick_max_ren: r.i32()? }; }
                v.push(k);
            }
            Some(v)
        } else { None };
        if r.1 != b.len() { return Err(format!("match save: {} trailing bytes", b.len() - r.1)); }
        Ok(MatchState { ps, rng, planned, rise_at, reseed, tl, wait })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccsearch::CcStyleBot;

    fn bots() -> [Box<dyn Bot>; 2] { [Box::new(CcStyleBot::new(400)), Box::new(CcStyleBot::new(400))] }

    #[test]
    fn save_restore_continues_identically() {
        let cfg = MatchConfig { seed: 4242, time_cap_ms: 40_000, ..Default::default() };
        // unbroken reference
        let mut b0 = bots();
        let mut s0 = match_start(&mut b0, &cfg);
        let r0 = match_run(&mut b0, &cfg, &mut s0, None).unwrap();
        // paused at 12 s, saved, restored, continued with clones of the bots
        let mut b1 = bots();
        let mut s1 = match_start(&mut b1, &cfg);
        s1.tl = Some(Vec::new());
        assert!(match_run(&mut b1, &cfg, &mut s1, Some(12_000)).is_none());
        let bytes = s1.to_bytes();
        let mut s2 = MatchState::from_bytes(&bytes).unwrap();
        assert_eq!(s2.to_bytes(), bytes);
        let r1 = match_run(&mut b1, &cfg, &mut s2, None).unwrap();
        assert_eq!((r0.winner, r0.time_ms, r0.pieces, r0.sent, r0.attack), (r1.winner, r1.time_ms, r1.pieces, r1.sent, r1.attack));
        assert!(MatchState::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        // the timeline: one tick per second up to the end, consistent with the result
        let tl = s2.tl.as_ref().unwrap();
        assert_eq!(tl.len() as u32, r1.time_ms / TICK_MS + 1);
        let last = tl.last().unwrap();
        for i in 0..2 { assert!(last[i].attack <= r1.attack[i] && last[i].sent <= r1.sent[i]); }
        assert!(tl.windows(2).all(|w| (0..2).all(|i| w[1][i].attack >= w[0][i].attack && w[1][i].received >= w[0][i].received)));
        if let Some(wi) = r1.winner { assert!(!last[1 - wi].alive && last[wi].alive); }
    }

    #[test]
    fn timeline_records_every_death() {
        // many short decisive games: the end time is the death time and the loser's last tick says dead
        let mut decisive = 0;
        for seed in 0..40u64 {
            let mut b: [Box<dyn Bot>; 2] = [Box::new(crate::ccsearch::CcStyleBot::new(300)), Box::new(crate::ccsearch::CcStyleBot::new(60))];
            let cfg = MatchConfig { seed, time_cap_ms: 60_000, ..Default::default() };
            let mut s = match_start(&mut b, &cfg);
            s.tl = Some(Vec::new());
            let r = match_run(&mut b, &cfg, &mut s, None).unwrap();
            let tl = s.tl.as_ref().unwrap();
            assert_eq!(tl.len() as u32, r.time_ms / TICK_MS + 1, "seed {seed}");
            if let Some(w) = r.winner {
                decisive += 1;
                assert!(!s.ps[1 - w].alive);
                // nothing happens after the end: every lock is at or before time_ms
                for i in 0..2 { assert!(r.time_ms >= s.ps[i].last_lock, "seed {seed}: end {} < lock {} of side {i}", r.time_ms, s.ps[i].last_lock); }
                if r.time_ms % TICK_MS == 0 { assert!(!tl.last().unwrap()[1 - w].alive, "seed {seed}"); }
            }
        }
        assert!(decisive > 0);
    }

    #[test]
    fn reseed_redraws_the_current_bag() {
        // the pieces after the visible queue must differ between two reseeds (they kept their real order before)
        let next_after = |rs: u64| {
            let cfg = MatchConfig { seed: 99, time_cap_ms: 15_000, reseed: Some((0, rs)), ..Default::default() };
            let mut b = bots();
            let mut s = match_start(&mut b, &cfg);
            let _ = match_run(&mut b, &cfg, &mut s, None);
            s.ps[0].seen.clone()
        };
        let a = next_after(1); let b = next_after(2);
        // both players keep one shared sequence after the reseed (also when one is ahead)
        let both = |rs: u64, t: u32| {
            let cfg = MatchConfig { seed: 99, time_cap_ms: 30_000, reseed: Some((t, rs)), ..Default::default() };
            let mut b = bots();
            let mut s = match_start(&mut b, &cfg);
            let _ = match_run(&mut b, &cfg, &mut s, None);
            let n = s.ps[0].seen.len().min(s.ps[1].seen.len());
            assert!(n > 20);
            assert_eq!(s.ps[0].seen[..n], s.ps[1].seen[..n], "reseed at {t}");
        };
        for t in [0, 2_345, 7_000, 11_111] { both(5, t); }
        let q = MatchConfig::default().preview + 1;
        assert_eq!(a[..q], b[..q]);
        // same 7-bag composition, different order somewhere in the first bags after the visible pieces
        assert_ne!(a[q..q + 14], b[q..q + 14]);
    }
}
