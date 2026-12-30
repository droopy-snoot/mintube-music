<#
.SYNOPSIS
    MinTube Music unified Windows installer.
.DESCRIPTION
    Installs MinTube Music using the best available method (winget -> scoop -> choco -> verified GitHub Release).
.EXAMPLE
    irm https://raw.githubusercontent.com/droopy-snoot/mintube-music/main/scripts/get.ps1 | iex
.EXAMPLE
    .\scripts\get.ps1 -Method scoop
.EXAMPLE
    .\scripts\get.ps1 -Method release -Version v1.0.0
.EXAMPLE
    .\scripts\get.ps1 -Uninstall
#>
param(
    [ValidateSet("auto", "winget", "scoop", "choco", "release")]
    [string]$Method = "auto",
    [string]$Version = "latest",
    [switch]$Uninstall,
    [switch]$DryRun
)
$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = "droopy-snoot/mintube-music"
$ScoopManifest = "https://raw.githubusercontent.com/$Repo/main/packaging/scoop/mintube-music.json"

function Have-Cmd([string]$Name) {
    return [bool](Get-Command $Name -ErrorAction SilentlyContinue)
}

function Invoke-Step([string]$Desc, [scriptblock]$Action) {
    if ($DryRun) {
        Write-Host "[dry-run] $Desc"
    } else {
        Write-Host $Desc
        & $Action
    }
}

if ($Uninstall) {
    if ((Have-Cmd "winget") -and ($Method -in @("auto", "winget"))) {
        $installed = winget list --id droopy-snoot.MinTubeMusic --exact 2>$null | Select-String "droopy-snoot.MinTubeMusic"
        if ($installed) {
            Invoke-Step "Uninstalling via WinGet..." { winget uninstall --id droopy-snoot.MinTubeMusic --exact }
            return
        }
    }
    if ((Have-Cmd "scoop") -and ($Method -in @("auto", "scoop"))) {
        $installed = scoop list mintube-music 2>$null | Select-String "mintube-music"
        if ($installed) {
            Invoke-Step "Uninstalling via Scoop..." { scoop uninstall mintube-music }
            return
        }
    }
    if ((Have-Cmd "choco") -and ($Method -in @("auto", "choco"))) {
        $installed = choco list --local-only --exact mintube-music 2>$null | Select-String "mintube-music"
        if ($installed) {
            Invoke-Step "Uninstalling via Chocolatey..." { choco uninstall mintube-music -y }
            return
        }
    }
    $localDir = Join-Path $env:LOCALAPPDATA "mintube-music"
    $localUninst = Join-Path $localDir "uninstall.ps1"
    if (Test-Path -LiteralPath $localUninst) {
        Invoke-Step "Running $localUninst..." { & powershell -NoProfile -ExecutionPolicy Bypass -File $localUninst }
    } elseif (Test-Path -LiteralPath $localDir) {
        Invoke-Step "Removing $localDir..." { Remove-Item -LiteralPath $localDir -Recurse -Force }
    } else {
        Write-Host "MinTube Music does not appear to be installed."
    }
    return
}

function Resolve-Tag {
    if ($Version -ne "latest") {
        if ($Version -match '^v[0-9]+\.[0-9]+\.[0-9]+$') { return $Version }
        if ($Version -match '^[0-9]+\.[0-9]+\.[0-9]+$') { return "v$Version" }
        throw "Invalid version: $Version"
    }
    $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "mintube-installer" }
    if (-not $rel.tag_name) { throw "Could not resolve latest release tag." }
    return [string]$rel.tag_name
}

function Install-ViaRelease {
    if ($DryRun) {
        Write-Host "[dry-run] Would download latest Windows setup .exe + SHA256SUMS.txt from GitHub Releases, verify SHA-256, and run installer."
        return
    }
    $tag = Resolve-Tag
    $exeName = "mintube-music-$tag-x86_64-windows-setup.exe"
    $baseUrl = "https://github.com/$Repo/releases/download/$tag"
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("mintube-install-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $tmp -Force | Out-Null
    try {
        $exePath = Join-Path $tmp $exeName
        $sumsPath = Join-Path $tmp "SHA256SUMS.txt"
        Write-Host "Downloading $exeName and SHA256SUMS.txt ..."
        Invoke-WebRequest -Uri "$baseUrl/$exeName" -OutFile $exePath
        Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS.txt" -OutFile $sumsPath

        $entry = Get-Content -LiteralPath $sumsPath | Where-Object { $_ -match "\s+\*?$([regex]::Escape($exeName))$" } | Select-Object -First 1
        if (-not $entry) { throw "No SHA-256 entry found for $exeName in SHA256SUMS.txt." }
        $expected = ($entry -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash -LiteralPath $exePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "SHA-256 mismatch for $exeName! Expected $expected, got $actual"
        }
        Write-Host "Verified SHA-256 for $exeName"
        Start-Process -FilePath $exePath -ArgumentList "/VERYSILENT /NORESTART /CURRENTUSER" -Wait
        Write-Host "Installed MinTube Music $tag"
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Install-ViaWinget {
    Invoke-Step "Installing via WinGet (droopy-snoot.MinTubeMusic)..." {
        winget install --id droopy-snoot.MinTubeMusic --exact --accept-source-agreements --accept-package-agreements
        if ($LASTEXITCODE -ne 0) { throw "winget install failed with exit code $LASTEXITCODE" }
    }
}

function Install-ViaScoop {
    Invoke-Step "Installing via Scoop..." {
        scoop install $ScoopManifest
        if ($LASTEXITCODE -ne 0) { throw "scoop install failed with exit code $LASTEXITCODE" }
    }
}

function Install-ViaChoco {
    Invoke-Step "Installing via Chocolatey..." {
        choco install mintube-music -y --no-progress
        if ($LASTEXITCODE -ne 0) { throw "choco install failed with exit code $LASTEXITCODE" }
    }
}

switch ($Method) {
    "winget"  { Install-ViaWinget }
    "scoop"   { Install-ViaScoop }
    "choco"   { Install-ViaChoco }
    "release" { Install-ViaRelease }
    "auto" {
        if (Have-Cmd "scoop") {
            # Prefer Scoop when installed because our manifest URL works directly without waiting on central repo PRs.
            Install-ViaScoop
        } elseif (Have-Cmd "winget") {
            try {
                Install-ViaWinget
            } catch {
                Write-Warning "WinGet package unavailable; falling back to verified GitHub Release."
                Install-ViaRelease
            }
        } elseif (Have-Cmd "choco") {
            try {
                Install-ViaChoco
            } catch {
                Write-Warning "Chocolatey package unavailable; falling back to verified GitHub Release."
                Install-ViaRelease
            }
        } else {
            Install-ViaRelease
        }
    }
}
