Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "Sections.nsh"

!define NAME "MusicBee Remote Runner"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\mbrc-runner"

Name "${NAME} ${VERSION}"
OutFile "${OUTPUT}"
InstallDir "$PROGRAMFILES64\${NAME}"
RequestExecutionLevel admin
SetCompressor /SOLID lzma
VIProductVersion "${NUMERIC_VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "CompanyName" "MusicBee Remote"
VIAddVersionKey "LegalCopyright" "MusicBee Remote contributors"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${SOURCE}\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!define MUI_FINISHPAGE_RUN_TEXT "Open guided QUIC setup"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchSetup
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Open Tray settings"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION LaunchDesktop
!define MUI_PAGE_CUSTOMFUNCTION_SHOW FinishOptions
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function LaunchSetup
  Exec '"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NoExit -ExecutionPolicy Bypass -File "$INSTDIR\scripts\setup.ps1"'
FunctionEnd

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "This build requires 64-bit Windows." /SD IDOK
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Var Paused

Function ResumeWorkers
  ${If} $Paused == 1
    StrCpy $Paused 0
    nsExec::ExecToStack '"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\setup.ps1" -Maintenance Resume'
    Pop $0
    Pop $1
    ${If} $0 != 0
      MessageBox MB_ICONSTOP "Could not restart workers. Check the Builder and Broker scheduled tasks. $1" /SD IDOK
      SetErrorLevel 1
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onGUIEnd
  Call ResumeWorkers
FunctionEnd

Function RequestTrayExit
  IfSilent done
  IfFileExists "$INSTDIR\mbrc-tray.exe" 0 done
  FindWindow $0 "MBRCTrayWindow" "MusicBee Remote Runner Tray"
  StrCmp $0 0 done
  SendMessage $0 0x0010 0 0 /TIMEOUT=2000
  StrCpy $1 60
  wait_tray:
    Sleep 250
    IsWindow $0 running
    Sleep 500
    Return
  running:
    IntOp $1 $1 - 1
    IntCmp $1 0 done done wait_tray
  done:
FunctionEnd

!macro CheckWorker File
  IfFileExists "$INSTDIR\${File}" 0 next_${File}
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\${File}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
  ${If} $0 == -1
    Goto pauseWorkers
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p r0)'
  next_${File}:
!macroend

Function OfferPause
  IfSilent done
  !insertmacro CheckWorker "mbrc-runner.exe"
  !insertmacro CheckWorker "mbrc-broker.exe"
  !insertmacro CheckWorker "mbrc-builder.exe"
  Return
  pauseWorkers:
  MessageBox MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION "Pause the isolated Broker and Builder tasks for this upgrade? Setup checks for an idle worker and restarts the tasks afterwards." IDNO done
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File "${SOURCE}\scripts\setup.ps1"
  nsExec::ExecToStack '"$WINDIR\Sysnative\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\setup.ps1" -Maintenance Pause'
  Pop $0
  Pop $1
  ${If} $0 == 0
    StrCpy $Paused 1
  ${Else}
    MessageBox MB_ICONEXCLAMATION "Cannot pause workers. Check for an active job or a custom installation. $1"
  ${EndIf}
  done:
FunctionEnd

!macro CheckIdle File
  IfFileExists "$INSTDIR\${File}" 0 idle_${File}
  retry_${File}:
  System::Call 'kernel32::CreateFileW(w "$INSTDIR\${File}", i 0x40000000, i 0, p 0, i 3, i 0, p 0) p.r0'
  ${If} $0 == -1
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${File} is in use or cannot be updated. Exit MusicBee Remote Runner Tray and close the old desktop listener. Wait for builds to finish, then stop the MBRC-Runner-Broker and MBRC-Runner-Builder tasks. Restart them after setup." /SD IDCANCEL IDRETRY retry_${File}
    SetErrorLevel 32
    Abort
  ${EndIf}
  System::Call 'kernel32::CloseHandle(p r0)'
  idle_${File}:
!macroend

Section "Runner"
  SectionIn RO
  Call RequestTrayExit
  !insertmacro CheckIdle "mbrc-tray.exe"
  !insertmacro CheckIdle "mbrc-tray-agent.exe"
  Call OfferPause
  !insertmacro CheckIdle "mbrc-runner.exe"
  !insertmacro CheckIdle "mbrc-worker.exe"
  !insertmacro CheckIdle "mbrc-desktop.exe"
  !insertmacro CheckIdle "mbrc-builder.exe"
  !insertmacro CheckIdle "mbrc-broker.exe"
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "${SOURCE}\mbrc-runner.exe"
  File "${SOURCE}\mbrc-worker.exe"
  File "${SOURCE}\mbrc-desktop.exe"
  File "${SOURCE}\mbrc-builder.exe"
  File "${SOURCE}\mbrc-broker.exe"
  File "${SOURCE}\LICENSE"
  File "${SOURCE}\THIRD-PARTY-NOTICES.txt"
  File "${SOURCE}\README.md"
  SetOutPath "$INSTDIR\profiles"
  File "${SOURCE}\profiles\plugin.ps1"
  SetOutPath "$INSTDIR\scripts"
  File "${SOURCE}\scripts\setup.ps1"
  File "${SOURCE}\scripts\start-desktop.ps1"
  File "${SOURCE}\scripts\desktop-action.ps1"
  File "${SOURCE}\scripts\register-quic.ps1"
  Delete "$INSTDIR\scripts\new-test-tracks.ps1"
  File "${SOURCE}\scripts\install-plugin.ps1"
  File "${SOURCE}\scripts\initialize-roles.ps1"
  SetOutPath "$INSTDIR\docs"
  File "${SOURCE}\docs\setup.md"
  File "${SOURCE}\docs\worker.md"
  File "${SOURCE}\docs\roadmap.md"
  File "${SOURCE}\docs\release.md"
  File "${SOURCE}\docs\isolation.md"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  ReadRegStr $0 HKLM "${UNINSTALL}" "DisplayVersion"
  ${If} $0 != ""
  ${AndIf} $0 != "${VERSION}"
    FileOpen $1 "$INSTDIR\previous-version" w
    FileWrite $1 "$0"
    FileClose $1
  ${EndIf}
  WriteRegStr HKLM "${UNINSTALL}" "DisplayName" "${NAME}"
  WriteRegStr HKLM "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL}" "Publisher" "MusicBee Remote"
  WriteRegStr HKLM "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKLM "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKLM "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL}" "NoRepair" 1
  Call ResumeWorkers
SectionEnd

Section "Runner tray" Tray
  SetShellVarContext all
  SetOutPath "$INSTDIR"
  File "${SOURCE}\mbrc-tray.exe"
  File "${SOURCE}\mbrc-tray-agent.exe"
  SetOutPath "$INSTDIR\scripts"
  File "${SOURCE}\scripts\update-runner.ps1"
  File "${SOURCE}\scripts\tray-dialog.ps1"
  SetOutPath "$INSTDIR"
  Delete "$SMPROGRAMS\MBRC Desktop\MBRC Desktop.lnk"
  Delete "$SMPROGRAMS\MBRC Desktop\Desktop settings.lnk"
  Delete "$SMPROGRAMS\MBRC Desktop\Desktop diagnostics.lnk"
  Delete "$SMPROGRAMS\MBRC Desktop\Remove my desktop settings.lnk"
  RMDir "$SMPROGRAMS\MBRC Desktop"
  CreateDirectory "$SMPROGRAMS\MusicBee Remote Runner"
  CreateShortcut "$SMPROGRAMS\MusicBee Remote Runner\MusicBee Remote Runner Tray.lnk" "$INSTDIR\mbrc-tray.exe"
  CreateShortcut "$SMPROGRAMS\MusicBee Remote Runner\Tray settings.lnk" "$INSTDIR\mbrc-tray.exe" "--setup"
  CreateShortcut "$SMPROGRAMS\MusicBee Remote Runner\Tray diagnostics.lnk" "$INSTDIR\mbrc-tray.exe" "--diagnose"
  CreateShortcut "$SMPROGRAMS\MusicBee Remote Runner\Remove my tray settings.lnk" "$INSTDIR\mbrc-tray.exe" "--remove"
SectionEnd

Function FinishOptions
  ${IfNot} ${SectionIsSelected} ${Tray}
    ShowWindow $mui.FinishPage.ShowReadme ${SW_HIDE}
  ${EndIf}
FunctionEnd

Function LaunchDesktop
  ${If} ${SectionIsSelected} ${Tray}
    SetShellVarContext all
    Exec '"$WINDIR\explorer.exe" "$SMPROGRAMS\MusicBee Remote Runner\Tray settings.lnk"'
  ${EndIf}
FunctionEnd

Section "Uninstall"
  !insertmacro CheckIdle "mbrc-runner.exe"
  !insertmacro CheckIdle "mbrc-worker.exe"
  !insertmacro CheckIdle "mbrc-desktop.exe"
  !insertmacro CheckIdle "mbrc-builder.exe"
  !insertmacro CheckIdle "mbrc-broker.exe"
  !insertmacro CheckIdle "mbrc-tray.exe"
  !insertmacro CheckIdle "mbrc-tray-agent.exe"
  SetShellVarContext all
  IfFileExists "$INSTDIR\mbrc-tray.exe" 0 trayRemoved
  ClearErrors
  Delete "$INSTDIR\mbrc-tray.exe"
  IfErrors 0 trayRemoved
    MessageBox MB_ICONSTOP "Exit MusicBee Remote Runner Tray before uninstalling." /SD IDOK
    Abort
  trayRemoved:
  Delete "$SMPROGRAMS\MusicBee Remote Runner\MusicBee Remote Runner Tray.lnk"
  Delete "$SMPROGRAMS\MusicBee Remote Runner\Tray settings.lnk"
  Delete "$SMPROGRAMS\MusicBee Remote Runner\Tray diagnostics.lnk"
  Delete "$SMPROGRAMS\MusicBee Remote Runner\Remove my tray settings.lnk"
  RMDir "$SMPROGRAMS\MusicBee Remote Runner"
  Delete "$INSTDIR\mbrc-broker.exe"
  Delete "$INSTDIR\mbrc-builder.exe"
  Delete "$INSTDIR\mbrc-desktop.exe"
  Delete "$INSTDIR\mbrc-worker.exe"
  Delete "$INSTDIR\mbrc-tray-agent.exe"
  Delete "$INSTDIR\previous-version"
  Delete "$INSTDIR\scripts\update-runner.ps1"
  Delete "$INSTDIR\scripts\tray-dialog.ps1"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "MBRC Desktop"
  SetRegView 64
  ClearErrors
  Delete "$INSTDIR\mbrc-runner.exe"
  IfErrors 0 +3
    MessageBox MB_ICONSTOP "Stop the worker before uninstalling." /SD IDOK
    Abort
  Delete "$INSTDIR\profiles\plugin.ps1"
  Delete "$INSTDIR\scripts\setup.ps1"
  Delete "$INSTDIR\scripts\start-desktop.ps1"
  Delete "$INSTDIR\scripts\desktop-action.ps1"
  Delete "$INSTDIR\scripts\register-quic.ps1"
  Delete "$INSTDIR\scripts\new-test-tracks.ps1"
  Delete "$INSTDIR\scripts\install-plugin.ps1"
  Delete "$INSTDIR\scripts\initialize-roles.ps1"
  Delete "$INSTDIR\docs\setup.md"
  Delete "$INSTDIR\docs\worker.md"
  Delete "$INSTDIR\docs\roadmap.md"
  Delete "$INSTDIR\docs\release.md"
  Delete "$INSTDIR\docs\isolation.md"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR\profiles"
  RMDir "$INSTDIR\scripts"
  RMDir "$INSTDIR\docs"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINSTALL}"
SectionEnd
