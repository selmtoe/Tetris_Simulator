//! Tiny MLP (ReLU hidden layers, linear output). Text format written by train.py:
//! line 1: "mlp <n_layers>" ; then per layer: "<out> <in>" followed by out*in weights and out biases.
pub struct Mlp { pub layers: Vec<(usize, usize, Vec<f32>, Vec<f32>)> }

impl Mlp {
    pub fn load(path: &str) -> std::io::Result<Mlp> {
        let s = std::fs::read_to_string(path)?;
        let mut it = s.split_whitespace();
        let tag = it.next().unwrap_or("");
        assert_eq!(tag, "mlp", "bad model file");
        let n: usize = it.next().unwrap().parse().unwrap();
        let mut layers = Vec::new();
        for _ in 0..n {
            let o: usize = it.next().unwrap().parse().unwrap();
            let i: usize = it.next().unwrap().parse().unwrap();
            let w: Vec<f32> = (0..o * i).map(|_| it.next().unwrap().parse().unwrap()).collect();
            let b: Vec<f32> = (0..o).map(|_| it.next().unwrap().parse().unwrap()).collect();
            layers.push((o, i, w, b));
        }
        Ok(Mlp { layers })
    }
    pub fn input_dim(&self) -> usize { self.layers[0].1 }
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
