//! The embedded predictor and forecast settings load from the in-process settings (no files).
fn main() {
    v3::install_settings();
    let m = bench::switch::pred_model().expect("V3_PRED inline model");
    let x = vec![0f32; m.n_in];
    println!("pred inputs {} layers {} -> {:+.3}", m.n_in, m.layers.len(), m.predict(&x));
    println!("osim spec prefix {}", &v3core::cfg::var("V3_OSIM_SPEC").unwrap()[..20]);
}
