use v3core::game::Bot;

pub fn make_bot(spec: &str) -> Box<dyn Bot> {
    if let Some(r) = spec.strip_prefix("cc") {
        let k: u32 = r.parse().unwrap_or(50);
        return Box::new(ccbridge::CcBot::new(k * 1000));
    }
    if let Some(r) = spec.strip_prefix("own") {
        // ownK[#k=v;k=v] : own Cold-Clear-style DAG search with K thousand nodes
        let (r, wspec) = match r.split_once('#') { Some((a, t)) => (a, t.to_string()), None => (r, String::new()) };
        let k: usize = r.parse().unwrap_or(20);
        let mut b = v3core::ccsearch::CcStyleBot::new(k * 1000);
        for kv in wspec.split(';') {
            if let Some((k, v)) = kv.split_once('=') {
                let v: i32 = v.parse().unwrap_or(0);
                match k { "st_hf" => b.w.st_hf = v, "st_intrude" => b.w.st_intrude = v, "st_seed3" => b.w.st_seed3 = v,
                          "combo" => b.w.combo_garbage = v, "top_half" => b.w.top_half = v, "height" => b.w.height = v,
                          "well" => b.w.well_depth = v, _ => eprintln!("unknown {k}") }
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
    use v3core::features::{features, side_summary, NF};
    use v3core::game::{Bot, View};
    use v3core::movegen::Move;

    #[derive(Clone)]
    pub struct Row { pub t: u32, pub attack: u32, pub received: u32, pub pieces: u32, pub f: [f32; NF] }

    pub struct Recorder { pub inner: Box<dyn Bot>, pub rows: Arc<Mutex<Vec<Row>>> }
    impl Bot for Recorder {
        fn name(&self) -> String { self.inner.name() }
        fn reset(&mut self) { self.inner.reset(); }
        fn choose(&mut self, v: &View) -> Option<Move> {
            let me = v.me;
            let opp = side_summary(&v.opp.board, v.opp.b2b, v.opp.ren, v.opp.total_incoming());
            let queued: u32 = me.incoming.iter().map(|g| g.lines).sum();
            let mut f = [0f32; NF];
            features(&me.board, me.b2b, me.ren, me.hold, me.pending, queued, &me.queue, &opp, &mut f);
            self.rows.lock().unwrap().push(Row { t: v.now, attack: me.attack_total, received: me.received, pieces: me.pieces, f });
            self.inner.choose(v)
        }
    }
}
