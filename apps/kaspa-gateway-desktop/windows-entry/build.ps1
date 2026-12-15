# Developer PowerShell with the x64 MSVC and Windows SDK tools on PATH.
# Use the windows-sys 0.61.2 rlib from the same frozen Windows Cargo build.
# Required Win32 features are imported at the top of main.rs.
param(
    [Parameter(Mandatory)][string]$Engine,
    [Parameter(Mandatory)][string]$WindowsSys,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$enginePath = (Resolve-Path -LiteralPath $Engine).Path
$bindings = (Resolve-Path -LiteralPath $WindowsSys).Path
$deps = Split-Path -Parent $bindings
$icon = (Resolve-Path -LiteralPath "$PSScriptRoot\..\src-tauri\icons\icon.ico").Path
if (Test-Path -LiteralPath $Destination) { throw 'Use a new bundle directory' }
$bundle = (New-Item -ItemType Directory -Path $Destination).FullName
$null = New-Item -ItemType Directory -Path "$bundle\runtime"
$child = "$bundle\runtime\kaspa-gateway-desktop.exe"
Copy-Item -LiteralPath $enginePath -Destination $child
$previous = $env:KGW_DESKTOP_SHA256
$work = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $work
try {
    $env:KGW_DESKTOP_SHA256 = (Get-FileHash -LiteralPath $child -Algorithm SHA256).Hash.ToLowerInvariant()
    ('1 ICON "' + $icon.Replace('\','/') + '"') | Set-Content -LiteralPath "$work\icon.rc" -Encoding Unicode
    & rc.exe /nologo /fo "$work\icon.res" "$work\icon.rc"
    if ($LASTEXITCODE) { throw 'Icon compilation failed' }
    & rustc.exe --edition=2024 --crate-name kaspa_gateway -C target-feature=+crt-static -C opt-level=s -C panic=abort -C debuginfo=0 -C link-arg=/DEBUG:NONE -C "link-arg=$work\icon.res" -L "dependency=$deps" --extern "windows_sys=$bindings" "$PSScriptRoot\main.rs" -o "$bundle\KaspaGateway.exe"
    if ($LASTEXITCODE) { throw 'Explorer entry build failed' }
    Get-FileHash -LiteralPath "$bundle\KaspaGateway.exe",$child -Algorithm SHA256
} finally {
    $env:KGW_DESKTOP_SHA256 = $previous
    Remove-Item -LiteralPath $work -Recurse -Force
}
