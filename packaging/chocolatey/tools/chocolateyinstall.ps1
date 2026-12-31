$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/droopy-snoot/mintube-music/releases/download/v1.1.0/mintube-music-v1.1.0-x86_64-windows-setup.exe'
  checksum64     = '79d296160cb09297fc4af69d5918bb150581c787c6c4f15cbaa0cc57fd45e836'
  checksumType64 = 'sha256'
  silentArgs     = '/VERYSILENT /NORESTART /CURRENTUSER'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
