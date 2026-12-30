param(
    [string]$InstallDir = "",
    [switch]$SkipFileRemoval
)
$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA) -or -not [System.IO.Path]::IsPathRooted($env:LOCALAPPDATA)) {
    throw "LOCALAPPDATA environment variable is missing or invalid."
}
if ([string]::IsNullOrWhiteSpace($env:APPDATA) -or -not [System.IO.Path]::IsPathRooted($env:APPDATA)) {
    throw "APPDATA environment variable is missing or invalid."
}

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    $InstallDir = Join-Path $env:LOCALAPPDATA "mintube-music"
}
if (-not [System.IO.Path]::IsPathRooted($InstallDir)) {
    throw "InstallDir must be an absolute path: $InstallDir"
}
$installDir = [System.IO.Path]::GetFullPath($InstallDir)

# Only stop mintube-music instances running from our install directory.
Get-Process -Name "mintube-music" -ErrorAction SilentlyContinue | ForEach-Object {
    try {
        $procPath = $_.Path
        if ($procPath -and $procPath.StartsWith($installDir, [System.StringComparison]::OrdinalIgnoreCase)) {
            Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
        }
    } catch {
        # Ignore processes we cannot inspect.
    }
}

if (-not $SkipFileRemoval -and (Test-Path -LiteralPath $installDir)) {
    $dirItem = Get-Item -LiteralPath $installDir -Force
    if (($dirItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Refusing to recursively remove symlink or junction: $installDir"
    }
    Remove-Item -LiteralPath $installDir -Recurse -Force
}

$lnkPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\MinTube Music.lnk"
if (Test-Path -LiteralPath $lnkPath) {
    $lnkItem = Get-Item -LiteralPath $lnkPath -Force
    if (($lnkItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -eq 0) {
        Remove-Item -LiteralPath $lnkPath -Force
    }
}

Write-Output "Removed MinTube Music files and Start Menu shortcut."
Write-Output "Note: saved cookies under $env:APPDATA\ytm-tui were preserved."
