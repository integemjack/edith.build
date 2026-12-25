; Windows 安装程序（Inno Setup 6.7，GitHub 的 Windows 机器上带着）。tools/package.ps1 用它，手动：
;   iscc /DTag=v0.1.5 /DFrom=装着程序的目录 /DOut=放哪 /DName=文件名 /DArch=x64|x86|arm64 tools\setup.iss
; 只给自己装，不要管理员：装在 %LOCALAPPDATA%\Programs\EDITH，以后自动更新在那里原地换（src/update.rs）。
; 静默装：…-setup.exe /VERYSILENT [/DIR=目录]；静默卸载：unins000.exe /VERYSILENT

#define Version Copy(Tag, 2)
#if Arch == "x64"
  #define Allowed "x64compatible"
#elif Arch == "arm64"
  #define Allowed "arm64"
#else
  #define Allowed ""
#endif

[Setup]
; 换了就认不出以前装的；src/update.rs 里也写着
AppId=EDITH-Desktop
AppName=EDITH
AppVersion={#Version}
AppVerName=EDITH {#Version}
AppPublisher=Integem
AppPublisherURL=https://github.com/integemjack/edith.build
VersionInfoVersion={#Version}
UninstallDisplayName=EDITH
UninstallDisplayIcon={app}\edith-desktop.exe
ArchitecturesAllowed={#Allowed}
ArchitecturesInstallIn64BitMode={#Allowed}
MinVersion=10.0
PrivilegesRequired=lowest
DefaultDirName={autopf}\EDITH
; 只有一页：选好地方就装
DisableDirPage=no
DisableProgramGroupPage=yes
DisableReadyPage=yes
OutputDir={#Out}
OutputBaseFilename={#Name}
SetupIconFile=..\assets\icon.ico
WizardStyle=modern dynamic
WizardImageFile=..\assets\setup-side.png
WizardImageFileDynamicDark=..\assets\setup-side.png
WizardSmallImageFile=..\assets\setup-corner.png
WizardSmallImageFileDynamicDark=..\assets\setup-corner.png
Compression=lzma2/max
SolidCompression=yes

[Languages]
; 没写到的句子是英文（少见的出错提示）
Name: zh; MessagesFile: "compiler:Default.isl,setup.zh.isl"

[Files]
Source: "{#From}\*"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\EDITH"; Filename: "{app}\edith-desktop.exe"
Name: "{autodesktop}\EDITH"; Filename: "{app}\edith-desktop.exe"

[Run]
Filename: "{app}\edith-desktop.exe"; Description: "打开 EDITH"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; 自动更新换下来的。目录里用户自己放的不动
Type: files; Name: "{app}\edith-desktop.exe.old"
Type: files; Name: "{app}\edith.exe.old"
Type: files; Name: "{app}\edith.version.old"
Type: filesandordirs; Name: "{app}\.update-*"
Type: dirifempty; Name: "{app}"

[Code]
{ 开着的那个多半藏在任务栏右下角：请它自己退，草稿都存好。正在干的活在大脑那边，不受影响 }
procedure AskToQuit;
var
  Code: Integer;
begin
  if FileExists(ExpandConstant('{app}\edith-desktop.exe')) then
    Exec(ExpandConstant('{app}\edith-desktop.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

{ 点了就开始装，别写「下一步」 }
procedure CurPageChanged(Page: Integer);
begin
  if Page = wpSelectDir then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  AskToQuit;
  Result := '';
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then
    AskToQuit;
end;
