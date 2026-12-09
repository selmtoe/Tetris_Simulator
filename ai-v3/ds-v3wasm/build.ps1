# Build v3.wasm and (optionally) run the native checks.
#   .\build.ps1          build + copy v3.wasm
#   .\build.ps1 -Test    also run `cargo test --release` and regenerate positions.json
param(
    [switch]$Test
)

$ErrorActionPreference = 'Stop'
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

cargo build --release --target wasm32-unknown-unknown
Copy-Item 'target\wasm32-unknown-unknown\release\v3.wasm' '.\v3.wasm' -Force
$size = (Get-Item '.\v3.wasm').Length
Write-Host "v3.wasm: $size bytes"

if ($Test) {
    cargo test --release
    # stdout redirect without a UTF-8 BOM (PowerShell 5.1 would add one):
    cargo run --release --example gen_positions 2>$null |
        python -c "import io,sys; io.open('positions.json','w',encoding='utf-8',newline='\n').write(sys.stdin.read())"
    Write-Host 'positions.json regenerated'
}
