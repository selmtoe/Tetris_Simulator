//! Attack table and per-player lock bookkeeping (simulator rules, spec §0).
use crate::board::Board;
use crate::piece::Spin;


/// The game constants the engine uses, in one place (AZ-PREP-TASKS P0-1). Only values the code actually reads are
/// here; rules the simulation does not model yet (per-line clear delays, ARE, ...) are added together with their code.
///
/// One rule set per process: `rules()` builds it on first use from the `V3_RULES` setting (a JSON file path, or
/// inline JSON starting with `{`; missing keys keep the defaults below = the simulator rules) and it never changes
/// afterwards (`set_rules` after first use panics unless the value is the same). Rule comparisons run in separate
/// processes.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    /// line-clear delay: after a clearing lock the next piece (and the garbage rise) waits this long
    pub line_clear_ms: u32,
    /// garbage confirms (can rise) this long after the sender's lock
    pub garbage_grace_ms: u32,
    /// time per input (move / rotate / hold / hard drop)
    pub input_ms: u32,
    /// soft drop time per row
    pub soft_row_ms: u32,
    /// chance the hole column changes between two rows of one garbage batch
    pub hole_change: f64,
    /// REN bonus by ren index (0 = first clear); the last entry is used for longer RENs
    pub ren_bonus: Vec<u32>,
    /// attack by lines cleared (index 0..=4), plain clears and full T-spins
    pub attack_plain: [u32; 5],
    pub attack_tspin: [u32; 5],
    /// back-to-back bonus
    pub b2b_bonus: u32,
    /// perfect clear attack (replaces the normal attack; no REN / B2B bonus)
    pub pc_attack: u32,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules { line_clear_ms: 650, garbage_grace_ms: 950, input_ms: 50, soft_row_ms: 50, hole_change: 0.3,
                ren_bonus: vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4, 5],
                attack_plain: [0, 0, 1, 2, 4], attack_tspin: [0, 2, 4, 6, 6], b2b_bonus: 1, pc_attack: 10 }
    }
}

impl Rules {
    /// REN bonus for ren index `ren` (>= 0), saturating at the last entry.
    #[inline]
    pub fn ren_bonus_at(&self, ren: usize) -> u32 { self.ren_bonus[ren.min(self.ren_bonus.len() - 1)] }
    /// Highest ren index with its own bonus entry (search states cap the ren counter here).
    #[inline]
    pub fn ren_cap(&self) -> usize { self.ren_bonus.len() - 1 }

    /// Parse a flat JSON object of numbers / number arrays; missing keys keep the defaults, unknown keys are errors.
    pub fn from_json(s: &str) -> Result<Rules, String> {
        let mut r = Rules::default();
        for (k, v) in parse_flat_json(s)? {
            let one = |v: &[f64]| -> Result<f64, String> { if v.len() == 1 { Ok(v[0]) } else { Err(format!("{k}: expected a number")) } };
            let int = |x: f64| -> Result<u32, String> { if x >= 0.0 && x.fract() == 0.0 && x <= u32::MAX as f64 { Ok(x as u32) } else { Err(format!("{k}: {x} is not a non-negative integer")) } };
            let arr5 = |v: &[f64]| -> Result<[u32; 5], String> {
                if v.len() != 5 { return Err(format!("{k}: expected 5 numbers")); }
                let mut a = [0u32; 5]; for i in 0..5 { a[i] = int(v[i])?; } Ok(a)
            };
            match k.as_str() {
                "line_clear_ms" => {
                    let x = int(one(&v)?)?;
                    if x == 0 { return Err("line_clear_ms: must be > 0".into()); }
                    r.line_clear_ms = x;
                }
                "garbage_grace_ms" => {
                    let x = int(one(&v)?)?;
                    if x == 0 { return Err("garbage_grace_ms: must be > 0".into()); }
                    r.garbage_grace_ms = x;
                }
                "input_ms" => {
                    let x = int(one(&v)?)?;
                    if x == 0 { return Err("input_ms: must be > 0".into()); }
                    r.input_ms = x;
                }
                "soft_row_ms" => r.soft_row_ms = int(one(&v)?)?,
                "hole_change" => { let x = one(&v)?; if !(0.0..=1.0).contains(&x) { return Err(format!("hole_change: {x} not in 0..1")); } r.hole_change = x }
                "ren_bonus" => { if v.is_empty() { return Err("ren_bonus: empty".into()); } r.ren_bonus = v.iter().map(|&x| int(x)).collect::<Result<_, _>>()? }
                "attack_plain" => r.attack_plain = arr5(&v)?,
                "attack_tspin" => r.attack_tspin = arr5(&v)?,
                "b2b_bonus" => r.b2b_bonus = int(one(&v)?)?,
                "pc_attack" => r.pc_attack = int(one(&v)?)?,
                _ => return Err(format!("unknown rules key {k}")),
            }
        }
        Ok(r)
    }

    pub fn to_json(&self) -> String {
        let a = |v: &[u32]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ");
        format!("{{\"line_clear_ms\": {}, \"garbage_grace_ms\": {}, \"input_ms\": {}, \"soft_row_ms\": {}, \"hole_change\": {}, \"ren_bonus\": [{}], \"attack_plain\": [{}], \"attack_tspin\": [{}], \"b2b_bonus\": {}, \"pc_attack\": {}}}",
                self.line_clear_ms, self.garbage_grace_ms, self.input_ms, self.soft_row_ms, self.hole_change,
                a(&self.ren_bonus), a(&self.attack_plain), a(&self.attack_tspin), self.b2b_bonus, self.pc_attack)
    }
}

/// `{"k": 1, "a": [1, 2]}` -> [(k, [1]), (a, [1, 2])]. Enough for the rules file (no nesting, no strings as values).
fn parse_flat_json(s: &str) -> Result<Vec<(String, Vec<f64>)>, String> {
    let b = s.trim();
    let b = b.strip_prefix('{').and_then(|x| x.strip_suffix('}')).ok_or("rules: expected a JSON object")?;
    let mut out = Vec::new();
    let mut rest = b.trim();
    while !rest.is_empty() {
        let r = rest.strip_prefix('"').ok_or_else(|| format!("rules: expected a key at {rest:.20}"))?;
        let e = r.find('"').ok_or("rules: unterminated key")?;
        let key = r[..e].to_string();
        let r = r[e + 1..].trim_start().strip_prefix(':').ok_or_else(|| format!("rules: expected ':' after {key}"))?.trim_start();
        let (vals, r) = if let Some(r) = r.strip_prefix('[') {
            let e = r.find(']').ok_or("rules: unterminated array")?;
            let v = r[..e].split(',').map(str::trim).filter(|x| !x.is_empty())
                .map(|x| x.parse::<f64>().map_err(|_| format!("rules: {key}: bad number {x}"))).collect::<Result<Vec<_>, _>>()?;
            (v, &r[e + 1..])
        } else {
            let e = r.find(',').unwrap_or(r.len());
            let x = r[..e].trim();
            (vec![x.parse::<f64>().map_err(|_| format!("rules: {key}: bad number {x}"))?], &r[e..])
        };
        out.push((key, vals));
        let r = r.trim_start();
        rest = match r.strip_prefix(',') { Some(x) => x.trim_start(), None if r.is_empty() => r, None => return Err(format!("rules: expected ',' at {r:.20}")) };
    }
    Ok(out)
}

static RULES: std::sync::OnceLock<Rules> = std::sync::OnceLock::new();

/// The process's rule set (see `Rules`).
#[inline]
pub fn rules() -> &'static Rules {
    RULES.get_or_init(|| match crate::cfg::var("V3_RULES") {
        Ok(v) if !v.trim().is_empty() => {
            let txt = if v.trim_start().starts_with('{') { v } else { std::fs::read_to_string(&v).unwrap_or_else(|e| panic!("V3_RULES {v}: {e}")) };
            Rules::from_json(&txt).unwrap_or_else(|e| panic!("V3_RULES: {e}"))
        }
        _ => Rules::default(),
    })
}

/// True once the rule set is fixed (first use or `set_rules`); a later `V3_RULES` setting has no effect.
pub fn rules_in_use() -> bool { RULES.get().is_some() }

/// Fix the rule set before first use. Panics if a different rule set is already in use.
pub fn set_rules(r: Rules) {
    if r.line_clear_ms == 0 { panic!("set_rules: line_clear_ms must be > 0"); }
    if r.garbage_grace_ms == 0 { panic!("set_rules: garbage_grace_ms must be > 0"); }
    if r.input_ms == 0 { panic!("set_rules: input_ms must be > 0"); }
    if let Err(r) = RULES.set(r) { assert!(rules() == &r, "rules already in use; one rule set per process"); }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClearInfo { pub lines: u32, pub attack: u32, pub pc: bool, pub b2b_bonus: bool }

/// Apply a lock result to (b2b, ren). `board_after` is the board after clearing.
/// ren is -1 when no combo is running (simulator convention).
pub fn score_lock(lines: u32, spin: Spin, board_after: &Board, b2b: &mut bool, ren: &mut i32) -> ClearInfo {
    if lines == 0 {
        *ren = -1;
        if spin != Spin::None { *b2b = false; }
        return ClearInfo::default();
    }
    *ren += 1;
    let pc = board_after.is_empty();
    let r = rules();
    if pc {
        *b2b = lines == 4 || spin != Spin::None;
        return ClearInfo { lines, attack: r.pc_attack, pc: true, b2b_bonus: false };
    }
    let mut attack = match spin {
        Spin::Full => r.attack_tspin[lines as usize],
        _ => r.attack_plain[lines as usize],
    };
    let eligible = lines == 4 || spin != Spin::None;
    let mut bonus = false;
    if eligible {
        if *b2b { attack += r.b2b_bonus; bonus = true; }
        *b2b = true;
    } else {
        *b2b = false;
    }
    attack += r.ren_bonus_at(*ren as usize);
    ClearInfo { lines, attack, pc: false, b2b_bonus: bonus }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_json_roundtrip() {
        let d = Rules::default();
        assert_eq!(Rules::from_json(&d.to_json()).unwrap(), d);
        assert_eq!(Rules::from_json("{}").unwrap(), d);
        let r = Rules::from_json(r#"{ "line_clear_ms": 600, "ren_bonus": [0, 1, 2], "attack_tspin": [0,2,4,6,8] }"#).unwrap();
        assert_eq!(r.line_clear_ms, 600);
        assert_eq!(r.ren_bonus_at(10), 2);
        assert_eq!(r.attack_tspin[4], 8);
        assert_eq!(r.input_ms, 50);
        assert!(Rules::from_json(r#"{"nope": 1}"#).is_err());
        assert!(Rules::from_json(r#"{"input_ms": -1}"#).is_err());
        assert!(Rules::from_json(r#"{"attack_plain": [1,2]}"#).is_err());
    }
    #[test]
    fn rejects_zero_timing_rules_in_json() {
        for (key, json) in [
            ("line_clear_ms", r#"{"line_clear_ms": 0}"#),
            ("garbage_grace_ms", r#"{"garbage_grace_ms": 0}"#),
            ("input_ms", r#"{"input_ms": 0}"#),
        ] {
            let e = Rules::from_json(json).expect_err("zero must be rejected");
            assert!(e.contains(key) && e.contains("> 0"), "{key}: unexpected error {e:?}");
            // positive values are still accepted
            let ok = json.replace(": 0", ": 1");
            assert!(Rules::from_json(&ok).is_ok(), "{key}: {ok}");
        }
    }

    #[test]
    fn set_rules_rejects_zero_timing_rules() {
        let check = |key: &str, f: fn(&mut Rules)| {
            let mut r = Rules::default();
            f(&mut r);
            let msg = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| set_rules(r)))
                .expect_err("set_rules with a zero timing rule must panic");
            let s = if let Some(s) = msg.downcast_ref::<&str>() { (*s).to_string() }
                    else if let Some(s) = msg.downcast_ref::<String>() { s.clone() }
                    else { String::new() };
            assert!(s.contains(key) && s.contains("> 0"), "{key}: unexpected panic message {s:?}");
        };
        check("line_clear_ms", |r| r.line_clear_ms = 0);
        check("garbage_grace_ms", |r| r.garbage_grace_ms = 0);
        check("input_ms", |r| r.input_ms = 0);
    }

    #[test]
    fn ren_and_b2b() {
        let b = Board::from_strings(&["#........."]);
        let (mut b2b, mut ren) = (false, -1);
        assert_eq!(score_lock(4, Spin::None, &b, &mut b2b, &mut ren).attack, 4);
        assert_eq!(score_lock(4, Spin::None, &b, &mut b2b, &mut ren).attack, 4 + 1 + 0); // ren 1 -> bonus 0
        assert_eq!(score_lock(1, Spin::None, &b, &mut b2b, &mut ren).attack, 0 + 1); // ren 2 -> 1
        assert!(!b2b);
        assert_eq!(score_lock(2, Spin::Full, &b, &mut b2b, &mut ren).attack, 4 + 1); // ren 3 -> 1
        assert_eq!(score_lock(0, Spin::None, &b, &mut b2b, &mut ren).attack, 0);
        assert_eq!(ren, -1);
    }
}

/// Lock out (PPT): every cell of the locked piece is at row 21 or above (y >= 20, rows counted from 0).
pub fn lock_out(pl: &crate::board::Placement) -> bool {
    crate::piece::CELLS.get(pl.piece, pl.rot).iter().all(|&(_, dy)| pl.y as i32 + dy as i32 >= 20)
}
