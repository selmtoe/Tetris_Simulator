// Ported from sfinder-cpp (https://github.com/knewjade/sfinder-cpp)
// Copyright (c) 2019 knewjade
// MIT License, see LICENSE-sfinder-cpp in this crate.
//
// Piece / block / SRS offset tables.  This mirrors core/piece.cpp exactly so
// that pivot coordinates, rotation point order and kick tables are bit-for-bit
// compatible with the original.

pub const FIELD_WIDTH: i32 = 10;
pub const MAX_FIELD_HEIGHT: i32 = 24;
pub const VALID_BOARD_RANGE: u64 = 0x0fff_ffff_ffff_ffff;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offset {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Transform {
    pub offset: Offset,
    pub to_rotate: u8,
}

const fn pt(x: i32, y: i32) -> Point {
    Point { x, y }
}

const fn off(x: i32, y: i32) -> Offset {
    Offset { x, y }
}

const fn tr(x: i32, y: i32, to: u8) -> Transform {
    Transform {
        offset: Offset { x, y },
        to_rotate: to,
    }
}

const T_TRANSFORMS: [Transform; 4] = [
    tr(0, 0, 0),
    tr(0, 0, 1),
    tr(0, 0, 2),
    tr(0, 0, 3),
];
const I_TRANSFORMS: [Transform; 4] = [
    tr(0, 0, 0),
    tr(0, -1, 3),
    tr(-1, 0, 0),
    tr(0, 0, 3),
];
const S_TRANSFORMS: [Transform; 4] = [
    tr(0, 0, 0),
    tr(1, 0, 3),
    tr(0, -1, 0),
    tr(0, 0, 3),
];
const Z_TRANSFORMS: [Transform; 4] = [
    tr(0, 0, 0),
    tr(0, 0, 1),
    tr(0, -1, 0),
    tr(-1, 0, 1),
];
const O_TRANSFORMS: [Transform; 4] = [
    tr(0, 0, 0),
    tr(0, -1, 0),
    tr(-1, -1, 0),
    tr(-1, 0, 0),
];

#[derive(Clone, Copy)]
pub struct Blocks {
    pub rotate_type: u8,
    pub points: [Point; 4],
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub width: i32,
    pub height: i32,
    /// Left aligned occupancy mask, relative to (minX, minY).
    pub mask_left: u64,
    /// Fast path: mask_low[left_x][lower_y] for 6-row boards.
    pub masks_low: [[u64; 6]; 10],
    /// Full C++ harddrop colliders, left aligned, indexed by lowerY 0..23.
    pub harddrop: [[u64; 4]; 24],
}

impl Blocks {
    #[inline]
    pub fn mask_low(&self, left_x: i32, lower_y: i32) -> u64 {
        self.masks_low[left_x as usize][lower_y as usize]
    }
}

pub struct Piece {
    pub piece_type: u8,
    pub blocks: [Blocks; 4],
    pub right_offsets: [Offset; 20],
    pub left_offsets: [Offset; 20],
    pub offsets_size: usize,
    pub transforms: [Transform; 4],
    pub unique_rotate_bit: u32,
    pub same_shape_rotates: [u32; 4],
}

pub struct Tables {
    pub pieces: [Piece; 7],
}

fn get_x_mask(x: i32, y: i32) -> u64 {
    1u64 << (x + y * FIELD_WIDTH)
}

fn rotate_right(points: [Point; 4]) -> [Point; 4] {
    [
        pt(points[0].y, -points[0].x),
        pt(points[1].y, -points[1].x),
        pt(points[2].y, -points[2].x),
        pt(points[3].y, -points[3].x),
    ]
}

fn rotate_left(points: [Point; 4]) -> [Point; 4] {
    [
        pt(-points[0].y, points[0].x),
        pt(-points[1].y, points[1].x),
        pt(-points[2].y, points[2].x),
        pt(-points[3].y, points[3].x),
    ]
}

fn rotate_reverse(points: [Point; 4]) -> [Point; 4] {
    [
        pt(-points[0].x, -points[0].y),
        pt(-points[1].x, -points[1].y),
        pt(-points[2].x, -points[2].y),
        pt(-points[3].x, -points[3].y),
    ]
}

fn merge_collider(
    prev: [u64; 4],
    mask: u64,
    height: i32,
    lower_y: i32,
) -> [u64; 4] {
    let mut collider = prev;
    let index = (lower_y / 6) as usize;
    let local_y = lower_y - 6 * index as i32;
    if 6 < local_y + height {
        collider[index] |= (mask << (local_y * FIELD_WIDTH)) & VALID_BOARD_RANGE;
        collider[index + 1] |= mask >> ((6 - local_y) * FIELD_WIDTH);
    } else {
        collider[index] |= mask << (local_y * FIELD_WIDTH);
    }
    collider
}

fn build_blocks(rotate_type: u8, points: [Point; 4]) -> Blocks {
    let mut min_x = points[0].x;
    let mut max_x = points[0].x;
    let mut min_y = points[0].y;
    let mut max_y = points[0].y;
    for p in points.iter().skip(1) {
        if p.x < min_x {
            min_x = p.x;
        }
        if p.x > max_x {
            max_x = p.x;
        }
        if p.y < min_y {
            min_y = p.y;
        }
        if p.y > max_y {
            max_y = p.y;
        }
    }

    let mut mask = 0u64;
    for p in points.iter() {
        mask |= get_x_mask(p.x - min_x, p.y - min_y);
    }

    let height = max_y - min_y + 1;
    let max = MAX_FIELD_HEIGHT - height;
    let mut harddrop = [[0u64; 4]; 24];
    harddrop[max as usize] = merge_collider([0u64; 4], mask, height, max);
    for index in (0..max).rev() {
        harddrop[index as usize] = merge_collider(harddrop[(index + 1) as usize], mask, height, index);
    }

    let mut masks_low = [[0u64; 6]; 10];
    for left_x in 0..10 {
        for lower_y in 0..6 {
            let shift = lower_y * FIELD_WIDTH + left_x;
            masks_low[left_x as usize][lower_y as usize] =
                (mask << shift) & VALID_BOARD_RANGE;
        }
    }

    Blocks {
        rotate_type,
        points,
        min_x,
        max_x,
        min_y,
        max_y,
        width: max_x - min_x + 1,
        height,
        mask_left: mask,
        masks_low,
        harddrop,
    }
}

fn make_piece(
    piece_type: u8,
    points: [Point; 4],
    offsets: [[Offset; 5]; 4],
    offsets_size: usize,
    transforms: [Transform; 4],
) -> Piece {
    let spawn = build_blocks(0, points);
    let right = build_blocks(1, rotate_right(points));
    let reverse = build_blocks(2, rotate_reverse(points));
    let left = build_blocks(3, rotate_left(points));

    let mut right_offsets = [Offset::default(); 20];
    let mut left_offsets = [Offset::default(); 20];
    for rotate in 0..4usize {
        let from = offsets[rotate];
        let to_right = offsets[(rotate + 1) % 4];
        let to_left = offsets[(rotate + 3) % 4];
        for index in 0..5usize {
            if index < offsets_size {
                right_offsets[rotate * 5 + index] = Offset {
                    x: from[index].x - to_right[index].x,
                    y: from[index].y - to_right[index].y,
                };
                left_offsets[rotate * 5 + index] = Offset {
                    x: from[index].x - to_left[index].x,
                    y: from[index].y - to_left[index].y,
                };
            } else {
                right_offsets[rotate * 5 + index] = Offset::default();
                left_offsets[rotate * 5 + index] = Offset::default();
            }
        }
    }

    let mut unique_rotate = 0u32;
    for t in transforms.iter() {
        unique_rotate |= 1u32 << t.to_rotate;
    }

    let mut same_shape_rotates = [0u32; 4];
    for rotate in 0..4usize {
        let mut same = 0u32;
        for target in 0..4usize {
            if rotate as u8 == transforms[target].to_rotate {
                same |= 1u32 << target;
            }
        }
        same_shape_rotates[rotate] = same;
    }
    for rotate in 0..4usize {
        let after = transforms[rotate].to_rotate as usize;
        if rotate != after {
            same_shape_rotates[rotate] = same_shape_rotates[after];
        }
    }

    Piece {
        piece_type,
        blocks: [spawn, right, reverse, left],
        right_offsets,
        left_offsets,
        offsets_size,
        transforms,
        unique_rotate_bit: unique_rotate,
        same_shape_rotates,
    }
}

const OTHER_OFFSETS: [[Offset; 5]; 4] = [
    [off(0, 0), off(0, 0), off(0, 0), off(0, 0), off(0, 0)],
    [off(0, 0), off(1, 0), off(1, -1), off(0, 2), off(1, 2)],
    [off(0, 0), off(0, 0), off(0, 0), off(0, 0), off(0, 0)],
    [off(0, 0), off(-1, 0), off(-1, -1), off(0, 2), off(-1, 2)],
];

const I_OFFSETS: [[Offset; 5]; 4] = [
    [off(0, 0), off(-1, 0), off(2, 0), off(-1, 0), off(2, 0)],
    [off(-1, 0), off(0, 0), off(0, 0), off(0, 1), off(0, -2)],
    [off(-1, 1), off(1, 1), off(-2, 1), off(1, 0), off(-2, 0)],
    [off(0, 1), off(0, 1), off(0, 1), off(0, -1), off(0, 2)],
];

const O_OFFSETS: [[Offset; 5]; 4] = [
    [off(0, 0), off(0, 0), off(0, 0), off(0, 0), off(0, 0)],
    [off(0, -1), off(0, 0), off(0, 0), off(0, 0), off(0, 0)],
    [off(-1, -1), off(0, 0), off(0, 0), off(0, 0), off(0, 0)],
    [off(-1, 0), off(0, 0), off(0, 0), off(0, 0), off(0, 0)],
];

impl Tables {
    pub fn create() -> Tables {
        let t = make_piece(
            0,
            [pt(0, 0), pt(-1, 0), pt(1, 0), pt(0, 1)],
            OTHER_OFFSETS,
            5,
            T_TRANSFORMS,
        );
        let i = make_piece(
            1,
            [pt(0, 0), pt(-1, 0), pt(1, 0), pt(2, 0)],
            I_OFFSETS,
            5,
            I_TRANSFORMS,
        );
        let l = make_piece(
            2,
            [pt(0, 0), pt(-1, 0), pt(1, 0), pt(1, 1)],
            OTHER_OFFSETS,
            5,
            T_TRANSFORMS,
        );
        let j = make_piece(
            3,
            [pt(0, 0), pt(-1, 0), pt(1, 0), pt(-1, 1)],
            OTHER_OFFSETS,
            5,
            T_TRANSFORMS,
        );
        let s = make_piece(
            4,
            [pt(0, 0), pt(-1, 0), pt(0, 1), pt(1, 1)],
            OTHER_OFFSETS,
            5,
            S_TRANSFORMS,
        );
        let z = make_piece(
            5,
            [pt(0, 0), pt(1, 0), pt(0, 1), pt(-1, 1)],
            OTHER_OFFSETS,
            5,
            Z_TRANSFORMS,
        );
        let o = make_piece(
            6,
            [pt(0, 0), pt(1, 0), pt(0, 1), pt(1, 1)],
            O_OFFSETS,
            1,
            O_TRANSFORMS,
        );
        Tables {
            pieces: [t, i, l, j, s, z, o],
        }
    }

    #[inline]
    pub fn blocks(&self, piece: usize, rotation: u8) -> &Blocks {
        &self.pieces[piece].blocks[rotation as usize]
    }
}
