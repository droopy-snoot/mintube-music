param(
    [string]$CoreExe = ""
)
$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$iconPath = Join-Path $repoRoot "assets\mintube.ico"
if (-not (Test-Path $iconPath)) {
    & (Join-Path $PSScriptRoot "make_icon.ps1") -OutPath $iconPath
}

$outExe = Join-Path $repoRoot "target\release\mintube-music.exe"
if (-not (Test-Path $outExe)) {
    throw "Release binary not found at $outExe. Build it first with: cargo build --release"
}

if ([string]::IsNullOrWhiteSpace($CoreExe)) {
    $CoreExe = Join-Path $repoRoot "mintube-core\target\release\mintube-core.exe"
}

$distDir = Join-Path $repoRoot "dist"
$stageDir = Join-Path $distDir "mintube-music-win-x64"
$zipPath = Join-Path $distDir "mintube-music-win-x64.zip"

if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

Copy-Item $outExe $stageDir -Force
Copy-Item $iconPath $stageDir -Force
Copy-Item (Join-Path $PSScriptRoot "install.ps1") $stageDir -Force
Copy-Item (Join-Path $PSScriptRoot "uninstall.ps1") $stageDir -Force
if (Test-Path -LiteralPath (Join-Path $PSScriptRoot "get.ps1")) {
    Copy-Item (Join-Path $PSScriptRoot "get.ps1") $stageDir -Force
}
Copy-Item (Join-Path $repoRoot "README.md") $stageDir -Force
Copy-Item (Join-Path $repoRoot "LICENSE") $stageDir -Force
if (Test-Path -LiteralPath (Join-Path $repoRoot "SECURITY.md")) {
    Copy-Item (Join-Path $repoRoot "SECURITY.md") $stageDir -Force
}
if (Test-Path -LiteralPath $CoreExe) {
    Copy-Item -LiteralPath $CoreExe (Join-Path $stageDir "mintube-core.exe") -Force
} else {
    throw "mintube-core.exe not found at '$CoreExe'. Build it first with: cargo build --release --manifest-path mintube-core\Cargo.toml"
}

Compress-Archive -Path "$stageDir\*" -DestinationPath $zipPath -Force
$size = (Get-Item $zipPath).Length
Write-Output "Packaged $zipPath ($size bytes)"
