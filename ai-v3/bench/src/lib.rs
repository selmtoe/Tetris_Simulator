use v3core::game::Bot;

pub fn make_bot(spec: &str) -> Box<dyn Bot> {
    if let Some(r) = spec.strip_prefix("cc") {
        let k: u32 = r.parse().unwrap_or(50);
        return Box::new(ccbridge::CcBot::new(k * 1000));
    }
    if let Some(r) = spec.strip_prefix("beam") {
        let mut it = r.split('x');
        let w = it.next().and_then(|s| s.parse().ok()).unwrap_or(200);
        let d = it.next().and_then(|s| s.parse().ok()).unwrap_or(6);
        return Box::new(v3core::search::BeamBot::new(w, d));
    }
    if let Some(r) = spec.strip_prefix("nn") {
        // nnWxD[@model][~temp]
        let (r, temp) = match r.split_once('~') { Some((a, t)) => (a, t.parse().unwrap_or(0.0)), None => (r, 0.0) };
        let (dims, model) = match r.split_once('@') { Some((a, m)) => (a, Some(m)), None => (r, None) };
        let mut it = dims.split('x');
        let w = it.next().and_then(|s| s.parse().ok()).unwrap_or(100);
        let d = it.next().and_then(|s| s.parse().ok()).unwrap_or(5);
        let mlp = model.map(|m| std::sync::Arc::new(v3core::nn::Mlp::load(m).expect("model")));
        static SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let s = SEED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        return Box::new(v3core::nnbot::NnBot::new(mlp, w, d, temp, s));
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
