param(
    [string]$InstallDir = ""
)
$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA) -or -not [System.IO.Path]::IsPathRooted($env:LOCALAPPDATA)) {
    throw "LOCALAPPDATA environment variable is missing or invalid."
}
if ([string]::IsNullOrWhiteSpace($env:APPDATA) -or -not [System.IO.Path]::IsPathRooted($env:APPDATA)) {
    throw "APPDATA environment variable is missing or invalid."
}

$pkgDir = $PSScriptRoot
if (Test-Path -LiteralPath (Join-Path $pkgDir "mintube-music.exe")) {
    $srcExe = Join-Path $pkgDir "mintube-music.exe"
    $srcCore = Join-Path $pkgDir "mintube-core.exe"
    $srcIcon = Join-Path $pkgDir "mintube.ico"
} else {
    $repoRoot = Split-Path -Parent $PSScriptRoot
    $srcExe = Join-Path $repoRoot "target\release\mintube-music.exe"
    $srcCore = Join-Path $repoRoot "mintube-core\target\release\mintube-core.exe"
    $srcIcon = Join-Path $repoRoot "assets\mintube.ico"
}

function Assert-NotReparsePoint([string]$Path) {
    if (Test-Path -LiteralPath $Path) {
        $item = Get-Item -LiteralPath $Path -Force
        if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Refusing to access symlink or junction target: $Path"
        }
    }
}

if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    $InstallDir = Join-Path $env:LOCALAPPDATA "mintube-music"
}
if (-not [System.IO.Path]::IsPathRooted($InstallDir)) {
    throw "InstallDir must be an absolute path: $InstallDir"
}
$installDir = [System.IO.Path]::GetFullPath($InstallDir)

if (Test-Path -LiteralPath $installDir) {
    $dirItem = Get-Item -LiteralPath $installDir -Force
    if (($dirItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "Refusing to install into a symlink or junction: $installDir"
    }
} else {
    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
}

function Copy-IfDifferent([string]$Src, [string]$Dst) {
    if (-not (Test-Path -LiteralPath $Src)) { return }
    $srcFull = [System.IO.Path]::GetFullPath($Src)
    $dstFull = [System.IO.Path]::GetFullPath($Dst)
    if ($srcFull.Equals($dstFull, [System.StringComparison]::OrdinalIgnoreCase)) { return }
    if (Test-Path -LiteralPath $dstFull) {
        $dstItem = Get-Item -LiteralPath $dstFull -Force
        if (($dstItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Refusing to overwrite symlink target: $dstFull"
        }
    }
    Copy-Item -LiteralPath $srcFull -Destination $dstFull -Force
}

$dstExe = Join-Path $installDir "mintube-music.exe"
$dstCore = Join-Path $installDir "mintube-core.exe"
$dstIcon = Join-Path $installDir "mintube.ico"

Copy-IfDifferent $srcExe $dstExe
Copy-IfDifferent $srcCore $dstCore
Copy-IfDifferent $srcIcon $dstIcon

# Configure Windows Terminal scheme + hidden profile cleanly (preserves all existing settings).
$wtSettings = Get-ChildItem -Path "$env:LOCALAPPDATA\Packages\Microsoft.WindowsTerminal*\LocalState\settings.json" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($wtSettings) {
    try {
        Assert-NotReparsePoint $wtSettings.FullName
        $rawJson = Get-Content -LiteralPath $wtSettings.FullName -Raw -Encoding UTF8
        $json = $rawJson | ConvertFrom-Json
        if (-not ($json.schemes | Where-Object { $_.name -eq "YTM Dark" })) {
            $scheme = [PSCustomObject]@{
                name="YTM Dark"; background="#131115"; foreground="#F2F0F5"; cursorColor="#2DD4BF"
                selectionBackground="#25222B"; black="#131115"; red="#F87171"; green="#14B8A6"
                yellow="#F59E0B"; blue="#81A1C1"; purple="#B48EAD"; cyan="#2DD4BF"; white="#F2F0F5"
                brightBlack="#635D6B"; brightRed="#FCA5A5"; brightGreen="#6EE7B7"; brightYellow="#FCD34D"
                brightBlue="#96B3D1"; brightPurple="#C7A4C0"; brightCyan="#6EE7B7"; brightWhite="#FAFAFA"
            }
            $json.schemes = @($json.schemes) + @($scheme)
        }
        $guid = "{d9b7e2a4-5c31-4f88-9a1e-3b2c4d5e6f70}"
        $existing = $json.profiles.list | Where-Object { $_.guid -eq $guid -or $_.name -eq "MinTube Music" } | Select-Object -First 1
        if (-not $existing) {
            $prof = [PSCustomObject]@{
                guid=$guid
                name="MinTube Music"
                commandline=$dstCore
                colorScheme="YTM Dark"
                font=[PSCustomObject]@{ face="Cascadia Mono"; size=8.5; cellHeight="1.02"; weight="normal" }
                padding="4, 2, 4, 2"
                scrollbarState="hidden"
                suppressApplicationTitle=$true
                tabTitle="MinTube Music"
                icon=$dstIcon
                closeOnExit="always"
                antialiasingMode="cleartype"
                hidden=$true
            }
            $json.profiles.list = @($json.profiles.list) + @($prof)
        } else {
            $existing.commandline = $dstCore
            $existing.icon = $dstIcon
            $existing.suppressApplicationTitle = $true
        }
        $backupPath = "$($wtSettings.FullName).mintube.bak"
        $tmpPath = "$($wtSettings.FullName).mintube.tmp"
        Assert-NotReparsePoint $backupPath
        Assert-NotReparsePoint $tmpPath
        Copy-Item -LiteralPath $wtSettings.FullName -Destination $backupPath -Force
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        $serialized = $json | ConvertTo-Json -Depth 32
        [System.IO.File]::WriteAllText($tmpPath, $serialized, $utf8NoBom)
        Move-Item -LiteralPath $tmpPath -Destination $wtSettings.FullName -Force
    } catch {
        Write-Warning "Could not update Windows Terminal settings.json automatically (e.g. JSONC comments present): $($_.Exception.Message)"
    }
}

# Create Start Menu shortcut.
$lnkPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\MinTube Music.lnk"
Assert-NotReparsePoint $lnkPath
$ws = New-Object -ComObject WScript.Shell
$sc = $ws.CreateShortcut($lnkPath)
$sc.TargetPath = $dstExe
$sc.WorkingDirectory = $installDir
$sc.IconLocation = "$dstIcon,0"
$sc.Description = "MinTube Music - standalone pure-Rust YouTube Music player"
$sc.Save()

Write-Output "Installed MinTube Music to $installDir"
Write-Output "Start Menu shortcut: $lnkPath"
