param([switch]$Test, [switch]$Release)
$ErrorActionPreference = 'Stop'
$previousPrefix = $env:GCC_EXEC_PREFIX
Push-Location $PSScriptRoot
try {
    $compiler = Get-Command gcc -ErrorAction Stop
    $mingw = Split-Path (Split-Path $compiler.Source -Parent) -Parent
    if ($mingw.Contains(' ')) {
        # WinLibs' default-manifest path is not quoted by its linker specs.
        # Use a junction only for the GCC library prefix, without copying tools.
        $toolsDir = Join-Path $PSScriptRoot '.tools'
        New-Item -ItemType Directory -Path $toolsDir -Force | Out-Null
        $aliasPath = Join-Path $toolsDir 'mingw'
        if (-not (Test-Path -LiteralPath $aliasPath)) {
            New-Item -ItemType Junction -Path $aliasPath -Target $mingw | Out-Null
        }
        $aliasItem = Get-Item -LiteralPath $aliasPath
        if ($aliasItem.LinkType -ne 'Junction' -or $aliasItem.Target -ne $mingw) {
            throw "Compiler junction points somewhere unexpected: $aliasPath"
        }
        $env:GCC_EXEC_PREFIX = ($aliasPath.Replace('\', '/') + '/lib/gcc/')
    }
    $cargoArgs = @('build', '--bin', 'ghost', '-j', '2')
    if ($Test) { $cargoArgs[0] = 'test' }
    if ($Release) { $cargoArgs += '--release' }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo failed with exit code $LASTEXITCODE" }
    $profileName = if ($Release) { 'release' } else { 'debug' }
    $profileDir = Join-Path (Split-Path $PSScriptRoot -Parent) "ghost-delete\target\$profileName"
    $loaderDst = Join-Path $profileDir 'WebView2Loader.dll'
    if (-not (Test-Path -LiteralPath $loaderDst)) {
        $loaderSrc = Get-ChildItem (Join-Path $profileDir 'build\webview2-com-sys\*\out\x64\WebView2Loader.dll') -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($loaderSrc) { Copy-Item $loaderSrc.FullName $loaderDst -Force }
    }
    if (-not $Test) {
        $exePath = Join-Path $profileDir 'ghost.exe'
        $manifestPath = Join-Path $PSScriptRoot 'resources\ghost.manifest'
        if ((Test-Path -LiteralPath $exePath) -and (Test-Path -LiteralPath $manifestPath)) {
            $pyCmd = Get-Command python -ErrorAction SilentlyContinue
            if ($pyCmd) {
                $pyCode = @"
import ctypes, sys
k32 = ctypes.windll.kernel32
k32.BeginUpdateResourceW.restype = ctypes.c_void_p
k32.UpdateResourceW.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint16, ctypes.c_void_p, ctypes.c_uint32]
k32.EndUpdateResourceW.argtypes = [ctypes.c_void_p, ctypes.c_int]
exe, mf = sys.argv[1], sys.argv[2]
data = open(mf, 'rb').read()
h = k32.BeginUpdateResourceW(exe, False)
if not h: raise ctypes.WinError()
# RT_MANIFEST = 24, resource id = 1, lang = 1033 (en-US)
if not k32.UpdateResourceW(h, ctypes.c_void_p(24), ctypes.c_void_p(1), 1033, data, len(data)):
    raise ctypes.WinError()
if not k32.EndUpdateResourceW(h, False):
    raise ctypes.WinError()
"@
                & $pyCmd.Source -c $pyCode $exePath $manifestPath
                if ($LASTEXITCODE -ne 0) { Write-Warning "Could not embed UAC manifest via UpdateResourceW; runtime elevation remains active." }
            }
        }
    }
} finally {
    $env:GCC_EXEC_PREFIX = $previousPrefix
    Pop-Location
}
