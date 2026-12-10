//! Replay simulator analyze snapshots (one hex-encoded wire snapshot per line, in order) through one
//! V3Bot, as the worker does, and print the switch mode after each decision. Set V3_DUMP=1 for internals.
//! `cargo run --release --example replay_snaps -- snaps.txt`
fn main() {
    let path = std::env::args().nth(1).expect("snaps file");
    let text = std::fs::read_to_string(path).expect("read");
    let mut bot = v3::V3Bot::new(30000, 0x5eed1234);
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() { continue; }
        let bytes: Vec<u8> = (0..line.len()).step_by(2).map(|k| u8::from_str_radix(&line[k..k + 2], 16).unwrap()).collect();
        let snap = v3::decode_snapshot(&bytes).expect("decode");
        let mv = bot.analyze(&snap);
        let mode = unsafe { v3::v3_mode(&bot) };
        println!("#{i} ren {} inc {} -> mode {} move {:?}", snap.me.ren, snap.me.incoming, mode, mv.map(|m| (m.x, m.y, m.rotation, m.hold)));
    }
}
