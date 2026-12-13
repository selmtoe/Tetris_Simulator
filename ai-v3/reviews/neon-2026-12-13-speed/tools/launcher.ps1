# Starts a DeepSeek worker for every jobs\<name>\ folder that has BRIEF.md and READY (empty marker file)
# but no run.log yet, keeping at most 4 workers running. Runs until STOP exists in the review folder.
$root = "C:\Users\hirom\Documents\tetris ai\ai-v3\reviews\neon-2026-12-13-speed"
$ds = "C:\Users\hirom\Documents\tetris ai\scratch\research\ds-run.ps1"
while (-not (Test-Path "$root\STOP")) {
    $jobs = Get-ChildItem "$root\jobs" -Directory
    $running = @($jobs | Where-Object { (Test-Path "$($_.FullName)\run.log") -and -not (Test-Path "$($_.FullName)\results.md") -and ((Get-Date) - (Get-Item "$($_.FullName)\run.log").LastWriteTime).TotalMinutes -lt 30 }).Count
    foreach ($j in $jobs) {
        if ($running -ge 4) { break }
        $f = $j.FullName
        if ((Test-Path "$f\BRIEF.md") -and (Test-Path "$f\READY") -and -not (Test-Path "$f\run.log")) {
            Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File',"`"$ds`"",'-Dir',"`"$f`""
            Add-Content "$root\launcher.log" "$(Get-Date -Format s) started $($j.Name)"
            $running++
            Start-Sleep 5
        }
    }
    Start-Sleep 30
}
