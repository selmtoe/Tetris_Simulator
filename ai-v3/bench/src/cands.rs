//! Candidate list for the chooser net (AZ-PREP-TASKS P2-3, V0 part: Normal moves).
//!
//! From a finished Normal search tree: the top `k` root moves by search value, plus diversity slots (the best move
//! of every (uses hold, places a T) group not yet in the list), each with what `encode::encode_cand` needs: the
//! board at the end of the move's best line over the visible pieces with the garbage of the CancelPlan rising in
//! as it falls due. Order is deterministic: value descending, ties by the move's placement key.
//! Mode candidates (start stacking / fire / abort) are added by the switch (they come from the other searches).
use v3core::ccsearch::{CancelPlan, CcSearch};
use v3core::encode::{CandInfo, CandMode};
use v3core::movegen::Move;
use v3core::piece::Piece;

fn key(m: &Move) -> (u8, u8, i8, i8, u8, bool) { (m.pl.piece as u8, m.pl.rot, m.pl.x, m.pl.y, m.pl.spin as u8, m.hold) }

/// `scale` divides the search values into roughly unit range for the net (e.g. the eval's k = 600).
pub fn normal_cands(s: &CcSearch, cp: Option<&CancelPlan>, k: usize, scale: f32) -> Vec<(Move, CandInfo)> {
    let mut all = s.candidates();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(key(&a.0).cmp(&key(&b.0))));
    let mut pick: Vec<usize> = (0..all.len().min(k)).collect();
    let group = |m: &Move| (m.hold, m.pl.piece == Piece::T);
    let mut seen: Vec<(bool, bool)> = pick.iter().map(|&i| group(&all[i].0)).collect();
    for (i, c) in all.iter().enumerate().skip(k) {
        let g = group(&c.0);
        if !seen.contains(&g) { seen.push(g); pick.push(i); }
    }
    let mut out = Vec::with_capacity(pick.len());
    for i in pick {
        let (mv, val, _spike, atk, after1) = &all[i];
        let (after, line_len, rose, alive) = s.pv_line(mv, cp).unwrap_or((*after1, 1, 0, true));
        let lines = { let mut b = s.root().board; b.place(mv.pl.piece, mv.pl.rot, mv.pl.x as i32, mv.pl.y as i32) as u8 };
        out.push((*mv, CandInfo { mode: CandMode::Normal, hold: mv.hold, time_ms: mv.time_ms, lines, attack: (*atk).max(0) as u32,
                                  after, line_len, rose, dies: !alive, search_value: *val as f32 / scale }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use v3core::cceval::StdW;
    use v3core::game::{PlayerState, View};

    #[test]
    fn deterministic_and_diverse() {
        let me = PlayerState::new(11, 5);
        let op = PlayerState::new(12, 5);
        let v = View { me: &me, opp: &op, now: 0 };
        let run = || {
            let mut s = CcSearch::new(v3core::ccsearch::root_from_view(&v), StdW::default(), 3);
            for _ in 0..3000 { s.think_once(); }
            normal_cands(&s, None, 8, 600.0)
        };
        let a = run();
        let b = run();
        assert_eq!(a.iter().map(|c| key(&c.0)).collect::<Vec<_>>(), b.iter().map(|c| key(&c.0)).collect::<Vec<_>>());
        assert!(a.len() >= 8);
        // both hold and no-hold moves are present
        assert!(a.iter().any(|c| c.0.hold) && a.iter().any(|c| !c.0.hold));
        assert!(a.iter().all(|c| c.1.line_len >= 1));
    }
}
