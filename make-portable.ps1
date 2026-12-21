# Gathers a built Ghost into one folder that runs from any drive and on another Windows PC.
# It builds nothing: run build-local.ps1 first.
#   .\make-portable.ps1                    -> dist\Ghost, settings kept in dist\Ghost\data
#   .\make-portable.ps1 -Out F:\Ghost      -> straight to another drive
#   .\make-portable.ps1 -NoLiveVoice       -> much smaller: without the Python of the live voice
#   .\make-portable.ps1 -UseAppData        -> settings in %APPDATA%\Ghost instead of beside ghost.exe
# Run it again to update the folder: what Ghost keeps in `data` is never touched.
param([string]$Out = (Join-Path $PSScriptRoot 'dist\Ghost'), [switch]$NoLiveVoice, [switch]$UseAppData)
$ErrorActionPreference = 'Stop'

$exe = 'release', 'debug' | ForEach-Object { Join-Path (Split-Path $PSScriptRoot -Parent) "ghost-delete\target\$_\ghost.exe" } |
    Where-Object { Test-Path -LiteralPath $_ } | Get-Item | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $exe) { throw 'There is no built ghost.exe yet. Run .\build-local.ps1 -Release first.' }
$newer = Get-ChildItem (Join-Path $PSScriptRoot 'src'), (Join-Path $PSScriptRoot 'ui') -Recurse -File |
    Where-Object LastWriteTime -gt $exe.LastWriteTime
if ($newer) { Write-Warning "ghost.exe is from $($exe.LastWriteTime): $(@($newer).Count) source files were changed after it. Build again to have those changes in it." }

# A folder this script did not make is not its to change.
if ((Test-Path -LiteralPath $Out) -and (Get-ChildItem -LiteralPath $Out -Force) -and -not (Test-Path -LiteralPath (Join-Path $Out 'ghost.exe'))) {
    throw "$Out already has other files in it. Name an empty or a new folder."
}
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName

function Copy-Tree([string]$From, [string]$To, [string[]]$NotFolders = @(), [string[]]$NotFiles = @()) {
    $options = @($From, $To, '/MIR', '/NJH', '/NJS', '/NDL', '/NFL', '/NP', '/R:2', '/W:1')
    if ($NotFolders) { $options += '/XD'; $options += $NotFolders }
    if ($NotFiles) { $options += '/XF'; $options += $NotFiles }
    & robocopy @options | Out-Null
    # robocopy answers 0 to 7 when all went well.
    if ($LASTEXITCODE -ge 8) { throw "Copying $From failed (robocopy $LASTEXITCODE)" }
    $global:LASTEXITCODE = 0
}

$exe | Copy-Item -Destination $Out -Force
Copy-Item (Join-Path $PSScriptRoot 'resources\WebView2Loader.dll'), (Join-Path $PSScriptRoot 'ui\ghost-orb.ico'), (Join-Path $PSScriptRoot 'ghost.py') -Destination $Out -Force
Copy-Tree (Join-Path $PSScriptRoot 'skills') (Join-Path $Out 'skills')
# Credits and licenses of the projects Ghost's desktop control learned from.
Copy-Item (Join-Path $PSScriptRoot 'NOTICE.md') -Destination $Out -Force
Copy-Tree (Join-Path $PSScriptRoot 'THIRD_PARTY_LICENSES') (Join-Path $Out 'THIRD_PARTY_LICENSES')

if (-not $NoLiveVoice) {
    New-Item -ItemType Directory -Force -Path (Join-Path $Out 'stt') | Out-Null
    Copy-Item (Join-Path $PSScriptRoot 'stt\pipecat_voice.py') -Destination (Join-Path $Out 'stt') -Force
    # Left out: what only building and drawing windows needs, and links to folders of this PC.
    $python = Join-Path $PSScriptRoot '.tools\python311'
    Copy-Tree $python (Join-Path $Out '.tools\python311') `
        -NotFolders '__pycache__', "$python\include", "$python\libs", "$python\Tools", "$python\tcl", "$python\Scripts", "$python\Lib\test", "$python\Lib\idlelib", "$python\Lib\tkinter", 'claude_bughunter-*.dist-info', 'cli_anything_hub-*.dist-info' `
        -NotFiles '__editable__*'
}

if (-not $UseAppData) { New-Item -ItemType Directory -Force -Path (Join-Path $Out 'data') | Out-Null }

# Safety: warn before packaging a developer's live profile data into a release.
$dataDir = Join-Path $Out 'data'
$liveMarkers = @('Login Data', 'Cookies', 'vault.json', 'ghost_memory.db')
$foundMarkers = $liveMarkers | Where-Object { Test-Path -LiteralPath (Join-Path $dataDir $_) }
if ($foundMarkers) {
    Write-Warning "Refusing to package live user data into a release."
    Write-Warning "Found in $dataDir: $($foundMarkers -join ', ')"
    Write-Warning "Remove these files from `data` and re-run, or use -UseAppData to keep settings outside the package."
    throw "Live user data detected in $dataDir; aborting to prevent shipping it."
}

$size = (Get-ChildItem -LiteralPath $Out -Recurse -File -Force | Measure-Object Length -Sum).Sum / 1MB
"Ghost is in $Out ({0:N0} MB). Copy the whole folder anywhere and start ghost.exe." -f $size
if (-not $UseAppData) {
    'Its settings, keys and memory stay in its `data` folder. Windows locks saved keys to your user,'
    'so on another PC add your keys again on the Models page.'
}
if ($NoLiveVoice) { 'Without the live voice. Chat, dictation and read-aloud work; system_monitor and process_cleanup need a Python with psutil on that PC.' }
