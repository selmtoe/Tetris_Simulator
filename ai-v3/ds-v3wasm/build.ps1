# Build v3.wasm and (optionally) run the native checks.
#   .\build.ps1          build + copy v3.wasm (default: SIMD / bulk-memory target features)
#   .\build.ps1 -Baseline build without the extra target features (for paired comparisons)
#   .\build.ps1 -Test    also run `cargo test --release` and regenerate positions.json
param(
    [switch]$Test,
    [switch]$Baseline
)

# stderr from cargo must not abort the script (PowerShell turns native stderr into error records)
$ErrorActionPreference = 'Continue'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

# wasm32-unknown-unknown enables none of these by default. simd128 lets LLVM vectorize the feature/
# evaluation loops, bulk-memory replaces the memset/memcpy helpers, sign-ext and nontrapping-fptoint
# shorten integer casts. V8/Deno (and every current browser) execute them; verified with
# bench_corpus_wasm.js -> moves_hash=0x028cddeb.
if ($Baseline) {
    Remove-Item Env:CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS -ErrorAction SilentlyContinue
} else {
    $env:CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS = '-C target-feature=+simd128,+bulk-memory,+sign-ext,+nontrapping-fptoint'
}

cargo build --release --target wasm32-unknown-unknown 2>&1 | ForEach-Object { Write-Host $_ }
if ($LASTEXITCODE -ne 0) { throw "cargo build failed: $LASTEXITCODE" }
Copy-Item 'target\wasm32-unknown-unknown\release\v3.wasm' '.\v3.wasm' -Force
$size = (Get-Item '.\v3.wasm').Length
Write-Host "v3.wasm: $size bytes (WASM_RUSTFLAGS=$($env:CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS))"

if ($Test) {
    cargo test --release 2>&1 | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed: $LASTEXITCODE" }
    # stdout redirect without a UTF-8 BOM (PowerShell 5.1 would add one):
    cargo run --release --example gen_positions 2>$null |
        python -c "import io,sys; io.open('positions.json','w',encoding='utf-8',newline='\n').write(sys.stdin.read())"
    Write-Host 'positions.json regenerated'
}
