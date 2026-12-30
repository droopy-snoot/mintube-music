$ErrorActionPreference = 'Stop'

$keys = Get-UninstallRegistryKey -SoftwareName 'MinTube Music*'
foreach ($key in $keys) {
  $raw = $key.UninstallString
  if (-not $raw) { continue }

  $file = $raw.Trim().Trim('"')
  # Require a local drive-letter Inno Setup uninstaller path; reject UNC paths and symlinks.
  if (
    ($file -match '^[A-Za-z]:\\.+\\unins\d{3}\.exe$') -and
    (-not $file.StartsWith('\\')) -and
    (Test-Path -LiteralPath $file)
  ) {
    $item = Get-Item -LiteralPath $file -Force
    if (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -eq 0) {
      Uninstall-ChocolateyPackage `
        -PackageName $env:ChocolateyPackageName `
        -FileType 'exe' `
        -SilentArgs '/VERYSILENT /NORESTART' `
        -ValidExitCodes @(0) `
        -File $file
    }
  }
}
