//! AlphaZero training data format (AZ-PREP-TASKS P4-1, P4-3) and the labels computed from the match timeline.
//!
//! Binary file (`ai-v3/data/az/*.azd`), little-endian:
//!   header: magic "V3AD", format_version u32 (= 1), encode_version u32, state_size u32, cand_size u32,
//!           n_aux u32, reserved u32
//!   records, each:
//!     n_cands u32, chosen u32 (candidate index, 0xFFFFFFFF = none), flags u32, t_ms u32, decision u32,
//!     result i32 (1 win, 0 draw, -1 loss from the recorded side), aux [f32; n_aux],
//!     state [f32; state_size], cands [f32; n_cands * cand_size], policy [f32; n_cands]
//!
//! Flags: bit 0 = label usable (`FLAG_LABEL_VALID`); bit 1 = position before the forced decision
//! (`FLAG_BEFORE_FORCE`); bit 2 = inside the opening REN ban window (`FLAG_OPENING_BAN`); bit 3 = a woken turn of a
//! waiting piece (`FLAG_WAKE`); bit 4 = the forced decision itself (`FLAG_FORCED`).
//! Labels (`aux`): [died within 20 s, attack difference over the next 30 s (lines), max active REN index in the
//! next 60 s (0 = one clear, -1 = none)].
//! Policy target: softmax of the candidate search values (`CandInfo::search_value`, already divided by the
//! search-value scale by `bench::cands::normal_cands`; temperature 1 in those units).
use crate::encode::{CAND, ENCODE_VERSION, STATE};
use crate::game::{Tick, TICK_MS};

pub const MAGIC: &[u8; 4] = b"V3AD";
pub const FORMAT_VERSION: u32 = 1;
pub const N_AUX: usize = 3;
pub const HEADER_BYTES: usize = 4 + 6 * 4;

pub const FLAG_LABEL_VALID: u32 = 1;
pub const FLAG_BEFORE_FORCE: u32 = 2;
pub const FLAG_OPENING_BAN: u32 = 4;
/// a woken turn of a waiting piece (WAIT-THEORY 8)
pub const FLAG_WAKE: u32 = 8;
/// the decision where this game's one forced alternative was played
pub const FLAG_FORCED: u32 = 16;
pub const CHOSEN_NONE: u32 = u32::MAX;

/// One encoded position and its training targets.
#[derive(Clone, Debug)]
pub struct Record {
    pub n_cands: u32,
    pub chosen: u32,
    pub flags: u32,
    pub t_ms: u32,
    pub decision: u32,
    pub result: i32,
    pub aux: [f32; N_AUX],
    pub state: Vec<f32>,
    pub cands: Vec<f32>,
    pub policy: Vec<f32>,
}

/// Labels computed after the game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Labels {
    pub result: i32,
    pub aux: [f32; N_AUX],
}

/// Softmax over the candidate search values (temperature 1 in the scaled search-value units).
pub fn policy_target(search_values: &[f32]) -> Vec<f32> {
    if search_values.is_empty() { return Vec::new(); }
    let m = search_values.iter().fold(f32::NEG_INFINITY, |a, &b| if b.is_finite() { a.max(b) } else { a });
    let mut e: Vec<f32> = search_values.iter().map(|&v| if v.is_finite() { (v - m).exp() } else { 0.0 }).collect();
    let z: f32 = e.iter().sum();
    if !(z > 0.0) { let n = e.len() as f32; return vec![1.0 / n; e.len()]; }
    for x in e.iter_mut() { *x /= z; }
    e
}

fn put_u32(out: &mut Vec<u8>, x: u32) { out.extend_from_slice(&x.to_le_bytes()); }
fn put_i32(out: &mut Vec<u8>, x: i32) { out.extend_from_slice(&x.to_le_bytes()); }
fn put_f32(out: &mut Vec<u8>, x: f32) { out.extend_from_slice(&x.to_le_bytes()); }

/// Header bytes of a file in this format.
pub fn header() -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_BYTES);
    out.extend_from_slice(MAGIC);
    for x in [FORMAT_VERSION, ENCODE_VERSION, STATE as u32, CAND as u32, N_AUX as u32, 0u32] { put_u32(&mut out, x); }
    out
}

/// Serialize one file (header + records) in this format.
pub fn encode_file(records: &[Record]) -> Vec<u8> {
    let mut out = header();
    for r in records {
        let n = r.n_cands as usize;
        debug_assert_eq!(r.state.len(), STATE);
        debug_assert_eq!(r.cands.len(), n * CAND);
        debug_assert_eq!(r.policy.len(), n);
        put_u32(&mut out, r.n_cands);
        put_u32(&mut out, r.chosen);
        put_u32(&mut out, r.flags);
        put_u32(&mut out, r.t_ms);
        put_u32(&mut out, r.decision);
        put_i32(&mut out, r.result);
        for x in r.aux { put_f32(&mut out, x); }
        for &x in &r.state { put_f32(&mut out, x); }
        for &x in &r.cands { put_f32(&mut out, x); }
        for &x in &r.policy { put_f32(&mut out, x); }
    }
    out
}

/// Write header + records to `path`.
pub fn write_file(path: &std::path::Path, records: &[Record]) -> std::io::Result<()> {
    std::fs::write(path, encode_file(records))
}

fn tick_index(t: u32, n: usize) -> usize {
    if n == 0 { return 0; }
    ((t / TICK_MS) as usize).min(n - 1)
}

/// Labels for one position from the per-second timeline `tl` (P0-7). `side` is the recorded player, `t` the
/// position time, `end_ms` the match end time (death or time cap) and `winner` the match winner.
pub fn labels_from_timeline(tl: &[[Tick; 2]], side: usize, t: u32, end_ms: u32, winner: Option<usize>) -> Labels {
    let result = match winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
    if tl.is_empty() {
        return Labels { result, aux: [0.0; N_AUX] };
    }
    let n = tl.len();
    // The loser's last timeline tick has alive = false (the match ends at the first death).
    let died = !tl[n - 1][side].alive;
    let died20 = died && end_ms >= t && end_ms <= t.saturating_add(20_000);
    let i0 = tick_index(t, n);
    let i30 = tick_index(t.saturating_add(30_000), n);
    let a_me = tl[i30][side].attack as i64 - tl[i0][side].attack as i64;
    let a_op = tl[i30][1 - side].attack as i64 - tl[i0][1 - side].attack as i64;
    let attack_diff30 = (a_me - a_op) as f32;
    let i60 = tick_index(t.saturating_add(60_000), n);
    let mut max_ren60 = -1i32;
    for tick in &tl[i0..=i60.max(i0)] { max_ren60 = max_ren60.max(tick[side].ren); }
    Labels { result, aux: [if died20 { 1.0 } else { 0.0 }, attack_diff30, max_ren60 as f32] }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Bot, MatchConfig};
    use crate::search::BeamBot;

    fn rec(state0: f32) -> Record {
        let n: u32 = 2;
        Record {
            n_cands: n,
            chosen: 1,
            flags: FLAG_LABEL_VALID,
            t_ms: 1234,
            decision: 8,
            result: -1,
            aux: [1.0, 7.5, 3.0],
            state: (0..STATE).map(|i| state0 + i as f32 * 0.01).collect(),
            cands: (0..n as usize * CAND).map(|i| (i as f32 - 10.0) * 0.125).collect(),
            policy: vec![0.25, 0.75],
        }
    }

    fn fnv(h: &mut u64, bytes: &[u8]) {
        for &b in bytes { *h ^= b as u64; *h = h.wrapping_mul(1099511628211); }
    }
    fn fnv_u32(h: &mut u64, x: u32) { fnv(h, &x.to_le_bytes()); }
    fn fnv_i32(h: &mut u64, x: i32) { fnv(h, &x.to_le_bytes()); }
    fn fnv_f32(h: &mut u64, x: f32) { fnv(h, &x.to_le_bytes()); }

    fn expected_hash(rs: &[Record]) -> u64 {
        let mut h = 14695981039346656037u64;
        for x in [FORMAT_VERSION, ENCODE_VERSION, STATE as u32, CAND as u32, N_AUX as u32, 0u32] { fnv_u32(&mut h, x); }
        for r in rs {
            for x in [r.n_cands, r.chosen, r.flags, r.t_ms, r.decision] { fnv_u32(&mut h, x); }
            fnv_i32(&mut h, r.result);
            for x in r.aux { fnv_f32(&mut h, x); }
            for &x in &r.state { fnv_f32(&mut h, x); }
            for &x in &r.cands { fnv_f32(&mut h, x); }
            for &x in &r.policy { fnv_f32(&mut h, x); }
        }
        h
    }

    #[test]
    fn format_header_and_roundtrip_values() {
        let rs = vec![rec(0.0), rec(2.5)];
        let bytes = encode_file(&rs);
        assert_eq!(&bytes[0..4], MAGIC);
        assert_eq!(&bytes[4..8], &FORMAT_VERSION.to_le_bytes());
        assert_eq!(&bytes[8..12], &ENCODE_VERSION.to_le_bytes());
        assert_eq!(bytes.len(), HEADER_BYTES + 2 * (5 * 4 + 4 + 3 * 4 + 4 * (STATE + 2 * CAND + 2)));
        // policy target: softmax of search values, sums to 1 and keeps the order
        let p = policy_target(&[0.0, 1.0, 2.0]);
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!(p[0] < p[1] && p[1] < p[2]);
        assert_eq!(policy_target(&[5.0]), vec![1.0]);
        assert_eq!(policy_target(&[]), Vec::<f32>::new());
    }

    #[test]
    fn python_reads_same_numbers() {
        let rs = vec![rec(0.25), rec(-1.5)];
        let path = std::env::temp_dir().join(format!("v3azd_cross_{}.azd", std::process::id()));
        write_file(&path, &rs).unwrap();
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../train/az_data.py");
        let out = ["py", "python", "python3"].iter().find_map(|prog| {
            let args: Vec<String> = if *prog == "py" {
                vec!["-3.11".into(), script.to_string_lossy().into_owned(), "--check".into(), path.to_string_lossy().into_owned()]
            } else {
                vec![script.to_string_lossy().into_owned(), "--check".into(), path.to_string_lossy().into_owned()]
            };
            std::process::Command::new(prog).args(&args).output().ok().filter(|o| o.status.success())
        });
        let _ = std::fs::remove_file(&path);
        let out = out.expect("python reader test: no python that can run train/az_data.py --check");
        let text = String::from_utf8_lossy(&out.stdout);
        let h = text.lines().find_map(|l| l.strip_prefix("hash=")).and_then(|x| x.trim().parse::<u64>().ok()).expect("hash= line");
        assert_eq!(h, expected_hash(&rs), "python decoded different numbers: {text}");
        assert!(text.contains(&format!("format_version={FORMAT_VERSION}")));
        assert!(text.contains(&format!("encode_version={ENCODE_VERSION}")));
        assert!(text.contains(&format!("state_size={STATE}")));
        assert!(text.contains(&format!("cand_size={CAND}")));
        assert!(text.contains(&format!("n_aux={N_AUX}")));
        assert!(text.contains("records=2"));
        assert!(text.contains("n_cands=2,2"));
    }

    #[test]
    fn labels_follow_timeline_and_result() {
        // 12 ticks (0..11 s). Side 0 loses at 15 s; side 1 wins.
        let mut tl = vec![[Tick::default(), Tick::default()]; 12];
        for i in 0..12 {
            let att = i as u32 * 2;
            tl[i][0] = Tick { attack: att, sent: att, received: 0, max_ren: if i >= 4 { 3 } else { -1 }, ren: if i >= 4 { 3 } else { -1 }, incoming: 0, height: 0, alive: true };
            tl[i][1] = Tick { attack: i as u32, sent: i as u32, received: 0, max_ren: if i == 5 { 5 } else { -1 }, ren: if i == 5 { 5 } else if i == 6 { 0 } else { -1 }, incoming: 0, height: 0, alive: true };
        }
        tl[11][0].alive = false;
        let win = labels_from_timeline(&tl, 1, 2_000, 15_000, Some(1));
        assert_eq!(win.result, 1);
        assert_eq!(win.aux[0], 0.0); // winner did not die
        // side 1 attack 2->11 = 9; side 0 attack 4->22 = 18 -> difference -9 over ticks 2..11
        assert_eq!(win.aux[1], -9.0);
        assert_eq!(win.aux[2], 5.0); // max active REN in the next 60 s
        let lose = labels_from_timeline(&tl, 0, 2_000, 15_000, Some(1));
        assert_eq!(lose.result, -1);
        assert_eq!(lose.aux[0], 1.0); // died at 15 s, within 20 s of t = 2 s
        // same death, but from t = 0 and a 25 s end (contrived): not within 20 s
        let early = labels_from_timeline(&tl, 0, 0, 25_000, Some(1));
        assert_eq!(early.aux[0], 0.0);
        // draw / time cap (both alive)
        let mut tl2 = tl.clone();
        tl2[11][0].alive = true;
        let draw = labels_from_timeline(&tl2, 0, 0, 11_000, None);
        assert_eq!(draw.result, 0);
        assert_eq!(draw.aux[0], 0.0);
    }

    #[test]
    fn labels_agree_with_real_match_result() {
        // A small real match with the timeline on: a declared winner's side has result 1, the other -1;
        // a live player at the cap has died20 = 0.
        let mut bots: [Box<dyn Bot>; 2] = [Box::new(BeamBot::new(2, 1)), Box::new(BeamBot::new(2, 1))];
        let cfg = MatchConfig { seed: 3, time_cap_ms: 4_000, ..Default::default() };
        let mut st = crate::game::match_start(&mut bots, &cfg);
        st.tl = Some(Vec::new());
        let r = crate::game::match_run(&mut bots, &cfg, &mut st, None).unwrap();
        let tl = st.tl.as_ref().unwrap();
        assert!(!tl.is_empty());
        for side in 0..2 {
            let lab = labels_from_timeline(tl, side, 0, r.time_ms, r.winner);
            match r.winner {
                Some(w) if w == side => assert_eq!(lab.result, 1),
                Some(_) => assert_eq!(lab.result, -1),
                None => assert_eq!(lab.result, 0),
            }
            if side == r.winner.unwrap_or(2) || r.winner.is_none() { assert_eq!(lab.aux[0], 0.0); }
        }
    }
}
