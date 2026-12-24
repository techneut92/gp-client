#Requires -Version 7
<#
.SYNOPSIS
Collects the licences of everything that is linked into the Windows programs. It fails when one is missing.

.DESCRIPTION
cargo-about, the usual tool for this, puts a standard text in the place of one that a crate leaves out, without the name
of the owner that such a licence asks for, and it knows only crates. What is linked here holds more: the standard library
of Rust, OpenSSL and the fonts. So this takes the crates that cargo names, with each text as its owner wrote it, and
compares those texts with the licence that the crate names.
#>
param(
  [Parameter(Mandatory)][string]$App,
  [Parameter(Mandatory)][string]$Backend,
  # A folder that is new or empty.
  [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'

# How the text of each licence is known.
$marks = @{
  '0BSD' = 'Permission to use, copy, modify, and/or distribute this software for any purpose'
  'Apache-2.0' = 'Apache License,? Version 2\.0'
  'BSD-2-Clause' = 'Redistribution and use in source and binary forms'
  'BSD-3-Clause' = 'Redistribution and use in source and binary forms.*(Neither|may not be used|used to endorse)'
  'BSL-1.0' = 'Boost Software License'
  'CC0-1.0' = 'CC0 1\.0|Creative Commons Legal Code'
  'GPL-3.0-only' = 'GNU GENERAL PUBLIC LICENSE Version 3'
  'GPL-3.0-or-later' = 'GNU GENERAL PUBLIC LICENSE Version 3'
  'ISC' = 'Permission to use, copy, modify, and(/or)? distribute this software for any purpose'
  'MIT' = 'Permission is hereby granted, free of charge.*The above copyright notice'
  'MIT-0' = 'Permission is hereby granted, free of charge'
  'MPL-2.0' = 'Mozilla Public License,? Version 2\.0'
  'Unicode-3.0' = 'UNICODE LICENSE V3'
  'Unlicense' = 'This is free and unencumbered software'
  'Zlib' = 'Altered source versions must be plainly marked'
}

# Crates that forgot their text, with the one in the folder `licenses` that is theirs: that of their project, or the
# Apache licence where the crate allows it, since that one names no owner.
$forgotten = @{ 'seahash' = 'seahash'; 'specta' = 'specta'; 'specta-macros' = 'specta'; 'taffy' = 'taffy'
  'webview2-com' = 'webview2-com'; 'webview2-com-macros' = 'webview2-com'; 'webview2-com-sys' = 'webview2-com' }
foreach ($name in 'accesskit', 'accesskit_consumer', 'accesskit_windows', 'gpui-kit', 'gpui-kit-assets', 'log-reload',
  'lyon_geom', 'lyon_path', 'mac', 'profiling', 'profiling-procmacros', 'redact-engine', 'svg_fmt', 'zune-inflate') {
  $forgotten[$name] = 'Apache-2.0'
}

function Invoke-Cargo([string]$Folder, [string[]]$Arguments) {
  Push-Location $Folder
  try {
    cargo @Arguments --locked
    if ($LASTEXITCODE) { throw "cargo $($Arguments[0]) failed in $Folder" }
  } finally { Pop-Location }
}

# What is linked into `Programs` of the workspace in `Folder`. What only runs during the build is left out, but for the
# crates that bring the source of a C library.
function Get-Crates([string]$Folder, [string[]]$Programs) {
  $select = $Programs | ForEach-Object { '-p', $_ }
  $names = foreach ($edges in 'normal', 'normal,build') {
    Invoke-Cargo $Folder (@('tree', '-e', $edges, '--target', $target, '--prefix', 'none', '--format', '{p}') + $select) |
      Where-Object { $_ } | ForEach-Object { ($_ -split ' ')[0, 1] -join ' ' } | Where-Object { $edges -eq 'normal' -or $_ -match '-src ' }
  }
  $metadata = Invoke-Cargo $Folder 'metadata', '--format-version', '1', '--filter-platform', $target | ConvertFrom-Json
  $packages = @{}
  foreach ($p in $metadata.packages) { $packages["$($p.name) v$($p.version)"] = $p }
  foreach ($name in $names | Sort-Object -Unique) {
    if (-not $packages[$name]) { throw "cargo metadata does not know $name" }
    if ($packages[$name].id -notin $metadata.workspace_members) { $packages[$name] }
  }
}

function Get-Texts($Crate) {
  $folder = Split-Path $Crate.manifest_path
  $files = @(Get-ChildItem $folder -File -Recurse | Where-Object {
      $_.Extension -notin '.rs', '.toml', '.py', '.sh', '.json', '.yml', '.html' -and
      ($_.Name -match '^(licen[sc]e|unlicense|copying|copyright|notice)' -or $_.Directory.Name -eq 'LICENSES') })
  if ($Crate.license_file) { $files += Get-Item (Join-Path $folder $Crate.license_file) }
  if ($forgotten[$Crate.name]) { $files += Get-Item "$PSScriptRoot\licenses\$($forgotten[$Crate.name]).txt" }
  $files | Sort-Object FullName -Unique | ForEach-Object { [IO.File]::ReadAllText($_.FullName) } | Where-Object { $_.Trim() }
}

# Whether the texts are enough for the licence that the crate names, such as `(MIT OR Apache-2.0) AND Unicode-3.0`.
function Test-Complete([string]$Name, [string]$Licence, [string[]]$Texts) {
  # Some are written as comments.
  $flat = $Texts | ForEach-Object { $_ -replace '(?m)^\s*(//|#)+', '' -replace '\s+', ' ' }
  $answers = [regex]::Replace(($Licence -replace '/', ' OR ' -replace ' WITH LLVM-exception'), '[\w.+-]+', {
      param($word)
      if ($word.Value -cin 'OR', 'AND') { return $word.Value }
      if (-not $marks[$word.Value]) { throw "$Name has a licence that this script does not know: $($word.Value)" }
      [string][bool]($flat -match $marks[$word.Value])
    })
  [Data.DataTable]::new().Compute($answers, '')
}

$crates = @(Get-Crates $App 'gp-client', 'gp-client-sso') + @(Get-Crates $Backend 'gpservice') |
  Sort-Object name, version -Unique
$texts = [ordered]@{}
$missing = @()
$list = foreach ($crate in $crates) {
  $name = "$($crate.name) $($crate.version)"
  $found = @(Get-Texts $crate)
  if (-not $crate.license) { throw "$name does not name its licence" }
  if (-not (Test-Complete $name $crate.license $found)) { $missing += "$name ($($crate.license), $($crate.repository))" }
  foreach ($text in $found) {
    # The same text often differs in its line ends and spaces only.
    $key = $text -replace '\s+', ' '
    if (-not $texts[$key]) { $texts[$key] = @{ Text = $text; Crates = [Collections.Generic.List[string]]::new() } }
    if ($name -notin $texts[$key].Crates) { $texts[$key].Crates.Add($name) }
  }
  "$name`n    $($crate.license)`n    $($crate.repository ?? "https://crates.io/crates/$($crate.name)")"
}
if ($missing) { throw "These crates do not bring the text of their licence:`n$($missing -join "`n")" }

New-Item -ItemType Directory $Output -Force | Out-Null
$line = '=' * 78
$parts = @("The $($crates.Count) crates in GP Client and gpservice for Windows, with their licences and where their source is. The texts follow.")
$parts += $list -join "`n"
$parts += foreach ($entry in $texts.Values) { "$line`n$($entry.Crates -join ', ')`n$line`n`n$($entry.Text.Replace("`r`n", "`n").Trim())" }
[IO.File]::WriteAllText("$Output\crates.txt", ($parts -join "`n`n") + "`n")

Copy-Item "$App\LICENSE" "$Output\GP-Client.txt"
Copy-Item "$Backend\LICENSE" "$Output\gpservice.txt"
Copy-Item "$App\assets\fonts\OFL.txt" "$Output\Adwaita-fonts-OFL.txt"
$openssl = $crates | Where-Object name -EQ 'openssl-src'
if (-not $openssl) { throw 'openssl-src is not in the list, so where does gpservice get OpenSSL?' }
Copy-Item (Join-Path (Split-Path $openssl.manifest_path) 'openssl\LICENSE.txt') "$Output\OpenSSL.txt"
# The loader of WebView2 comes with this crate, whose own licence does not cover it.
if ($crates.name -contains 'webview2-com-sys') { Copy-Item "$PSScriptRoot\licenses\WebView2.txt" $Output }
foreach ($folder in $App, $Backend) {
  Push-Location $folder
  try { $root = rustc --print sysroot; $release = (rustc -vV | Select-String '^release: (.+)').Matches.Groups[1].Value } finally { Pop-Location }
  $library = "$root\share\doc\rust\COPYRIGHT-library.html"
  if (-not (Test-Path $library)) { throw "The licences of the standard library of Rust are not in $root. Add the component rust-docs with rustup" }
  Copy-Item $library "$Output\Rust-library-$release.html"
}
[IO.File]::WriteAllText("$Output\README.txt", @'
GP Client (gp-client.exe and gp-client-sso.exe): GPL-3.0-or-later, GP-Client.txt
  Its source: https://github.com/techneut92/gp-client
The service (gpservice.exe): GPL-3.0-only, gpservice.txt
  Its source: https://github.com/techneut92/GlobalProtect-Service

In both programs are the crates in crates.txt and the standard library of Rust, and in gpservice.exe is OpenSSL.
GP Client shows its texts in the Adwaita fonts.

Wintun (wintun.dll) is not a part of these programs. The installer got it from https://www.wintun.net, and its
licence is LICENSE.txt beside it.
'@.Replace("`r`n", "`n") + "`n")
"licenses.ps1: $($crates.Count) crates, $($texts.Count) texts"
