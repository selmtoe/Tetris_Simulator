//! Generate `positions.json` for `test.html`: three fixed positions plus the move the native
//! bot (real bench code, theta from its file) picks. The browser test sends the very same
//! snapshot to `v3-worker.js` and checks that the wasm path agrees.
//!
//! Run from this folder:  cargo run --release --example gen_positions > positions.json

use v3::*;
use v3core::game::{Bot, View};

fn rows_json(rows: &[u16; 40]) -> String {
    // The simulator's board is top-down (row 0 = top); v3core rows are bottom-up.
    let v: Vec<String> = (0..40)
        .rev()
        .map(|y| {
            let cells: Vec<String> = (0..10)
                .map(|x| {
                    if rows[y] >> x & 1 == 1 {
                        "1".to_string()
                    } else {
                        "0".to_string()
                    }
                })
                .collect();
            format!("[{}]", cells.join(","))
        })
        .collect();
    format!("[{}]", v.join(","))
}

fn quote(c: Option<v3core::piece::Piece>) -> String {
    match c {
        Some(p) => format!("\"{}\"", p.to_char()),
        None => "null".into(),
    }
}

fn main() {
    install_settings();
    let mut out: Vec<String> = Vec::new();
    for fx in fixtures::all() {
        let snap = &fx.snapshot;
        // Native reference: the real bench code with theta read from its file.
        let (mut native, _info) = bench::switch::make_switch(
            "own30#theta=../runs/tune5/theta_snap_0850.json;ren=20",
            600,
            99,
            None,
            20,
        );
        native.seed_game(snap.seed as u64);
        let seen = initial_seen(&snap.me);
        let (me, opp) = view_for(snap, &seen);
        let mv = native
            .choose(&View {
                me: &me,
                opp: &opp,
                now: snap.now,
            })
            .unwrap_or_else(|| panic!("{}: no native move", fx.name));
        let sim = to_sim(&mv, mv.inputs.max(1) as u32);

        // Cross-check the ABI in the same process; the browser re-checks it through JS.
        let bytes = encode_snapshot(snap);
        let handle = unsafe { v3_create(30_000, snap.seed) };
        let mut abi = V3Move::default();
        let status = unsafe { v3_analyze(handle, bytes.as_ptr(), bytes.len() as u32, &mut abi) };
        unsafe { v3_destroy(handle) };
        assert_eq!(status, 1, "{}: ABI returned no move", fx.name);
        assert_eq!(
            (abi.piece, abi.hold, abi.rotation, abi.x, abi.y),
            (
                sim.piece.to_char() as u8,
                sim.hold as u8,
                sim.rotation,
                sim.x,
                sim.y
            ),
            "{}: native and ABI disagree",
            fx.name
        );

        let queue: Vec<String> = snap.me.queue.iter().map(|&p| quote(Some(p))).collect();
        let opp_json = match &snap.opp {
            None => String::new(),
            Some(o) => {
                let q: Vec<String> = o.queue.iter().map(|&p| quote(Some(p))).collect();
                format!(
                    ",\"opponent\":{{\"board\":{},\"currentPiece\":{},\"nextQueue\":[{}],\"holdPiece\":{},\"canHold\":{},\"isB2B\":{},\"ren\":{},\"incoming\":{},\"pieces\":{},\"averagePieceMs\":{}}}",
                    rows_json(&o.rows),
                    quote(o.current),
                    q.join(","),
                    quote(o.hold),
                    o.can_hold,
                    o.b2b,
                    o.ren,
                    o.incoming,
                    o.pieces,
                    o.avg_piece_ms
                )
            }
        };
        out.push(format!(
            "{{\"name\":\"{}\",\"message\":{{\"type\":\"analyze\",\"board\":{},\"currentPiece\":{},\"nextQueue\":[{}],\"holdPiece\":{},\"canHold\":{},\"isB2B\":{},\"ren\":{},\"incoming\":{},\"pieces\":{},\"averagePieceMs\":{},\"now\":{},\"seed\":{},\"thinkTimeMs\":180,\"nodeLimit\":120000,\"background\":false{}}},\"expected\":{{\"piece\":\"{}\",\"hold\":{},\"rotation\":{},\"x\":{},\"y\":{}}}}}",
            fx.name,
            rows_json(&snap.me.rows),
            quote(snap.me.current),
            queue.join(","),
            quote(snap.me.hold),
            snap.me.can_hold,
            snap.me.b2b,
            snap.me.ren,
            snap.me.incoming,
            snap.me.pieces,
            snap.me.avg_piece_ms,
            snap.now,
            snap.seed,
            opp_json,
            sim.piece.to_char(),
            sim.hold,
            sim.rotation,
            sim.x,
            sim.y
        ));
    }
    println!("[{}]", out.join(",\n"));
}
