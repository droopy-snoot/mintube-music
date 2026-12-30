$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/droopy-snoot/mintube-music/releases/download/v1.0.0/mintube-music-v1.0.0-x86_64-windows-setup.exe'
  checksum64     = '0000000000000000000000000000000000000000000000000000000000000000'
  checksumType64 = 'sha256'
  silentArgs     = '/VERYSILENT /NORESTART /CURRENTUSER'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
