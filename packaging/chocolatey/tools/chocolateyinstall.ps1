$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/droopy-snoot/mintube-music/releases/download/v1.0.0/mintube-music-v1.0.0-x86_64-windows-setup.exe'
  checksum64     = 'ba131c1f5a983c56e965edce3c7e2775396dba8cc5e1cae1107ec5a114bcf386'
  checksumType64 = 'sha256'
  silentArgs     = '/VERYSILENT /NORESTART /CURRENTUSER'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
