$ErrorActionPreference = 'Stop'

$packageArgs = @{
  packageName    = $env:ChocolateyPackageName
  fileType       = 'exe'
  url64bit       = 'https://github.com/droopy-snoot/mintube-music/releases/download/v1.2.0/mintube-music-v1.2.0-x86_64-windows-setup.exe'
  checksum64     = '035816052ee1bec4c80a49b5f332770ff6cfd2e20a2435986ddca6909a2e2878'
  checksumType64 = 'sha256'
  silentArgs     = '/VERYSILENT /NORESTART /CURRENTUSER'
  validExitCodes = @(0)
}

Install-ChocolateyPackage @packageArgs
