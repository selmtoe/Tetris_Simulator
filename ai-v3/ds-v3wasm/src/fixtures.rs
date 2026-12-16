//! Fixed positions shared by the native tests and the `gen_positions` tool.
//!
//! Position 1 is the empty board. Positions 2 and 3 are real decisions taken from
//! `../replays/ren3/g50064.json` (a tuned switch-bot game): position 2 is a stacking decision,
//! position 3 is a REN decision with incoming garbage and a populated opponent board.
//! The replay boards are already in v3core's orientation (row 0 = bottom).

use crate::{SnapPlayer, Snapshot};
use v3core::piece::Piece;

pub struct Fixture {
    pub name: &'static str,
    pub snapshot: Snapshot,
}

fn p(c: char) -> Piece {
    Piece::from_char(c).expect("fixture piece")
}

fn queue(chars: &str) -> Vec<Piece> {
    chars.chars().map(p).collect()
}

fn rows(r: &[u16]) -> [u16; 40] {
    let mut out = [0u16; 40];
    out[..r.len()].copy_from_slice(r);
    out
}

fn player(
    board: &[u16],
    current: char,
    next: &str,
    hold: Option<char>,
    ren: i32,
    b2b: bool,
    incoming: u32,
    pieces: u32,
) -> SnapPlayer {
    SnapPlayer {
        rows: rows(board),
        current: Some(p(current)),
        queue: queue(next),
        hold: hold.map(p),
        can_hold: true,
        b2b,
        ren,
        incoming,
        pieces,
        avg_piece_ms: 250,
        gmask: 0,
        ready_at: u32::MAX,
        last_lock: u32::MAX,
        packets: Vec::new(),
    }
}

pub fn all() -> Vec<Fixture> {
    vec![
        Fixture {
            name: "empty",
            snapshot: Snapshot {
                me: player(&[], 'T', "ILJSZ", None, -1, false, 0, 0),
                opp: None,
                now: 0,
                seed: 0x1111,
            },
        },
        Fixture {
            name: "stack-midgame",
            snapshot: Snapshot {
                me: player(
                    &[
                        903, 903, 903, 903, 903, 903, 903, 903, 903, 903, 903, 899, 897, 896, 768,
                        768, 768,
                    ],
                    'S',
                    "ZJTLI",
                    Some('Z'),
                    -1,
                    false,
                    4,
                    40,
                ),
                opp: Some(SnapPlayer {
                    rows: rows(&[511, 511, 511, 511, 463, 399, 7]),
                    current: Some(p('I')),
                    queue: vec![],
                    hold: None,
                    can_hold: false,
                    b2b: false,
                    ren: 0,
                    incoming: 0,
                    pieces: 40,
                    avg_piece_ms: 250,
        gmask: 0,
        ..SnapPlayer::default()
                }),
                now: 5500,
                seed: 0x2222,
            },
        },
        Fixture {
            name: "ren-midgame",
            snapshot: Snapshot {
                me: player(
                    &[
                        511, 1019, 959, 959, 959, 959, 1007, 1007, 991, 927, 911, 903, 903, 899,
                        771, 770, 768,
                    ],
                    'Z',
                    "SJZOI",
                    Some('T'),
                    3,
                    false,
                    5,
                    41,
                ),
                opp: Some(SnapPlayer {
                    rows: rows(&[1015, 1022, 511, 304]),
                    current: Some(p('I')),
                    queue: vec![],
                    hold: None,
                    can_hold: false,
                    b2b: false,
                    ren: 0,
                    incoming: 0,
                    pieces: 41,
                    avg_piece_ms: 250,
        gmask: 0,
        ..SnapPlayer::default()
                }),
                now: 11800,
                seed: 0x3333,
            },
        },
    ]
}
