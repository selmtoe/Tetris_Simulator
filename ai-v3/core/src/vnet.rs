//! The chooser net (AZ-PREP-TASKS P3-2): position once, every candidate cheaply. Matches `train/az_model.py`.
//!
//! Two trunk variants share the same heads (and the same `encode.rs` input layout):
//! - 1-D (version 1 / variant 0): the 10 columns are a sequence, each column = its 24 cells + the 3 column-summary
//!   values (27 inputs); two Conv1d (kernel 3, padding 1, ReLU) give `c2` channels x 10 columns, flattened
//!   column-major as PyTorch's `flatten(1)` does (channel outer, column inner).
//! - 2-D (variant 1): the board plane is a 24x10 image with the 3 column-summary values broadcast over all rows
//!   (4 input channels); a few 3x3 Conv2d (padding 1, stride 1 or 2, ReLU) then average-pool to `pool_h` x
//!   `pool_w` and flatten channel-major (channel, pooled row, pooled column). The spatial shape is shared across
//!   heights; a stride-2 first layer makes the trunk cheap.
//! - State: [trunk(me), trunk(opp), both side scalar blocks, tools, global] -> Linear `hs` + ReLU.
//! - Candidate: [trunk(after), candidate scalars] -> Linear `hc` + ReLU.
//! - Joint: [state, candidate] -> Linear `hj` + ReLU -> heads: WDL logits (3), auxiliary values (`naux`), policy
//!   logit (1; softmax over the candidates of one position).
//!
//! Weight file (little-endian). Version 1 (old files, still written for the 1-D trunk): magic "V3AZ", file
//! version u32 = 1, encode version u32, then u32 sizes STATE, CAND, c1, c2, hs, hc, hj, naux, then the tensors as
//! f32 in this order, each PyTorch-shaped: conv1.w [c1][27][3], conv1.b [c1], conv2.w [c2][c1][3], conv2.b [c2],
//! state.w [hs][IN_S], state.b, cand.w [hc][IN_C], cand.b, joint.w [hj][hs+hc], joint.b, wdl.w [3][hj], wdl.b,
//! aux.w [naux][hj], aux.b, pol.w [1][hj], pol.b.
//! Version 2 (variant selectable): magic, file version u32 = 2, encode version u32, STATE, CAND, hs, hc, hj, naux,
//! variant u32 (0 = 1-D, 1 = 2-D), then the trunk shape. Variant 0: c1, c2 and the same conv1/conv2 tensors as
//! version 1. Variant 1: nconv, channels[nconv], strides[nconv] (1 or 2), pool_h, pool_w, then per layer conv.w
//! [oc][ic][3][3], conv.b [oc] (ic = 4 for the first layer, else the previous oc); then the same state..pol tensors
//! as version 1.
use crate::encode::{CAND, CAND_MODES, COLS, COLSUM, COL_FEATS, ENCODE_VERSION, PLANE, ROWS, SIDE, STATE};

const MAGIC: &[u8; 4] = b"V3AZ";
const FILE_VERSION_1D: u32 = 1;
const FILE_VERSION: u32 = 2;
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

/// Net outputs for one candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct Out { pub wdl: [f32; 3], pub aux: Vec<f32>, pub logit: f32 }

#[derive(Clone, Debug)]
pub struct VNet { trunk: Trunk, state: Lin, cand: Lin, joint: Lin, wdl: Lin, aux: Lin, pol: Lin, pub naux: usize }

/// Scratch buffers (reuse one per thread).
#[derive(Default)]
pub struct Scratch { col: Vec<f32>, t1: Vec<f32>, t2: Vec<f32>, unf: Vec<f32>, inp: Vec<f32>, h: Vec<f32>, j: Vec<f32>, o: Vec<f32>, pad: Vec<f32> }

impl VNet {
    pub fn trunk_out(&self) -> usize { self.trunk.out() }

    pub fn from_bytes(b: &[u8]) -> Result<VNet, String> {
        let mut p = 0usize;
        let mut take = |n: usize| -> Result<&[u8], String> { if p + n > b.len() { return Err("vnet: truncated".into()); } let s = &b[p..p + n]; p += n; Ok(s) };
        if take(4)? != MAGIC { return Err("vnet: bad magic".into()); }
        let mut u = || -> Result<u32, String> { Ok(u32::from_le_bytes(take(4)?.try_into().unwrap())) };
        let fv = u()?;
        if fv != FILE_VERSION_1D && fv != FILE_VERSION { return Err(format!("vnet: file version {fv}, expected {FILE_VERSION_1D} or {FILE_VERSION}")); }
        let ev = u()?; if ev != ENCODE_VERSION { return Err(format!("vnet: encode version {ev}, this build encodes {ENCODE_VERSION}")); }
        let (st, ca) = (u()? as usize, u()? as usize);
        if st != STATE || ca != CAND { return Err(format!("vnet: input sizes {st}/{ca}, this build has {STATE}/{CAND}")); }
        let (hs, hc, hj, naux, shape) = if fv == FILE_VERSION_1D {
            let (c1, c2, hs, hc, hj, naux) = (u()? as usize, u()? as usize, u()? as usize, u()? as usize, u()? as usize, u()? as usize);
            (hs, hc, hj, naux, Shape::Conv1(c1, c2))
        } else {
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
            (hs, hc, hj, naux, shape)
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
        let cand = Lin { w: f(hc * in_c)?, b: f(hc)?, i: in_c, o: hc };
        let joint = Lin { w: f(hj * (hs + hc))?, b: f(hj)?, i: hs + hc, o: hj };
        let wdl = Lin { w: f(3 * hj)?, b: f(3)?, i: hj, o: 3 };
        let aux = Lin { w: f(naux * hj)?, b: f(naux)?, i: hj, o: naux };
        let pol = Lin { w: f(hj)?, b: f(1)?, i: hj, o: 1 };
        drop(f);
        if p != b.len() { return Err(format!("vnet: {} trailing bytes", b.len() - p)); }
        Ok(VNet { trunk, state, cand, joint, wdl, aux, pol, naux })
    }

    pub fn load(path: &str) -> Result<VNet, String> { VNet::from_bytes(&std::fs::read(path).map_err(|e| format!("vnet {path}: {e}"))?) }

    /// plane (PLANE, row-major y*10+x) + column summary (COLSUM) -> trunk features appended to `out`
    fn trunk(&self, plane: &[f32], colsum: &[f32], s: &mut Scratch, out: &mut Vec<f32>) {
        self.trunk.fwd(plane, colsum, s, out);
    }

    /// The position part (`encode_state` output) -> state features (length hs).
    pub fn state_features(&self, x: &[f32], s: &mut Scratch) -> Vec<f32> {
        assert_eq!(x.len(), STATE);
        let mut inp = std::mem::take(&mut s.inp);
        inp.clear();
        for k in 0..2 {
            let b = &x[k * SIDE..(k + 1) * SIDE];
            self.trunk(&b[..PLANE], &b[PLANE..PLANE + COLSUM], s, &mut inp);
        }
        for k in 0..2 { inp.extend_from_slice(&x[k * SIDE + PLANE + COLSUM..(k + 1) * SIDE]); }
        inp.extend_from_slice(&x[2 * SIDE..]);
        let mut h = Vec::new();
        self.state.fwd(&inp, &mut h, true);
        s.inp = inp;
        h
    }

    /// One candidate (`encode_cand` output) given the state features.
    pub fn cand_out(&self, hs: &[f32], c: &[f32], s: &mut Scratch) -> Out {
        assert_eq!(c.len(), CAND);
        let mut inp = std::mem::take(&mut s.inp);
        inp.clear();
        self.trunk(&c[CAND_PRE..CAND_PRE + PLANE], &c[CAND_PRE + PLANE..CAND_PRE + PLANE + COLSUM], s, &mut inp);
        inp.extend_from_slice(&c[..CAND_PRE]);
        inp.extend_from_slice(&c[CAND - CAND_POST..]);
        let mut h = std::mem::take(&mut s.h);
        self.cand.fwd(&inp, &mut h, true);
        inp.clear();
        inp.extend_from_slice(hs);
        inp.extend_from_slice(&h);
        let mut j = std::mem::take(&mut s.j);
        self.joint.fwd(&inp, &mut j, true);
        let mut o = std::mem::take(&mut s.o);
        self.wdl.fwd(&j, &mut o, false);
        let wdl = [o[0], o[1], o[2]];
        self.aux.fwd(&j, &mut o, false);
        let aux = o.clone();
        self.pol.fwd(&j, &mut o, false);
        let logit = o[0];
        s.inp = inp; s.h = h; s.j = j; s.o = o;
        Out { wdl, aux, logit }
    }

    /// All candidates of one position.
    pub fn eval(&self, state: &[f32], cands: &[f32], s: &mut Scratch) -> Vec<Out> {
        let hs = self.state_features(state, s);
        cands.chunks_exact(CAND).map(|c| self.cand_out(&hs, c, s)).collect()
    }
}

/// Trunk shape read from a version-2 weight file (version 1 is always the 1-D shape).
enum Shape { Conv1(usize, usize), Conv2(Vec<usize>, Vec<usize>, usize, usize) }

/// Softmax of WDL logits -> (win, draw, loss) probabilities.
pub fn wdl_probs(l: &[f32; 3]) -> [f32; 3] {
    let m = l[0].max(l[1]).max(l[2]);
    let e = [(l[0] - m).exp(), (l[1] - m).exp(), (l[2] - m).exp()];
    let z = e[0] + e[1] + e[2];
    [e[0] / z, e[1] / z, e[2] / z]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rnd(n: usize, b: &mut Vec<u8>) {
        let mut r = 12345u32;
        for _ in 0..n { r = r.wrapping_mul(1664525).wrapping_add(1013904223); b.extend_from_slice(&(((r >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.2).to_le_bytes()); }
    }

    fn tiny() -> Vec<u8> {
        let (c1, c2, hs, hc, hj, naux) = (4usize, 3usize, 5usize, 4usize, 6usize, 2usize);
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        for x in [FILE_VERSION_1D, ENCODE_VERSION, STATE as u32, CAND as u32, c1 as u32, c2 as u32, hs as u32, hc as u32, hj as u32, naux as u32] { b.extend_from_slice(&x.to_le_bytes()); }
        let tr = c2 * COLS;
        let n = c1 * COL_IN * 3 + c1 + c2 * c1 * 3 + c2 + hs * (2 * tr + 2 * SIDE_SCALARS + STATE_REST) + hs
            + hc * (tr + CAND_PRE + CAND_POST) + hc + hj * (hs + hc) + hj + 3 * hj + 3 + naux * hj + naux + hj + 1;
        rnd(n, &mut b);
        b
    }

    fn tiny2() -> Vec<u8> {
        let (ch, st, ph, pw, hs, hc, hj, naux) = ([3usize, 2usize], [2usize, 1usize], 12usize, 5usize, 5usize, 4usize, 6usize, 2usize);
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        for x in [FILE_VERSION, ENCODE_VERSION, STATE as u32, CAND as u32, hs as u32, hc as u32, hj as u32, naux as u32, 1u32, ch.len() as u32, ch[0] as u32, ch[1] as u32, st[0] as u32, st[1] as u32, ph as u32, pw as u32] { b.extend_from_slice(&x.to_le_bytes()); }
        let tr = ch[1] * ph * pw;
        let n = ch[0] * IN2D * 9 + ch[0] + ch[1] * ch[0] * 9 + ch[1] + hs * (2 * tr + 2 * SIDE_SCALARS + STATE_REST) + hs
            + hc * (tr + CAND_PRE + CAND_POST) + hc + hj * (hs + hc) + hj + 3 * hj + 3 + naux * hj + naux + hj + 1;
        rnd(n, &mut b);
        b
    }

    fn eval_ok(b: &[u8]) {
        let net = VNet::from_bytes(b).unwrap();
        assert!(VNet::from_bytes(&b[..b.len() - 1]).is_err());
        let st: Vec<f32> = (0..STATE).map(|i| (i % 7) as f32 * 0.1).collect();
        let ca: Vec<f32> = (0..2 * CAND).map(|i| (i % 5) as f32 * 0.1).collect();
        let mut s = Scratch::default();
        let o = net.eval(&st, &ca, &mut s);
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].aux.len(), net.naux);
        // same input -> same output; scratch reuse does not leak state
        assert_eq!(net.eval(&st, &ca, &mut s), o);
        let p = wdl_probs(&o[0].wdl);
        assert!((p.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn load_and_eval() {
        let b = tiny();
        eval_ok(&b);
        let mut bad = b.clone(); bad[8] ^= 1; // encode version
        assert!(VNet::from_bytes(&bad).is_err());
    }

    #[test]
    fn load_and_eval_2d() {
        let b = tiny2();
        eval_ok(&b);
        let mut bad = b.clone(); bad[36] = 9; // unknown variant
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[60..64].copy_from_slice(&5u32.to_le_bytes()); // 12 % 5 != 0
        assert!(VNet::from_bytes(&bad).is_err());
        let mut bad = b.clone(); bad[52..56].copy_from_slice(&3u32.to_le_bytes()); // stride must be 1 or 2
        assert!(VNet::from_bytes(&bad).is_err());
    }
}
