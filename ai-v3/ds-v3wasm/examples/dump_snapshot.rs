//! Debug helper: write the reference (Rust) snapshot encodings for the fixed positions.
//! `cargo run --example dump_snapshot` -> target/snap_<i>.bin ; `tools/node_check.js --dump`
//! writes target/jsnap_<i>.bin so the JS encoder can be compared byte for byte.

use v3::fixtures;

fn main() {
    v3::install_settings();
    std::fs::create_dir_all("target").ok();
    for (i, fx) in fixtures::all().iter().enumerate() {
        let bytes = v3::encode_snapshot(&fx.snapshot);
        let name = format!("target/snap_{i}.bin");
        std::fs::write(&name, &bytes).expect("write");
        println!("{}: {} bytes -> {name}", fx.name, bytes.len());
    }
}
