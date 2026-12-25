#Requires -Version 7
<#
.SYNOPSIS
Makes the installer of GP Client for Windows from the release programs of both repositories.

.DESCRIPTION
This builds the programs from two clean checkouts, checks them, collects them with the licences, and writes the installer
with its SHA-256 beside it. It installs nothing.

.EXAMPLE
packaging\windows\build.ps1 -Backend ..\GlobalProtect-Service

.EXAMPLE
$env:GP_PRERELEASE = 'rc.2'; packaging\windows\build.ps1 -Backend ..\GlobalProtect-Service -BackendPrerelease rc.1

A release candidate, with the service as it is at its own tag vX.Y.Z-rc.1.

.EXAMPLE
packaging\windows\build.ps1 -Backend ..\GlobalProtect-Service -Test "$env:TEMP\gp-installer\app" -Programs C:\programs

The form for tests: it installs any programs into that folder, without rights, service, driver or shortcut.
#>
[CmdletBinding(DefaultParameterSetName = 'Release')]
param(
  # The checkout of GlobalProtect-Service.
  [Parameter(Mandatory)][string]$Backend,
  # The rc.N of the tag that this checkout is of, and nothing for a release or a commit.
  [string]$BackendPrerelease,
  [string]$Output,
  [Parameter(Mandatory, ParameterSetName = 'Test')][string]$Test,
  # A folder with the three programs, which may be debug builds.
  [Parameter(Mandatory, ParameterSetName = 'Test')][string]$Programs
)
$ErrorActionPreference = 'Stop'
$app = (Resolve-Path "$PSScriptRoot\..\..").Path
$Backend = (Resolve-Path $Backend).Path
if (-not $Output) { $Output = "$app\target\installer" }

# What the programs of the checkout say when they are built with this GP_PRERELEASE.
function Get-Version([string]$Folder, [string]$Prerelease) {
  $text = [IO.File]::ReadAllText("$Folder\Cargo.toml")
  $found = [regex]::Match($text, '(?ms)^\[workspace\.package\]\r?$[^\[]*?^version = "(\d+\.\d+\.\d+)"')
  if (-not $found.Success) { throw "$Folder\Cargo.toml names no version of the form X.Y.Z" }
  $found.Groups[1].Value + $(if ($Prerelease) { "-$Prerelease" })
}

# The version of the messages between the two, with where it comes from.
function Get-Protocol([string]$Folder) {
  $found = [regex]::Match([IO.File]::ReadAllText("$Folder\Cargo.lock"), '(?m)^name = "gp-protocol"\r?\n(version = .+\r?\n(source = .+)?)')
  if (-not $found.Success) { throw "$Folder\Cargo.lock does not have gp-protocol" }
  $found.Groups[1].Value.Trim() -replace '\s+', ' '
}

# The commit of the checkout. A change that is not committed would be in the installer and in no source.
function Get-Commit([string]$Folder) {
  $changes = git -C $Folder status --porcelain --untracked-files=no
  if ($LASTEXITCODE) { throw "git does not know $Folder" }
  if ($changes) { throw "$Folder has changes that are not committed:`n$($changes -join "`n")" }
  git -C $Folder rev-parse HEAD
}

# Also when the programs are there: only cargo knows whether they are older than the commit, and does nothing when not.
function Build-Programs([string]$Folder, [string]$Prerelease, [string[]]$Arguments) {
  Push-Location $Folder
  $before = $env:GP_PRERELEASE
  $env:GP_PRERELEASE = $Prerelease
  try {
    cargo @Arguments --locked --release --target-dir "$Folder\target"
    if ($LASTEXITCODE) { throw "cargo did not build the programs of $Folder" }
  } finally {
    $env:GP_PRERELEASE = $before
    Pop-Location
  }
}

# The DLLs that Windows loads for a program, at its start and at the first use, read from its import tables.
function Get-Imports([string]$Path) {
  $bytes = [IO.File]::ReadAllBytes($Path)
  $headers = [Reflection.PortableExecutable.PEHeaders]::new([IO.MemoryStream]::new($bytes))
  if ($headers.CoffHeader.Machine -ne 'Amd64') { throw "$Path is not a program for x64" }
  function Get-Offset([int]$Address) {
    $section = $headers.SectionHeaders[$headers.GetContainingSectionIndex($Address)]
    $Address - $section.VirtualAddress + $section.PointerToRawData
  }
  # The size of an entry, and where in it the address of the name is.
  foreach ($table in @($headers.PEHeader.ImportTableDirectory, 20, 12), @($headers.PEHeader.DelayImportTableDirectory, 32, 4)) {
    if (-not $table[0].RelativeVirtualAddress) { continue }
    for ($at = Get-Offset $table[0].RelativeVirtualAddress; ; $at += $table[1]) {
      $name = [BitConverter]::ToInt32($bytes, $at + $table[2])
      if (-not $name) { break }
      $start = Get-Offset $name
      [Text.Encoding]::ASCII.GetString($bytes, $start, [Array]::IndexOf($bytes, [byte]0, $start) - $start)
    }
  }
}

function Test-Program([string]$Path, [string]$Version) {
  if (-not (Test-Path $Path)) { throw "$Path is not there" }
  $answer = (& $Path --version | Out-String).Trim()
  if ($answer -notmatch "^$Version$") { throw "$Path --version says '$answer', which is not '$Version'" }
  foreach ($dll in Get-Imports $Path) {
    if ($dll -match '^(vcruntime|vccorlib|vcomp|vcamp|concrt|msvcp|msvcr\d|mfc\d|atl\d|ucrtbased)') {
      throw "$Path needs $dll of the Visual C++ runtime: build it with the target feature crt-static"
    }
    if ($dll -notmatch '^(api|ext)-ms-win-' -and -not (Test-Path "$env:SystemRoot\System32\$dll")) {
      throw "$Path needs $dll, which is not a part of Windows"
    }
  }
  # The messages of a crash name the source, and OpenSSL the folder that it was built in.
  $text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($Path)).Replace('/', '\')
  if (-not $Test -and $text.Contains($env:USERPROFILE, 'OrdinalIgnoreCase')) {
    throw "$Path holds the path of your own folder. A release is built where cargo, rustup and both checkouts are outside the folder of a user"
  }
  "  $answer"
}

$iscc = 'HKCU:', 'HKLM:' | ForEach-Object {
  Get-ItemPropertyValue "$_\Software\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 7_is1" InstallLocation -ErrorAction Ignore
} | Select-Object -First 1 | Join-Path -ChildPath ISCC.exe
if (-not $iscc -or -not (Test-Path $iscc)) { throw 'Inno Setup 7 is not on this computer: winget install JRSoftware.InnoSetup.7' }

$version = Get-Version $app $env:GP_PRERELEASE
$serviceVersion = Get-Version $Backend $BackendPrerelease
if ((Get-Protocol $app) -ne (Get-Protocol $Backend)) {
  throw "The two were made for different messages.`nApp: $(Get-Protocol $app)`nService: $(Get-Protocol $Backend)"
}
if ($Test) {
  $client = $sso = $service = $Programs
  $commit = '[0-9a-f]{9,}'
  $browser = '.+'
  $name = "gp-client-$version-test"
} else {
  $client = $sso = "$app\target\release"
  $service = "$Backend\target\release"
  "App: $(Get-Commit $app)`nService: $(Get-Commit $Backend)"
  Build-Programs $app $env:GP_PRERELEASE 'build', '-p', 'gp-client', '-p', 'gp-client-sso'
  Build-Programs $Backend $BackendPrerelease '--config', 'packaging/windows/cargo.toml', 'build', '-p', 'gpservice'
  $commit = git -C $Backend rev-parse --short=9 HEAD
  $browser = 'WebView2 .+'
  $name = "gp-client-$version-x64-setup"
}

'Programs:'
Test-Program "$client\gp-client.exe" "gp-client $([regex]::Escape($version))"
Test-Program "$sso\gp-client-sso.exe" "gp-client-sso $([regex]::Escape($version)) \($browser\)"
Test-Program "$service\gpservice.exe" "gpservice $([regex]::Escape($serviceVersion)) \($commit\)"
foreach ($program in "$client\gp-client.exe", "$sso\gp-client-sso.exe") {
  $shown = (Get-Item $program).VersionInfo.ProductVersion
  if ($shown -ne $version) { throw "Windows shows $program as version '$shown', which is not $version" }
}

$stage = "$Output\files"
if (Test-Path $stage) { Remove-Item $stage -Recurse }
New-Item -ItemType Directory $stage -Force | Out-Null
Copy-Item "$client\gp-client.exe", "$sso\gp-client-sso.exe", "$service\gpservice.exe" $stage
& "$PSScriptRoot\licenses.ps1" -App $app -Backend $Backend -Output "$stage\licenses"

& $iscc --quiet "--output-dir=$Output" "--output-filename=$name" "-dVersion=$version" "-dServiceVersion=$serviceVersion" `
  "-dStage=$stage" $(if ($Test) { "-dTest=$Test" } else { '-dRelease' }) "$PSScriptRoot\gp-client.iss"
if ($LASTEXITCODE) { throw 'Inno Setup did not make the installer' }

$hash = (Get-FileHash "$Output\$name.exe" -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$Output\$name.exe.sha256", "$hash  $name.exe`n")
"$Output\$name.exe`nSHA-256 $hash"
