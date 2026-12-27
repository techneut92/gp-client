; The installer of GP Client for Windows. build.ps1 collects the files, checks them and compiles this script.
; docs/packaging.md says what it does and why.
;
; There are two forms, and none is made by default. Release is the installer. Test is one that needs no rights: another
; name, a folder below the temporary one, no service, no driver and no shortcut. Only Test may run where it was built.

#if Defined(Release) == Defined(Test)
  #error Say which form: /dRelease, or /dTest=<a folder below the temporary folder>
#endif

#define AppId "io.github.techneut92.GPClient"
#define ServiceName "io.github.techneut92.GPService"

#define WintunZip "wintun-0.14.1.zip"
#define WintunUrl "https://www.wintun.net/builds/" + WintunZip
#define WintunZipHash "07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51"
#define WintunDllHash "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce"
; Of LICENSE.txt in the zip, and of wintun-LICENSE.txt here, which the wizard shows.
#define WintunLicenseHash "183adac21e7d96c508c8fd34d394b7b6708bc81564ad1bad61ab66143a008cd2"
#if GetSHA256OfFile(AddBackslash(SourcePath) + "wintun-LICENSE.txt") != WintunLicenseHash
  #error wintun-LICENSE.txt is not the licence of this version of Wintun
#endif

#ifdef Test
  #if Pos(LowerCase(AddBackslash(GetEnv("TEMP"))), LowerCase(Test)) != 1 || Pos("..", Test) != 0
    #error The folder of the form for tests is not below the temporary folder
  #endif
  #define SetupId "GPClientInstallerTest"
  #define Name "GP Client Installer Test"
  #define Dir Test
#else
  #define SetupId AppId
  #define Name "GP Client"
  #define Dir "{autopf}\GP Client"
#endif
#define UninstallKey "Software\Microsoft\Windows\CurrentVersion\Uninstall\" + SetupId + "_is1"

; Version is X.Y.Z, or X.Y.Z-rc.N for a release candidate. The fixed part of a version resource takes the numbers only.
#define Numbers Pos("-", Version) ? Copy(Version, 1, Pos("-", Version) - 1) : Version

[Setup]
AppId={#SetupId}
AppName={#Name}
AppVersion={#Version}
AppPublisher=GP Client
AppPublisherURL=https://github.com/techneut92/gp-client
DefaultDirName={#Dir}
; The service runs as SYSTEM, so only a folder where nobody else can write is safe. PrepareToInstall refuses /DIR.
DisableDirPage=yes
UsePreviousAppDir=no
DisableProgramGroupPage=yes
#ifdef Test
PrivilegesRequired=lowest
#else
PrivilegesRequired=admin
#endif
MinVersion=10.0.22000
SetupArchitecture=x64
; Not x64compatible: on Arm the driver for x64 does not load.
ArchitecturesAllowed=x64os
LicenseFile=wintun-LICENSE.txt
CloseApplications=force
; Setup does not put back a file that it replaced, so an update that stops halfway leaves two versions.
AllowCancelDuringInstall=no
RestartApplications=no
SetupMutex={#SetupId}.Setup,Global\{#SetupId}.Setup
SetupLogging=yes
UninstallLogging=yes
WizardStyle=modern dynamic
SetupIconFile=..\..\assets\icons\gp-client.ico
WizardSmallImageFile=..\..\assets\icons\256x256\io.github.techneut92.GPClient.png
WizardSmallImageFileDynamicDark=..\..\assets\icons\256x256\io.github.techneut92.GPClient.png
UninstallDisplayIcon={app}\gp-client.exe
VersionInfoVersion={#Numbers}
VersionInfoTextVersion={#Version}
Compression=lzma2/max
SolidCompression=yes
ShowLanguageDialog=auto

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl,en.isl"
Name: "da"; MessagesFile: "compiler:Languages\Danish.isl,da.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl,de.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl,es.isl"
Name: "fi"; MessagesFile: "compiler:Languages\Finnish.isl,fi.isl"
Name: "nb"; MessagesFile: "compiler:Languages\Norwegian.isl,nb.isl"
Name: "nl"; MessagesFile: "compiler:Languages\Dutch.isl,nl.isl"
Name: "pt"; MessagesFile: "compiler:Languages\Portuguese.isl,pt.isl"
Name: "sv"; MessagesFile: "compiler:Languages\Swedish.isl,sv.isl"

[InstallDelete]
; The list of an older version can name what is no longer in it.
Type: filesandordirs; Name: "{app}\licenses"

[UninstallDelete]
; What "gpservice update" had beside its program when the power went.
Type: files; Name: "{app}\gpservice.exe.new"
Type: files; Name: "{app}\gpservice.exe.old"
Type: files; Name: "{app}\gpservice.exe.lock"

[Files]
Source: "{#Stage}\gp-client.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\gp-client-sso.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\gpservice.exe"; DestDir: "{app}"; Flags: ignoreversion; Check: not KeepsService
Source: "{#Stage}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{tmp}\wintun\bin\amd64\wintun.dll"; DestDir: "{app}"; Hash: "{#WintunDllHash}"; Flags: external ignoreversion; Check: WintunNeeded
Source: "{tmp}\wintun\LICENSE.txt"; DestDir: "{app}"; Hash: "{#WintunLicenseHash}"; Flags: external ignoreversion; Check: WintunNeeded
#ifdef Test
Source: "test\service.cmd"; DestDir: "{app}"; Flags: ignoreversion
#endif

#ifndef Test
[Icons]
; The id is the one that the app gives itself, so that its windows and notifications belong to this shortcut.
Name: "{autoprograms}\GP Client"; Filename: "{app}\gp-client.exe"; AppUserModelID: "{#AppId}"
#endif

[Run]
; Never elevated. Setup starts it as the user who started Setup, and when that was elevated already, Explorer does it.
Filename: "{app}\gp-client.exe"; Description: "{cm:LaunchProgram,GP Client}"; Flags: postinstall nowait skipifsilent runasoriginaluser; Check: not StartedElevated
Filename: "{win}\explorer.exe"; Parameters: """{app}\gp-client.exe"""; Description: "{cm:LaunchProgram,GP Client}"; Flags: postinstall nowait skipifsilent runascurrentuser; Check: StartedElevated

[Code]
const
  // An installation that went well but for the service.
  ExitWithoutService = 10;
  MB_ICONERROR = $10;
  SC_MANAGER_CONNECT = 1;
  SERVICE_QUERY_STATUS = 4;
  SERVICE_RUNNING = 4;

type
  // SERVICE_STATUS of Windows.
  TServiceStatus = record
    ServiceType, CurrentState, ControlsAccepted, ExitCode, SpecificExitCode, CheckPoint, WaitHint: DWORD;
  end;

var
  Known, Elevated: Boolean;
  Updating, Stopped, Copying, Copied, ServiceFailed: Boolean;
  // The version of the service that is there, when that is newer than the one here and runs.
  NewerService: String;
  Download: TDownloadWizardPage;

function MessageBox(Owner: HWND; Text, Caption: String; Kind: UINT): Integer;
  external 'MessageBoxW@user32.dll stdcall';

function OpenSCManager(Computer, Database: String; Access: DWORD): HANDLE;
  external 'OpenSCManagerW@advapi32.dll stdcall';
function OpenService(Manager: HANDLE; Name: String; Access: DWORD): HANDLE;
  external 'OpenServiceW@advapi32.dll stdcall';
function QueryServiceStatus(Opened: HANDLE; var Status: TServiceStatus): BOOL;
  external 'QueryServiceStatus@advapi32.dll stdcall';
function CloseServiceHandle(Opened: HANDLE): BOOL;
  external 'CloseServiceHandle@advapi32.dll stdcall';

// {app} has no value before the installation begins.
function Installed(const Name: String): String;
begin
  Result := AddBackslash(ExpandConstant('{#Dir}')) + Name;
end;

function HasHash(const Path, Hash: String): Boolean;
begin
  Result := False;
  if FileExists(Path) then
    try
      Result := SameText(GetSHA256OfFile(Path), Hash);
    except
      Log(GetExceptionMessage);
    end;
end;

// False while a program runs from it.
function CanReplace(const Path: String): Boolean;
begin
  Result := True;
  if FileExists(Path) then
    try
      TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive).Free;
    except
      Result := False;
    end;
end;

function Execute(const Path, Parameters, Folder: String): Integer;
begin
  if not ExecAndLogOutput(Path, Parameters, Folder, SW_SHOWNORMAL, ewWaitUntilTerminated, Result, nil) then
    Log(Format('%s did not start: %s', [Path, SysErrorMessage(Result)]));
end;

// The service, and the service manager of Windows. A script stands for both in the form for tests.
function Service(const Command: String): Integer;
begin
#ifdef Test
  Result := Execute(Installed('service.cmd'), Command, '');
#else
  Result := Execute(Installed('gpservice.exe'), Command, '');
#endif
end;

procedure ServiceManager(const Command: String);
begin
#ifdef Test
  Execute(Installed('service.cmd'), Command, '');
#else
  Execute(ExpandConstant('{sys}\net.exe'), Command + ' {#ServiceName}', '');
#endif
end;

// Whether the service manager says that it runs. One that hangs while it starts or stops has its program open too.
function ServiceRuns: Boolean;
#ifdef Test
begin
  Result := Service('running') = 0;
end;
#else
var
  Manager, Opened: HANDLE;
  Status: TServiceStatus;
begin
  Result := False;
  Manager := OpenSCManager('', 'ServicesActive', SC_MANAGER_CONNECT);
  if Manager = 0 then
    exit;
  Opened := OpenService(Manager, '{#ServiceName}', SERVICE_QUERY_STATUS);
  if Opened <> 0 then begin
    if QueryServiceStatus(Opened, Status) then
      Result := Status.CurrentState = SERVICE_RUNNING;
    CloseServiceHandle(Opened);
  end;
  CloseServiceHandle(Manager);
end;
#endif

// The service says that it stopped a moment before its process ends. False when that takes too long.
function ServiceEnded: Boolean;
var
  I: Integer;
begin
  for I := 1 to 40 do begin
    Result := CanReplace(Installed('gpservice.exe'));
    if Result then
      exit;
    Sleep(500);
  end;
end;

// Whether what Setup starts as the user who started it would be elevated: Setup itself was then started elevated.
function StartedElevated: Boolean;
var
  Code: Integer;
begin
  if not Known then begin
    // The label of a high integrity level.
    Elevated := not ExecAsOriginalUser(ExpandConstant('{cmd}'), '/d /c ""' + ExpandConstant('{sys}') + '\whoami.exe" /groups | "' +
      ExpandConstant('{sys}') + '\findstr.exe" /c:"S-1-16-12288""', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code = 0);
    Known := True;
    if Elevated then
      Log('Setup was started elevated, so Explorer starts the app')
    else
      Log('Setup starts the app as the user who started Setup');
  end;
  Result := Elevated;
end;

function WintunNeeded: Boolean;
begin
  Result := not HasHash(Installed('wintun.dll'), '{#WintunDllHash}') or
    not HasHash(Installed('LICENSE.txt'), '{#WintunLicenseHash}');
end;

function HasWebView2: Boolean;
var
  Version: String;
begin
  #define WebView2 "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
  Result := (RegQueryStringValue(HKLM, 'SOFTWARE\WOW6432Node\{#WebView2}', 'pv', Version) or
    RegQueryStringValue(HKCU, 'Software\{#WebView2}', 'pv', Version)) and (Version <> '') and (Version <> '0.0.0.0');
end;

// A release candidate comes before its release: the fourth number is its N, and the highest one for a release.
function ReadVersion(Text: String; var Version: Int64): Boolean;
begin
  if StringChange(Text, '-rc.', '.') = 0 then
    Text := Text + '.65535';
  Result := StrToVersion(Text, Version);
end;

// GP Client also updates the service without Setup. One that does not run, or hangs, is replaced, whatever its version
// is: Setup is the repair for it.
procedure LookForNewerService;
var
  Output: TExecOutput;
  Code: Integer;
  Text: String;
  There, New: Int64;
begin
  NewerService := '';
  if not ServiceRuns then
    exit;
  // The answer is "gpservice X.Y.Z (commit)". Only administrators can put another program there.
  try
    if ExecAndCaptureOutput(Installed('gpservice.exe'), '--version', '', SW_SHOWNORMAL, ewWaitUntilTerminated, Code,
         Output) and (GetArrayLength(Output.StdOut) > 0) then
      Text := Output.StdOut[0];
  except
    Log(GetExceptionMessage);
  end;
  Delete(Text, 1, Pos(' ', Text));
  Text := Copy(Text, 1, Pos(' ', Text) - 1);
  if ReadVersion(Text, There) and ReadVersion('{#ServiceVersion}', New) and (ComparePackedVersion(There, New) > 0) then
    NewerService := Text;
end;

function KeepsService: Boolean;
begin
  Result := NewerService <> '';
end;

function InitializeSetup: Boolean;
var
  Text: String;
  There, New: Int64;
begin
  Result := True;
  Updating := RegQueryStringValue(HKA, '{#UninstallKey}', 'DisplayVersion', Text);
  if Updating and ReadVersion(Text, There) and ReadVersion('{#Version}', New) and
     (ComparePackedVersion(There, New) > 0) then begin
    SuppressibleMsgBox(FmtMessage(CustomMessage('NewerThere'), [Text, '{#Version}']), mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

procedure InitializeWizard;
begin
  Download := CreateDownloadPage(SetupMessage(msgWizardPreparing), CustomMessage('DownloadDescription'), nil);
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = wpLicense) and not WintunNeeded;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo,
  MemoTasksInfo: String): String;
var
  ServiceVersion: String;
begin
  LookForNewerService;
  ServiceVersion := '{#ServiceVersion}';
  if KeepsService then
    ServiceVersion := NewerService;
  Result := FmtMessage(CustomMessage('ReadyVersions'), ['{#Version}', ServiceVersion]) + NewLine + Space +
    ExpandConstant('{#Dir}');
  if Updating then
    Result := Result + NewLine + NewLine + CustomMessage('ReadyUpdate');
  if WintunNeeded then
    Result := Result + NewLine + NewLine + CustomMessage('ReadyWintun');
  if not HasWebView2 then
    Result := Result + NewLine + NewLine + CustomMessage('ReadyWebView2');
end;

// Puts the files of Wintun into the temporary folder of Setup, or says why it cannot.
function GetWintun: String;
var
  Zip, Beside, Url: String;
begin
  Result := '';
  Zip := ExpandConstant('{tmp}\{#WintunZip}');
  Beside := ExpandConstant('{src}\{#WintunZip}');
  Url := '{#WintunUrl}';
#ifdef Test
  Url := ExpandConstant('{param:WintunUrl|{#WintunUrl}}');
#endif
  // First copied, then checked: others can write in the folder of Setup.
  if CopyFile(Beside, Zip, False) and HasHash(Zip, '{#WintunZipHash}') then
    Log('Takes ' + Beside)
  else begin
    DeleteFile(Zip);
    Download.Clear;
    Download.Add(Url, '{#WintunZip}', '{#WintunZipHash}');
    Download.Show;
    try
      try
        Download.Download;
      except
        if Download.AbortedByUser then
          Result := CustomMessage('WintunStopped')
        else
          Result := FmtMessage(CustomMessage('WintunFailed'), [AddPeriod(GetExceptionMessage), '{#WintunUrl}']);
        if FileExists(Beside) then
          Result := Result + #13#10#13#10 + FmtMessage(CustomMessage('WintunBeside'), ['{#WintunZip}']);
      end;
    finally
      Download.Hide;
    end;
  end;
  // With tar of Windows: the library of Inno Setup for a zip has a license of its own and makes this file larger.
  // No path goes to tar, since it reads only the letters of the code page of Windows.
  if (Result = '') and (Execute(ExpandConstant('{sys}\tar.exe'), '-xf {#WintunZip}', ExpandConstant('{tmp}')) <> 0) then
    Result := FmtMessage(CustomMessage('WintunFailed'), ['tar.exe', '{#WintunUrl}']);
end;

// Everything that can go wrong without a change comes before the first change, which ends the VPN.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not PathSame(WizardDirValue, ExpandConstant('{#Dir}')) then
    Result := FmtMessage(CustomMessage('FixedFolder'), [ExpandConstant('{#Dir}')])
  else if WintunNeeded then begin
    if WizardSilent and (ExpandConstant('{param:AcceptWintunLicense}') <> 'yes') then
      Result := CustomMessage('SilentLicense')
    else
      Result := GetWintun;
  end;
  if (Result <> '') or not FileExists(Installed('gpservice.exe')) then
    exit;
  LookForNewerService;
  if KeepsService then begin
    Log(Format('gpservice %s stays, since it is newer than {#ServiceVersion}', [NewerService]));
    exit;
  end;
  Stopped := True;
  ServiceManager('stop');
  if not ServiceEnded then
    Result := CustomMessage('ServiceStays');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep = ssInstall then
    Copying := True
  else if CurStep = ssPostInstall then begin
    Copied := True;
    if KeepsService and ServiceRuns then
      exit;
    WizardForm.StatusLabel.Caption := CustomMessage('ServiceStarts');
    Code := Service('install');
    ServiceFailed := Code <> 0;
    if ServiceFailed then
      SuppressibleMsgBox(FmtMessage(CustomMessage('ServiceFailed'), [IntToStr(Code), ExpandConstant('{log}')]),
        mbError, MB_OK, IDOK);
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if ServiceFailed then
    Result := ExitWithoutService;
end;

procedure DeinitializeSetup;
begin
  if Copied or not (Stopped or KeepsService) then
    exit;
  if Stopped then
    ServiceManager('start');
  if Copying then begin
    Log(CustomMessage('UpdateIncomplete'));
    // Not a box of Inno Setup: those close by themselves once Setup is ending.
    if not WizardSilent then
      MessageBox(0, CustomMessage('UpdateIncomplete'), SetupMessage(msgSetupAppTitle), MB_OK or MB_ICONERROR or MB_SETFOREGROUND);
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and not (CanReplace(ExpandConstant('{app}\gp-client.exe')) and
                        CanReplace(ExpandConstant('{app}\gp-client-sso.exe'))) do
    Result := SuppressibleMsgBox(CustomMessage('StillRuns'), mbError, MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

// What the app writes for its user, in the registry of `User`, and only where it names this program.
procedure Forget(const User: String);
var
  App, Command: String;
begin
  App := Lowercase('"' + ExpandConstant('{app}\gp-client.exe') + '"');
  if RegQueryStringValue(HKU, User + '\Software\Microsoft\Windows\CurrentVersion\Run', 'GP Client', Command) and
     (Pos(App, Lowercase(Command)) = 1) and
     RegDeleteValue(HKU, User + '\Software\Microsoft\Windows\CurrentVersion\Run', 'GP Client') then
    Log('No start at sign-in any more for ' + User);
  if RegQueryStringValue(HKU, User + '\Software\Classes\globalprotectcallback\shell\open\command', '', Command) and
     (Pos(App, Lowercase(Command)) = 1) and
     RegDeleteKeyIncludingSubkeys(HKU, User + '\Software\Classes\globalprotectcallback') then
    Log('No callback address any more for ' + User);
  if RegDeleteKeyIncludingSubkeys(HKU, User + '\Software\Classes\AppUserModelId\{#AppId}') then
    Log('No name for notifications any more for ' + User);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Users: TArrayOfString;
  Code, I: Integer;
begin
  if CurUninstallStep <> usUninstall then
    exit;
  if FileExists(ExpandConstant('{app}\gpservice.exe')) then begin
    // Before a file goes: without the program nothing could clean up any more.
    Code := Service('uninstall');
    if (Code <> 0) and (SuppressibleMsgBox(FmtMessage(CustomMessage('ServiceNotRemoved'), [IntToStr(Code)]),
        mbError, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDNO) then
      Abort;
    if not ServiceEnded then
      Log('The program of the service still runs, so its files stay behind');
  end;
  // The users who are signed in: Windows has no others at hand.
  if RegGetSubkeyNames(HKU, '', Users) then
    for I := 0 to GetArrayLength(Users) - 1 do
      if Pos('_Classes', Users[I]) = 0 then
#ifdef Test
        Forget(Users[I] + '\{#UninstallKey}\Test');
#else
        Forget(Users[I]);
#endif
end;
