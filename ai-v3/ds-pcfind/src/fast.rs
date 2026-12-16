// Ported from sfinder-cpp (https://github.com/knewjade/sfinder-cpp)
// Copyright (c) 2019 knewjade
// MIT License, see LICENSE-sfinder-cpp in this crate.
//
// Fast path for boards that fit in 6 rows (60 bits): the whole field is one
// u64 and all piece masks / harddrop colliders are precomputed.

use crate::tables::{Blocks, Piece, Tables, FIELD_WIDTH};
use crate::OpCore;

pub(crate) const MAX_MOVES: usize = 256;

// Failed-state transposition table.  Only fully explored states that produced
// no PC are stored, so pruning them never changes which first solution is
// found.  The table is allocated lazily on heavy searches.
const MEMO_TABLE_SIZE: usize = 1 << 21;
const MEMO_THRESHOLD_NODES: u32 = 4096;
const MEMO_MAX_USED: usize = MEMO_TABLE_SIZE * 7 / 8;

#[derive(Clone, Copy, Default)]
struct MemoEntry {
    board: u64,
    tagged_meta: u64,
}

pub(crate) struct Memo {
    table: Option<Vec<MemoEntry>>,
    generation: u8,
    used: usize,
}

impl Memo {
    pub fn new() -> Self {
        Memo {
            table: None,
            generation: 0,
            used: 0,
        }
    }

    #[inline]
    fn begin(&mut self) {
        self.used = 0;
        if self.table.is_some() {
            self.generation = self.generation.wrapping_add(1);
            if self.generation == 0 {
                self.table.as_mut().unwrap().fill(MemoEntry::default());
                self.generation = 1;
            }
        } else {
            self.generation = 0;
        }
    }

    fn activate(&mut self) {
        if self.table.is_none() {
            self.table = Some(vec![MemoEntry::default(); MEMO_TABLE_SIZE]);
        }
        self.generation = 1;
        self.used = 0;
    }

    #[inline]
    fn is_active(&self) -> bool {
        self.table.is_some() && self.generation != 0
    }

    #[inline(always)]
    fn hash(board: u64, meta: u64) -> usize {
        let mut x = board ^ meta.rotate_left(17).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        x ^= x >> 30;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 27;
        x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^= x >> 31;
        (x as usize) & (MEMO_TABLE_SIZE - 1)
    }

    #[inline]
    fn contains(&self, board: u64, meta: u64) -> bool {
        let table = match self.table.as_ref() {
            Some(t) => t,
            None => return false,
        };
        let generation = self.generation as u64;
        let target = (generation << 56) | meta;
        let mut index = Self::hash(board, meta);
        loop {
            let entry = unsafe { *table.get_unchecked(index) };
            if (entry.tagged_meta >> 56) as u8 != self.generation {
                return false;
            }
            if entry.board == board && entry.tagged_meta == target {
                return true;
            }
            index = (index + 1) & (MEMO_TABLE_SIZE - 1);
        }
    }

    #[inline]
    fn insert(&mut self, board: u64, meta: u64) {
        if self.used >= MEMO_MAX_USED {
            return;
        }
        let table = match self.table.as_mut() {
            Some(t) => t,
            None => return,
        };
        let generation = self.generation as u64;
        let target = (generation << 56) | meta;
        let mut index = Self::hash(board, meta);
        loop {
            let entry = unsafe { table.get_unchecked_mut(index) };
            if (entry.tagged_meta >> 56) as u8 != self.generation {
                *entry = MemoEntry {
                    board,
                    tagged_meta: target,
                };
                self.used += 1;
                return;
            }
            if entry.board == board && entry.tagged_meta == target {
                return;
            }
            index = (index + 1) & (MEMO_TABLE_SIZE - 1);
        }
    }
}

#[inline(always)]
fn pack_meta(depth: usize, current_index: usize, hold_index: isize, left_line: i32) -> Option<u64> {
    if depth >= (1 << 16)
        || current_index >= (1 << 16)
        || hold_index < -1
        || hold_index >= (1 << 16) - 1
        || left_line < 0
        || left_line >= 256
    {
        return None;
    }
    let meta = (current_index as u64)
        | (((hold_index + 1) as u64) << 16)
        | ((depth as u64) << 32)
        | ((left_line as u64) << 48);
    Some(meta)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Move {
    pub rot: u8,
    pub x: i32,
    pub y: i32,
}

const NO: u8 = 0;
const HARDDROP: u8 = 1;
const SOFTDROP: u8 = 2;

const FROM_NONE: u8 = 0;
const FROM_RIGHT: u8 = 1;
const FROM_LEFT: u8 = 2;

const ROW_MASK: u64 = 0x3ff;
const ROW_STARTS: u64 = (1u64 << 0)
    | (1u64 << 10)
    | (1u64 << 20)
    | (1u64 << 30)
    | (1u64 << 40)
    | (1u64 << 50);

const K_COLUMN_ONE_LINE_BELOW_Y: [u64; 7] = [
    0, 0x1, 0x401, 0x100401, 0x40100401, 0x10040100401, 0x4010040100401,
];

#[inline(always)]
pub fn build_initial(rows_bottom_up: &[u16]) -> u64 {
    let mut board = 0u64;
    for (y, &row) in rows_bottom_up.iter().enumerate() {
        board |= (row as u64) << (y * 10);
    }
    board
}

#[inline(always)]
fn cache_bit(x: i32, y: i32) -> u64 {
    1u64 << (x + y * 10)
}

#[derive(Clone, Copy, Default)]
struct CacheFast {
    visited: [u64; 4],
    found: [u64; 4],
    pushed: [u64; 4],
}

impl CacheFast {
    #[inline(always)]
    fn clear(&mut self) {
        self.visited = [0; 4];
        self.found = [0; 4];
        self.pushed = [0; 4];
    }

    #[inline(always)]
    fn reset_trail(&mut self) {
        self.visited = [0; 4];
    }

    #[inline(always)]
    fn is_visit(&self, x: i32, y: i32, rot: u8) -> bool {
        (self.visited[rot as usize] & cache_bit(x, y)) != 0
    }

    #[inline(always)]
    fn visit(&mut self, x: i32, y: i32, rot: u8) {
        self.visited[rot as usize] |= cache_bit(x, y);
    }

    #[inline(always)]
    fn found(&mut self, x: i32, y: i32, rot: u8) {
        self.found[rot as usize] |= cache_bit(x, y);
    }

    #[inline(always)]
    fn is_found(&self, x: i32, y: i32, rot: u8) -> bool {
        (self.found[rot as usize] & cache_bit(x, y)) != 0
    }

    #[inline(always)]
    fn push(&mut self, x: i32, y: i32, rot: u8) {
        self.pushed[rot as usize] |= cache_bit(x, y);
    }

    #[inline(always)]
    fn is_pushed(&self, x: i32, y: i32, rot: u8) -> bool {
        (self.pushed[rot as usize] & cache_bit(x, y)) != 0
    }
}

#[inline(always)]
fn can_put_at_mask(board: u64, blocks: &Blocks, left_x: i32, lower_y: i32) -> bool {
    debug_assert!(left_x >= 0 && left_x <= FIELD_WIDTH - blocks.width);
    debug_assert!(lower_y >= 0);
    if lower_y >= 6 {
        // Rows 6..23 are empty in the fast path.
        true
    } else {
        let mask = unsafe {
            *blocks
                .masks_low
                .get_unchecked(left_x as usize)
                .get_unchecked(lower_y as usize)
        };
        (board & mask) == 0
    }
}

#[inline(always)]
fn can_put(board: u64, blocks: &Blocks, x: i32, y: i32) -> bool {
    can_put_at_mask(board, blocks, x + blocks.min_x, y + blocks.min_y)
}

#[inline(always)]
fn is_on_ground(board: u64, blocks: &Blocks, x: i32, y: i32) -> bool {
    y <= -blocks.min_y || !can_put(board, blocks, x, y - 1)
}

#[inline(always)]
fn can_reach_on_harddrop(board: u64, blocks: &Blocks, x: i32, y: i32) -> bool {
    let left_x = x + blocks.min_x;
    let lower_y = y + blocks.min_y;
    debug_assert!(left_x >= 0 && left_x < FIELD_WIDTH);
    debug_assert!(lower_y >= 0);
    if lower_y >= 6 {
        true
    } else {
        let col = unsafe { blocks.harddrop.get_unchecked(lower_y as usize) };
        (board & (col[0] << left_x)) == 0
    }
}

#[inline(always)]
fn clear_lines_fast(board: u64) -> (u64, u32) {
    let t1 = board & (board >> 1);
    let t2 = t1 & (t1 >> 2);
    let t4 = t2 & (t2 >> 4);
    let starts = t4 & (board >> 8) & (board >> 9) & ROW_STARTS;
    if starts == 0 {
        return (board, 0);
    }
    let cleared = starts.count_ones();
    let mut out = 0u64;
    let mut dst = 0u32;
    for y in 0..6u32 {
        if (starts & (1u64 << (y * 10))) != 0 {
            continue;
        }
        let row = (board >> (y * 10)) & ROW_MASK;
        out |= row << (dst * 10);
        dst += 1;
    }
    (out, cleared)
}

#[inline(always)]
fn put_clear(board: u64, blocks: &Blocks, x: i32, y: i32) -> (u64, u32) {
    let left_x = x + blocks.min_x;
    let lower_y = y + blocks.min_y;
    debug_assert!(left_x >= 0 && left_x <= FIELD_WIDTH - blocks.width);
    debug_assert!(lower_y >= 0 && lower_y < 6);
    let mask = unsafe {
        *blocks
            .masks_low
            .get_unchecked(left_x as usize)
            .get_unchecked(lower_y as usize)
    };
    clear_lines_fast(board | mask)
}

#[inline(always)]
fn count_col(board: u64, x: i32, max_y: i32) -> i32 {
    debug_assert!(max_y >= 0 && max_y <= 6);
    let mask = unsafe { *K_COLUMN_ONE_LINE_BELOW_Y.get_unchecked(max_y as usize) } << x;
    (board & mask).count_ones() as i32
}

#[inline(always)]
fn is_wall_between(board: u64, x: i32, max_y: i32) -> bool {
    debug_assert!(x >= 1 && x < FIELD_WIDTH);
    debug_assert!(max_y >= 0 && max_y <= 6);
    if max_y == 0 {
        return true;
    }
    let mask_high = unsafe { *K_COLUMN_ONE_LINE_BELOW_Y.get_unchecked(max_y as usize) };
    let reverse = !board;
    let column_high = mask_high << x;
    let right_high = reverse & column_high;
    let left_high = reverse & (column_high >> 1);
    ((left_high << 1) & right_high) == 0
}

#[inline]
fn validate(board: u64, max_line: i32) -> bool {
    debug_assert!(max_line > 0 && max_line <= 6);
    let mut sum = max_line - count_col(board, 0, max_line);
    for x in 1..FIELD_WIDTH {
        let empty_in_column = max_line - count_col(board, x, max_line);
        if is_wall_between(board, x, max_line) {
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

struct FastSearch<'a> {
    tables: &'a Tables,
    cache: CacheFast,
    board: u64,
    appear_y: i32,
}

impl<'a> FastSearch<'a> {
    #[inline]
    fn new(tables: &'a Tables, board: u64, appear_y: i32) -> Self {
        FastSearch {
            tables,
            cache: CacheFast::default(),
            board,
            appear_y,
        }
    }

    fn search_moves(
        &mut self,
        moves: &mut [Move; MAX_MOVES],
        piece_idx: usize,
        valid_height: i32,
    ) -> usize {
        self.appear_y = valid_height;
        self.cache.clear();

        let tables: &'a Tables = self.tables;
        let piece = &tables.pieces[piece_idx];
        let mut count = 0usize;

        for rotate in 0..4usize {
            let blocks = &piece.blocks[rotate];
            let max_x = FIELD_WIDTH - blocks.max_x;
            let min_y = -blocks.min_y;
            for x in -blocks.min_x..max_x {
                let mut y = valid_height - blocks.max_y - 1;
                while y >= min_y {
                    if can_put(self.board, blocks, x, y) && is_on_ground(self.board, blocks, x, y) {
                        let result = self.check(piece, blocks, x, y, FROM_NONE, true);
                        if result != NO {
                            self.cache.found(x, y, rotate as u8);
                            let transform = piece.transforms[rotate];
                            let new_rotate = transform.to_rotate;
                            let new_x = x + transform.offset.x;
                            let new_y = y + transform.offset.y;
                            if !self.cache.is_pushed(new_x, new_y, new_rotate) {
                                self.cache.push(new_x, new_y, new_rotate);
                                debug_assert!(count < MAX_MOVES);
                                moves[count] = Move {
                                    rot: new_rotate,
                                    x: new_x,
                                    y: new_y,
                                };
                                count += 1;
                            }
                        }
                        self.cache.reset_trail();
                    }
                    y -= 1;
                }
            }
        }
        count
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
                && can_put_at_mask(self.board, to_blocks, to_x, to_y)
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
                && can_put_at_mask(self.board, to_blocks, to_x, to_y)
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
        let field = self.board;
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
                && can_put_at_mask(field, from_blocks, from_left_x, from_lower_y)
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
        let field = self.board;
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
                && can_put_at_mask(field, from_blocks, from_left_x, from_lower_y)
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
        if can_reach_on_harddrop(self.board, blocks, x, y) {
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
        if up_y < self.appear_y && can_put(self.board, blocks, x, up_y) {
            let result = self.check(piece, blocks, x, up_y, FROM_NONE, false);
            if result != NO {
                return result;
            }
        }

        let left_x = x - 1;
        if from != FROM_LEFT
            && -blocks.min_x <= left_x
            && can_put(self.board, blocks, left_x, y)
        {
            let result = self.check(piece, blocks, left_x, y, FROM_RIGHT, false);
            if result != NO {
                return result;
            }
        }

        let right_x = x + 1;
        if from != FROM_RIGHT
            && right_x < FIELD_WIDTH - blocks.max_x
            && can_put(self.board, blocks, right_x, y)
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

struct FastFinder<'a, 'b, 'c> {
    tables: &'a Tables,
    pieces: &'a [u8],
    max_depth: usize,
    solution: &'b mut [OpCore],
    found: bool,
    found_depth: usize,
    memo: &'c mut Memo,
    memo_active: bool,
    nodes: u32,
    visited_nodes: u64,
    node_limit: u64,
    aborted: bool,
    use_memo: bool,
}

impl<'a, 'b, 'c> FastFinder<'a, 'b, 'c> {
    fn search(
        &mut self,
        board: u64,
        depth: usize,
        current_index: usize,
        hold_index: isize,
        left_line: i32,
    ) {
        if self.found || self.aborted {
            return;
        }
        self.visited_nodes += 1;
        if self.visited_nodes > self.node_limit {
            self.aborted = true;
            return;
        }

        let mut memo_key: Option<u64> = None;
        if self.use_memo {
            if !self.memo_active {
                self.nodes = self.nodes.wrapping_add(1);
                if self.nodes >= MEMO_THRESHOLD_NODES {
                    self.memo.activate();
                    self.memo_active = true;
                }
            }
            if self.memo_active {
                if let Some(meta) = pack_meta(depth, current_index, hold_index, left_line) {
                    if self.memo.contains(board, meta) {
                        return;
                    }
                    memo_key = Some(meta);
                }
            }
        }

        let piece_size = self.pieces.len();
        let can_use_current = current_index < piece_size;

        if can_use_current {
            let current = self.pieces[current_index] as usize;
            self.do_move(
                board,
                depth,
                current,
                current_index + 1,
                hold_index,
                left_line,
            );
            if self.found || self.aborted {
                return;
            }
        }

        if hold_index >= 0 {
            let hold_idx = hold_index as usize;
            if !can_use_current || self.pieces[current_index] != self.pieces[hold_idx] {
                let hold_piece = self.pieces[hold_idx] as usize;
                self.do_move(
                    board,
                    depth,
                    hold_piece,
                    current_index + 1,
                    current_index as isize,
                    left_line,
                );
                if self.found || self.aborted {
                    return;
                }
            }
        } else if can_use_current {
            let next_index = current_index + 1;
            if next_index < piece_size && self.pieces[current_index] != self.pieces[next_index] {
                let next_piece = self.pieces[next_index] as usize;
                self.do_move(
                    board,
                    depth,
                    next_piece,
                    next_index + 1,
                    current_index as isize,
                    left_line,
                );
                if self.found || self.aborted {
                    return;
                }
            }
        }

        if let Some(meta) = memo_key {
            if self.memo_active && !self.found && !self.aborted {
                self.memo.insert(board, meta);
            }
        }
    }

    fn do_move(
        &mut self,
        board: u64,
        depth: usize,
        piece_type: usize,
        next_index: usize,
        next_hold_index: isize,
        left_line: i32,
    ) {
        let tables = self.tables;
        let mut moves = [Move::default(); MAX_MOVES];
        let count = {
            let mut search = FastSearch::new(tables, board, left_line);
            search.search_moves(&mut moves, piece_type, left_line)
        };

        for mv in moves.iter().take(count) {
            if self.found || self.aborted {
                return;
            }
            let blocks = tables.blocks(piece_type, mv.rot);
            let (freeze, num_cleared) = put_clear(board, blocks, mv.x, mv.y);

            self.solution[depth] = OpCore {
                piece: piece_type as u8,
                rotation: mv.rot,
                x: mv.x,
                y: mv.y,
            };

            let next_left_line = left_line - num_cleared as i32;
            if next_left_line == 0 {
                if freeze == 0 {
                    self.found = true;
                    self.found_depth = depth + 1;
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

            if !validate(freeze, next_left_line) {
                continue;
            }

            self.search(
                freeze,
                next_depth,
                next_index,
                next_hold_index,
                next_left_line,
            );
            if self.found || self.aborted {
                return;
            }
        }
    }
}

/// Returns the finder's raw solution vector (length max_depth, with x = -1
/// sentinels beyond the depth where the PC was found), or None when no PC
/// was found.  Exactly mirrors `finder::PerfectFinder::run`.
pub fn find(
    tables: &Tables,
    board: u64,
    pieces: &[u8],
    max_depth: usize,
    max_lines: usize,
    hold_empty: bool,
    memo: &mut Memo,
) -> Option<Vec<OpCore>> {
    find_limited(
        tables,
        board,
        pieces,
        max_depth,
        max_lines,
        hold_empty,
        memo,
        u64::MAX,
    )
    .0
}

/// Same as `find`, but aborts (returning aborted = true) after `node_limit`
/// visited search states, and also reports how many states were visited.
/// Used by the deterministic test-case generator to keep the 3,000-position
/// dataset and benchmark runnable.
pub fn find_limited(
    tables: &Tables,
    board: u64,
    pieces: &[u8],
    max_depth: usize,
    max_lines: usize,
    hold_empty: bool,
    memo: &mut Memo,
    node_limit: u64,
) -> (Option<Vec<OpCore>>, bool, u64) {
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

    memo.begin();

    let (found, found_depth, aborted, visited_nodes) = {
        let active_at_start = memo.is_active();
        let mut finder = FastFinder {
            tables,
            pieces,
            max_depth,
            solution: &mut solution,
            found: false,
            found_depth: 0,
            memo,
            memo_active: active_at_start,
            nodes: 0,
            visited_nodes: 0,
            node_limit,
            aborted: false,
            use_memo: true,
        };
        finder.search(board, 0, current_index, hold_index, max_lines as i32);
        (
            finder.found,
            finder.found_depth,
            finder.aborted,
            finder.visited_nodes,
        )
    };

    if aborted {
        return (None, true, visited_nodes);
    }
    if !found {
        return (None, false, visited_nodes);
    }

    // If a PC was found before the last depth, the original implementation
    // returns its whole solution buffer including stale entries from earlier
    // failed branches.  The memo only skips failed branches, but to reproduce
    // that stale tail bit-for-bit in this rare case we re-run without memo.
    if found_depth < max_depth {
        for entry in solution.iter_mut() {
            *entry = OpCore {
                piece: 0,
                rotation: 0,
                x: -1,
                y: -1,
            };
        }
        memo.begin();
        let mut finder = FastFinder {
            tables,
            pieces,
            max_depth,
            solution: &mut solution,
            found: false,
            found_depth: 0,
            memo,
            memo_active: false,
            nodes: 0,
            visited_nodes: 0,
            node_limit,
            aborted: false,
            use_memo: false,
        };
        finder.search(board, 0, current_index, hold_index, max_lines as i32);
        if finder.aborted {
            return (None, true, visited_nodes);
        }
        if !finder.found {
            return (None, false, visited_nodes);
        }
    }

    (Some(solution), false, visited_nodes)
}

/// Replay one operation on the 6-row fast board (put + clear lines).
#[inline]
pub fn replay_put_clear(tables: &Tables, board: u64, op: &OpCore) -> u64 {
    let blocks = tables.blocks(op.piece as usize, op.rotation);
    put_clear(board, blocks, op.x, op.y).0
}
