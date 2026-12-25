# Installs NASM on a Windows runner, for the assembly of aws-lc-sys and OpenSSL, and puts it on the path of the next steps.
$ErrorActionPreference = 'Stop'
choco install nasm --version 3.2.0 --yes --no-progress
& "$env:ProgramFiles\NASM\nasm.exe" -v
Add-Content $env:GITHUB_PATH "$env:ProgramFiles\NASM"
