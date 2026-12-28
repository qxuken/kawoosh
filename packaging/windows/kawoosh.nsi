Unicode true
!ifdef LOCAL_BUILD
  SetCompress off
!else
  SetCompressor /SOLID lzma
!endif
RequestExecutionLevel user

!include "FileFunc.nsh"
!include "MUI2.nsh"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Kawoosh"

Name "Kawoosh"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Kawoosh"

!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Fresh
Var Managed

Function .onInit
  ; Keep two setup processes from competing for Kawoosh.new.
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\KawooshSetup") p .r0 ?e'
  Pop $1
  StrCmp $0 0 busy
  StrCmp $1 183 busy done
  busy:
    MessageBox MB_ICONEXCLAMATION|MB_OK "Kawoosh Setup is already running." /SD IDOK
    SetErrorLevel 1
    Abort
  done:
FunctionEnd

Section "Install"
  SetShellVarContext current
  InitPluginsDir
  ${GetParent} "$INSTDIR" $0
  ClearErrors
  CreateDirectory "$0"
  IfErrors failed
  GetTempFileName $Fresh "$0"
  IfErrors failed
  Delete "$Fresh"
  IfErrors failed
  SetOutPath "$Fresh"
  IfErrors failed
  File /r "${BUNDLE}\*"
  IfErrors failed
  SetOutPath "$PLUGINSDIR"
  CopyFiles /SILENT "$Fresh\kawoosh-update.exe" "$PLUGINSDIR"
  IfErrors failed
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/STAGE" $1
  StrCpy $2 "--stage"
  IfErrors manual
  ; An in-app update must keep a portable copy portable.
  ExecWait '"$PLUGINSDIR\kawoosh-update.exe" --managed "$INSTDIR"' $3
  IfErrors failed
  StrCmp $3 10 managed
  StrCmp $3 0 unpacked failed
  manual:
    StrCpy $2 "--install"
  managed:
    ClearErrors
    WriteUninstaller "$Fresh\Uninstall.exe"
    IfErrors failed
    FileOpen $4 "$Fresh\register-on-swap" w
    IfErrors failed
    FileClose $4
  unpacked:
    ClearErrors
  ExecWait '"$PLUGINSDIR\kawoosh-update.exe" $2 "$INSTDIR" "$Fresh" "${VERSION}"' $1
  IfErrors failed
  StrCmp $1 10 registered
  StrCmp $1 0 registered failed

  registered:
    StrCmp $2 "--stage" 0 shortcuts
    StrCmp $3 10 shortcuts done
  shortcuts:
    SetOutPath "$PROFILE"
    CreateShortCut "$SMPROGRAMS\Kawoosh.lnk" "$INSTDIR\kawoosh.exe"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Kawoosh"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "qxuken"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\kawoosh.exe,0"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
    ; The previous uninstaller may predate these registrations.
    ; A staged update publishes them only after :relaunch swaps it in.
    StrCmp $1 10 staged
    Delete "$INSTDIR\register-on-swap"
    ClearErrors
    ExecWait '"$PLUGINSDIR\kawoosh-update.exe" --register "$INSTDIR"' $0
    IfErrors registration_failed
    StrCmp $0 0 done registration_failed
  staged:
    DetailPrint "Update ready. Use :relaunch in the running Kawoosh to install it."
    IfSilent done
    MessageBox MB_ICONINFORMATION|MB_OK "Update ready. Use :relaunch in Kawoosh to install it."
    Goto done

  registration_failed:
    MessageBox MB_ICONSTOP|MB_OK "Kawoosh is installed, but could not register with Explorer." /SD IDOK
    SetErrorLevel 1
    Abort

  failed:
    SetOutPath "$TEMP"
    StrCmp $Fresh "" report
    RMDir /r "$Fresh"
  report:
    StrCpy $2 "Could not install Kawoosh. Check that the installation folder is writable and try again."
    FileOpen $3 "$PLUGINSDIR\install-error.txt" r
    IfErrors show
    FileRead $3 $2
    FileClose $3
  show:
    MessageBox MB_ICONSTOP|MB_OK "$2" /SD IDOK
    SetErrorLevel 1
    Abort
  done:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  ClearErrors
  CopyFiles /SILENT "$INSTDIR\kawoosh-update.exe" "$PLUGINSDIR"
  IfErrors busy
  IfFileExists "$INSTDIR\kawoosh.exe" 0 unregister
  ExecWait '"$PLUGINSDIR\kawoosh-update.exe" --running "$INSTDIR"' $0
  IfErrors busy
  StrCmp $0 0 0 busy
  unregister:
    ; Check identity while the directory still exists, including installs
    ; opened through a junction. Removing App Paths can change this answer.
    ExecWait '"$PLUGINSDIR\kawoosh-update.exe" --managed "$INSTDIR"' $Managed
    IfErrors unregister_failed
    StrCmp $Managed 10 unregister_shell
    StrCmp $Managed 0 0 unregister_failed
  unregister_shell:
  ExecWait '"$PLUGINSDIR\kawoosh-update.exe" --unregister "$INSTDIR"' $0
  IfErrors unregister_failed
  StrCmp $0 0 remove
  unregister_failed:
    MessageBox MB_ICONSTOP|MB_OK "Could not remove Kawoosh's Explorer registration." /SD IDOK
    SetErrorLevel 1
    Abort
  busy:
    MessageBox MB_ICONEXCLAMATION|MB_OK "Quit Kawoosh before uninstalling it." /SD IDOK
    SetErrorLevel 1
    Abort

  remove:
    Delete "$INSTDIR\kawoosh.exe"
    Delete "$INSTDIR\kawoosh.com"
    Delete "$INSTDIR\kawoosh-edit.exe"
    Delete "$INSTDIR\kawoosh-update.exe"
    Delete "$INSTDIR\install-error.txt"
    Delete "$INSTDIR\register-on-swap"
    Delete "$INSTDIR\conpty.dll"
    Delete "$INSTDIR\OpenConsole.exe"
    Delete "$INSTDIR\kawoosh.lib"
    Delete "$INSTDIR\Uninstall.exe"
    RMDir /r "$INSTDIR\fonts"
    RMDir /r "$INSTDIR\include"
    RMDir "$INSTDIR"
    IfFileExists "$INSTDIR.new\ready" 0 shortcuts
    IfFileExists "$INSTDIR.new\kawoosh-update.exe" 0 shortcuts
    RMDir /r "$INSTDIR.new"
  shortcuts:
    StrCmp $Managed 10 0 done
    Delete "$SMPROGRAMS\Kawoosh.lnk"
    DeleteRegKey HKCU "${UNINSTALL_KEY}"
  done:
SectionEnd
