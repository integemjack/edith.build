; 安装程序界面上的字。只写看得到的，别的照 Default.isl（英文）
[LangOptions]
LanguageName=简体中文
LanguageID=$0804
LanguageCodePage=936
DialogFontName=Microsoft YaHei UI
DialogFontSize=9
WelcomeFontName=Microsoft YaHei UI

[Messages]
SetupAppTitle=安装
SetupWindowTitle=安装 %1
UninstallAppTitle=卸载
UninstallAppFullTitle=卸载 %1
InformationTitle=说明
ConfirmTitle=确认
ErrorTitle=出错了

LastErrorMessage=%1。%n%n错误 %2：%3
SetupFileCorrupt=安装程序坏了，重新下载一份。
SetupFileCorruptOrWrongVer=安装程序坏了，重新下载一份。
SetupAlreadyRunning=安装程序已经开着了。
WindowsVersionNotSupported=这个程序用不了你的 Windows 版本。
WinVersionTooLowError=要 %1 %2 或者更新的。
OnlyOnTheseArchitectures=这个安装程序是给另一种处理器的：%n%n%1%n%n到下载页换一个。

ExitSetupTitle=不装了？
ExitSetupMessage=还没装完，现在退出就是没装。%n%n退出吗？
AboutSetupMenuItem=关于安装程序(&A)…
AboutSetupTitle=关于安装程序

ButtonBack=< 上一步(&B)
ButtonNext=下一步(&N) >
ButtonInstall=安装(&I)
ButtonOK=好
ButtonCancel=取消
ButtonYes=是(&Y)
ButtonYesToAll=全部是(&A)
ButtonNo=否(&N)
ButtonNoToAll=全部否(&O)
ButtonFinish=完成(&F)
ButtonBrowse=换一个(&B)…
ButtonWizardBrowse=换一个(&R)…
ButtonNewFolder=新建文件夹(&M)

ClickNext=点「下一步」继续，点「取消」退出。
BrowseDialogTitle=选一个文件夹
BrowseDialogLabel=在下面选一个文件夹，再点「好」。
NewFolderName=新文件夹

WelcomeLabel1=安装 [name]
WelcomeLabel2=要把 [name/ver] 装到这台电脑上。

WizardSelectDir=装在哪
SelectDirDesc=[name] 装在哪个文件夹里？
SelectDirLabel3=会装到下面这个文件夹里。
SelectDirBrowseLabel=要换地方就点「换一个」。
DiskSpaceGBLabel=要有 [gb] GB 空的地方。
DiskSpaceMBLabel=要有 [mb] MB 空的地方。
CannotInstallToNetworkDrive=装不到网络盘上。
CannotInstallToUNCPath=装不到网络路径上。
InvalidPath=要写完整的路径，带上盘符，比如：%n%nC:\EDITH
InvalidDrive=没有这个盘，或者进不去。换一个。
DiskSpaceWarningTitle=地方不够
DiskSpaceWarning=要 %1 KB，这个盘只剩 %2 KB。%n%n还是接着装吗？
DirNameTooLong=文件夹的名字或者路径太长了。
InvalidDirName=文件夹的名字不对。
BadDirName32=文件夹的名字里不能有这些：%n%n%1
DirExistsTitle=已经有这个文件夹了
DirExists=已经有这个文件夹了：%n%n%1%n%n还是装在里面吗？
DirDoesntExistTitle=没有这个文件夹
DirDoesntExist=没有这个文件夹：%n%n%1%n%n建一个吗？

WizardPreparing=准备安装
PreparingDesc=准备把 [name] 装到这台电脑上。
PreviousInstallNotCompleted=上次安装或者卸载别的程序还没弄完，要先重启电脑。%n%n重启以后再开这个安装程序。
CannotContinue=装不下去了，点「取消」退出。
ApplicationsFound=这些程序占着要换的文件，最好让安装程序替你关掉它们。
ApplicationsFound2=这些程序占着要换的文件，最好让安装程序替你关掉它们，装完再打开。
CloseApplications=替我关掉(&A)
DontCloseApplications=不关(&D)
ErrorCloseApplications=有的程序关不掉。先自己把它们关了，再接着装。

WizardInstalling=正在安装
InstallingLabel=正在把 [name] 装到这台电脑上。

FinishedHeadingLabel=[name] 装好了
FinishedLabelNoIcons=[name] 装好了。
FinishedLabel=[name] 装好了，开始菜单里就有。以后有新版本它自己会下好。
ClickFinish=点「完成」退出。
FinishedRestartLabel=要重启电脑才算装完 [name]。现在重启吗？
FinishedRestartMessage=要重启电脑才算装完 [name]。%n%n现在重启吗？
YesRadio=现在重启(&Y)
NoRadio=等会儿我自己重启(&N)

SetupAborted=没装成。%n%n先解决上面说的问题，再开一次安装程序。
AbortRetryIgnoreSelectAction=怎么办
AbortRetryIgnoreRetry=再试一次(&T)
AbortRetryIgnoreIgnore=不管它，接着装(&I)
AbortRetryIgnoreCancel=不装了
RetryCancelSelectAction=怎么办
RetryCancelRetry=再试一次(&T)
RetryCancelCancel=取消

StatusClosingApplications=正在关掉程序…
StatusCreateDirs=正在建文件夹…
StatusExtractFiles=正在放文件…
StatusCreateIcons=正在放图标…
StatusCreateRegistryEntries=正在写注册表…
StatusSavingUninstall=正在记下怎么卸载…
StatusRunProgram=快装完了…
StatusRollback=正在退回去…

ErrorCreatingDir=建不了文件夹「%1」
ErrorFunctionFailedWithMessage=%1 没成功；代码 %2。%n%3
ErrorExecutingProgram=跑不了：%n%1
FileAbortRetryIgnoreSkipNotRecommended=跳过这个文件（别这样）(&S)
FileAbortRetryIgnoreIgnoreNotRecommended=不管它，接着装（别这样）(&I)
ErrorReplacingExistingFile=换掉原来的文件时出错了：
ErrorCreatingTemp=在文件夹里建文件时出错了：
ErrorCopying=拷文件时出错了：

ConfirmUninstall=卸载 %1？%n%n会话、设置和智能体自己（用户文件夹里的 .edith）留着，再装还能接着用。
UninstallStatusLabel=正在卸载 %1。
UninstalledAll=%1 卸载好了。
UninstalledMost=%1 卸载好了。%n%n有几样没删掉，可以自己删。
UninstalledAndNeedsRestart=要重启电脑才算卸载完 %1。%n%n现在重启吗？
WizardUninstalling=卸载
StatusUninstalling=正在卸载 %1…
UninstallOpenError=打不开「%1」，卸载不了
UninstallDataCorrupted=「%1」坏了，卸载不了
ShutdownBlockReasonInstallingApp=正在安装 %1。
ShutdownBlockReasonUninstallingApp=正在卸载 %1。
