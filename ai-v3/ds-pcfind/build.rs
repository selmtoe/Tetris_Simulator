use std::path::PathBuf;

fn main() {
    // the C++ original is only for the differential test / benchmark (feature cpp-ref)
    if std::env::var_os("CARGO_FEATURE_CPP_REF").is_none() { return; }
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    // ds-pcfind -> ai-v3 -> "tetris ai"
    let root = manifest_dir.join("..").join("..");
    let sfinder = root.join("third_party").join("sfinder-cpp-master");
    let sim = root.join("simulator").join("pc-solver");

    let mut build = cc::Build::new();
    build.cpp(true);
    build.flag_if_supported("/std:c++17");
    build.flag_if_supported("-std=c++17");
    build.flag_if_supported("/O2");
    build.flag_if_supported("-O2");
    build.include(sfinder.join("src"));
    build.include(&sim);

    build.file(sim.join("pc_solver_api.cpp"));
    build.file(manifest_dir.join("cpp").join("bench_api.cpp"));
    for file in [
        "bits.cpp",
        "field.cpp",
        "moves.cpp",
        "piece.cpp",
        "srs.cpp",
    ] {
        build.file(sfinder.join("src").join("core").join(file));
    }
    build.file(sfinder.join("src").join("finder").join("perfect.cpp"));

    build.compile("sfinder_pc");

    println!("cargo:rerun-if-changed=cpp/bench_api.cpp");
    println!("cargo:rerun-if-changed=build.rs");
}
