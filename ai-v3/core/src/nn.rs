//! Tiny MLP (ReLU hidden layers, linear output). Text format written by train.py:
//! line 1: "mlp <n_layers>" ; then per layer: "<out> <in>" followed by out*in weights and out biases.
/// `uses_ren`: the model was trained with the REN-expectation slots (43, 44); file tag "mlpr".
pub struct Mlp { pub layers: Vec<(usize, usize, Vec<f32>, Vec<f32>)>, pub uses_ren: bool }

impl Mlp {
    pub fn load(path: &str) -> std::io::Result<Mlp> {
        let s = std::fs::read_to_string(path)?;
        let mut it = s.split_whitespace();
        let tag = it.next().unwrap_or("");
        assert!(tag == "mlp" || tag == "mlpr", "bad model file");
        let uses_ren = tag == "mlpr";
        let n: usize = it.next().unwrap().parse().unwrap();
        let mut layers = Vec::new();
        for _ in 0..n {
            let o: usize = it.next().unwrap().parse().unwrap();
            let i: usize = it.next().unwrap().parse().unwrap();
            let w: Vec<f32> = (0..o * i).map(|_| it.next().unwrap().parse().unwrap()).collect();
            let b: Vec<f32> = (0..o).map(|_| it.next().unwrap().parse().unwrap()).collect();
            layers.push((o, i, w, b));
        }
        Ok(Mlp { layers, uses_ren })
    }
    pub fn input_dim(&self) -> usize { self.layers[0].1 }
    /// First output only, without heap allocation (same arithmetic as `forward`). Layers up to 256 wide.
    pub fn forward1(&self, x: &[f32]) -> f32 {
        let mut a = [0f32; 256];
        let mut bb = [0f32; 256];
        a[..x.len()].copy_from_slice(x);
        let nl = self.layers.len();
        let (mut cur, mut nxt) = (&mut a, &mut bb);
        for (li, (o, i, w, b)) in self.layers.iter().enumerate() {
            for r in 0..*o {
                let row = &w[r * i..(r + 1) * i];
                let mut acc = 0.0f32;
                for k in 0..*i { acc += row[k] * cur[k]; }
                let mut v = b[r] + acc;
                if li + 1 < nl && v < 0.0 { v = 0.0; }
                nxt[r] = v;
            }
            std::mem::swap(&mut cur, &mut nxt);
        }
        cur[0]
    }
    pub fn forward(&self, x: &[f32]) -> Vec<f32> {
        let mut cur: Vec<f32> = x.to_vec();
        let nl = self.layers.len();
        for (li, (o, i, w, b)) in self.layers.iter().enumerate() {
            let mut nxt = b.clone();
            for r in 0..*o {
                let row = &w[r * i..(r + 1) * i];
                let mut acc = 0.0f32;
                for k in 0..*i { acc += row[k] * cur[k]; }
                nxt[r] += acc;
                if li + 1 < nl && nxt[r] < 0.0 { nxt[r] = 0.0; }
            }
            cur = nxt;
        }
        cur
    }
}
