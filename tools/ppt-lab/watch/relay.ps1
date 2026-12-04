<#
PPT Lab 新着巡回の窓口（watch.py serve, 127.0.0.1:8796）を PC の中から叩く中継。
MUSE が SSH で入って実行する想定。トークンは PC 上のファイルから読み、表示しない。

  relay.ps1 new                 まだ渡していない通知だけ（渡した位置は relay-cursor.txt に記録）
  relay.ps1 outbox [-Since c]   通知の一覧（位置を指定）
  relay.ps1 questions           答え待ちの質問
  relay.ps1 answer <ID> yes|no  答えを返す
  relay.ps1 health              窓口が生きているか

出力は UTF-8 の JSON 1 つ。
#>
param(
    [Parameter(Position = 0)][string]$Command = 'new',
    [Parameter(Position = 1)][string]$Id = '',
    [Parameter(Position = 2)][string]$Answer = '',
    [string]$Since = '',
    [int]$Port = 8796
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$data = Join-Path $env:LOCALAPPDATA 'PPTLab\watch'
$tokenPath = Join-Path $data 'token.txt'
$cursorPath = Join-Path $data 'relay-cursor.txt'
$base = "http://127.0.0.1:$Port"

function Get-Token {
    if (-not (Test-Path $tokenPath)) { throw "token not found (watch.py serve has not run yet)" }
    return (Get-Content -Raw -Encoding UTF8 $tokenPath).Trim()
}

function Invoke-Watch([string]$Method, [string]$Path, $Body = $null) {
    $headers = @{ Authorization = 'Bearer ' + (Get-Token) }
    if ($null -eq $Body) {
        return Invoke-RestMethod -Method $Method -Uri ($base + $Path) -Headers $headers -TimeoutSec 20
    }
    $bytes = [System.Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Compress))
    return Invoke-RestMethod -Method $Method -Uri ($base + $Path) -Headers $headers -TimeoutSec 20 `
        -ContentType 'application/json; charset=utf-8' -Body $bytes
}

try {
    switch ($Command) {
        'health' { $result = Invoke-RestMethod -Uri ($base + '/health') -TimeoutSec 5 }
        'questions' { $result = Invoke-Watch 'GET' '/questions?status=asking' }
        'outbox' { $result = Invoke-Watch 'GET' ('/outbox?since=' + [uri]::EscapeDataString($Since)) }
        'new' {
            $last = ''
            if (Test-Path $cursorPath) { $last = (Get-Content -Raw $cursorPath).Trim() }
            $result = Invoke-Watch 'GET' ('/outbox?since=' + [uri]::EscapeDataString($last))
            $messages = @($result.messages)
            if ($messages.Count -gt 0) {
                Set-Content -Path $cursorPath -Value $messages[-1].cursor -Encoding ASCII
            }
        }
        'answer' {
            if (-not $Id -or $Answer -notin @('yes', 'no')) { throw 'usage: relay.ps1 answer <ID> yes|no' }
            $result = Invoke-Watch 'POST' '/answer' @{ id = $Id; answer = $Answer; via = 'muse' }
        }
        default { throw "unknown command: $Command" }
    }
    $result | ConvertTo-Json -Depth 6 -Compress
} catch {
    @{ error = $_.Exception.Message } | ConvertTo-Json -Compress
    exit 1
}
