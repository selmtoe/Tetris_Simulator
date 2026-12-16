//! Deterministic random position generator used by both the differential test
//! and the benchmark.

#[derive(Clone, Debug)]
pub struct Case {
    pub rows_bottom_up: Vec<u16>,
    pub pieces: Vec<u8>,
    pub max_depth: usize,
    pub max_lines: usize,
    pub hold_empty: bool,
}

struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Rng { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    fn shuffle_u8(&mut self, values: &mut [u8]) {
        for i in (1..values.len()).rev() {
            let j = self.below(i + 1);
            values.swap(i, j);
        }
    }

    fn shuffle_u16(&mut self, values: &mut [u16]) {
        for i in (1..values.len()).rev() {
            let j = self.below(i + 1);
            values.swap(i, j);
        }
    }
}

fn random_bag_sequence(rng: &mut Rng, length: usize) -> Vec<u8> {
    let mut sequence = Vec::with_capacity(length);
    while sequence.len() < length {
        let mut bag = [0u8, 1, 2, 3, 4, 5, 6];
        rng.shuffle_u8(&mut bag);
        for piece in bag {
            if sequence.len() < length {
                sequence.push(piece);
            }
        }
    }
    sequence
}

fn random_board(rng: &mut Rng, height: usize, cells: usize) -> Vec<u16> {
    let total = height * 10;
    let mut positions: Vec<u16> = (0..total as u16).collect();
    rng.shuffle_u16(&mut positions[..]);
    positions.truncate(cells);

    // Make sure the top row is actually used when the board is non-empty.
    if cells > 0 {
        let top_start = (height - 1) * 10;
        if !positions.iter().any(|&p| p as usize >= top_start) {
            let top_pos = (top_start + rng.below(10)) as u16;
            positions[0] = top_pos;
        }
    }

    let mut rows = vec![0u16; height];
    for p in positions {
        let x = p as usize % 10;
        let y = p as usize / 10;
        rows[y] |= 1u16 << x;
    }
    rows
}

/// Deterministic search-node cap used while sampling the benchmark/test set.
/// Positions whose first/failed search exceeds it are resampled; this keeps
/// the 3,000-position differential test and benchmark runnable while still
/// covering empty boards and partial boards of height 2/4/6, max_lines 4/6.
const SAMPLE_NODE_LIMIT: u64 = 1_000;

fn random_case(rng: &mut Rng, index: usize) -> Case {
    if index % 7 == 0 {
        let max_lines = 4usize;
        let max_depth = 10usize;
        let length = 10 + rng.below(2); // 10 or 11
        let pieces = random_bag_sequence(rng, length);
        let rows = vec![0u16; 6];
        let hold_empty = (rng.next_u64() & 1) == 0;
        return Case {
            rows_bottom_up: rows,
            pieces,
            max_depth,
            max_lines,
            hold_empty,
        };
    }

    let height = [2usize, 4, 6][rng.below(3)];
    let max_lines = if rng.below(2) == 0 { 4usize } else { 6usize };

    // C = 10 * max_lines - 4 * max_depth, with 5 <= max_depth <= 11 and
    // 0 <= C <= 10 * height.
    let mut valid_depths = Vec::new();
    for d in 5..=11usize {
        let cells = 10 * max_lines;
        if 4 * d <= cells {
            let c = cells - 4 * d;
            if c <= 10 * height {
                valid_depths.push(d);
            }
        }
    }
    let max_depth = valid_depths[rng.below(valid_depths.len())];
    let cells = 10 * max_lines - 4 * max_depth;
    let rows = random_board(rng, height, cells);
    let min_len = max_depth.max(5);
    let length = min_len + rng.below(12 - min_len); // 5..=11
    let pieces = random_bag_sequence(rng, length);
    let hold_empty = (rng.next_u64() & 1) == 0;
    Case {
        rows_bottom_up: rows,
        pieces,
        max_depth,
        max_lines,
        hold_empty,
    }
}

/// Generates `count` cases.  Empty boards plus random partial boards of height
/// 2/4/6, random 7-bag sequences of 5..11 pieces, hold empty/not,
/// max_depth = pieces needed, max_lines in {4, 6}.
pub fn generate_cases(count: usize) -> Vec<Case> {
    let mut rng = Rng::new(0x5f37_5d3c_91a2_b4c7);
    let mut cases = Vec::with_capacity(count);
    let tables = crate::tables::Tables::create();
    let mut memo = crate::fast::Memo::new();

    let mut index = 0usize;
    while index < count {
        let candidate = random_case(&mut rng, index);
        let board = crate::fast::build_initial(&candidate.rows_bottom_up);
        let (_, aborted, _) = crate::fast::find_limited(
            &tables,
            board,
            &candidate.pieces,
            candidate.max_depth,
            candidate.max_lines,
            candidate.hold_empty,
            &mut memo,
            SAMPLE_NODE_LIMIT,
        );
        if !aborted {
            cases.push(candidate);
            index += 1;
        }
    }
    cases
}

/// Generates `count` random positions whose normal search visits between
/// `min_nodes` and `max_nodes` states.  Used to exercise the failed-state
/// transposition table (which only activates above 4096 visited states).
pub fn generate_medium_cases(count: usize, min_nodes: u64, max_nodes: u64) -> Vec<Case> {
    let mut rng = Rng::new(0x91e1_0da5_c3f7_2b41);
    let mut cases = Vec::with_capacity(count);
    let tables = crate::tables::Tables::create();
    let mut memo = crate::fast::Memo::new();

    let mut index = 0usize;
    while index < count {
        let candidate = random_case(&mut rng, index);
        let board = crate::fast::build_initial(&candidate.rows_bottom_up);
        let (_, aborted, visited) = crate::fast::find_limited(
            &tables,
            board,
            &candidate.pieces,
            candidate.max_depth,
            candidate.max_lines,
            candidate.hold_empty,
            &mut memo,
            max_nodes,
        );
        if !aborted && visited >= min_nodes {
            cases.push(candidate);
            index += 1;
        }
    }
    cases
}
