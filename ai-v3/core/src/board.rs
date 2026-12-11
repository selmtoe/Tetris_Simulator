//! Board: 10 x 40, row bitmasks, y = 0 is the bottom row.
use crate::piece::{Piece, Spin, CELLS};

pub const W: i32 = 10;
pub const H: i32 = 40;
pub const FULL: u16 = (1 << 10) - 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Board { pub rows: [u16; 40] }

impl Default for Board { fn default() -> Self { Board { rows: [0; 40] } } }

impl std::fmt::Debug for Board {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let top = self.height_max().max(1) as usize;
        for y in (0..top).rev() {
            let s: String = (0..10).map(|x| if self.rows[y] >> x & 1 == 1 { '#' } else { '.' }).collect();
            writeln!(f, "{s}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Placement { pub piece: Piece, pub rot: u8, pub x: i8, pub y: i8, pub spin: Spin }

impl Board {
    #[inline]
    pub fn occupied(&self, x: i32, y: i32) -> bool {
        if x < 0 || x >= W || y < 0 { return true; }
        if y >= H { return false; }
        self.rows[y as usize] >> x & 1 == 1
    }

    #[inline]
    pub fn fits(&self, p: Piece, rot: u8, x: i32, y: i32) -> bool {
        for &(dx, dy) in CELLS.get(p, rot) {
            if self.occupied(x + dx as i32, y + dy as i32) { return false; }
        }
        true
    }

    /// Lowest y reachable by dropping straight down from (x, y).
    #[inline]
    pub fn drop_y(&self, p: Piece, rot: u8, x: i32, mut y: i32) -> i32 {
        while self.fits(p, rot, x, y - 1) { y -= 1; }
        y
    }

    pub fn height(&self, x: i32) -> i32 {
        for y in (0..H).rev() { if self.rows[y as usize] >> x & 1 == 1 { return y + 1; } }
        0
    }
    pub fn heights(&self) -> [i32; 10] {
        // scan rows top-down, resolving each column at its highest filled cell
        let mut h = [0; 10];
        let mut rem: u16 = FULL;
        let mut y = H as usize;
        while y > 0 && rem != 0 {
            y -= 1;
            let mut r = self.rows[y] & rem;
            if r == 0 { continue; }
            rem &= !r;
            while r != 0 {
                let x = r.trailing_zeros() as usize;
                h[x] = y as i32 + 1;
                r &= r - 1;
            }
        }
        h
    }
    pub fn height_max(&self) -> i32 {
        for y in (0..H).rev() { if self.rows[y as usize] != 0 { return y + 1; } }
        0
    }
    /// `height_max` when every row at index >= `start` is known to be empty.
    #[inline]
    pub fn height_max_from(&self, start: i32) -> i32 {
        let mut y = start.clamp(0, H) as usize;
        while y > 0 { if self.rows[y - 1] != 0 { return y as i32; } y -= 1; }
        0
    }
    pub fn is_empty(&self) -> bool { self.rows.iter().all(|&r| r == 0) }

    /// T-spin check using the simulator's rule: last input was a rotation, >= 3 of the 4
    /// diagonal corners of the centre filled; full if both front corners are filled or the
    /// rotation used the 5th kick, otherwise mini.
    pub fn spin_status(&self, p: Piece, rot: u8, x: i32, y: i32, last_rot: bool, kick5: bool) -> Spin {
        if p != Piece::T || !last_rot { return Spin::None; }
        let c = [(-1, 1), (1, 1), (-1, -1), (1, -1)]; // y up: TL, TR, BL, BR
        let filled: Vec<bool> = c.iter().map(|&(dx, dy)| self.occupied(x + dx, y + dy)).collect();
        let n = filled.iter().filter(|&&b| b).count();
        if n < 3 { return Spin::None; }
        // front corners: the side the T points to.
        let front = match rot { 0 => [0, 1], 1 => [1, 3], 2 => [2, 3], _ => [0, 2] };
        if (filled[front[0]] && filled[front[1]]) || kick5 { Spin::Full } else { Spin::Mini }
    }

    /// Place cells and clear lines. Returns the number of cleared lines.
    pub fn place(&mut self, p: Piece, rot: u8, x: i32, y: i32) -> u32 {
        let mut any_full = false;
        for &(dx, dy) in CELLS.get(p, rot) {
            let (cx, cy) = (x + dx as i32, y + dy as i32);
            if (0..H).contains(&cy) {
                self.rows[cy as usize] |= 1 << cx;
                any_full |= self.rows[cy as usize] == FULL;
            }
        }
        // only rows touched by the piece can have become full; other full rows
        // (none in legal play) are still handled by the general path
        if !any_full && !self.rows.contains(&FULL) { return 0; }
        self.clear_lines()
    }

    /// `place` for a board without full rows: only rows touched by the piece can clear.
    #[inline]
    pub fn place_clean(&mut self, p: Piece, rot: u8, x: i32, y: i32) -> u32 { self.place_clean_from(p, rot, x, y, 0) }

    /// `place_clean` over a board whose bottom `y0` rows are solid stand-in rows (never cleared).
    #[inline]
    pub fn place_clean_from(&mut self, p: Piece, rot: u8, x: i32, y: i32, y0: usize) -> u32 {
        let mut any_full = false;
        for &(dx, dy) in CELLS.get(p, rot) {
            let (cx, cy) = (x + dx as i32, y + dy as i32);
            if (0..H).contains(&cy) {
                self.rows[cy as usize] |= 1 << cx;
                any_full |= self.rows[cy as usize] == FULL;
            }
        }
        if !any_full { return 0; }
        self.clear_lines_from(y0)
    }

    /// Rows (bit y) that would be full after placing the piece (before clearing).
    pub fn full_rows_after(&self, p: Piece, rot: u8, x: i32, y: i32) -> u64 {
        let mut b = *self;
        for &(dx, dy) in CELLS.get(p, rot) {
            let (cx, cy) = (x + dx as i32, y + dy as i32);
            if (0..H).contains(&cy) { b.rows[cy as usize] |= 1 << cx; }
        }
        (0..40).filter(|&r| b.rows[r] == FULL).fold(0u64, |m, r| m | 1 << r)
    }

    pub fn clear_lines(&mut self) -> u32 { self.clear_lines_from(0) }

    /// Clear full rows at or above row `y0` (rows below stay: solid stand-in garbage rows).
    pub fn clear_lines_from(&mut self, y0: usize) -> u32 {
        let mut w = y0;
        let mut n = 0;
        for r in y0..40 {
            let row = self.rows[r];
            if row == FULL { n += 1; continue; }
            self.rows[w] = row;
            w += 1;
        }
        for r in w..40 { self.rows[r] = 0; }
        n
    }

    /// Push `n` garbage rows with the given hole columns (holes[0] is the top new row).
    /// Returns false if a block was pushed out of the top (death by rise).
    /// Raise the board by n completely filled rows (a stand-in for garbage whose hole column is not known yet).
    /// false = something was pushed out of the top (top out).
    pub fn shift_up_solid(&mut self, n: usize) -> bool {
        if n == 0 { return true; }
        let mut alive = n < 40;
        for k in 0..n.min(40) { if self.rows[39 - k] != 0 { alive = false; } }
        let n = n.min(40);
        for r in (n..40).rev() { self.rows[r] = self.rows[r - n]; }
        for r in 0..n { self.rows[r] = FULL; }
        alive
    }

    pub fn rise(&mut self, holes: &[u8]) -> bool {
        let n = holes.len();
        if n == 0 { return true; }
        let mut alive = true;
        for k in 0..n { if self.rows[39 - k.min(39)] != 0 { alive = false; } }
        if n >= 40 { alive = false; }
        let n = n.min(40);
        for r in (n..40).rev() { self.rows[r] = self.rows[r - n]; }
        for k in 0..n {
            // row n-1-k from the bottom gets holes[k]
            self.rows[n - 1 - k] = FULL & !(1 << holes[k]);
        }
        alive
    }

    pub fn from_strings(rows_top_down: &[&str]) -> Board {
        let mut b = Board::default();
        let n = rows_top_down.len();
        for (i, s) in rows_top_down.iter().enumerate() {
            let y = n - 1 - i;
            for (x, ch) in s.chars().enumerate() {
                if ch != '.' && ch != '_' && ch != ' ' { b.rows[y] |= 1 << x; }
            }
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clear_and_rise() {
        let mut b = Board::from_strings(&["##########", "#########."]);
        assert_eq!(b.clear_lines(), 1);
        assert_eq!(b.rows[0], FULL & !(1 << 9));
        assert!(b.rise(&[3, 3]));
        assert_eq!(b.rows[0], FULL & !(1 << 3));
        assert_eq!(b.rows[2], FULL & !(1 << 9));
    }
    #[test]
    fn tsd_detected() {
        // classic TSD slot
        let b = Board::from_strings(&[
            "##........",
            "#...######",
            "##.#######",
        ]);
        // T pointing down (rot 2) with centre at x=2, y=1
        assert!(b.fits(Piece::T, 2, 2, 1));
        assert_eq!(b.spin_status(Piece::T, 2, 2, 1, true, false), Spin::Full);
        let mut c = b;
        assert_eq!(c.place(Piece::T, 2, 2, 1), 2);
    }
}

/// Drop the bits of `cleared` rows from a per-row mask and close the gaps (rows above move down).
pub fn compact_mask(mask: u64, cleared: u64) -> u64 {
    let mut out = 0u64; let mut w = 0;
    for r in 0..40 { if cleared >> r & 1 == 1 { continue; } if mask >> r & 1 == 1 { out |= 1 << w; } w += 1; }
    out
}
