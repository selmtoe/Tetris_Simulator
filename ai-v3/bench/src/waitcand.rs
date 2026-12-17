//! Waiting as a candidate move (WAIT-THEORY v9, chapters 5, 8, 9): the deadlines of a wait, the rule-level safety
//! check, and (with `stall-algo`'s `wake` routes) the wait candidates at a normal turn and the candidates at a wake.
use v3core::encode::WaitKind;
use v3core::game::{Incoming, PlayerState, View};
use v3core::movegen::Move;

/// The time cap the match runs with (bots cannot see `MatchConfig`; the same setting `MatchConfig::default` reads).
pub fn time_cap_ms() -> u32 { v3core::cfg::var("V3_TIMECAP").ok().and_then(|x| x.parse().ok()).unwrap_or(180_000) }

/// How many of the own-confirm deadlines a wait gets (earliest first).
pub const CONFIRM_DEADLINES: usize = 3;

/// The deadlines δ of a wait for placement `mv` decided at `now` whose longest stall locks at `d_max` (absolute)
/// (WAIT-THEORY 5): D(p) itself, just before each of own garbage packets still to confirm (c - 1, c - ℓ - 1 when the
/// move clears lines; the first 3 valid ones), just before the opponent's clear delay ends (u0 - 1 / u0 - ℓ - 1),
/// and just before the time cap. Only now < δ <= D(p); one entry per distinct δ (the first kind in this order wins).
pub fn deadlines(v: &View, d_max: u32, clears: bool) -> Vec<(u32, WaitKind)> {
    let ell = v3core::rules::rules().line_clear_ms;
    let before = |t: u32| -> Option<u32> { t.checked_sub(if clears { ell + 1 } else { 1 }) };
    let ok = |d: u32| d > v.now && d <= d_max;
    let mut out: Vec<(u32, WaitKind)> = vec![(d_max, WaitKind::Max)];
    let mut cs: Vec<u32> = v.me.incoming.iter().filter(|g| g.lines > 0 && g.confirm_at > v.now).map(|g| g.confirm_at).collect();
    cs.sort_unstable();
    cs.dedup();
    let mut nc = 0;
    for c in cs {
        if nc >= CONFIRM_DEADLINES { break; }
        if let Some(d) = before(c) { if ok(d) { nc += 1; if !out.iter().any(|o| o.0 == d) { out.push((d, WaitKind::BeforeConfirm)); } } }
    }
    if let Some(u0) = v.opp.clear_end { if u0 > v.now {
        if let Some(d) = before(u0) { if ok(d) && !out.iter().any(|o| o.0 == d) { out.push((d, WaitKind::BeforeOppClear)); } }
    } }
    if let Some(d) = before(time_cap_ms()) { if ok(d) && !out.iter().any(|o| o.0 == d) { out.push((d, WaitKind::BeforeCap)); } }
    out
}

/// Own garbage lines that rise with the lock of `mv` at absolute time `lt` (WAIT-THEORY 9): confirmed + the known
/// packets confirming by the lock (by lock + ℓ when it clears), minus what the move's attack cancels (pending first,
/// then unconfirmed packets earliest first), at least 0. Returns (rows rising, lines confirming by the lock before
/// the cancel, board after the lock with lines cleared, lines cleared).
pub fn rise_at_lock(me: &PlayerState, mv: &Move, lt: u32) -> (u32, u32, v3core::board::Board, u32) {
    let ell = v3core::rules::rules().line_clear_ms;
    let mut b = me.board;
    let lines = b.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32);
    let (mut b2b, mut ren) = (me.b2b, me.ren);
    let atk = v3core::rules::score_lock(lines, mv.pl.spin, &b, &mut b2b, &mut ren).attack;
    let mut inc: Vec<Incoming> = me.incoming.iter().copied().filter(|g| g.lines > 0).collect();
    inc.sort_by_key(|g| g.confirm_at);
    let mut pend = me.pending;
    inc.retain(|g| if g.confirm_at <= lt { pend += g.lines; false } else { true });
    let mut by_lock = pend - me.pending;
    let mut a = atk;
    let c = a.min(pend); pend -= c; a -= c;
    for g in inc.iter_mut() { if a == 0 { break; } let c = g.lines.min(a); g.lines -= c; a -= c; }
    inc.retain(|g| g.lines > 0);
    if lines > 0 {
        let t = lt + ell;
        inc.retain(|g| if g.confirm_at <= t { pend += g.lines; by_lock += g.lines; false } else { true });
    }
    (pend, by_lock, b, lines)
}

/// Rule-level death of locking `mv` at `lt` (WAIT-THEORY 9, exact for the garbage known now): lock out, the rising
/// rows push the stack over the top, or the next piece's spawn is blocked after the rise. The holes do not matter
/// (one hole per row; every piece has two or more cells in its spawn row).
pub fn dies_at(me: &PlayerState, mv: &Move, lt: u32) -> bool {
    if v3core::rules::lock_out(&mv.pl) { return true; }
    let (n, _, mut b, _) = rise_at_lock(me, mv, lt);
    if n > 0 && !b.rise(&vec![0u8; n.min(40) as usize]) { return true; }
    let next = if mv.hold && me.hold.is_none() { me.queue.get(1) } else { me.queue.first() };
    match next { Some(&p) => v3core::movegen::spawn(&b, p).is_none(), None => false }
}

/// A wait locking at `lt` passes the safety check unless it dies by the rules while the plain lock at `l_lt` does not.
pub fn wait_safe(me: &PlayerState, mv: &Move, lt: u32, l_lt: u32) -> bool { !dies_at(me, mv, lt) || dies_at(me, mv, l_lt) }

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::board::Board;
    use v3core::movegen::gen_moves;

    fn view<'a>(me: &'a PlayerState, op: &'a PlayerState, now: u32) -> View<'a> { View { me, opp: op, now } }

    #[test]
    fn deadline_kinds() {
        let mut me = PlayerState::new(1, 5);
        let mut op = PlayerState::new(2, 5);
        me.incoming = vec![Incoming { lines: 2, confirm_at: 1500 }, Incoming { lines: 1, confirm_at: 900 }, Incoming { lines: 1, confirm_at: 2500 },
                           Incoming { lines: 1, confirm_at: 1800 }, Incoming { lines: 1, confirm_at: 2000 }, Incoming { lines: 3, confirm_at: 400 }];
        op.clear_end = Some(1200);
        let v = view(&me, &op, 500);
        let d = deadlines(&v, 3000, false);
        assert_eq!(d[0], (3000, WaitKind::Max));
        let c: Vec<u32> = d.iter().filter(|x| x.1 == WaitKind::BeforeConfirm).map(|x| x.0).collect();
        assert_eq!(c, vec![899, 1499, 1799]); // the 3 earliest after now (400 is already due)
        assert!(d.contains(&(1199, WaitKind::BeforeOppClear)));
        assert!(!d.iter().any(|x| x.1 == WaitKind::BeforeCap)); // the cap is far
        // a clearing move: the rows rise ℓ after the lock
        let ell = v3core::rules::rules().line_clear_ms;
        let d2 = deadlines(&v, 3000, true);
        assert!(d2.iter().all(|x| x.0 > 500 && x.0 <= 3000));
        assert!(d2.contains(&(1500 - ell - 1, WaitKind::BeforeConfirm)));
        assert!(!d2.iter().any(|x| x.0 == 900 - ell - 1)); // before now
    }

    #[test]
    fn rise_and_safety() {
        let mut me = PlayerState::new(3, 5);
        me.board = Board::from_strings(&vec!["#########."; 14]);
        me.incoming = vec![Incoming { lines: 8, confirm_at: 2000 }];
        me.ready_at = 1000;
        let mut ms = Vec::new();
        gen_moves(&me.board, me.current, me.hold, me.queue.first().copied(), true, &mut ms);
        let mut n = 0;
        for m in ms.iter().filter(|m| { let mut b = me.board; b.place(m.pl.piece, m.pl.rot, m.pl.x as i32, m.pl.y as i32) == 0 }) {
            // before the packet confirms nothing rises; after, 8 rows rise (no attack without a clear)
            assert_eq!(rise_at_lock(&me, m, 1999).0, 0);
            assert_eq!(rise_at_lock(&me, m, 2000).0, 8);
            assert!(!dies_at(&me, m, 1999));
            assert!(dies_at(&me, m, 2000), "8 rows on a 14-row stack block the spawn");
            assert!(wait_safe(&me, m, 1999, 1100));
            assert!(!wait_safe(&me, m, 2000, 1100));
            n += 1;
        }
        assert!(n > 5);
    }
}
