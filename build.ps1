# Builds GlassBet for Windows.
#
#   .\build.ps1            executable and installer  -> dist\
#   .\build.ps1 -NoBundle  executable only           -> dist\
#   .\build.ps1 -Dev       development run
#   .\build.ps1 -Test      tests: Rust and, with Node.js, the texts of the interface
#
# Uses the default rustup toolchain even if an older "cargo" comes first in PATH: Tauri 2 needs Rust 1.90 or later.
param([switch]$NoBundle, [switch]$Dev, [switch]$Test)
$ErrorActionPreference = 'Stop'

$root = $PSScriptRoot
$dist = Join-Path $root 'dist'
if (Get-Command rustup -ErrorAction SilentlyContinue) {
    $env:PATH = (Split-Path (rustup which cargo)) + ';' + $env:PATH
}

# Runs a program and stops here if it fails.
function Invoke-Step([string]$program, [string[]]$arguments) {
    & $program @arguments
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Push-Location (Join-Path $root 'src-tauri')
try {
    if ($Test) {
        if (Get-Command node -ErrorAction SilentlyContinue) {
            Invoke-Step 'node' @('--test', (Join-Path $root 'tests\i18n.test.mjs'))
        } else {
            Write-Warning 'Node.js not found: the texts of the interface were not checked.'
        }
        Invoke-Step 'cargo' @('test', '--lib')
        exit 0
    }
    if ($Dev) {
        Invoke-Step 'cargo' @('tauri', 'dev')
        exit 0
    }

    # Rust leaves the paths of the sources in the executable (user folder, cargo registry): neutral names replace them, so
    # what is distributed says nothing about the computer it was built on.
    $remap = @("--remap-path-prefix=$root=glassbet", "--remap-path-prefix=$HOME=~")
    if ($env:CARGO_HOME) { $remap += "--remap-path-prefix=$($env:CARGO_HOME)=cargo" }
    if ($env:RUSTUP_HOME) { $remap += "--remap-path-prefix=$($env:RUSTUP_HOME)=rustup" }
    $env:CARGO_ENCODED_RUSTFLAGS = $remap -join [char]0x1F

    $version = (Get-Content 'tauri.conf.json' -Raw | ConvertFrom-Json).version
    $name = "GlassBet-$version-windows-x64"
    New-Item -ItemType Directory -Force $dist | Out-Null
    if ($NoBundle) {
        Invoke-Step 'cargo' @('build', '--release')
    } else {
        Invoke-Step 'cargo' @('tauri', 'build')
        Copy-Item "target\release\bundle\nsis\GlassBet_${version}_x64-setup.exe" (Join-Path $dist "$name-setup.exe") -Force
    }
    Copy-Item 'target\release\glassbet.exe' (Join-Path $dist "$name.exe") -Force
    Get-ChildItem $dist -Filter "$name*" | ForEach-Object { Write-Host "Ready: dist\$($_.Name)" }
} finally {
    Pop-Location
}
