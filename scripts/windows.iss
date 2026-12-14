#define DisplayVersion "V" + Copy(ReleaseVersion, 1, Pos("-", ReleaseVersion + "-") - 1)
#ifndef BinDir
#define BinDir "..\target\release"
#endif
#ifndef TargetArch
#define TargetArch "x64"
#endif
[Setup]
AppId={{3C0D946E-A413-48A4-884E-6D68D080FA68}
AppName=MyNote
AppVersion={#ReleaseVersion}
AppVerName=MyNote {#DisplayVersion}
AppPublisher=MyNote
VersionInfoVersion={#FileVersion}
VersionInfoProductVersion={#FileVersion}
VersionInfoProductTextVersion={#ReleaseVersion}
VersionInfoDescription=MyNote 安装向导
DefaultDirName={localappdata}\Programs\MyNote
DefaultGroupName=MyNote
PrivilegesRequired=lowest
#if TargetArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
DisableWelcomePage=no
DisableDirPage=auto
DisableProgramGroupPage=yes
DisableReadyPage=no
DisableFinishedPage=no
WizardStyle=modern dynamic
SetupIconFile=..\target\installer-tools\MyNote.ico
UninstallDisplayIcon={app}\mynote.exe
UninstallDisplayName=MyNote
OutputDir=..\dist
OutputBaseFilename=MyNote-{#ReleaseVersion}-windows-{#TargetArch}-Setup
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
AllowNoIcons=yes
RestartApplications=no

[Languages]
Name: "zhcn"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Messages]
WelcomeLabel1=欢迎安装 MyNote
WelcomeLabel2=即将为当前用户安装 MyNote {#DisplayVersion}。%n%n安装前，请保存笔记并从系统托盘退出旧版 MyNote，关闭正在使用 MyNote MCP 的工具。%n%n程序与笔记分开存放。升级或卸载会保留笔记和个人设置。
FinishedLabel=MyNote 已安装完成。%n%n你可以从开始菜单打开 MyNote。无需登录即可使用本地笔记。登录账号后自动同步云端笔记。

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#BinDir}\mynote.exe"; DestDir: "{app}"
Source: "{#BinDir}\mynote-mcp.exe"; DestDir: "{app}"
Source: "..\docs\SECURITY.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\API_AND_MCP.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\SYNC_PROTOCOL.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\CLOUD_DEPLOYMENT.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\VALIDATION.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\UPDATES.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\docs\V0.4.0.md"; DestDir: "{app}\docs"; Flags: ignoreversion

[Icons]
Name: "{group}\MyNote"; Filename: "{app}\mynote.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\MyNote"; Filename: "{app}\mynote.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\mynote.exe"; Description: "{cm:LaunchProgram,MyNote}"; Flags: nowait postinstall skipifsilent

Filename: "{app}\mynote.exe"; Description: "重新启动 MyNote"; Flags: nowait runasoriginaluser; Check: ShouldRestartMyNote

[Code]
function ShouldRestartMyNote: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:MYNOTERESTART|0}') = '1');
end;

function InitializeSetup: Boolean;
begin
  if ExpandConstant('{param:MYNOTEUPDATE|0}') = '1' then Sleep(1500);
  Result := True;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Installed, Candidate: Int64;
  PreviousDir: String;
begin
  Result := '';
  if not StrToVersion('{#FileVersion}', Candidate) then begin
    Result := '安装包版本号无效。';
    exit;
  end;
  if not RegQueryStringValue(HKCU,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{3C0D946E-A413-48A4-884E-6D68D080FA68}_is1',
    'InstallLocation', PreviousDir) then
    PreviousDir := WizardDirValue;
  if (GetPackedVersion(AddBackslash(PreviousDir) + 'mynote.exe', Installed) and
     (ComparePackedVersion(Installed, Candidate) > 0)) or
     (GetPackedVersion(AddBackslash(WizardDirValue) + 'mynote.exe', Installed) and
     (ComparePackedVersion(Installed, Candidate) > 0)) then
    Result := '已安装更新版本的 MyNote，无法直接降级。请使用相同或更高版本的安装包。';
end;
