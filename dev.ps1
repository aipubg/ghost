# Run Ghost in dev mode: the real app plus its UI in your browser on localhost,
# wired to the real backend (keys, voice, MCP, chat). No release build.
#   .\dev.ps1            -> http://127.0.0.1:8780 (opens automatically)
#   .\dev.ps1 -Port 8790
param([int]$Port = 8780)
# Locate the MinGW GCC toolchain: prefer the .tools junction (created by build-local.ps1),
# then fall back to a common msys64 install, then PATH.
$mingwCandidates = @(
    (Join-Path $PSScriptRoot '.tools\mingw\bin'),
    'C:\msys64\mingw64\bin',
)
$mingwBin = ($mingwCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1)
if ($mingwBin) { $env:PATH = "$mingwBin;$env:PATH" }
$env:CARGO_INCREMENTAL = "0"
if (-not $env:GHOST_LOG) { $env:GHOST_LOG = "ghost=info" }
Set-Location $PSScriptRoot
$urlFile = Join-Path $env:APPDATA "Ghost\dev-url.txt"
Remove-Item $urlFile -ErrorAction SilentlyContinue
& "$PSScriptRoot\build-local.ps1"
if (-not $?) { exit 1 }
$log = Join-Path $env:TEMP "ghost-dev.log"
# The build output is in ..\ghost-delete\target (see README); Ghost starts from the project
# folder so it finds stt\, and is told where the voice's Python is.
$env:GHOST_STT_PYTHON = Join-Path $PSScriptRoot '.tools\python311\python.exe'
$ghost = Start-Process -FilePath "$(Split-Path $PSScriptRoot -Parent)\ghost-delete\target\debug\ghost.exe" -ArgumentList "--serve", $Port -WorkingDirectory $PSScriptRoot -RedirectStandardError $log -RedirectStandardOutput "$log.out" -WindowStyle Hidden -PassThru
for ($i = 0; $i -lt 40 -and -not (Test-Path $urlFile); $i++) { Start-Sleep -Milliseconds 500 }
if (Test-Path $urlFile) {
  $lines = Get-Content $urlFile
  "Ghost dev mode is running (pid $($ghost.Id))."
  "  Main app:        $($lines[0])"
  "  Floating window: $($lines[1])"
  "  Log:             $log"
  "Close Ghost from its tray icon (Quit) to stop."
} else {
  "Ghost started (pid $($ghost.Id)) but the dev server did not report a link; is port $Port busy?"
}
