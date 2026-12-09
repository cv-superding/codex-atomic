param(
    [switch]$Release = $true,
    [switch]$Gui,
    [switch]$Check
)

# Build helper for machines where the default rustc is the MSVC target but no
# Visual Studio linker is installed. Override the two paths if yours differ.
$ErrorActionPreference = 'Stop'

$GnuBin   = $env:CODEX_ATOMIC_GNU_BIN
$MingwBin = $env:CODEX_ATOMIC_MINGW_BIN

if (-not $GnuBin)   { $GnuBin   = 'F:\Code\ENV\RUST-GNU\toolchains\stable-x86_64-pc-windows-gnu\bin' }
if (-not $MingwBin) { $MingwBin = 'F:\Code\ENV\Artex-ENV\mingw\mingw64\bin' }

if (Test-Path -LiteralPath $GnuBin) {
    $env:Path = "$GnuBin;$MingwBin;" + $env:Path
    if (-not $env:CARGO_HOME) {
        $candidate = Join-Path (Split-Path (Split-Path $GnuBin -Parent) -Parent) 'cargo-home'
        if (Test-Path -LiteralPath $candidate) { $env:CARGO_HOME = $candidate }
    }
}

Set-Location -LiteralPath $PSScriptRoot

if ($Check) {
    cargo check
    exit $LASTEXITCODE
}

$cargoArgs = @('build')
if ($Release) { $cargoArgs += '--release' }
if ($Gui)     { $cargoArgs += @('--features', 'gui') }

& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$profile = if ($Release) { 'release' } else { 'debug' }
$exe = Join-Path $PSScriptRoot "target\$profile\codex-atomic.exe"
if (Test-Path -LiteralPath $exe) {
    $size = [math]::Round((Get-Item -LiteralPath $exe).Length / 1MB, 2)
    Write-Host "[codex-atomic] $exe ($size MB)"
}
