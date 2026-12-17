//! The chooser net (AZ-PREP-TASKS P3-2): position once, every candidate cheaply. Matches `train/az_model.py`.
//!
//! File version 3 is a Dueling architecture (`ENCODE_VERSION` 5):
//! - Trunk variants share the same encoder layout:
//!   - variant 0 (1-D): the 10 columns are a sequence, each column = its 24 cells + the 3 column-summary values
//!     (27 inputs); two Conv1d (kernel 3, padding 1, ReLU) give `c2` channels x 10 columns, flattened
//!     column-major as PyTorch's `flatten(1)` does (channel outer, column inner).
//!   - variant 1 (2-D): the board plane is a 24x10 image with the 3 column-summary values broadcast over all rows
//!     (4 input channels); a few 3x3 Conv2d (padding 1, stride 1 or 2, ReLU) then average-pool to `pool_h` x
//!     `pool_w` and flatten channel-major (channel, pooled row, pooled column). The spatial shape is shared across
//!     heights; a stride-2 first layer makes the trunk cheap.
//! - State-only value head: [trunk(me), trunk(opp), both side scalar blocks, tools, global] -> Linear `hs` + ReLU
//!   -> `v_wdl` (3 WDL logits, no ReLU) and `v_aux` (`naux` auxiliary values, no ReLU).
//! - Candidate: [trunk(after), candidate scalars] -> Linear `hc` + ReLU.
//! - Joint: [state features `hs`, candidate features] -> Linear `hj` + ReLU.
//! - Candidate delta heads: `dq_wdl` (3) and `pol` (1 logit) on `j` (no ReLU). The candidate's WDL logits are
//!   `Q_wdl = V_wdl + delta_Q_wdl`; the state's `v_aux` is returned unchanged for every candidate.
//!
//! Weight file (little-endian). Magic "V3AZ", then 9 u32s:
//! `file_version (= 3), encode_version (= ENCODE_VERSION), STATE, CAND, hs, hc, hj, naux, variant`,
//! then the trunk shape u32s:
//! - variant 0 (Conv1d): `c1, c2`.
//! - variant 1 (Conv2d): `nconv, channels[0..nconv], strides[0..nconv], pool_h, pool_w`;
//!   `1 <= nconv <= 8`, channels > 0, strides in {1, 2}, pool divides the output height/width.
//! Then f32 tensors in PyTorch row-major `(weight, bias)` order:
//! 1. Trunk (`conv1, conv2` for variant 0; `convs[0..nconv]` for variant 1, first layer `ic = 4`; w then b per
//!    layer; Conv2d w is `[oc][ic][3][3]`)
//! 2. `state`: `[hs][in_s]`, `[hs]`
//! 3. `v_wdl`: `[3][hs]`, `[3]`
//! 4. `v_aux`: `[naux][hs]`, `[naux]`
//! 5. `cand`: `[hc][in_c]`, `[hc]`
//! 6. `joint`: `[hj][hs + hc]`, `[hj]`
//! 7. `dq_wdl`: `[3][hj]`, `[3]`
//! 8. `pol`: `[1][hj]`, `[1]`
use crate::encode::{CAND, CAND_MODES, COLS, COLSUM, COL_FEATS, ENCODE_VERSION, PLANE, ROWS, SIDE, STATE};

const MAGIC: &[u8; 4] = b"V3AZ";
pub const FILE_VERSION: u32 = 3;
const COL_IN: usize = ROWS + COL_FEATS;
const IN2D: usize = 1 + COL_FEATS;
/// candidate scalars before the plane (mode, hold, time, lines, attack) and after the column summary
const CAND_PRE: usize = CAND_MODES + 1 + 1 + 5 + 1;
const CAND_POST: usize = CAND - CAND_PRE - PLANE - COLSUM;
const SIDE_SCALARS: usize = SIDE - PLANE - COLSUM;
const STATE_REST: usize = STATE - 2 * SIDE;

/// Dot product with 8 partial sums (lets the compiler use SIMD; the summation order differs from PyTorch's by
/// rounding only, far below the 1e-5 check).
#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    let (a, b) = (&a[..n], &b[..n]);
    let mut acc = [0f32; 8];
    let ca = a.chunks_exact(8);
    let cb = b.chunks_exact(8);
    let (ra, rb) = (ca.remainder(), cb.remainder());
    for (x, y) in ca.zip(cb) { for k in 0..8 { acc[k] += x[k] * y[k]; } }
    let mut s = ((acc[0] + acc[4]) + (acc[1] + acc[5])) + ((acc[2] + acc[6]) + (acc[3] + acc[7]));
    for (x, y) in ra.iter().zip(rb) { s += x * y; }
    s
}

#[derive(Clone, Debug)]
struct Lin { w: Vec<f32>, b: Vec<f32>, i: usize, o: usize }
impl Lin {
    #[inline]
    fn fwd(&self, x: &[f32], y: &mut Vec<f32>, relu: bool) {
        debug_assert_eq!(x.len(), self.i);
        y.clear();
        for o in 0..self.o {
            let s = self.b[o] + dot(&self.w[o * self.i..(o + 1) * self.i], x);
            y.push(if relu && s < 0.0 { 0.0 } else { s });
        }
    }
    fn count(&self) -> usize { self.w.len() + self.b.len() }
}

#[derive(Clone, Debug)]
struct Conv { w: Vec<f32>, b: Vec<f32>, i: usize, o: usize }
impl Conv {
    /// x: [i][COLS] channel-major; y: [o][COLS]; kernel 3, padding 1, ReLU. As a matrix product: the input is
    /// unfolded per column into [i][3] (im2col, zero padding) and every output is one dot with the [i][3] kernel.
    fn fwd(&self, x: &[f32], y: &mut Vec<f32>, cols: &mut Vec<f32>) {
        let k = self.i * 3;
        cols.clear();
        cols.resize(COLS * k, 0.0);
        for c in 0..COLS {
            let dst = &mut cols[c * k..(c + 1) * k];
            for i in 0..self.i {
                let xi = &x[i * COLS..(i + 1) * COLS];
                dst[i * 3] = if c > 0 { xi[c - 1] } else { 0.0 };
                dst[i * 3 + 1] = xi[c];
                dst[i * 3 + 2] = if c + 1 < COLS { xi[c + 1] } else { 0.0 };
            }
        }
        y.clear();
        y.resize(self.o * COLS, 0.0);
        for o in 0..self.o {
            let w = &self.w[o * k..(o + 1) * k];
            for c in 0..COLS { y[o * COLS + c] = (self.b[o] + dot(w, &cols[c * k..(c + 1) * k])).max(0.0); }
        }
    }
    fn count(&self) -> usize { self.w.len() + self.b.len() }
}

#[derive(Clone, Debug)]
struct Conv2d { w: Vec<f32>, b: Vec<f32>, i: usize, o: usize, ih: usize, iw: usize, oh: usize, ow: usize, stride: usize }
impl Conv2d {
    /// x: [i][ih][iw] channel-major; y: [o][oh][ow]; kernel 3, padding 1, stride 1 or 2, ReLU. The input is padded
    /// with one zero cell around the board, unfolded into [oh*ow][i][3][3] and every output is a dot per position.
    fn fwd(&self, x: &[f32], y: &mut Vec<f32>, cols: &mut Vec<f32>, pad: &mut Vec<f32>) {
        let (ic, oc, ih, iw, oh, ow, st) = (self.i, self.o, self.ih, self.iw, self.oh, self.ow, self.stride);
        let (hp, wp) = (ih + 2, iw + 2);
        pad.clear();
        pad.resize(ic * hp * wp, 0.0);
        for c in 0..ic {
            let src = &x[c * ih * iw..(c + 1) * ih * iw];
            let dst = &mut pad[c * hp * wp..(c + 1) * hp * wp];
            for y in 0..ih { dst[(y + 1) * wp + 1..(y + 1) * wp + 1 + iw].copy_from_slice(&src[y * iw..(y + 1) * iw]); }
        }
        let k = ic * 9;
        let npos = oh * ow;
        cols.clear();
        cols.resize(npos * k, 0.0);
        for oy in 0..oh {
            for ox in 0..ow {
                let dst = &mut cols[(oy * ow + ox) * k..(oy * ow + ox + 1) * k];
                let (py, px) = (oy * st, ox * st);
                for c in 0..ic {
                    let b = c * hp * wp + py * wp + px;
                    let d = &mut dst[c * 9..(c + 1) * 9];
                    d[0] = pad[b]; d[1] = pad[b + 1]; d[2] = pad[b + 2];
                    d[3] = pad[b + wp]; d[4] = pad[b + wp + 1]; d[5] = pad[b + wp + 2];
                    d[6] = pad[b + 2 * wp]; d[7] = pad[b + 2 * wp + 1]; d[8] = pad[b + 2 * wp + 2];
                }
            }
        }
        y.clear();
        y.resize(oc * npos, 0.0);
        // position outer, output channel inner: one unfolded position stays in cache while all kernels read it
        for p in 0..npos {
            let cp = &cols[p * k..(p + 1) * k];
            for o in 0..oc {
                let s = self.b[o] + dot(&self.w[o * k..(o + 1) * k], cp);
                y[o * npos + p] = s.max(0.0);
            }
        }
    }
    fn count(&self) -> usize { self.w.len() + self.b.len() }
}

#[derive(Clone, Debug)]
enum Trunk {
    Conv1 { conv1: Conv, conv2: Conv },
    Conv2 { convs: Vec<Conv2d>, pool_h: usize, pool_w: usize },
}

impl Trunk {
    fn out(&self) -> usize {
        match self {
            Trunk::Conv1 { conv2, .. } => conv2.o * COLS,
            Trunk::Conv2 { convs, pool_h, pool_w } => convs.last().map_or(0, |c| c.o) * pool_h * pool_w,
        }
    }

    fn count(&self) -> usize {
        match self {
            Trunk::Conv1 { conv1, conv2 } => conv1.count() + conv2.count(),
            Trunk::Conv2 { convs, .. } => convs.iter().map(|c| c.count()).sum(),
        }
    }

    /// Board plane (row-major y*COLS+x) + column summary (x*COL_FEATS+k) -> trunk features appended to `out`.
    fn fwd(&self, plane: &[f32], colsum: &[f32], s: &mut Scratch, out: &mut Vec<f32>) {
        match self {
            Trunk::Conv1 { conv1, conv2 } => {
                s.col.clear();
                s.col.resize(COL_IN * COLS, 0.0);
                // channel-major input: channel r < ROWS = cell (r, x); then the column-summary channels
                for y in 0..ROWS { for x in 0..COLS { s.col[y * COLS + x] = plane[y * COLS + x]; } }
                for x in 0..COLS { for k in 0..COL_FEATS { s.col[(ROWS + k) * COLS + x] = colsum[x * COL_FEATS + k]; } }
                let (col, t1, t2, unf) = (&s.col, &mut s.t1, &mut s.t2, &mut s.unf);
                conv1.fwd(col, t1, unf);
                conv2.fwd(t1, t2, unf);
                out.extend_from_slice(t2);
            }
            Trunk::Conv2 { convs, pool_h, pool_w } => {
                let mut a = std::mem::take(&mut s.col);
                let mut b = std::mem::take(&mut s.t1);
                let mut im = std::mem::take(&mut s.unf);
                let mut pad = std::mem::take(&mut s.pad);
                a.clear();
                a.resize(IN2D * PLANE, 0.0);
                a[..PLANE].copy_from_slice(&plane[..PLANE]);
                for k in 0..COL_FEATS {
                    let ch = &mut a[(1 + k) * PLANE..(2 + k) * PLANE];
                    for x in 0..COLS { let v = colsum[x * COL_FEATS + k]; for y in 0..ROWS { ch[y * COLS + x] = v; } }
                }
                for conv in convs { conv.fwd(&a, &mut b, &mut im, &mut pad); std::mem::swap(&mut a, &mut b); }
                let (ph, pw) = (*pool_h, *pool_w);
                let (h, w) = convs.last().map_or((ROWS, COLS), |c| (c.oh, c.ow));
                let (bh, bw) = (h / ph, w / pw);
                let oc = convs.last().map_or(0, |c| c.o);
                let base = out.len();
                out.resize(base + oc * ph * pw, 0.0);
                let inv = 1.0 / (bh * bw) as f32;
                for o in 0..oc {
                    let src = &a[o * h * w..(o + 1) * h * w];
                    for py in 0..ph {
                        for px in 0..pw {
                            let mut sum = 0f32;
                            for yy in py * bh..(py + 1) * bh { for &v in &src[yy * w + px * bw..yy * w + (px + 1) * bw] { sum += v; } }
                            out[base + (o * ph + py) * pw + px] = sum * inv;
                        }
                    }
                }
                s.col = a; s.t1 = b; s.unf = im; s.pad = pad;
            }
        }
    }
}

/// State-only outputs: the state features, the WDL value logits and the auxiliary values.
#[derive(Clone, Debug, PartialEq)]
pub struct StateOut { pub hs: Vec<f32>, pub v_wdl: [f32; 3], pub v_aux: Vec<f32> }

/// Net outputs for one candidate. `wdl` is the Dueling Q value (`V_wdl + delta_Q_wdl`).
#[derive(Clone, Debug, PartialEq)]
pub struct Out { pub wdl: [f32; 3], pub aux: Vec<f32>, pub logit: f32 }

#[derive(Clone, Debug)]
pub struct VNet { trunk: Trunk, state: Lin, v_wdl: Lin, v_aux: Lin, cand: Lin, joint: Lin, dq_wdl: Lin, pol: Lin, pub naux: usize }

/// Scratch buffers (reuse one per thread).
#[derive(Default)]
pub struct Scratch { col: Vec<f32>, t1: Vec<f32>, t2: Vec<f32>, unf: Vec<f32>, inp: Vec<f32>, h: Vec<f32>, j: Vec<f32>, o: Vec<f32>, pad: Vec<f32> }

/// Trunk shape read from a version-3 weight file.
enum Shape { Conv1(usize, usize), Conv2(Vec<usize>, Vec<usize>, usize, usize) }

impl VNet {
    pub fn trunk_out(&self) -> usize { self.trunk.out() }

    pub fn param_count(&self) -> usize {
        self.trunk.count() + self.state.count() + self.v_wdl.count() + self.v_aux.count() + self.cand.count()
            + self.joint.count() + self.dq_wdl.count() + self.pol.count()
    }

    pub fn from_bytes(b: &[u8]) -> Result<VNet, String> {
        let mut p = 0usize;
        let mut take = |n: usize| -> Result<&[u8], String> { if p + n > b.len() { return Err("vnet: truncated".into()); } let s = &b[p..p + n]; p += n; Ok(s) };
        if take(4)? != MAGIC { return Err("vnet: bad magic".into()); }
        let mut u = || -> Result<u32, String> { Ok(u32::from_le_bytes(take(4)?.try_into().unwrap())) };
        let fv = u()?;
        if fv != FILE_VERSION {
            return Err(format!("vnet: file version {fv}, expected {FILE_VERSION} (v3 Dueling architecture, encode version {ENCODE_VERSION})"));
        }
        let ev = u()?; if ev != ENCODE_VERSION { return Err(format!("vnet: encode version {ev}, this build encodes {ENCODE_VERSION}")); }
        let (st, ca) = (u()? as usize, u()? as usize);
        if st != STATE || ca != CAND { return Err(format!("vnet: input sizes {st}/{ca}, this build has {STATE}/{CAND}")); }
        let (hs, hc, hj, naux) = (u()? as usize, u()? as usize, u()? as usize, u()? as usize);
        let variant = u()?;
        let shape = match variant {
            0 => { let (c1, c2) = (u()? as usize, u()? as usize); Shape::Conv1(c1, c2) }
            1 => {
                let nconv = u()? as usize;
                if nconv == 0 || nconv > 8 { return Err(format!("vnet: bad conv2d layer count {nconv}")); }
                let mut channels = Vec::with_capacity(nconv);
                for _ in 0..nconv { let c = u()? as usize; if c == 0 { return Err("vnet: zero conv2d channel".into()); } channels.push(c); }
                let mut strides = Vec::with_capacity(nconv);
                for _ in 0..nconv {
                    let s = u()? as usize;
                    if s != 1 && s != 2 { return Err(format!("vnet: bad conv2d stride {s}")); }
                    strides.push(s);
                }
                let (ph, pw) = (u()? as usize, u()? as usize);
                let (mut h, mut w) = (ROWS, COLS);
                for &s in &strides { h = (h - 1) / s + 1; w = (w - 1) / s + 1; }
                if ph == 0 || pw == 0 || ph > h || pw > w || h % ph != 0 || w % pw != 0 {
                    return Err(format!("vnet: bad 2-D pool {ph}x{pw} for {h}x{w}"));
                }
                Shape::Conv2(channels, strides, ph, pw)
            }
            _ => return Err(format!("vnet: unknown trunk variant {variant}")),
        };
        drop(u);
        let mut f = |n: usize| -> Result<Vec<f32>, String> {
            let bytes = n.checked_mul(4).ok_or_else(|| "vnet: tensor size overflow".to_string())?;
            Ok(take(bytes)?.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
        };
        let trunk = match shape {
            Shape::Conv1(c1, c2) => {
                let conv1 = Conv { w: f(c1 * COL_IN * 3)?, b: f(c1)?, i: COL_IN, o: c1 };
                let conv2 = Conv { w: f(c2 * c1 * 3)?, b: f(c2)?, i: c1, o: c2 };
                Trunk::Conv1 { conv1, conv2 }
            }
            Shape::Conv2(channels, strides, pool_h, pool_w) => {
                let mut convs = Vec::with_capacity(channels.len());
                let (mut ih, mut iw, mut ic) = (ROWS, COLS, IN2D);
                for (&oc, &st) in channels.iter().zip(&strides) {
                    let (oh, ow) = ((ih - 1) / st + 1, (iw - 1) / st + 1);
                    convs.push(Conv2d { w: f(oc * ic * 9)?, b: f(oc)?, i: ic, o: oc, ih, iw, oh, ow, stride: st });
                    ic = oc; ih = oh; iw = ow;
                }
                Trunk::Conv2 { convs, pool_h, pool_w }
            }
        };
        let tr = trunk.out();
        let in_s = 2 * tr + 2 * SIDE_SCALARS + STATE_REST;
        let in_c = tr + CAND_PRE + CAND_POST;
        let state = Lin { w: f(hs * in_s)?, b: f(hs)?, i: in_s, o: hs };
        let v_wdl = Lin { w: f(3 * hs)?, b: f(3)?, i: hs, o: 3 };
        let v_aux = Lin { w: f(naux * hs)?, b: f(naux)?, i: hs, o: naux };
        let cand = Lin { w: f(hc * in_c)?, b: f(hc)?, i: in_c, o: hc };
        let joint = Lin { w: f(hj * (hs + hc))?, b: f(hj)?, i: hs + hc, o: hj };
        let dq_wdl = Lin { w: f(3 * hj)?, b: f(3)?, i: hj, o: 3 };
        let pol = Lin { w: f(hj)?, b: f(1)?, i: hj, o: 1 };
        drop(f);
        if p != b.len() { return Err(format!("vnet: {} trailing bytes", b.len() - p)); }
        Ok(VNet { trunk, state, v_wdl, v_aux, cand, joint, dq_wdl, pol, naux })
    }

    pub fn load(path: &str) -> Result<VNet, String> { VNet::from_bytes(&std::fs::read(path).map_err(|e| format!("vnet {path}: {e}"))?) }

    /// plane (PLANE, row-major y*10+x) + column summary (COLSUM) -> trunk features appended to `out`
    fn trunk(&self, plane: &[f32], colsum: &[f32], s: &mut Scratch, out: &mut Vec<f32>) {
        self.trunk.fwd(plane, colsum, s, out);
    }

    /// The state part (`encode_state` output) -> state-only outputs (features `hs`, WDL value, auxiliary values).
    pub fn eval_state(&self, state: &[f32], s: &mut Scratch) -> StateOut {
        assert_eq!(state.len(), STATE);
        let mut inp = std::mem::take(&mut s.inp);
        inp.clear();
        for k in 0..2 {
            let b = &state[k * SIDE..(k + 1) * SIDE];
            self.trunk(&b[..PLANE], &b[PLANE..PLANE + COLSUM], s, &mut inp);
        }
        for k in 0..2 { inp.extend_from_slice(&state[k * SIDE + PLANE + COLSUM..(k + 1) * SIDE]); }
        inp.extend_from_slice(&state[2 * SIDE..]);
        let mut hs = std::mem::take(&mut s.h);
        self.state.fwd(&inp, &mut hs, true);
        let mut o = std::mem::take(&mut s.o);
        self.v_wdl.fwd(&hs, &mut o, false);
        let v_wdl = [o[0], o[1], o[2]];
        self.v_aux.fwd(&hs, &mut o, false);
        let v_aux = o.clone();
        let out = StateOut { hs: hs.clone(), v_wdl, v_aux };
        s.inp = inp; s.h = hs; s.o = o;
        out
    }

    /// The state features only (kept for compatibility): `self.eval_state(x, s).hs`.
    pub fn state_features(&self, x: &[f32], s: &mut Scratch) -> Vec<f32> {
        self.eval_state(x, s).hs
    }

    /// One candidate (`encode_cand` output) given the state outputs.
    pub fn cand_out(&self, so: &StateOut, c: &[f32], s: &mut Scratch) -> Out {
        assert_eq!(c.len(), CAND);
        let mut inp = std::mem::take(&mut s.inp);
        inp.clear();
        self.trunk(&c[CAND_PRE..CAND_PRE + PLANE], &c[CAND_PRE + PLANE..CAND_PRE + PLANE + COLSUM], s, &mut inp);
        inp.extend_from_slice(&c[..CAND_PRE]);
        inp.extend_from_slice(&c[CAND - CAND_POST..]);
        let mut h = std::mem::take(&mut s.h);
        self.cand.fwd(&inp, &mut h, true);
        inp.clear();
        inp.extend_from_slice(&so.hs);
        inp.extend_from_slice(&h);
        let mut j = std::mem::take(&mut s.j);
        self.joint.fwd(&inp, &mut j, true);
        let mut o = std::mem::take(&mut s.o);
        self.dq_wdl.fwd(&j, &mut o, false);
        let wdl = [so.v_wdl[0] + o[0], so.v_wdl[1] + o[1], so.v_wdl[2] + o[2]];
        self.pol.fwd(&j, &mut o, false);
        let logit = o[0];
        s.inp = inp; s.h = h; s.j = j; s.o = o;
        Out { wdl, aux: so.v_aux.clone(), logit }
    }

    /// All candidates of one position: `eval_state` once, then `cand_out` for every `CAND`-sized chunk.
    pub fn eval(&self, state: &[f32], cands: &[f32], s: &mut Scratch) -> Vec<Out> {
        let so = self.eval_state(state, s);
        if cands.is_empty() { return Vec::new(); }
        cands.chunks_exact(CAND).map(|c| self.cand_out(&so, c, s)).collect()
    }
}

/// Softmax of WDL logits -> (win, draw, loss) probabilities.
pub fn wdl_probs(l: &[f32; 3]) -> [f32; 3] {
    let m = l[0].max(l[1]).max(l[2]);
    let e = [(l[0] - m).exp(), (l[1] - m).exp(), (l[2] - m).exp()];
    let z = e[0] + e[1] + e[2];
    [e[0] / z, e[1] / z, e[2] / z]
}

fn put_u32(out: &mut Vec<u8>, x: u32) { out.extend_from_slice(&x.to_le_bytes()); }

/// Deterministic valid v3 Conv2d weight bytes matching the default architecture: channels [16, 24, 16],
/// strides [2, 1, 1], pool (4, 5), hs = 128, hc = 64, hj = 64, naux = 3, weights in [-0.02, 0.02) from the
/// LCG used by the random-weight tool. Same seed -> same bytes.
pub fn random_v3_bytes(seed: u32) -> Vec<u8> {
    let (hs, hc, hj, naux) = (128usize, 64usize, 64usize, 3usize);
    let channels = [16usize, 24usize, 16usize];
    let strides = [2usize, 1usize, 1usize];
    let (pool_h, pool_w) = (4usize, 5usize);
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC);
    for x in [FILE_VERSION, ENCODE_VERSION, STATE as u32, CAND as u32, hs as u32, hc as u32, hj as u32, naux as u32, 1u32] {
        put_u32(&mut b, x);
    }
    put_u32(&mut b, channels.len() as u32);
    for &c in &channels { put_u32(&mut b, c as u32); }
    for &s in &strides { put_u32(&mut b, s as u32); }
    put_u32(&mut b, pool_h as u32); put_u32(&mut b, pool_w as u32);
    let mut r = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    let mut put = |out: &mut Vec<u8>, n: usize| {
        for _ in 0..n {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            let x = ((r >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.04;
            out.extend_from_slice(&x.to_le_bytes());
        }
    };
    let mut ic = IN2D;
    for &oc in &channels {
        put(&mut b, oc * ic * 9); put(&mut b, oc);
        ic = oc;
    }
    let tr = channels[channels.len() - 1] * pool_h * pool_w;
    let in_s = 2 * tr + 2 * SIDE_SCALARS + STATE_REST;
    let in_c = tr + CAND_PRE + CAND_POST;
    put(&mut b, hs * in_s); put(&mut b, hs);
    put(&mut b, 3 * hs); put(&mut b, 3);
    put(&mut b, naux * hs); put(&mut b, naux);
    put(&mut b, hc * in_c); put(&mut b, hc);
    put(&mut b, hj * (hs + hc)); put(&mut b, hj);
    put(&mut b, 3 * hj); put(&mut b, 3);
    put(&mut b, hj); put(&mut b, 1);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rnd(n: usize, b: &mut Vec<u8>) {
        let mut r = 12345u32;
        for _ in 0..n { r = r.wrapping_mul(1664525).wrapping_add(1013904223); b.extend_from_slice(&(((r >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.2).to_le_bytes()); }
    }
    fn zeros(n: usize, b: &mut Vec<u8>) { for _ in 0..n { b.extend_from_slice(&0f32.to_le_bytes()); } }

    fn heads(b: &mut Vec<u8>, hs: usize, hc: usize, hj: usize, naux: usize, tr: usize, zero_dq: bool) {
        let in_s = 2 * tr + 2 * SIDE_SCALARS + STATE_REST;
        let in_c = tr + CAND_PRE + CAND_POST;
        rnd(hs * in_s, b); rnd(hs, b);
        rnd(3 * hs, b); rnd(3, b);
        rnd(naux * hs, b); rnd(naux, b);
        rnd(hc * in_c, b); rnd(hc, b);
        rnd(hj * (hs + hc), b); rnd(hj, b);
        if zero_dq { zeros(3 * hj, b); zeros(3, b); } else { rnd(3 * hj, b); rnd(3, b); }
        rnd(hj, b); rnd(1, b);
    }

    fn tiny3_conv1(zero_dq: bool) -> Vec<u8> {
        let (c1, c2, hs, hc, hj, naux) = (4usize, 3usize, 5usize, 4usize, 6usize, 2usize);
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        for x in [FILE_VERSION, ENCODE_VERSION, STATE as u32, CAND as u32, hs as u32, hc as u32, hj as u32, naux as u32, 0u32, c1 as u32, c2 as u32] {
            put_u32(&mut b, x);
        }
        rnd(c1 * COL_IN * 3, &mut b); rnd(c1, &mut b);
        rnd(c2 * c1 * 3, &mut b); rnd(c2, &mut b);
        heads(&mut b, hs, hc, hj, naux, c2 * COLS, zero_dq);
        b
    }

    fn tiny3_conv2(zero_dq: bool) -> Vec<u8> {
        let (ch, st, ph, pw, hs, hc, hj, naux) = ([3usize, 2usize], [2usize, 1usize], 12usize, 5usize, 5usize, 4usize, 6usize, 2usize);
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        for x in [FILE_VERSION, ENCODE_VERSION, STATE as u32, CAND as u32, hs as u32, hc as u32, hj as u32, naux as u32, 1u32,
                  ch.len() as u32, ch[0] as u32, ch[1] as u32, st[0] as u32, st[1] as u32, ph as u32, pw as u32] {
            put_u32(&mut b, x);
        }
        rnd(ch[0] * IN2D * 9, &mut b); rnd(ch[0], &mut b);
        rnd(ch[1] * ch[0] * 9, &mut b); rnd(ch[1], &mut b);
        heads(&mut b, hs, hc, hj, naux, ch[1] * ph * pw, zero_dq);
        b
    }

    fn eval_ok(b: &[u8]) {
        let net = VNet::from_bytes(b).unwrap();
        assert!(VNet::from_bytes(&b[..b.len() - 1]).is_err());
        assert!(VNet::from_bytes(&b[..20]).is_err());
        let st: Vec<f32> = (0..STATE).map(|i| (i % 7) as f32 * 0.1).collect();
        let ca: Vec<f32> = (0..2 * CAND).map(|i| (i % 5) as f32 * 0.1).collect();
        let mut s = Scratch::default();
        let so = net.eval_state(&st, &mut s);
        assert_eq!(so.v_aux.len(), net.naux);
        assert_eq!(net.state_features(&st, &mut s), so.hs);
        let o = net.eval(&st, &ca, &mut s);
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].aux.len(), net.naux);
        assert_eq!(o[0].aux, so.v_aux);
        let first = net.cand_out(&so, &ca[..CAND], &mut s);
        assert_eq!(first, o[0]);
        // same input -> same output; scratch reuse does not leak state
        assert_eq!(net.eval(&st, &ca, &mut s), o);
        assert_eq!(net.eval_state(&st, &mut s), so);
        assert!(net.eval(&st, &[], &mut s).is_empty());
        let p = wdl_probs(&o[0].wdl);
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn load_and_eval_v3_conv1() {
        let b = tiny3_conv1(false);
        eval_ok(&b);
        let mut bad = b.clone(); bad[8] ^= 1; // encode version
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[4..8].copy_from_slice(&2u32.to_le_bytes()); // old file version 2
        let err = VNet::from_bytes(&bad).unwrap_err();
        assert!(err.contains("file version"), "unclear error: {err}");
        let mut bad = b.clone(); bad[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert!(VNet::from_bytes(&bad).is_err());
    }

    #[test]
    fn load_and_eval_v3_conv2() {
        let b = tiny3_conv2(false);
        eval_ok(&b);
        let mut bad = b.clone(); bad[36] = 9; // unknown variant
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[60..64].copy_from_slice(&5u32.to_le_bytes()); // 12 % 5 != 0
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[52..56].copy_from_slice(&3u32.to_le_bytes()); // stride must be 1 or 2
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[40..44].copy_from_slice(&0u32.to_le_bytes()); // nconv must be >= 1
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[4..8].copy_from_slice(&2u32.to_le_bytes()); // old file version 2
        assert!(VNet::from_bytes(&bad).is_err());
    }

    #[test]
    fn dueling_identity_and_delta_q() {
        for b in [tiny3_conv1(true), tiny3_conv2(true)] {
            let net = VNet::from_bytes(&b).unwrap();
            let st: Vec<f32> = (0..STATE).map(|i| (i % 7) as f32 * 0.1).collect();
            let ca: Vec<f32> = (0..CAND).map(|i| (i % 5) as f32 * 0.1).collect();
            let mut s = Scratch::default();
            let so = net.eval_state(&st, &mut s);
            let o = net.cand_out(&so, &ca, &mut s);
            // dq_wdl weights/biases are zero -> Q_wdl == V_wdl and aux is the state's aux
            assert_eq!(o.wdl, so.v_wdl);
            assert_eq!(o.aux, so.v_aux);
            let outs = net.eval(&st, &ca, &mut s);
            assert_eq!(outs.len(), 1);
            assert_eq!(outs[0], o);
        }
        // non-zero dq_wdl makes the candidate value differ from the state value
        let net = VNet::from_bytes(&tiny3_conv1(false)).unwrap();
        let st: Vec<f32> = (0..STATE).map(|i| (i % 7) as f32 * 0.1).collect();
        let ca: Vec<f32> = (0..CAND).map(|i| (i % 5) as f32 * 0.1).collect();
        let mut s = Scratch::default();
        let so = net.eval_state(&st, &mut s);
        let o = net.cand_out(&so, &ca, &mut s);
        assert_ne!(o.wdl, so.v_wdl);
    }

    #[test]
    fn random_v3_bytes_loads_evals_and_counts() {
        let b = random_v3_bytes(1);
        assert_eq!(b, random_v3_bytes(1));
        assert_ne!(b, random_v3_bytes(2));
        let net = VNet::from_bytes(&b).unwrap();
        assert_eq!(net.naux, 3);
        assert_eq!(net.trunk_out(), 16 * 4 * 5);
        assert_eq!(net.param_count(), 156_098);
        assert_eq!(b.len(), 4 + 18 * 4 + 156_098 * 4);
        // all weights in [-0.02, 0.02)
        let body = &b[4 + 18 * 4..];
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for c in body.chunks_exact(4) {
            let x = f32::from_le_bytes(c.try_into().unwrap());
            lo = lo.min(x); hi = hi.max(x);
        }
        assert!(lo >= -0.02 && hi < 0.02, "weight range [{lo}, {hi})");
        let st: Vec<f32> = (0..STATE).map(|i| (i % 11) as f32 * 0.01).collect();
        let ca: Vec<f32> = (0..2 * CAND).map(|i| (i % 13) as f32 * 0.01).collect();
        let mut s = Scratch::default();
        let out = net.eval(&st, &ca, &mut s);
        assert_eq!(out.len(), 2);
        for o in &out {
            assert_eq!(o.aux.len(), 3);
            assert!(o.wdl.iter().all(|x| x.is_finite()));
            assert!(o.logit.is_finite());
            let p = wdl_probs(&o.wdl);
            assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        }
        let so = net.eval_state(&st, &mut s);
        let o = net.cand_out(&so, &ca[..CAND], &mut s);
        assert_eq!(o, out[0]);
        assert!(net.eval(&st, &[], &mut s).is_empty());
        assert_eq!(net.eval_state(&st, &mut s), so);
    }
}
