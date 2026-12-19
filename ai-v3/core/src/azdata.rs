//! AlphaZero training data format (AZ-PREP-TASKS P4-1, P4-3) and the labels computed from the match timeline.
//!
//! Binary file (`ai-v3/data/az/*.azd`), little-endian:
//!   header: magic "V3AD", format_version u32 (= 2), encode_version u32, state_size u32, cand_size u32,
//!           n_aux u32, reserved u32
//!   records, each:
//!     n_cands u32, chosen u32 (candidate index, 0xFFFFFFFF = none), flags u32, t_ms u32, decision u32,
//!     game_id u32, result i32 (1 win, 0 draw, -1 loss from the recorded side), aux [f32; n_aux],
//!     state [f32; state_size], cands [f32; n_cands * cand_size], policy [f32; n_cands],
//!     cand_wdl [f32; n_cands * 3] only when `flags & FLAG_HAS_CAND_WDL != 0`
//!
//! Flags: bit 0 = label usable (`FLAG_LABEL_VALID`); bit 1 = position before the forced decision
//! (`FLAG_BEFORE_FORCE`); bit 2 = inside the opening REN ban window (`FLAG_OPENING_BAN`); bit 3 = a woken turn of a
//! waiting piece (`FLAG_WAKE`); bit 4 = the forced decision itself (`FLAG_FORCED`); bit 5 = the 20 s label is
//! censored (`FLAG_CENSORED_20S`); bit 6 = the 30 s label is censored (`FLAG_CENSORED_30S`); bit 7 = per-candidate
//! soft WDL targets are present (`FLAG_HAS_CAND_WDL`); bit 8 = the recorded side is side 1 (`FLAG_OPP_SIDE`).
//! Labels (`aux`): [died within 20 s, attack difference over the next 30 s (lines), max active REN index in the
//! next 60 s (0 = one clear, -1 = none)].
//! Policy target: softmax of the candidate search values (`CandInfo::search_value`, already divided by the
//! search-value scale by `bench::cands::normal_cands`; temperature 1 in those units). Masked candidates use
//! `POLICY_MASK` (-1.0, see `policy_target_masked`).
use crate::encode::{CAND, ENCODE_VERSION, STATE};
use crate::game::{Tick, TICK_MS};

pub const MAGIC: &[u8; 4] = b"V3AD";
pub const FORMAT_VERSION: u32 = 2;
pub const N_AUX: usize = 3;
pub const HEADER_BYTES: usize = 4 + 6 * 4;

pub const FLAG_LABEL_VALID: u32 = 1;
pub const FLAG_BEFORE_FORCE: u32 = 2;
pub const FLAG_OPENING_BAN: u32 = 4;
/// a woken turn of a waiting piece (WAIT-THEORY 8)
pub const FLAG_WAKE: u32 = 8;
/// the decision where this game's one forced alternative was played
pub const FLAG_FORCED: u32 = 16;
/// the 20 s death label is censored (the game ended before t + 20 s without a winner)
pub const FLAG_CENSORED_20S: u32 = 32;
/// the 30 s attack label is censored (the game ended before t + 30 s without a winner)
pub const FLAG_CENSORED_30S: u32 = 64;
/// per-candidate soft WDL targets `cand_wdl` follow the policy in the record
pub const FLAG_HAS_CAND_WDL: u32 = 128;
/// the record was recorded from side 1 (the second player)
pub const FLAG_OPP_SIDE: u32 = 256;
/// Opponent identity tag stored in Record.flags bits 12..14 (0 = unknown/legacy).
pub const FLAG_OPP_SHIFT: u32 = 12;
pub const FLAG_OPP_MASK: u32 = 0b111 << FLAG_OPP_SHIFT;
pub const OPP_TAG_UNKNOWN: u32 = 0;
pub const OPP_TAG_SWITCH: u32 = 1;
pub const OPP_TAG_PROD: u32 = 2;
pub const OPP_TAG_ATK: u32 = 3;
pub const OPP_TAG_OPENREN: u32 = 4;
pub const OPP_TAG_STRONG: u32 = 5;

pub fn opp_tag_from_spec(spec: &str) -> u32 {
    match spec.trim() {
        "pool:switch" => OPP_TAG_SWITCH,
        "pool:prod" => OPP_TAG_PROD,
        "pool:atk" => OPP_TAG_ATK,
        "pool:openren" => OPP_TAG_OPENREN,
        "pool:strong" => OPP_TAG_STRONG,
        _ => OPP_TAG_UNKNOWN,
    }
}

pub fn opp_tag_flag(tag: u32) -> u32 {
    (tag & 0b111) << FLAG_OPP_SHIFT
}
pub const CHOSEN_NONE: u32 = u32::MAX;
/// policy target entry of a masked / unavailable candidate
pub const POLICY_MASK: f32 = -1.0;

/// One encoded position and its training targets.
#[derive(Clone, Debug)]
pub struct Record {
    pub n_cands: u32,
    pub chosen: u32,
    pub flags: u32,
    pub t_ms: u32,
    pub decision: u32,
    pub game_id: u32,
    pub result: i32,
    pub aux: [f32; N_AUX],
    pub state: Vec<f32>,
    pub cands: Vec<f32>,
    pub policy: Vec<f32>,
    /// per-candidate soft WDL targets (length n_cands * 3) when `flags & FLAG_HAS_CAND_WDL != 0`, else empty
    pub cand_wdl: Vec<f32>,
}

/// Labels computed after the game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Labels {
    pub result: i32,
    pub aux: [f32; N_AUX],
    /// the game ended before t + 20 s without a winner: the died20 label is unknown
    pub censored_20s: bool,
    /// the game ended before t + 30 s without a winner: the attack_diff30 label is unknown
    pub censored_30s: bool,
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

/// Softmax (temperature 1) of `search_values` strictly over the finite entries with `mask[i] == true`.
/// Every masked or non-finite entry is `POLICY_MASK`; with fewer than two mask-true indices (or no finite
/// mask-true value) every entry is `POLICY_MASK`.
pub fn policy_target_masked(search_values: &[f32], mask: &[bool]) -> Vec<f32> {
    let n = search_values.len();
    let unmasked = (0..n).filter(|&i| mask.get(i).copied().unwrap_or(false)).count();
    if unmasked < 2 { return vec![POLICY_MASK; n]; }
    let allowed: Vec<usize> = (0..n).filter(|&i| mask.get(i).copied().unwrap_or(false) && search_values[i].is_finite()).collect();
    if allowed.is_empty() { return vec![POLICY_MASK; n]; }
    let m = allowed.iter().fold(f32::NEG_INFINITY, |a, &i| a.max(search_values[i]));
    let mut e = vec![0.0f32; n];
    for &i in &allowed { e[i] = (search_values[i] - m).exp(); }
    let z: f32 = allowed.iter().map(|&i| e[i]).sum();
    let mut out = vec![POLICY_MASK; n];
    if z > 0.0 {
        for &i in &allowed { out[i] = e[i] / z; }
    } else {
        let k = allowed.len() as f32;
        for &i in &allowed { out[i] = 1.0 / k; }
    }
    out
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
        let has_wdl = r.flags & FLAG_HAS_CAND_WDL != 0;
        if has_wdl { assert_eq!(r.cand_wdl.len(), n * 3, "azdata: FLAG_HAS_CAND_WDL requires cand_wdl.len() == n_cands * 3"); }
        debug_assert_eq!(r.cand_wdl.len(), if has_wdl { n * 3 } else { 0 });
        put_u32(&mut out, r.n_cands);
        put_u32(&mut out, r.chosen);
        put_u32(&mut out, r.flags);
        put_u32(&mut out, r.t_ms);
        put_u32(&mut out, r.decision);
        put_u32(&mut out, r.game_id);
        put_i32(&mut out, r.result);
        for x in r.aux { put_f32(&mut out, x); }
        for &x in &r.state { put_f32(&mut out, x); }
        for &x in &r.cands { put_f32(&mut out, x); }
        for &x in &r.policy { put_f32(&mut out, x); }
        if has_wdl { for &x in &r.cand_wdl { put_f32(&mut out, x); } }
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
    labels_from_timeline_at(tl, side, t, end_ms, winner, None)
}

/// Like `labels_from_timeline`, with an optional exact `(attack_me, attack_opp)` pair at time `t` used as the
/// baseline of the 30 s attack difference (instead of the timeline tick at `t`) and with censoring flags.
pub fn labels_from_timeline_at(tl: &[[Tick; 2]], side: usize, t: u32, end_ms: u32, winner: Option<usize>,
                               attack_at_t: Option<(u32, u32)>) -> Labels {
    let result = match winner { Some(w) if w == side => 1, Some(_) => -1, None => 0 };
    let censored_20s = winner.is_none() && end_ms < t.saturating_add(20_000);
    let censored_30s = winner.is_none() && end_ms < t.saturating_add(30_000);
    if tl.is_empty() {
        return Labels { result, aux: [0.0; N_AUX], censored_20s, censored_30s };
    }
    let n = tl.len();
    // The match ends at the first death, so this side died exactly when the other side won. (The timeline's last
    // tick is pushed at a whole second and usually before the death, so its `alive` flag cannot tell.)
    let died = matches!(winner, Some(w) if w != side);
    let died20 = died && end_ms >= t && end_ms <= t.saturating_add(20_000);
    let i0 = tick_index(t, n);
    let i30 = tick_index(t.saturating_add(30_000), n);
    let (base_me, base_op) = match attack_at_t {
        Some((a_me, a_op)) => (a_me as i64, a_op as i64),
        None => (tl[i0][side].attack as i64, tl[i0][1 - side].attack as i64),
    };
    let a_me = tl[i30][side].attack as i64 - base_me;
    let a_op = tl[i30][1 - side].attack as i64 - base_op;
    let attack_diff30 = (a_me - a_op) as f32;
    let i60 = tick_index(t.saturating_add(60_000), n);
    // ceil(t / TICK_MS), clamped to the last tick: a pre-t REN must not leak into the 60 s window
    let i_start = ((t.saturating_add(TICK_MS - 1) / TICK_MS) as usize).min(n - 1);
    let mut max_ren60 = -1i32;
    for tick in &tl[i_start..=i60.max(i_start)] {
        max_ren60 = max_ren60.max(tick[side].ren.max(tick[side].tick_max_ren));
    }
    Labels { result, aux: [if died20 { 1.0 } else { 0.0 }, attack_diff30, max_ren60 as f32], censored_20s, censored_30s }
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
            game_id: 42,
            result: -1,
            aux: [1.0, 7.5, 3.0],
            state: (0..STATE).map(|i| state0 + i as f32 * 0.01).collect(),
            cands: (0..n as usize * CAND).map(|i| (i as f32 - 10.0) * 0.125).collect(),
            policy: vec![0.25, 0.75],
            cand_wdl: Vec::new(),
        }
    }

    /// State-only record: no candidates (chosen = CHOSEN_NONE), used for value-only training.
    fn rec_state_only(state0: f32) -> Record {
        Record {
            n_cands: 0,
            chosen: CHOSEN_NONE,
            flags: FLAG_LABEL_VALID,
            t_ms: 2500,
            decision: 4,
            game_id: 43,
            result: 0,
            aux: [0.0, -1.5, 0.0],
            state: (0..STATE).map(|i| state0 + i as f32 * 0.02).collect(),
            cands: Vec::new(),
            policy: Vec::new(),
            cand_wdl: Vec::new(),
        }
    }

    /// Fork record: two candidates with per-candidate soft WDL targets (one masked row, one soft row).
    fn rec_fork(state0: f32) -> Record {
        let n: u32 = 2;
        Record {
            n_cands: n,
            chosen: 0,
            flags: FLAG_LABEL_VALID | FLAG_HAS_CAND_WDL | FLAG_OPP_SIDE,
            t_ms: 777,
            decision: 3,
            game_id: 44,
            result: 1,
            aux: [0.0, 4.0, 1.0],
            state: (0..STATE).map(|i| state0 - i as f32 * 0.005).collect(),
            cands: (0..n as usize * CAND).map(|i| (i as f32 - 3.0) * 0.0625).collect(),
            policy: vec![0.0, 1.0],
            cand_wdl: vec![-1.0, -1.0, -1.0, 0.6, 0.3, 0.1],
        }
    }

    /// The three test records (trajectory, state-only, fork) shared by both format tests.
    fn test_records() -> Vec<Record> {
        vec![rec(0.0), rec_state_only(1.25), rec_fork(2.5)]
    }

    /// Serialized size of one record in format v2.
    fn record_bytes(r: &Record) -> usize {
        let n = r.n_cands as usize;
        7 * 4 + N_AUX * 4 + STATE * 4 + n * CAND * 4 + n * 4
            + if r.flags & FLAG_HAS_CAND_WDL != 0 { n * 3 * 4 } else { 0 }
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
            for x in [r.n_cands, r.chosen, r.flags, r.t_ms, r.decision, r.game_id] { fnv_u32(&mut h, x); }
            fnv_i32(&mut h, r.result);
            for x in r.aux { fnv_f32(&mut h, x); }
            for &x in &r.state { fnv_f32(&mut h, x); }
            for &x in &r.cands { fnv_f32(&mut h, x); }
            for &x in &r.policy { fnv_f32(&mut h, x); }
            if r.flags & FLAG_HAS_CAND_WDL != 0 { for &x in &r.cand_wdl { fnv_f32(&mut h, x); } }
        }
        h
    }

    #[test]
    fn format_header_and_roundtrip_values() {
        let rs = test_records();
        let bytes = encode_file(&rs);
        assert_eq!(&bytes[0..4], MAGIC);
        assert_eq!(&bytes[4..8], &FORMAT_VERSION.to_le_bytes());
        assert_eq!(&bytes[8..12], &ENCODE_VERSION.to_le_bytes());
        assert_eq!(&bytes[12..16], &(STATE as u32).to_le_bytes());
        assert_eq!(&bytes[16..20], &(CAND as u32).to_le_bytes());
        let want_len = HEADER_BYTES + rs.iter().map(record_bytes).sum::<usize>();
        assert_eq!(bytes.len(), want_len);
        // v2 record prefix: <6Ii = n_cands, chosen, flags, t_ms, decision, game_id, result
        let p = HEADER_BYTES;
        let u = |off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let i = |off: usize| i32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        assert_eq!((u(p), u(p + 4), u(p + 8), u(p + 12), u(p + 16), u(p + 20)), (2, 1, FLAG_LABEL_VALID, 1234, 8, 42));
        assert_eq!(i(p + 24), -1);
        // policy target: softmax of search values, sums to 1 and keeps the order
        let p = policy_target(&[0.0, 1.0, 2.0]);
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!(p[0] < p[1] && p[1] < p[2]);
        assert_eq!(policy_target(&[5.0]), vec![1.0]);
        assert_eq!(policy_target(&[]), Vec::<f32>::new());
    }

    #[test]
    fn policy_target_masked_rules() {
        assert_eq!(policy_target_masked(&[], &[]), Vec::<f32>::new());
        // masked entries are POLICY_MASK, the finite unmasked ones form a softmax
        let sv = [0.0, 1.0, 2.0];
        let mask = [true, false, true];
        let p = policy_target_masked(&sv, &mask);
        assert_eq!(p[1], POLICY_MASK);
        assert!((p[0] + p[2] - 1.0).abs() < 1e-6);
        assert!(p[0] < p[2] && p[0] > 0.0);
        // fewer than two indices with mask == true -> all masked
        assert_eq!(policy_target_masked(&[0.0, 1.0, 2.0], &[true, false, false]), vec![POLICY_MASK; 3]);
        assert_eq!(policy_target_masked(&[0.0, 1.0, 2.0], &[false, false, false]), vec![POLICY_MASK; 3]);
        // non-finite unmasked values are excluded (become POLICY_MASK), the rest still sums to 1
        let p = policy_target_masked(&[f32::INFINITY, 0.0, 0.0], &[true, true, true]);
        assert_eq!(p[0], POLICY_MASK);
        assert!((p[1] - 0.5).abs() < 1e-6 && (p[2] - 0.5).abs() < 1e-6);
        let p = policy_target_masked(&[f32::NAN, 1.0, 2.0], &[true, true, true]);
        assert_eq!(p[0], POLICY_MASK);
        assert!((p[1] + p[2] - 1.0).abs() < 1e-6);
        // two mask-true entries but no finite one -> all masked
        assert_eq!(policy_target_masked(&[f32::NAN, f32::NEG_INFINITY, 1.0], &[true, true, false]), vec![POLICY_MASK; 3]);
    }

    #[test]
    fn python_reads_same_numbers() {
        let rs = test_records();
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
        assert!(text.contains("records=3"));
        assert!(text.contains("n_cands=2,0,2"));
    }

    #[test]
    fn labels_follow_timeline_and_result() {
        // 12 ticks (0..11 s). Side 0 loses at 15 s; side 1 wins.
        let mut tl = vec![[Tick::default(), Tick::default()]; 12];
        for i in 0..12 {
            let att = i as u32 * 2;
            tl[i][0] = Tick { attack: att, sent: att, received: 0, max_ren: if i >= 4 { 3 } else { -1 }, ren: if i >= 4 { 3 } else { -1 }, incoming: 0, height: 0, alive: true, tick_max_ren: if i >= 4 { 3 } else { -1 } };
            tl[i][1] = Tick { attack: i as u32, sent: i as u32, received: 0, max_ren: if i == 5 { 5 } else { -1 }, ren: if i == 5 { 5 } else if i == 6 { 0 } else { -1 }, incoming: 0, height: 0, alive: true, tick_max_ren: if i == 5 { 5 } else if i == 6 { 0 } else { -1 } };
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
    fn died20_comes_from_the_winner_not_the_last_tick() {
        // Real matches end between ticks: the last tick usually still shows the loser alive.
        let tl = vec![[Tick::default(); 2]; 12];
        assert!(tl[11][0].alive == Tick::default().alive);
        let mut tl = tl;
        for row in tl.iter_mut() { row[0].alive = true; row[1].alive = true; }
        let lost = labels_from_timeline(&tl, 0, 2_000, 11_500, Some(1));
        assert_eq!(lost.result, -1);
        assert_eq!(lost.aux[0], 1.0, "loser within 20 s of the end");
        let early = labels_from_timeline(&tl, 0, 0, 25_000, Some(1));
        assert_eq!(early.aux[0], 0.0, "death more than 20 s later");
        let won = labels_from_timeline(&tl, 1, 2_000, 11_500, Some(1));
        assert_eq!(won.aux[0], 0.0);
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

    #[test]
    fn censored_flags_and_attack_at_t() {
        let mut tl = vec![[Tick::default(), Tick::default()]; 40];
        for i in 0..40 {
            tl[i][0].attack = i as u32 * 10;
            tl[i][1].attack = i as u32 * 5;
            tl[i][0].alive = true;
            tl[i][1].alive = true;
        }
        let t = 2_000u32;
        // no winner and end before t + 20 s: both labels censored
        let l = labels_from_timeline_at(&tl, 0, t, 10_000, None, None);
        assert!(l.censored_20s && l.censored_30s);
        assert_eq!(l.result, 0);
        // no winner and end in [t + 20 s, t + 30 s): only the 30 s label censored
        let l = labels_from_timeline_at(&tl, 0, t, 25_000, None, None);
        assert!(!l.censored_20s && l.censored_30s);
        // no winner and end >= t + 30 s: neither censored
        let l = labels_from_timeline_at(&tl, 0, t, 40_000, None, None);
        assert!(!l.censored_20s && !l.censored_30s);
        // a winner never censors, even if the game ended before t + 20 s
        let l = labels_from_timeline_at(&tl, 1, t, 10_000, Some(1), None);
        assert!(!l.censored_20s && !l.censored_30s);
        assert_eq!(l.result, 1);
        // attack_diff30 from the timeline tick at t (i0 = 2, i30 = 32):
        // side 0: 320 - 20 = 300; side 1: 160 - 10 = 150; difference 150
        let l = labels_from_timeline_at(&tl, 0, t, 40_000, Some(0), None);
        assert_eq!(l.aux[1], 150.0);
        // exact attack values at t override the tick baseline: (50, 70) -> (320 - 50) - (160 - 70) = 180
        let l = labels_from_timeline_at(&tl, 0, t, 40_000, Some(0), Some((50, 70)));
        assert_eq!(l.aux[1], 180.0);
        // labels_from_timeline keeps the old None behavior
        assert_eq!(labels_from_timeline(&tl, 0, t, 40_000, Some(0)).aux[1], 150.0);
    }

    #[test]
    fn max_ren60_uses_ceiling_start_and_tick_max_ren() {
        let mut tl = vec![[Tick::default(), Tick::default()]; 20];
        // pre-t REN at tick 1 (1000 ms) must not leak into a window starting at t = 1500 ms
        tl[1][1].ren = 9;
        tl[1][1].tick_max_ren = 9;
        // REN that started and broke inside tick 2 (2000 ms): ren = -1 at the boundary, tick_max_ren = 4
        tl[2][1].ren = -1;
        tl[2][1].tick_max_ren = 4;
        tl[3][1].ren = 1;
        tl[3][1].tick_max_ren = 1;
        for i in 0..20 { tl[i][0].ren = -1; tl[i][0].tick_max_ren = -1; }
        let l = labels_from_timeline(&tl, 1, 1_500, 20_000, Some(1));
        assert_eq!(l.aux[2], 4.0, "tick_max_ren from the ceiling tick >= t is used, pre-t tick 1 is ignored");
        // t = 0 starts at tick 0 (the pre-t leak rule applies only to t > 0)
        tl[0][1].ren = 2;
        tl[0][1].tick_max_ren = 2;
        assert_eq!(labels_from_timeline(&tl, 1, 0, 20_000, Some(1)).aux[2], 9.0);
        // exact tick boundary t = 2000 starts at tick 2
        assert_eq!(labels_from_timeline(&tl, 1, 2_000, 20_000, Some(1)).aux[2], 4.0);
        // t beyond the timeline clamps to the last tick
        tl[19][1].ren = -1;
        tl[19][1].tick_max_ren = 7;
        assert_eq!(labels_from_timeline(&tl, 1, 100_000, 150_000, None).aux[2], 7.0);
    }

    #[test]
    fn opp_tag_bits_roundtrip_preserve_legacy_flags() {
        assert_eq!(FORMAT_VERSION, 2, "format version must stay 2");
        assert_eq!(FLAG_OPP_SHIFT, 12);
        assert_eq!(FLAG_OPP_MASK, 0b111 << 12);
        // Every tag is small enough for bits 12..14, leaves bits 0..11 alone and has no bits above bit 14.
        for (spec, tag) in [
            ("pool:switch", OPP_TAG_SWITCH),
            ("pool:prod", OPP_TAG_PROD),
            ("pool:atk", OPP_TAG_ATK),
            ("pool:openren", OPP_TAG_OPENREN),
            ("pool:strong", OPP_TAG_STRONG),
            ("  pool:strong  ", OPP_TAG_STRONG),
            ("  pool:switch  ", OPP_TAG_SWITCH),
            ("own1#ren=20", OPP_TAG_UNKNOWN),
            ("mix", OPP_TAG_UNKNOWN),
        ] {
            assert_eq!(opp_tag_from_spec(spec), tag, "spec {spec:?}");
            let flag = opp_tag_flag(tag);
            assert_eq!(flag & !FLAG_OPP_MASK, 0, "tag {tag} leaked outside bits 12..14");
            assert_eq!((flag & FLAG_OPP_MASK) >> FLAG_OPP_SHIFT, tag & 0b111);
        }
        // Existing flags 0..8 survive OR-ing the tag and the tag decodes cleanly after encode_file.
        let existing = FLAG_LABEL_VALID
            | FLAG_BEFORE_FORCE
            | FLAG_OPENING_BAN
            | FLAG_WAKE
            | FLAG_FORCED
            | FLAG_CENSORED_20S
            | FLAG_CENSORED_30S
            | FLAG_HAS_CAND_WDL
            | FLAG_OPP_SIDE;
        let tags = [
            OPP_TAG_UNKNOWN,
            OPP_TAG_SWITCH,
            OPP_TAG_PROD,
            OPP_TAG_ATK,
            OPP_TAG_OPENREN,
            OPP_TAG_STRONG,
        ];
        let rs: Vec<Record> = tags
            .iter()
            .map(|&tag| {
                let mut r = rec_fork(0.0);
                r.flags = existing | opp_tag_flag(tag);
                r
            })
            .collect();
        let bytes = encode_file(&rs);
        let mut off = HEADER_BYTES;
        for (i, r) in rs.iter().enumerate() {
            let flags = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().unwrap());
            assert_eq!(flags, existing | opp_tag_flag(tags[i]), "record {i} flags");
            assert_eq!(flags & 0xFF, existing & 0xFF, "legacy flags 0..7 changed");
            assert_eq!(flags & FLAG_OPP_SIDE, FLAG_OPP_SIDE, "legacy flag bit 8 changed");
            assert_eq!((flags >> FLAG_OPP_SHIFT) & 0b111, tags[i], "decoded tag record {i}");
            off += record_bytes(r);
        }
        assert_eq!(off, bytes.len(), "record size mismatch");
        assert_eq!(opp_tag_from_spec("pool:strong"), OPP_TAG_STRONG);
    }
}
