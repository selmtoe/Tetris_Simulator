use v3core::game::Bot;

pub fn make_bot(spec: &str) -> Box<dyn Bot> {
    if let Some(r) = spec.strip_prefix("cc") {
        let k: u32 = r.parse().unwrap_or(50);
        return Box::new(ccbridge::CcBot::new(k * 1000));
    }
    if let Some(r) = spec.strip_prefix("own") {
        // ownK[@model[*scale]][#k=v;k=v] : own Cold-Clear-style DAG search with K thousand nodes
        let (r, wspec) = match r.split_once('#') { Some((a, t)) => (a, t.to_string()), None => (r, String::new()) };
        let (r, model) = match r.split_once('@') { Some((a, m)) => (a, Some(m.to_string())), None => (r, None) };
        let k: usize = r.parse().unwrap_or(20);
        let mut b = v3core::ccsearch::CcStyleBot::new(k * 1000);
        if let Some(m) = model {
            let (path, scale) = match m.split_once('*') { Some((p, s)) => (p.to_string(), s.parse().unwrap_or(100.0)), None => (m, 100.0) };
            b.mlp = Some(std::sync::Arc::new(v3core::nn::Mlp::load(&path).expect("model")));
            b.nn_scale = scale;
        }
        if let Ok(t) = std::env::var("V3_THETA") { apply_theta(&mut b.w, &t); }
        for kv in wspec.split(';') {
            if let Some((k, v)) = kv.split_once('=') {
                if k == "theta" { apply_theta(&mut b.w, v); continue; }
                let v: i32 = v.parse().unwrap_or(0);
                match k { "st_hf" => b.w.st_hf = v, "st_intrude" => b.w.st_intrude = v, "st_seed3" => b.w.st_seed3 = v,
                          "combo" => b.w.combo_garbage = v, "top_half" => b.w.top_half = v, "height" => b.w.height = v,
                          "well" => b.w.well_depth = v, "ren" => b.w.ren_root = v, _ => eprintln!("unknown {k}") }
            }
        }
        static S: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(11);
        b.seed = S.fetch_add(1000, std::sync::atomic::Ordering::SeqCst);
        return Box::new(b);
    }
    if let Some(r) = spec.strip_prefix("beam") {
        let mut it = r.split('x');
        let w = it.next().and_then(|s| s.parse().ok()).unwrap_or(200);
        let d = it.next().and_then(|s| s.parse().ok()).unwrap_or(6);
        return Box::new(v3core::search::BeamBot::new(w, d));
    }
    if let Some(r) = spec.strip_prefix("nn") {
        // nnWxD[@model][~temp][!stack][#weights k=v;k=v]
        let (r, wspec) = match r.split_once('#') { Some((a, t)) => (a, t.replace(';', ",")), None => (r, String::new()) };
        let (r, stack) = match r.split_once('!') { Some((a, t)) => (a, t.parse().unwrap_or(1.0)), None => (r, 0.0) };
        let (r, temp) = match r.split_once('~') { Some((a, t)) => (a, t.parse().unwrap_or(0.0)), None => (r, 0.0) };
        let (dims, model) = match r.split_once('@') { Some((a, m)) => (a, Some(m)), None => (r, None) };
        let mut it = dims.split('x');
        let w = it.next().and_then(|s| s.parse().ok()).unwrap_or(100);
        let d = it.next().and_then(|s| s.parse().ok()).unwrap_or(5);
        let mlp = model.map(|m| std::sync::Arc::new(v3core::nn::Mlp::load(m).expect("model")));
        static SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let s = SEED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut b = v3core::nnbot::NnBot::new(mlp, w, d, temp, s);
        b.w.stack = stack;
        b.w.apply(&wspec);
        return Box::new(b);
    }
    panic!("unknown bot {spec}");
}


pub mod rec {
    use std::sync::{Arc, Mutex};
    use v3core::features::{side_summary, NF};
    use v3core::game::{Bot, View};
    use v3core::movegen::Move;

    #[derive(Clone)]
    pub struct Row { pub t: u32, pub attack: u32, pub received: u32, pub pieces: u32, pub f: [f32; NF] }

    pub struct Recorder { pub inner: Box<dyn Bot>, pub rows: Arc<Mutex<Vec<Row>>> }
    impl Bot for Recorder {
        fn name(&self) -> String { self.inner.name() }
        fn reset(&mut self) { self.inner.reset(); }
        fn seed_game(&mut self, s: u64) { self.inner.seed_game(s); }
        fn choose(&mut self, v: &View) -> Option<Move> {
            let me = v.me;
            let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
            let mut f = [0f32; NF];
            let bag = v3core::ccsearch::root_from_view(v).bag;
            v3core::features::features_full(&me.board, Some(me.current), &me.queue, bag, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
            self.rows.lock().unwrap().push(Row { t: v.now, attack: me.attack_total, received: me.received, pieces: me.pieces, f });
            self.inner.choose(v)
        }
    }
}

/// Load SPSA theta (same order as bench/src/bin/tune.rs) into StdW.
pub fn apply_theta(w: &mut v3core::cceval::StdW, path: &str) {
    let s = std::fs::read_to_string(path).unwrap_or_default();
    let t: Vec<f64> = s.split(|c: char| c == '[' || c == ']' || c == ',').filter_map(|x| x.trim().parse().ok()).collect();
    if t.len() < 25 { eprintln!("theta file too short"); return; }
    let g = |i: usize| t[i].round() as i32;
    w.back_to_back = g(0); w.bumpiness = g(1); w.bumpiness_sq = g(2); w.row_transitions = g(3); w.height = g(4);
    w.top_half = g(5); w.top_quarter = g(6); w.jeopardy = g(7); w.cavity_cells = g(8); w.overhang_cells = g(9);
    w.covered_cells = g(10); w.tslot[1] = g(11); w.tslot[2] = g(12); w.tslot[3] = g(13); w.well_depth = g(14);
    w.b2b_clear = g(15); w.clear[4] = g(16); w.tspin[2] = g(17); w.tspin[3] = g(18); w.combo_garbage = g(19);
    w.wasted_t = g(20); w.st_hf = g(21); w.st_intrude = g(22); w.st_seed3 = g(23); w.kill = g(24);
    if t.len() >= 26 { w.ren_root = g(25); }
}

/// Start boards from `V3_STARTS` (a starts.json with "boards": [[40 row ints], ...]); the game seed picks one.
pub fn start_for(seed: u64) -> Option<v3core::board::Board> {
    static B: std::sync::OnceLock<Vec<v3core::board::Board>> = std::sync::OnceLock::new();
    let boards = B.get_or_init(|| {
        let Ok(p) = std::env::var("V3_STARTS") else { return Vec::new() };
        let s = std::fs::read_to_string(&p).expect("V3_STARTS file");
        let body = &s[s.find("\"boards\"").expect("boards key")..];
        let body = &body[..body.find("\"meta\"").unwrap_or(body.len())];
        let nums: Vec<u16> = body.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
        nums.chunks_exact(40).map(|c| { let mut b = v3core::board::Board::default(); b.rows.copy_from_slice(c); b }).collect()
    });
    if boards.is_empty() { None } else { Some(boards[(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) as usize % boards.len()]) }
}
