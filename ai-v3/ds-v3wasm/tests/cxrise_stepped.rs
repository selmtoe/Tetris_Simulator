//! Rise mode (`cxrise=1`, garbage rising inside the Normal search) on the browser's timed path: the Normal
//! decision may now speculate (adversarial review 2 #7: it never did with any cx setting), and a speculation run
//! to the node target gives exactly the blocking `v3_analyze` move. Own test binary: it changes the process-wide
//! settings (V3_ME_EXTRA).
use v3::*;

fn hex(s: &str) -> Vec<u8> { (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect() }

fn mv(o: &V3Move) -> String { format!("{:?}", (o.hold, o.piece, o.rotation, o.tspin, o.x, o.y)) }

#[test]
fn rise_mode_speculates_and_matches_blocking() {
    v3::install_settings();
    v3core::cfg::set("V3_PRED_THR_RE", Some("2"));
    v3core::cfg::set("V3_ME_EXTRA", Some(";cxrise=1"));
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus_120k.txt")).unwrap();
    let (a, b) = (v3_create(30_000, 0x5eed1234), v3_create(30_000, 0x5eed1234));
    let (mut spec_n, mut garbage_spec, mut normal) = (0, 0, 0);
    for line in text.trim().lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        // every other position gets garbage on its way (3 lines, confirming 600 ms from now): the corpus has none
        let mut snap = decode_snapshot(&hex(f[4])).unwrap();
        if f[1].parse::<u32>().unwrap() % 2 == 0 && snap.me.packets.is_empty() {
            snap.me.packets.push((3, snap.now + 600));
            snap.me.incoming += 3;
        }
        let bytes = encode_snapshot(&snap);
        let mode = unsafe { v3_mode(a) };
        let mut ra = V3Move::default();
        let sa = unsafe { v3_analyze(a, bytes.as_ptr(), bytes.len() as u32, &mut ra) };
        let mut rb = V3Move::default();
        let sb = if mode == 0 || mode == 3 {
            normal += 1;
            let mut info = SpecInfo::default();
            if unsafe { v3_spec_begin_timed(b, bytes.as_ptr(), bytes.len() as u32, &mut info) } == 1 {
                spec_n += 1;
                if !snap.me.packets.is_empty() { garbage_spec += 1; }
                while unsafe { v3_spec_step(b, 512) } != 0 {}
                unsafe { v3_spec_finish_now(b, 0, 0.0, &mut rb) }
            } else {
                unsafe { v3_analyze(b, bytes.as_ptr(), bytes.len() as u32, &mut rb) }
            }
        } else {
            unsafe { v3_analyze(b, bytes.as_ptr(), bytes.len() as u32, &mut rb) }
        };
        assert_eq!(sa, sb, "{} {}: status", f[0], f[1]);
        assert_eq!(mv(&ra), mv(&rb), "{} {} (mode {mode}): moves differ", f[0], f[1]);
    }
    println!("normal {normal}, speculated {spec_n}, with garbage waiting {garbage_spec}");
    assert!(spec_n * 2 > normal, "rise mode should speculate most Normal decisions");
    assert!(garbage_spec > 0, "no speculated decision had garbage scheduled");
    unsafe { v3_destroy(a); v3_destroy(b); }
}
