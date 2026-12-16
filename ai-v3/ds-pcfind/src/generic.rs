// Ported from sfinder-cpp (https://github.com/knewjade/sfinder-cpp)
// Copyright (c) 2019 knewjade
// MIT License, see LICENSE-sfinder-cpp in this crate.
//
// Generic 24-row (4 x u64) fallback implementation, directly following
// core/field.cpp, core/moves.cpp and finder/perfect.cpp.

use crate::fast::Move;
use crate::tables::{Blocks, Piece, Tables, FIELD_WIDTH, MAX_FIELD_HEIGHT, VALID_BOARD_RANGE};
use crate::OpCore;

const NO: u8 = 0;
const HARDDROP: u8 = 1;
const SOFTDROP: u8 = 2;

const FROM_NONE: u8 = 0;
const FROM_RIGHT: u8 = 1;
const FROM_LEFT: u8 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Field4 {
    pub b: [u64; 4],
}

#[inline]
fn mask_parts(blocks: &Blocks, left_x: i32, local_y: i32) -> (u64, u64) {
    let slide = blocks.mask_left << left_x;
    if 6 < local_y + blocks.height {
        (
            (slide << (local_y * FIELD_WIDTH)) & VALID_BOARD_RANGE,
            slide >> ((6 - local_y) * FIELD_WIDTH),
        )
    } else {
        (slide << (local_y * FIELD_WIDTH), 0)
    }
}

impl Field4 {
    pub fn from_rows(rows_bottom_up: &[u16]) -> Field4 {
        let mut field = Field4::default();
        for (y, &row) in rows_bottom_up.iter().enumerate() {
            for x in 0..FIELD_WIDTH {
                if (row as u32 & (1u32 << x)) != 0 {
                    field.set_block(x, y as i32);
                }
            }
        }
        field
    }

    #[inline]
    fn set_block(&mut self, x: i32, y: i32) {
        let index = (y / 6) as usize;
        self.b[index] |= 1u64 << (x + (y - 6 * index as i32) * FIELD_WIDTH);
    }

    #[inline]
    fn is_empty(&self, x: i32, y: i32) -> bool {
        let index = (y / 6) as usize;
        let bit = 1u64 << (x + (y - 6 * index as i32) * FIELD_WIDTH);
        (self.b[index] & bit) == 0
    }

    #[inline]
    fn put(&mut self, blocks: &Blocks, x: i32, y: i32) {
        self.put_at_mask_index(blocks, x + blocks.min_x, y + blocks.min_y);
    }

    #[inline]
    fn put_at_mask_index(&mut self, blocks: &Blocks, left_x: i32, lower_y: i32) {
        let index = (lower_y / 6) as usize;
        let local_y = lower_y - 6 * index as i32;
        let (low, high) = mask_parts(blocks, left_x, local_y);
        self.b[index] |= low;
        if index <= 2 {
            self.b[index + 1] |= high;
        }
    }

    #[inline]
    fn can_put(&self, blocks: &Blocks, x: i32, y: i32) -> bool {
        self.can_put_at_mask_index(blocks, x + blocks.min_x, y + blocks.min_y)
    }

    #[inline]
    fn can_put_at_mask_index(&self, blocks: &Blocks, left_x: i32, lower_y: i32) -> bool {
        debug_assert!(left_x >= 0 && left_x <= FIELD_WIDTH - blocks.width);
        debug_assert!(lower_y >= 0 && lower_y < MAX_FIELD_HEIGHT);
        if lower_y >= MAX_FIELD_HEIGHT {
            return true;
        }
        let index = (lower_y / 6) as usize;
        let local_y = lower_y - 6 * index as i32;
        let (low, high) = mask_parts(blocks, left_x, local_y);
        if index <= 2 {
            (self.b[index] & low) == 0 && (self.b[index + 1] & high) == 0
        } else {
            (self.b[index] & low) == 0
        }
    }

    #[inline]
    fn is_on_ground(&self, blocks: &Blocks, x: i32, y: i32) -> bool {
        y <= -blocks.min_y || !self.can_put(blocks, x, y - 1)
    }

    #[inline]
    fn can_reach_on_harddrop(&self, blocks: &Blocks, x: i32, y: i32) -> bool {
        let left_x = x + blocks.min_x;
        let lower_y = y + blocks.min_y;
        debug_assert!(left_x >= 0 && left_x < FIELD_WIDTH);
        debug_assert!(lower_y >= 0 && lower_y < MAX_FIELD_HEIGHT);
        let col = &blocks.harddrop[lower_y as usize];
        (self.b[0] & (col[0] << left_x)) == 0
            && (self.b[1] & (col[1] << left_x)) == 0
            && (self.b[2] & (col[2] << left_x)) == 0
            && (self.b[3] & (col[3] << left_x)) == 0
    }

    fn clear_line_return_num(&mut self) -> u32 {
        let mut full = [false; 24];
        let mut count = 0u32;
        for y in 0..24i32 {
            let mut is_full = true;
            for x in 0..FIELD_WIDTH {
                if self.is_empty(x, y) {
                    is_full = false;
                    break;
                }
            }
            if is_full {
                full[y as usize] = true;
                count += 1;
            }
        }
        if count == 0 {
            return 0;
        }
        let mut new_field = Field4::default();
        let mut dst = 0i32;
        for y in 0..24i32 {
            if full[y as usize] {
                continue;
            }
            for x in 0..FIELD_WIDTH {
                if !self.is_empty(x, y) {
                    new_field.set_block(x, dst);
                }
            }
            dst += 1;
        }
        *self = new_field;
        count
    }

    #[inline]
    fn get_block_on_x(&self, x: i32, max_y: i32) -> i32 {
        let mut count = 0;
        for y in 0..max_y {
            if !self.is_empty(x, y) {
                count += 1;
            }
        }
        count
    }

    #[inline]
    fn is_wall_between(&self, x: i32, max_y: i32) -> bool {
        if max_y == 0 {
            return true;
        }
        for y in 0..max_y {
            if self.is_empty(x, y) && self.is_empty(x - 1, y) {
                return false;
            }
        }
        true
    }

    #[inline]
    pub(crate) fn is_empty_field(&self) -> bool {
        self.b[0] == 0 && self.b[1] == 0 && self.b[2] == 0 && self.b[3] == 0
    }
}

#[inline]
fn validate(field: &Field4, max_line: i32) -> bool {
    let mut sum = max_line - field.get_block_on_x(0, max_line);
    for x in 1..FIELD_WIDTH {
        let empty_in_column = max_line - field.get_block_on_x(x, max_line);
        if field.is_wall_between(x, max_line) {
            if sum % 4 != 0 {
                return false;
            }
            sum = empty_in_column;
        } else {
            sum += empty_in_column;
        }
    }
    sum % 4 == 0
}

#[derive(Clone, Copy, Default)]
struct Cache4 {
    visited: [u64; 16],
    found: [u64; 16],
    pushed: [u64; 16],
}

#[inline(always)]
fn cache_pos(x: i32, y: i32, rot: u8) -> (usize, u64) {
    let index = y / 6;
    let local_y = y - 6 * index;
    let board_index = rot as usize * 4 + index as usize;
    (board_index, 1u64 << (x + local_y * FIELD_WIDTH))
}

impl Cache4 {
    #[inline]
    fn clear(&mut self) {
        self.visited = [0; 16];
        self.found = [0; 16];
        self.pushed = [0; 16];
    }

    #[inline]
    fn reset_trail(&mut self) {
        self.visited = [0; 16];
    }

    #[inline]
    fn is_visit(&self, x: i32, y: i32, rot: u8) -> bool {
        let (i, m) = cache_pos(x, y, rot);
        (self.visited[i] & m) != 0
    }

    #[inline]
    fn visit(&mut self, x: i32, y: i32, rot: u8) {
        let (i, m) = cache_pos(x, y, rot);
        self.visited[i] |= m;
    }

    #[inline]
    fn found(&mut self, x: i32, y: i32, rot: u8) {
        let (i, m) = cache_pos(x, y, rot);
        self.found[i] |= m;
    }

    #[inline]
    fn is_found(&self, x: i32, y: i32, rot: u8) -> bool {
        let (i, m) = cache_pos(x, y, rot);
        (self.found[i] & m) != 0
    }

    #[inline]
    fn push(&mut self, x: i32, y: i32, rot: u8) {
        let (i, m) = cache_pos(x, y, rot);
        self.pushed[i] |= m;
    }

    #[inline]
    fn is_pushed(&self, x: i32, y: i32, rot: u8) -> bool {
        let (i, m) = cache_pos(x, y, rot);
        (self.pushed[i] & m) != 0
    }
}

struct GenericSearch<'a> {
    tables: &'a Tables,
    cache: Cache4,
    field: Field4,
    appear_y: i32,
}

impl<'a> GenericSearch<'a> {
    #[inline]
    fn new(tables: &'a Tables, field: Field4, appear_y: i32) -> Self {
        GenericSearch {
            tables,
            cache: Cache4::default(),
            field,
            appear_y,
        }
    }

    fn search_moves(
        &mut self,
        moves: &mut Vec<Move>,
        piece_idx: usize,
        valid_height: i32,
    ) {
        self.appear_y = valid_height;
        self.cache.clear();

        let tables: &'a Tables = self.tables;
        let piece = &tables.pieces[piece_idx];

        for rotate in 0..4usize {
            let blocks = &piece.blocks[rotate];
            let max_x = FIELD_WIDTH - blocks.max_x;
            let min_y = -blocks.min_y;
            for x in -blocks.min_x..max_x {
                let mut y = valid_height - blocks.max_y - 1;
                while y >= min_y {
                    let field = self.field;
                    if field.can_put(blocks, x, y) && field.is_on_ground(blocks, x, y) {
                        let result = self.check(piece, blocks, x, y, FROM_NONE, true);
                        if result != NO {
                            self.cache.found(x, y, rotate as u8);
                            let transform = piece.transforms[rotate];
                            let new_rotate = transform.to_rotate;
                            let new_x = x + transform.offset.x;
                            let new_y = y + transform.offset.y;
                            if !self.cache.is_pushed(new_x, new_y, new_rotate) {
                                self.cache.push(new_x, new_y, new_rotate);
                                moves.push(Move {
                                    rot: new_rotate,
                                    x: new_x,
                                    y: new_y,
                                });
                            }
                        }
                        self.cache.reset_trail();
                    }
                    y -= 1;
                }
            }
        }
    }

    fn srs_right(
        &self,
        piece: &'a Piece,
        from_rotate: u8,
        to_blocks: &'a Blocks,
        from_x: i32,
        from_y: i32,
    ) -> i32 {
        let from_left_x = from_x + to_blocks.min_x;
        let from_lower_y = from_y + to_blocks.min_y;
        let head = from_rotate as usize * 5;
        let width = FIELD_WIDTH - to_blocks.width;
        for index in head..head + piece.offsets_size {
            let offset = piece.right_offsets[index];
            let to_x = from_left_x + offset.x;
            let to_y = from_lower_y + offset.y;
            if to_x >= 0
                && to_x <= width
                && to_y >= 0
                && self.field.can_put_at_mask_index(to_blocks, to_x, to_y)
            {
                return index as i32;
            }
        }
        -1
    }

    fn srs_left(
        &self,
        piece: &'a Piece,
        from_rotate: u8,
        to_blocks: &'a Blocks,
        from_x: i32,
        from_y: i32,
    ) -> i32 {
        let from_left_x = from_x + to_blocks.min_x;
        let from_lower_y = from_y + to_blocks.min_y;
        let head = from_rotate as usize * 5;
        let width = FIELD_WIDTH - to_blocks.width;
        for index in head..head + piece.offsets_size {
            let offset = piece.left_offsets[index];
            let to_x = from_left_x + offset.x;
            let to_y = from_lower_y + offset.y;
            if to_x >= 0
                && to_x <= width
                && to_y >= 0
                && self.field.can_put_at_mask_index(to_blocks, to_x, to_y)
            {
                return index as i32;
            }
        }
        -1
    }

    fn check_right_rotation(
        &mut self,
        piece: &'a Piece,
        to_blocks: &'a Blocks,
        to_x: i32,
        to_y: i32,
    ) -> u8 {
        let field = self.field;
        let from_rotate = ((to_blocks.rotate_type + 3) % 4) as u8;
        let from_blocks = &piece.blocks[from_rotate as usize];
        let to_left_x = to_x + from_blocks.min_x;
        let to_lower_y = to_y + from_blocks.min_y;
        let head = from_rotate as usize * 5;
        let width = FIELD_WIDTH - from_blocks.width;
        for index in head..head + piece.offsets_size {
            let offset = piece.right_offsets[index];
            let from_left_x = to_left_x - offset.x;
            let from_lower_y = to_lower_y - offset.y;
            if from_left_x >= 0
                && from_left_x <= width
                && from_lower_y >= 0
                && field.can_put_at_mask_index(from_blocks, from_left_x, from_lower_y)
            {
                let from_x = to_x - offset.x;
                let from_y = to_y - offset.y;
                let srs_result = self.srs_right(piece, from_rotate, to_blocks, from_x, from_y);
                if srs_result == -1 {
                    continue;
                }
                let kicks = piece.right_offsets[srs_result as usize];
                if offset.x == kicks.x && offset.y == kicks.y {
                    let result = self.check(piece, from_blocks, from_x, from_y, FROM_NONE, false);
                    if result != NO {
                        return result;
                    }
                }
            }
        }
        NO
    }

    fn check_left_rotation(
        &mut self,
        piece: &'a Piece,
        to_blocks: &'a Blocks,
        to_x: i32,
        to_y: i32,
    ) -> u8 {
        let field = self.field;
        let from_rotate = ((to_blocks.rotate_type + 1) % 4) as u8;
        let from_blocks = &piece.blocks[from_rotate as usize];
        let to_left_x = to_x + from_blocks.min_x;
        let to_lower_y = to_y + from_blocks.min_y;
        let head = from_rotate as usize * 5;
        let width = FIELD_WIDTH - from_blocks.width;
        for index in head..head + piece.offsets_size {
            let offset = piece.left_offsets[index];
            let from_left_x = to_left_x - offset.x;
            let from_lower_y = to_lower_y - offset.y;
            if from_left_x >= 0
                && from_left_x <= width
                && from_lower_y >= 0
                && field.can_put_at_mask_index(from_blocks, from_left_x, from_lower_y)
            {
                let from_x = to_x - offset.x;
                let from_y = to_y - offset.y;
                let srs_result = self.srs_left(piece, from_rotate, to_blocks, from_x, from_y);
                if srs_result == -1 {
                    continue;
                }
                let kicks = piece.left_offsets[srs_result as usize];
                if offset.x == kicks.x && offset.y == kicks.y {
                    let result = self.check(piece, from_blocks, from_x, from_y, FROM_NONE, false);
                    if result != NO {
                        return result;
                    }
                }
            }
        }
        NO
    }

    fn check(
        &mut self,
        piece: &'a Piece,
        blocks: &'a Blocks,
        x: i32,
        y: i32,
        from: u8,
        is_first_call: bool,
    ) -> u8 {
        let field = self.field;
        if field.can_reach_on_harddrop(blocks, x, y) {
            return if is_first_call { HARDDROP } else { SOFTDROP };
        }

        if self.appear_y <= y {
            return SOFTDROP;
        }

        let rotate = blocks.rotate_type;

        if self.cache.is_visit(x, y, rotate) {
            return if self.cache.is_found(x, y, rotate) {
                SOFTDROP
            } else {
                NO
            };
        }
        self.cache.visit(x, y, rotate);

        let up_y = y + 1;
        if up_y < self.appear_y && field.can_put(blocks, x, up_y) {
            let result = self.check(piece, blocks, x, up_y, FROM_NONE, false);
            if result != NO {
                return result;
            }
        }

        let left_x = x - 1;
        if from != FROM_LEFT
            && -blocks.min_x <= left_x
            && field.can_put(blocks, left_x, y)
        {
            let result = self.check(piece, blocks, left_x, y, FROM_RIGHT, false);
            if result != NO {
                return result;
            }
        }

        let right_x = x + 1;
        if from != FROM_RIGHT
            && right_x < FIELD_WIDTH - blocks.max_x
            && field.can_put(blocks, right_x, y)
        {
            let result = self.check(piece, blocks, right_x, y, FROM_LEFT, false);
            if result != NO {
                return result;
            }
        }

        let result = self.check_right_rotation(piece, blocks, x, y);
        if result != NO {
            return result;
        }

        let result = self.check_left_rotation(piece, blocks, x, y);
        if result != NO {
            return result;
        }

        NO
    }
}

struct GenericFinder<'a, 'b> {
    tables: &'a Tables,
    pieces: &'a [u8],
    max_depth: usize,
    solution: &'b mut [OpCore],
    found: bool,
}

impl<'a, 'b> GenericFinder<'a, 'b> {
    fn search(
        &mut self,
        field: Field4,
        depth: usize,
        current_index: usize,
        hold_index: isize,
        left_line: i32,
    ) {
        if self.found {
            return;
        }

        let piece_size = self.pieces.len();
        let can_use_current = current_index < piece_size;

        if can_use_current {
            let current = self.pieces[current_index] as usize;
            self.do_move(
                field,
                depth,
                current,
                current_index + 1,
                hold_index,
                left_line,
            );
            if self.found {
                return;
            }
        }

        if hold_index >= 0 {
            let hold_idx = hold_index as usize;
            if !can_use_current || self.pieces[current_index] != self.pieces[hold_idx] {
                let hold_piece = self.pieces[hold_idx] as usize;
                self.do_move(
                    field,
                    depth,
                    hold_piece,
                    current_index + 1,
                    current_index as isize,
                    left_line,
                );
                if self.found {
                    return;
                }
            }
        } else if can_use_current {
            let next_index = current_index + 1;
            if next_index < piece_size && self.pieces[current_index] != self.pieces[next_index] {
                let next_piece = self.pieces[next_index] as usize;
                self.do_move(
                    field,
                    depth,
                    next_piece,
                    next_index + 1,
                    current_index as isize,
                    left_line,
                );
                if self.found {
                    return;
                }
            }
        }
    }

    fn do_move(
        &mut self,
        field: Field4,
        depth: usize,
        piece_type: usize,
        next_index: usize,
        next_hold_index: isize,
        left_line: i32,
    ) {
        let tables = self.tables;
        let mut moves = Vec::new();
        {
            let mut search = GenericSearch::new(tables, field, left_line);
            search.search_moves(&mut moves, piece_type, left_line);
        }

        for mv in moves.iter() {
            if self.found {
                return;
            }
            let blocks = tables.blocks(piece_type, mv.rot);
            let mut freeze = field;
            freeze.put(blocks, mv.x, mv.y);
            let num_cleared = freeze.clear_line_return_num();

            self.solution[depth] = OpCore {
                piece: piece_type as u8,
                rotation: mv.rot,
                x: mv.x,
                y: mv.y,
            };

            let next_left_line = left_line - num_cleared as i32;
            if next_left_line == 0 {
                if freeze.is_empty_field() {
                    self.found = true;
                    return;
                }
                continue;
            }
            if next_left_line < 0 {
                continue;
            }

            let next_depth = depth + 1;
            if self.max_depth <= next_depth {
                continue;
            }

            if !validate(&freeze, next_left_line) {
                continue;
            }

            self.search(
                freeze,
                next_depth,
                next_index,
                next_hold_index,
                next_left_line,
            );
            if self.found {
                return;
            }
        }
    }
}

/// Same contract as fast::find, for boards taller than 6 rows or max_lines > 6.
pub fn find(
    tables: &Tables,
    field: Field4,
    pieces: &[u8],
    max_depth: usize,
    max_lines: usize,
    hold_empty: bool,
) -> Option<Vec<OpCore>> {
    let mut solution = vec![
        OpCore {
            piece: 0,
            rotation: 0,
            x: -1,
            y: -1,
        };
        max_depth
    ];
    let (current_index, hold_index) = if hold_empty { (0usize, -1isize) } else { (1usize, 0isize) };

    let found = {
        let mut finder = GenericFinder {
            tables,
            pieces,
            max_depth,
            solution: &mut solution,
            found: false,
        };
        finder.search(field, 0, current_index, hold_index, max_lines as i32);
        finder.found
    };
    if found {
        Some(solution)
    } else {
        None
    }
}

pub fn replay_put_clear(tables: &Tables, field: Field4, op: &OpCore) -> Field4 {
    let blocks = tables.blocks(op.piece as usize, op.rotation);
    let mut next = field;
    next.put(blocks, op.x, op.y);
    next.clear_line_return_num();
    next
}
