<#
.SYNOPSIS
Looks whether GP Client is installed as it should be. It only reads.

.DESCRIPTION
Run it twice: as a normal user, and as an administrator, who also sees the folder of the service. Start GP Client first
to have its rights checked too. ServiceVersion is that of the installer, or a newer one that GP Client installed after
it. The exit code is 1 when something is wrong.

.EXAMPLE
powershell -ExecutionPolicy RemoteSigned -File check-installed.ps1 -Version 2.0.1 -ServiceVersion 1.7.1
#>
param(
  [Parameter(Mandatory)][string]$Version,
  [Parameter(Mandatory)][string]$ServiceVersion,
  [string]$Folder = "$env:ProgramFiles\GP Client",
  # For the form for tests, which has no service, shortcut or folder of its own.
  [switch]$FilesOnly
)
$id = 'io.github.techneut92.GPClient'
$service = 'io.github.techneut92.GPService'
# SYSTEM, the administrators, and TrustedInstaller.
$trusted = 'S-1-5-18', 'S-1-5-32-544', 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
$elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')
$script:failed = 0

function Test-That([string]$What, $Good, [string]$Found) {
  if ($Good) { "ok    $What" } else { $script:failed++; "FAIL  $What$(if ($Found) { ": $Found" })" }
}

# Who may do something of `Mask` with a folder, apart from those above.
function Get-Others([string]$Path, [int]$Mask) {
  $list = Get-Acl -LiteralPath $Path
  $sid = [Security.Principal.SecurityIdentifier]
  if ($list.GetOwner($sid).Value -notin $trusted) { "owner $($list.GetOwner($sid).Value)" }
  foreach ($rule in $list.GetAccessRules($true, $true, $sid)) {
    if ($rule.AccessControlType -eq 'Allow' -and $rule.PropagationFlags -ne 'InheritOnly' -and
      $rule.IdentityReference.Value -notin $trusted -and ([int]$rule.FileSystemRights -band $Mask)) { $rule.IdentityReference.Value }
  }
}

"As $(if ($elevated) { 'an administrator' } else { 'a normal user' })"

foreach ($name in 'gp-client.exe', 'gp-client-sso.exe', 'gpservice.exe', 'wintun.dll', 'LICENSE.txt', 'licenses\README.txt', 'licenses\GP-Client.txt',
  'licenses\gpservice.txt', 'licenses\crates.txt', 'licenses\OpenSSL.txt', 'licenses\Adwaita-fonts-OFL.txt', 'licenses\Rust-library-*.html') {
  Test-That $name (Test-Path "$Folder\$name") 'not there'
}
foreach ($file in @('wintun.dll', 'e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce'),
  @('LICENSE.txt', '183adac21e7d96c508c8fd34d394b7b6708bc81564ad1bad61ab66143a008cd2')) {
  Test-That "$($file[0]) is that of Wintun 0.14.1" ((Get-FileHash "$Folder\$($file[0])" -ErrorAction Ignore).Hash -eq $file[1])
}

$left = @('new', 'old', 'lock' | ForEach-Object { "gpservice.exe.$_" } | Where-Object { Test-Path "$Folder\$_" })
Test-That 'nothing is left of an update of the service' (-not $left) ($left -join ', ')

foreach ($program in @('gp-client.exe', "^gp-client $([regex]::Escape($Version))$"),
  @('gp-client-sso.exe', "^gp-client-sso $([regex]::Escape($Version)) \(.+\)$"),
  @('gpservice.exe', "^gpservice $([regex]::Escape($ServiceVersion)) \([0-9a-f]+\)$")) {
  $answer = (& "$Folder\$($program[0])" --version | Out-String).Trim()
  Test-That "$($program[0]) --version" ($answer -match $program[1]) $answer
}
$answer = '{"v":2}' | & "$Folder\gp-client-sso.exe" 2>$null | Out-String
Test-That 'the sign-in window refuses another contract' ($LASTEXITCODE -eq 3 -and $answer -match '"failed".*"internal"') "exit $LASTEXITCODE, $answer"

if (-not $FilesOnly) {
  $key = Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\${id}_is1" -ErrorAction Ignore
  Test-That 'Windows knows this version' ($key.DisplayVersion -eq $Version) $key.DisplayVersion

  $link = "$([Environment]::GetFolderPath('CommonPrograms'))\GP Client.lnk"
  $item = (New-Object -ComObject Shell.Application).Namespace((Split-Path $link)).ParseName((Split-Path $link -Leaf))
  Test-That 'the Start menu has GP Client' $item 'no shortcut'
  if ($item) {
    Test-That '  it starts this program' ($item.ExtendedProperty('System.Link.TargetParsingPath') -eq "$Folder\gp-client.exe") $item.ExtendedProperty('System.Link.TargetParsingPath')
    Test-That '  notifications belong to it' ($item.ExtendedProperty('System.AppUserModel.ID') -ceq $id) $item.ExtendedProperty('System.AppUserModel.ID')
  }

  $others = @(Get-Others $Folder 0xD0156)
  Test-That 'only administrators can write in the program folder' (-not $others) ($others -join ', ')

  $found = Get-CimInstance Win32_Service -Filter "Name='$service'"
  Test-That 'the service is there' $found "no $service"
  if ($found) {
    Test-That '  it runs' ($found.State -eq 'Running') $found.State
    Test-That '  it starts with Windows' ($found.StartMode -eq 'Auto') $found.StartMode
    Test-That '  as LocalSystem' ($found.StartName -eq 'LocalSystem') $found.StartName
    Test-That '  its path is in quotation marks' ($found.PathName -like "`"$Folder\gpservice.exe`"*") $found.PathName
    Test-That '  Windows starts it again after a crash' (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Services\$service").FailureActions
    $rules = (New-Object Security.AccessControl.RawSecurityDescriptor ((sc.exe sdshow $service | Out-String).Trim())).DiscretionaryAcl
    # To start, stop, pause, change or delete it, or to change its rights.
    $others = @($rules | Where-Object { $_.AceQualifier -eq 'AccessAllowed' -and $_.SecurityIdentifier.Value -notin $trusted -and ($_.AccessMask -band 0xD0072) })
    Test-That '  only administrators can stop or change it' (-not $others) ($others.SecurityIdentifier.Value -join ', ')
  }

  $data = "$env:ProgramData\GP Client"
  if ($elevated) {
    Test-That 'the service has its folder' (Test-Path $data) "no $data"
    if (Test-Path $data) {
      $others = @(Get-Others $data -1)
      Test-That '  only administrators can open it' (-not $others) ($others -join ', ')
    }
  } else {
    Get-ChildItem $data -ErrorAction SilentlyContinue -ErrorVariable refused | Out-Null
    Test-That 'a normal user cannot open the folder of the service' ($refused.CategoryInfo.Category -eq 'PermissionDenied') "$refused"
  }

  $browser = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
  $runtime = Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\$browser", "HKCU:\Software\$browser" -ErrorAction Ignore
  Test-That 'WebView2 is there for the sign-in window' $runtime.pv
}

Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class Rights {
  [DllImport("kernel32")] static extern IntPtr OpenProcess(uint access, bool inherit, int id);
  [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("advapi32")] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
  [DllImport("advapi32")] static extern bool GetTokenInformation(IntPtr token, int kind, out int value, int size, out int length);
  // 1 when the token of the process is elevated, 0 when it is not, -1 when Windows does not say.
  public static int Elevated(int id) {
    IntPtr process = OpenProcess(0x1000, false, id), token;
    if (process == IntPtr.Zero) return -1;
    int value = -1, length;
    if (OpenProcessToken(process, 8, out token)) { if (!GetTokenInformation(token, 20, out value, 4, out length)) value = -1; CloseHandle(token); }
    CloseHandle(process);
    return value;
  }
}
'@
$running = @(Get-CimInstance Win32_Process -Filter "Name='gp-client.exe'" | Where-Object ExecutablePath -EQ "$Folder\gp-client.exe")
if (-not $running) { '      GP Client does not run, so its rights were not looked at' }
foreach ($process in $running) {
  $value = [Rights]::Elevated($process.ProcessId)
  Test-That "GP Client ($($process.ProcessId)) is not elevated" ($value -eq 0) $(if ($value -eq 1) { 'it is' } else { 'Windows does not say' })
}

"$script:failed wrong"
exit [int][bool]$script:failed
