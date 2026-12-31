$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/droopy-snoot/mintube-music/releases/download/v1.2.1/mintube-music-v1.2.1-x86_64-windows-setup.exe'
  checksum64     = '68669e45f14b75b33fca0f76bea045b536ecc8d285430db8530404ac4cd78919'
  checksumType64 = 'sha256'
  silentArgs     = '/VERYSILENT /NORESTART /CURRENTUSER'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
