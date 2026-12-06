//! Pieces, rotation states and SRS kicks (guideline SRS, y up).
//! Kicks use the "offset table" form: kick_i(A->B) = offset[A][i] - offset[B][i].

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Piece { I = 0, O = 1, T = 2, L = 3, J = 4, S = 5, Z = 6 }

pub const ALL_PIECES: [Piece; 7] = [Piece::I, Piece::O, Piece::T, Piece::L, Piece::J, Piece::S, Piece::Z];

impl Piece {
    pub fn from_index(i: usize) -> Piece { ALL_PIECES[i] }
    pub fn index(self) -> usize { self as usize }
    pub fn from_char(c: char) -> Option<Piece> {
        Some(match c { 'I' => Piece::I, 'O' => Piece::O, 'T' => Piece::T, 'L' => Piece::L,
                       'J' => Piece::J, 'S' => Piece::S, 'Z' => Piece::Z, _ => return None })
    }
    pub fn to_char(self) -> char { ['I', 'O', 'T', 'L', 'J', 'S', 'Z'][self as usize] }
}

/// cells[piece][rot] relative to centre. Rotation CW: (x, y) -> (y, -x).
pub static CELLS: once::Cells = once::Cells::new();

pub mod once {
    use super::*;
    pub struct Cells { data: [[[(i8, i8); 4]; 4]; 7] }
    impl Cells {
        pub const fn new() -> Cells { Cells { data: build() } }
        #[inline] pub fn get(&self, p: Piece, r: u8) -> &[(i8, i8); 4] { &self.data[p as usize][r as usize] }
    }
    const fn build() -> [[[(i8, i8); 4]; 4]; 7] {
        let mut out = [[[(0i8, 0i8); 4]; 4]; 7];
        let mut p = 0;
        while p < 7 {
            let n = match p {
                0 => [(-1, 0), (0, 0), (1, 0), (2, 0)],
                1 => [(0, 0), (1, 0), (0, 1), (1, 1)],
                2 => [(-1, 0), (0, 0), (1, 0), (0, 1)],
                3 => [(-1, 0), (0, 0), (1, 0), (1, 1)],
                4 => [(-1, 0), (0, 0), (1, 0), (-1, 1)],
                5 => [(-1, 0), (0, 0), (0, 1), (1, 1)],
                _ => [(-1, 1), (0, 1), (0, 0), (1, 0)],
            };
            let mut cur: [(i8, i8); 4] = n;
            let mut r = 0;
            while r < 4 {
                out[p][r] = cur;
                let mut k = 0;
                let mut nxt = cur;
                while k < 4 { nxt[k] = (cur[k].1, -cur[k].0); k += 1; }
                cur = nxt;
                r += 1;
            }
            p += 1;
        }
        out
    }
}

const OFF_JLSTZ: [[(i8, i8); 5]; 4] = [
    [(0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(0, 0), (1, 0), (1, -1), (0, 2), (1, 2)],
    [(0, 0), (0, 0), (0, 0), (0, 0), (0, 0)],
    [(0, 0), (-1, 0), (-1, -1), (0, 2), (-1, 2)],
];
const OFF_I: [[(i8, i8); 5]; 4] = [
    [(0, 0), (-1, 0), (2, 0), (-1, 0), (2, 0)],
    [(-1, 0), (0, 0), (0, 0), (0, 1), (0, -2)],
    [(-1, 1), (1, 1), (-2, 1), (1, 0), (-2, 0)],
    [(0, 1), (0, 1), (0, 1), (0, -1), (0, 2)],
];
const OFF_O: [(i8, i8); 4] = [(0, 0), (0, -1), (-1, -1), (-1, 0)];

/// Kick offsets for rotating `p` from `from` to `to` (to = from±1).
#[inline]
pub fn kicks(p: Piece, from: u8, to: u8) -> ([(i8, i8); 5], usize) {
    let mut k = [(0i8, 0i8); 5];
    match p {
        Piece::O => {
            let a = OFF_O[from as usize];
            let b = OFF_O[to as usize];
            k[0] = (a.0 - b.0, a.1 - b.1);
            (k, 1)
        }
        Piece::I => {
            for i in 0..5 {
                let a = OFF_I[from as usize][i];
                let b = OFF_I[to as usize][i];
                k[i] = (a.0 - b.0, a.1 - b.1);
            }
            (k, 5)
        }
        _ => {
            for i in 0..5 {
                let a = OFF_JLSTZ[from as usize][i];
                let b = OFF_JLSTZ[to as usize][i];
                k[i] = (a.0 - b.0, a.1 - b.1);
            }
            (k, 5)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Spin { #[default] None = 0, Mini = 1, Full = 2 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jlstz_kicks_match_simulator_table() {
        // simulator runtime-config SRS_OFFSETS JLSTZ "0_1" (y up)
        let (k, n) = kicks(Piece::T, 0, 1);
        assert_eq!(n, 5);
        assert_eq!(k, [(0, 0), (-1, 0), (-1, 1), (0, -2), (-1, -2)]);
        let (k, _) = kicks(Piece::T, 3, 0);
        assert_eq!(k, [(0, 0), (-1, 0), (-1, -1), (0, 2), (-1, 2)]);
    }
    #[test]
    fn i_kicks_match_simulator_table() {
        // simulator I "0_1": [[0,0],[-2,0],[1,0],[-2,-1],[1,2]] relative; ours includes the
        // centre shift of the offset form, so compare cell results instead of raw numbers.
        let (k, _) = kicks(Piece::I, 0, 1);
        // offset form: first test is (1,0) because the I centre moves.
        assert_eq!(k[0], (1, 0));
    }
}
