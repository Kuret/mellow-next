# Use a native Windows SDK and the MSVC Rust toolchain.
$ErrorActionPreference = 'Stop'
$root = Join-Path (Split-Path $PSScriptRoot) 'target\cef'
$previousTarget = $env:CARGO_TARGET_DIR
$previousCef = $env:CEF_PATH
$previousHost = $env:MELLOW_CEF_OSR
Push-Location (Split-Path $PSScriptRoot)
try {
    $env:CARGO_TARGET_DIR = $root
    if (!$env:CEF_PATH) { $env:CEF_PATH = Join-Path $root 'sdk' }
    $bundle = Join-Path $root 'bundle'
    $tools = Join-Path $root 'tools'
    New-Item -ItemType Directory -Force -Path $bundle | Out-Null
    Set-Location 'helpers\cef'
    cargo install --locked --root $tools --debug --version '=158.1.1' cef --bin bundle-cef-app
    if ($LASTEXITCODE) { throw 'CEF bundler installation failed.' }
    cargo build --locked --lib
    if ($LASTEXITCODE) { throw 'CEF host build failed.' }
    & (Join-Path $tools 'bin\bundle-cef-app.exe') mellowcef -o $bundle
    if ($LASTEXITCODE) { throw 'CEF sandbox bundle failed.' }
    # Keep the native build on the same CEF SDK as the cross-built ZIP.
    foreach ($line in Get-Content -LiteralPath (Join-Path $PSScriptRoot 'windows-cef.sha256')) {
        $digest, $name = $line -split '\s+', 2
        $file = Join-Path $bundle $name
        if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $digest) {
            throw "$name doesn't match the CEF 158.0.7 x64 minimal distribution."
        }
    }
    $env:MELLOW_CEF_OSR = (Resolve-Path (Join-Path $bundle 'mellowcef.exe')).Path
    $env:CARGO_TARGET_DIR = $previousTarget
    Set-Location '..\..'
    if ($args.Length) {
        $command, $rest = $args
        & $command @rest
    } else {
        cargo run --locked -p mellow-desktop
    }
    if ($LASTEXITCODE) { throw 'The desktop lab exited with an error.' }
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:CEF_PATH = $previousCef
    $env:MELLOW_CEF_OSR = $previousHost
    Pop-Location
}
