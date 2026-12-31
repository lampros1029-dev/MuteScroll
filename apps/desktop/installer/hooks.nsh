; MuteScroll Desktop installer hooks (lane L7 `package`, ULTRAPLAN 7.2).
;
; installer.nsi includes this file right after the NSIS headers and before its
; own defines and variables. So the Functions below may only use what is
; defined above them (no $UpdateMode, $PassiveMode, ${PRODUCTNAME}, ...).
; The NSIS_HOOK_* macros are expanded later, inside the template's sections,
; where everything is defined.
;
; No PowerShell: running processes end through the Windows Restart Manager,
; assistant entries are removed by the bridge (`--unregister-assistants`).

!define MSD_INSTALL_DIRNAME "MuteScrollDesktop"
!define MSD_DATA_DIRNAME "MuteScrollDesktop"
!define MSD_REGKEY "Software\MuteScroll\Desktop"
!define MSD_REGROOT_KEY "Software\MuteScroll"
!define MSD_DATA_MARKER ".mutescroll-desktop-data"
!define MSD_BRIDGE_EXE "mutescroll-desktop-mcp.exe"
!define MSD_RUNTIME_EXE "llama-server.exe"
!define MSD_MIN_FREE_MB 300
!define MSD_UNREGISTER_TIMEOUT_MS 20000
!define MSD_QUIT_TIMEOUT_MS 10000
!define MSD_QUIT_ARGS "--quit-running"
!define MSD_RUNONCE_KEY "Software\Microsoft\Windows\CurrentVersion\RunOnce"
!define MSD_ART "${TAURIDIR}\..\installer\art"
!define /ifndef ERROR_MORE_DATA 234

Var MsdDataRoot   ; libraries, catalog, components, logs and bin
Var MsdModelsRoot ; models folder when the user moved it, else empty
Var MsdEarlierDataRoot   ; both as they were when this installer started
Var MsdEarlierModelsRoot
Var MsdDataSize   ; for example "1.3 GB", shown next to the data checkbox
Var MsdRmSession  ; Restart Manager session handle
Var MsdDpi        ; DPI of the installer window
Var MsdQuitArgs   ; set before MsdCloseImage: arguments that ask the image to quit by itself

; ---------------------------------------------------------------------------
; Shared functions, defined once for the installer and once for the uninstaller
; ---------------------------------------------------------------------------

!macro MSD_SHARED_FUNCTIONS UN
  ; Ends every process whose image is the file on top of the stack.
  ; The Restart Manager asks it to close first and terminates it after that.
  Function ${UN}MsdEndImage
    Push ""
    Call ${UN}MsdCloseImage
  FunctionEnd

  ; Pushes 1 when a process runs from the image on top of the stack, else 0.
  ; A fresh Restart Manager session each time, so a process that exited is
  ; never reported from an earlier session's list.
  Function ${UN}MsdImageRunning
    Exch $R9
    Push $0
    Push $1
    Push $2
    Push $3
    StrCpy $R8 0
    !insertmacro RestartManager_StartSession $MsdRmSession
    ${If} $MsdRmSession != ""
      !insertmacro RestartManager_RegisterFile $MsdRmSession "$R9"
      ${If} $0 = 0
        ; $3 receives the reboot reasons, so it is not a counter here
        System::Call 'RSTRTMGR::RmGetList(p $MsdRmSession, *i .r1, *i .r2, p 0, *i .r3) i .r0'
        ${If} $0 = ${ERROR_MORE_DATA}
          StrCpy $R8 1
        ${EndIf}
      ${EndIf}
      !insertmacro RestartManager_EndSession $MsdRmSession
    ${EndIf}
    Pop $3
    Pop $2
    Pop $1
    Pop $0
    StrCpy $R9 $R8
    Exch $R9
  FunctionEnd

  ; Stack: path, then a prompt on top ("" = no prompt). When a process runs from
  ; the path and the installer shows its UI (not /S, not /P), the prompt asks
  ; first; Cancel aborts. Used for the app instead of the template's
  ; CheckIfAppIsRunning macro, which may be inserted once per section only.
  ; When $MsdQuitArgs is set (the app: --quit-running), the running copy is asked
  ; to quit by itself first, so it stops its runtime servers and closes its
  ; databases (7.2); the Restart Manager ends whatever still runs after 10 s.
  ; The image is only started with those arguments while a copy of it runs, so
  ; the single-instance plugin hands them to that copy and the new one exits.
  Function ${UN}MsdCloseImage
    Exch $R8 ; prompt
    Exch
    Exch $R9 ; path
    Push $0
    Push $1
    Push $2
    Push $3
    Push $R6
    Push $R7
    ${If} ${FileExists} "$R9"
      Push $R8
      Push "$R9"
      Call ${UN}MsdImageRunning
      Pop $R6 ; 1 = running
      Pop $R8
      ${If} $R6 = 1
        StrCpy $R7 "close"
        ${If} $R8 != ""
        ${AndIfNot} ${Silent}
          ${${UN}GetParameters} $1
          ClearErrors
          ${GetOptions} $1 "/P" $2
          ${If} ${Errors}
            MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "$R8" IDOK +2
            StrCpy $R7 "cancel"
          ${EndIf}
        ${EndIf}
        ${If} $R7 == "cancel"
          Abort "$R8"
        ${EndIf}
        ${If} $MsdQuitArgs != ""
          DetailPrint "Asking $R9 to quit"
          nsExec::Exec /TIMEOUT=${MSD_QUIT_TIMEOUT_MS} '"$R9" $MsdQuitArgs'
          Pop $1
          StrCpy $R7 0 ; milliseconds waited
          ${Do}
            Sleep 500
            IntOp $R7 $R7 + 500
            Push $R8
            Push "$R9"
            Call ${UN}MsdImageRunning
            Pop $R6
            Pop $R8
            ${If} $R6 <> 1
              ${ExitDo}
            ${EndIf}
          ${LoopUntil} $R7 >= ${MSD_QUIT_TIMEOUT_MS}
          ${If} $R6 <> 1
            DetailPrint "$R9 quit by itself after $R7 ms"
          ${EndIf}
        ${EndIf}
        ${If} $R6 = 1
          DetailPrint "Closing $R9"
          !insertmacro RestartManager_StartSession $MsdRmSession
          ${If} $MsdRmSession != ""
            !insertmacro RestartManager_RegisterFile $MsdRmSession "$R9"
            ${If} $0 = 0
              System::Call 'RSTRTMGR::RmShutdown(p $MsdRmSession, i ${RmForceShutdown}, p 0) i .r0'
              ${If} $0 <> 0
                DetailPrint "Could not close $R9 (error $0)"
              ${EndIf}
            ${EndIf}
            !insertmacro RestartManager_EndSession $MsdRmSession
          ${EndIf}
        ${EndIf}
      ${EndIf}
    ${EndIf}
    Pop $R7
    Pop $R6
    Pop $3
    Pop $2
    Pop $1
    Pop $0
    Pop $R9
    Pop $R8
  FunctionEnd

  ; Ends llama-server.exe in every runtime\llama-<tag> folder under the folder
  ; on top of the stack (7.2: runtime folders are versioned).
  Function ${UN}MsdEndRuntimesIn
    Exch $R8
    Push $R7
    Push $R6
    ClearErrors
    FindFirst $R7 $R6 "$R8\*"
    ${DoUntil} ${Errors}
      ${If} $R6 != "."
      ${AndIf} $R6 != ".."
      ${AndIf} ${FileExists} "$R8\$R6\${MSD_RUNTIME_EXE}"
        Push "$R8\$R6\${MSD_RUNTIME_EXE}"
        Call ${UN}MsdEndImage
      ${EndIf}
      ClearErrors
      FindNext $R7 $R6
    ${Loop}
    FindClose $R7
    Pop $R6
    Pop $R7
    Pop $R8
  FunctionEnd

  ; Swaps the MUI header bitmap for the one drawn for this DPI, so it stays
  ; sharp at 150% and 200% (6.10). MUI loads $PLUGINSDIR\modern-header.bmp.
  Function ${UN}MsdGuiInit
    Push $0
    System::Call "user32::GetDpiForWindow(p $HWNDPARENT) i .r0"
    StrCpy $MsdDpi $0
    ${If} $MsdDpi >= 168
      File "/oname=$PLUGINSDIR\modern-header.bmp" "${MSD_ART}\header-200.bmp"
      SetBrandingImage /IMGID=1046 /RESIZETOFIT "$PLUGINSDIR\modern-header.bmp"
    ${ElseIf} $MsdDpi >= 132
      File "/oname=$PLUGINSDIR\modern-header.bmp" "${MSD_ART}\header-150.bmp"
      SetBrandingImage /IMGID=1046 /RESIZETOFIT "$PLUGINSDIR\modern-header.bmp"
    ${EndIf}
    !if "${UN}" == ""
      ; The finish page loads its sidebar from $PLUGINSDIR\modern-wizard.bmp when it is shown
      ${If} $MsdDpi >= 168
        File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${MSD_ART}\sidebar-200.bmp"
      ${ElseIf} $MsdDpi >= 132
        File "/oname=$PLUGINSDIR\modern-wizard.bmp" "${MSD_ART}\sidebar-150.bmp"
      ${EndIf}
    !endif
    Pop $0
  FunctionEnd

  ; In: a folder. Out: the same folder, or "" when it holds no data of ours. A folder on
  ; a drive that is not connected right now counts as ours: the app checks the marker
  ; itself before it uses the folder.
  Function ${UN}MsdFolderToRemember
    Exch $0
    Push $1
    ${If} $0 != ""
    ${AndIfNot} ${FileExists} "$0\${MSD_DATA_MARKER}"
      StrCpy $1 $0 3 ; "E:\"
      ${If} ${FileExists} "$1*.*"
        StrCpy $0 ""
      ${EndIf}
    ${EndIf}
    Pop $1
    Exch $0
  FunctionEnd
!macroend

!insertmacro MSD_SHARED_FUNCTIONS ""
!insertmacro MSD_SHARED_FUNCTIONS "un."

; Tells installer.nsi to register MsdGuiInit as the MUI GUI init function
!macro MSD_HOOK_GUIINIT
!macroend

; ---------------------------------------------------------------------------
; Installer functions
; ---------------------------------------------------------------------------

; 7.2 .onInit: 64-bit Windows only; warn when the installer runs elevated,
; because a per-user install would land in the administrator's profile.
Function MsdOnInit
  Push $0
  Push $R0
  Push $R1
  ; Before the page that offers "uninstall first": the uninstaller of 0.1.0 forgets both.
  ReadRegStr $MsdEarlierDataRoot HKCU "${MSD_REGKEY}" "DataRoot"
  ReadRegStr $MsdEarlierModelsRoot HKCU "${MSD_REGKEY}" "ModelsRoot"
  ${IfNot} ${RunningX64}
  ${AndIfNot} ${IsNativeARM64}
    IfSilent +2
      MessageBox MB_ICONSTOP|MB_OK "$(msdNeeds64Bit)"
    SetErrorLevel 1
    Quit
  ${EndIf}

  ; While this installer runs, an assistant's bridge must not start the app again
  ; (the app would hold files the installer replaces). The mutex lives until the
  ; installer exits; msd-bridge checks it before it starts the app (win.rs SETUP_MUTEX).
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\MuteScrollDesktopSetup") p .r0'

  IfSilent msd_oninit_done
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "/MSDUNELEVATED" $R1
  ${IfNot} ${Errors}
    Goto msd_oninit_done ; already relaunched once, never loop
  ${EndIf}
  System::Call 'shell32::IsUserAnAdmin() i .r0'
  ${If} $0 <> 0
    MessageBox MB_ICONEXCLAMATION|MB_YESNO "$(msdElevated)" IDNO msd_oninit_done
    nsis_tauri_utils::RunAsUser "$EXEPATH" "$R0 /MSDUNELEVATED"
    Quit
  ${EndIf}

  msd_oninit_done:
  Pop $R1
  Pop $R0
  Pop $0
FunctionEnd

; Data root for a new install: MSD_DATA_ROOT (dev and test runs, the same
; variable the app reads), then the folder a previous install recorded, then
; %LOCALAPPDATA%\MuteScrollDesktop. A folder that an uninstall on the way here
; forgot counts unless its data is gone (the user may have deleted it there).
Function MsdResolveDataRootForInstall
  ReadEnvStr $MsdDataRoot "MSD_DATA_ROOT"
  ${If} $MsdDataRoot == ""
    ReadRegStr $MsdDataRoot HKCU "${MSD_REGKEY}" "DataRoot"
  ${EndIf}
  ${If} $MsdDataRoot == ""
    Push $MsdEarlierDataRoot
    Call MsdFolderToRemember
    Pop $MsdDataRoot
  ${EndIf}
  ReadRegStr $MsdModelsRoot HKCU "${MSD_REGKEY}" "ModelsRoot"
  ${If} $MsdModelsRoot == ""
    Push $MsdEarlierModelsRoot
    Call MsdFolderToRemember
    Pop $MsdModelsRoot
    ${If} $MsdModelsRoot != ""
      WriteRegStr HKCU "${MSD_REGKEY}" "ModelsRoot" "$MsdModelsRoot"
    ${EndIf}
  ${EndIf}
  ${If} $MsdDataRoot == ""
    StrCpy $MsdDataRoot "$LOCALAPPDATA\${MSD_DATA_DIRNAME}"
  ${EndIf}
FunctionEnd

; ---------------------------------------------------------------------------
; Uninstaller functions
; ---------------------------------------------------------------------------

; Data root for the uninstaller: what the installer recorded first.
Function un.MsdResolveDataRoot
  ReadRegStr $MsdDataRoot HKCU "${MSD_REGKEY}" "DataRoot"
  ${If} $MsdDataRoot == ""
    ReadEnvStr $MsdDataRoot "MSD_DATA_ROOT"
  ${EndIf}
  ${If} $MsdDataRoot == ""
    StrCpy $MsdDataRoot "$LOCALAPPDATA\${MSD_DATA_DIRNAME}"
  ${EndIf}
  ; Written by the app when the user moves the models folder (Settings)
  ReadRegStr $MsdModelsRoot HKCU "${MSD_REGKEY}" "ModelsRoot"
FunctionEnd

; Size of the data that "Also delete my libraries and downloaded models" removes.
Function un.MsdOnInit
  Push $0
  Push $1
  Push $2
  Push $3
  ; Same mutex as the installer: a held bridge does not restart the app mid-uninstall.
  System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\MuteScrollDesktopSetup") p .r0'
  Call un.MsdResolveDataRoot
  StrCpy $3 0
  IfSilent msd_un_oninit_done
  ${If} ${FileExists} "$MsdDataRoot\${MSD_DATA_MARKER}"
    ${un.GetSize} "$MsdDataRoot" "/S=0M" $0 $1 $2
    ${IfNot} ${Errors}
      IntOp $3 $3 + $0
    ${EndIf}
  ${EndIf}
  ${If} $MsdModelsRoot != ""
  ${AndIf} ${FileExists} "$MsdModelsRoot\${MSD_DATA_MARKER}"
    StrLen $1 "$MsdDataRoot\"
    StrCpy $0 "$MsdModelsRoot" $1
    ${If} $0 != "$MsdDataRoot\" ; the moved folder is not inside the data root
      ${un.GetSize} "$MsdModelsRoot" "/S=0M" $0 $1 $2
      ${IfNot} ${Errors}
        IntOp $3 $3 + $0
      ${EndIf}
    ${EndIf}
  ${EndIf}
  msd_un_oninit_done:
  ${If} $3 >= 1024
    IntOp $0 $3 / 1024
    IntOp $1 $3 % 1024
    IntOp $1 $1 * 10
    IntOp $1 $1 / 1024
    StrCpy $MsdDataSize "$0$(msdDecimalSep)$1 GB"
  ${Else}
    StrCpy $MsdDataSize "$3 MB"
  ${EndIf}
  ClearErrors
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

; Removes only our assistant entries, through the bridge's journal and backups
; (lane L4). The bridge in the install folder is preferred, then DATA_ROOT\bin.
Function un.MsdUnregisterAssistants
  Push $R0
  Push $R1
  StrCpy $R0 ""
  ${If} ${FileExists} "$INSTDIR\${MSD_BRIDGE_EXE}"
    StrCpy $R0 "$INSTDIR\${MSD_BRIDGE_EXE}"
  ${ElseIf} ${FileExists} "$MsdDataRoot\bin\${MSD_BRIDGE_EXE}"
    StrCpy $R0 "$MsdDataRoot\bin\${MSD_BRIDGE_EXE}"
  ${EndIf}
  ${If} $R0 != ""
    DetailPrint "$(msdUnregisterAssistants)"
    nsExec::ExecToLog /TIMEOUT=${MSD_UNREGISTER_TIMEOUT_MS} '"$R0" --unregister-assistants'
    Pop $R1
    DetailPrint "--unregister-assistants: $R1"
  ${EndIf}
  Pop $R1
  Pop $R0
FunctionEnd

; Deletes the bridge copy in DATA_ROOT\bin. A running assistant may still hold
; it: then it is renamed and deleted at the next sign-in (HKCU RunOnce, no admin).
Function un.MsdRemoveBridgeCopy
  Push $R0
  StrCpy $R0 "$MsdDataRoot\bin\${MSD_BRIDGE_EXE}"
  ${If} ${FileExists} "$R0"
    Delete "$R0"
    ${If} ${FileExists} "$R0"
      Delete "$R0.delete"
      Rename "$R0" "$R0.delete"
      ${If} ${FileExists} "$R0.delete"
        WriteRegStr HKCU "${MSD_RUNONCE_KEY}" "MuteScrollDesktopBridgeCleanup" '"$SYSDIR\cmd.exe" /d /c del /f /q "$R0.delete" & rmdir "$MsdDataRoot\bin"'
      ${EndIf}
    ${EndIf}
  ${EndIf}
  RMDir /r "$MsdDataRoot\bin\old" ; earlier copies from bridge rename-swaps (5.2)
  RMDir "$MsdDataRoot\bin"
  Pop $R0
FunctionEnd

; Deletes the folder on top of the stack, but only when it holds the marker
; file and is not a drive root or a Windows profile folder. So a folder the user
; picked for models, such as D:\, is never wiped.
Function un.MsdDeleteMarkedFolder
  Exch $R9
  Push $R8
  ${If} $R9 == ""
    Goto msd_delete_done
  ${EndIf}
  ${IfNot} ${FileExists} "$R9\${MSD_DATA_MARKER}"
    DetailPrint "Kept $R9 (no ${MSD_DATA_MARKER})"
    Goto msd_delete_done
  ${EndIf}
  ${un.GetRoot} "$R9" $R8
  ${If} $R9 == $R8
  ${OrIf} $R9 == "$R8\"
  ${OrIf} $R9 == $PROFILE
  ${OrIf} $R9 == $LOCALAPPDATA
  ${OrIf} $R9 == $APPDATA
  ${OrIf} $R9 == $DOCUMENTS
  ${OrIf} $R9 == $DESKTOP
  ${OrIf} $R9 == $WINDIR
    DetailPrint "Kept $R9 (protected folder)"
    Goto msd_delete_done
  ${EndIf}
  DetailPrint "Deleting $R9"
  RMDir /r "$R9"
  msd_delete_done:
  Pop $R8
  Pop $R9
FunctionEnd

; ---------------------------------------------------------------------------
; Tauri hooks
; ---------------------------------------------------------------------------

!macro NSIS_HOOK_PREINSTALL
  ; At least 300 MB free on the install drive
  ${GetRoot} "$INSTDIR" $R0
  ClearErrors
  ${DriveSpace} "$R0\" "/D=F /S=M" $R1
  ${IfNot} ${Errors}
  ${AndIf} $R1 < ${MSD_MIN_FREE_MB}
    IfSilent +2
      MessageBox MB_ICONSTOP|MB_OK "$(msdDiskFull)"
    !insertmacro WriteErrorToConsole "$(msdDiskFull)$\n"
    SetErrorLevel 1
    Abort "$(msdDiskFull)"
  ${EndIf}

  ; The app first (asks in the UI, closes it in silent and passive mode), then
  ; the runtime servers and the bridge copy that run from the install folder.
  ; The bridge in DATA_ROOT\bin is never ended here: assistants may hold it.
  StrCpy $MsdQuitArgs "${MSD_QUIT_ARGS}"
  Push "$INSTDIR\${MAINBINARYNAME}.exe"
  Push "$(msdAppRunning)"
  Call MsdCloseImage
  StrCpy $MsdQuitArgs ""
  Push "$INSTDIR\runtime"
  Call MsdEndRuntimesIn
  Push "$INSTDIR\${MSD_BRIDGE_EXE}"
  Call MsdEndImage
!macroend

; MSD_SAFEMODE_* are in installer/lang/<language>.nsh
!macro MSD_DELETE_SAFEMODE_SHORTCUTS
  Delete "$SMPROGRAMS\${MSD_SAFEMODE_EN}.lnk"
  Delete "$SMPROGRAMS\${MSD_SAFEMODE_EL}.lnk"
  Delete "$SMPROGRAMS\${MSD_SAFEMODE_ES}.lnk"
  Delete "$SMPROGRAMS\${MSD_SAFEMODE_DE}.lnk"
  Delete "$SMPROGRAMS\${MSD_SAFEMODE_FR}.lnk"
  Delete "$SMPROGRAMS\${MSD_SAFEMODE_PT}.lnk"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Call MsdResolveDataRootForInstall
  CreateDirectory "$MsdDataRoot"
  ${IfNot} ${FileExists} "$MsdDataRoot\${MSD_DATA_MARKER}"
    ClearErrors
    FileOpen $R0 "$MsdDataRoot\${MSD_DATA_MARKER}" w
    ${IfNot} ${Errors}
      FileWrite $R0 "MuteScroll Desktop data folder. The uninstaller deletes a folder only when it holds this file.$\r$\n"
      FileClose $R0
    ${EndIf}
  ${EndIf}

  WriteRegStr HKCU "${MSD_REGKEY}" "InstallPath" "$INSTDIR"
  WriteRegStr HKCU "${MSD_REGKEY}" "DataRoot" "$MsdDataRoot"
  WriteRegStr HKCU "${MSD_REGKEY}" "Version" "${VERSION}"
  ; The uninstaller reads the language from here (MUI_UNGETLANGUAGE). Without it, an installer
  ; with several languages and no selector makes the uninstaller ask "Please select a language".
  WriteRegStr HKCU "${MANUPRODUCTKEY}" "Installer Language" $LANGUAGE

  ; The bridge goes to DATA_ROOT\bin only when absent; the app swaps in newer
  ; copies by rename (5.2), so assistants keep a stable path across updates.
  ${If} ${FileExists} "$INSTDIR\${MSD_BRIDGE_EXE}"
  ${AndIfNot} ${FileExists} "$MsdDataRoot\bin\${MSD_BRIDGE_EXE}"
    CreateDirectory "$MsdDataRoot\bin"
    CopyFiles /SILENT "$INSTDIR\${MSD_BRIDGE_EXE}" "$MsdDataRoot\bin"
  ${EndIf}

  ; Start menu shortcut for safe mode (7.7)
  ${If} $NoShortcutMode <> 1
  ${AndIf} $UpdateMode <> 1
    ; An update in another language would leave the old name next to the new one.
    !insertmacro MSD_DELETE_SAFEMODE_SHORTCUTS
    CreateShortcut "$SMPROGRAMS\$(msdSafeModeShortcut).lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "--safe-mode" "$INSTDIR\${MAINBINARYNAME}.exe" 0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  StrCpy $MsdQuitArgs "${MSD_QUIT_ARGS}"
  Push "$INSTDIR\${MAINBINARYNAME}.exe"
  Push "$(msdAppRunning)"
  Call un.MsdCloseImage
  StrCpy $MsdQuitArgs ""
  Push "$INSTDIR\runtime"
  Call un.MsdEndRuntimesIn
  Push "$MsdDataRoot\components\runtime"
  Call un.MsdEndRuntimesIn
  ${If} $MsdModelsRoot != ""
    Push "$MsdModelsRoot\runtime"
    Call un.MsdEndRuntimesIn
  ${EndIf}
  ${If} $UpdateMode <> 1
    Call un.MsdUnregisterAssistants
    Push "$MsdDataRoot\bin\${MSD_BRIDGE_EXE}"
    Call un.MsdEndImage
  ${EndIf}
  Push "$INSTDIR\${MSD_BRIDGE_EXE}"
  Call un.MsdEndImage
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    !insertmacro MSD_DELETE_SAFEMODE_SHORTCUTS
    Call un.MsdRemoveBridgeCopy
    ; WebView2 cache only; the data checkbox below also removes the rest
    RMDir /r "$LOCALAPPDATA\${BUNDLEID}\EBWebView"
    RMDir "$LOCALAPPDATA\${BUNDLEID}"
    ${If} $DeleteAppDataCheckboxState = 1
      Push $MsdModelsRoot
      Call un.MsdDeleteMarkedFolder
      Push $MsdDataRoot
      Call un.MsdDeleteMarkedFolder
    ${EndIf}
    ; The data stays: a reinstall must find the folder the user moved it to, or the app would
    ; open an empty library next to the full one. Nothing is kept for the usual folder.
    ${If} $DeleteAppDataCheckboxState = 1
    ${OrIf} $MsdDataRoot == "$LOCALAPPDATA\${MSD_DATA_DIRNAME}"
      StrCpy $MsdDataRoot ""
    ${EndIf}
    ${If} $DeleteAppDataCheckboxState = 1
      StrCpy $MsdModelsRoot ""
    ${EndIf}
    Push $MsdDataRoot
    Call un.MsdFolderToRemember
    Pop $MsdDataRoot
    Push $MsdModelsRoot
    Call un.MsdFolderToRemember
    Pop $MsdModelsRoot
    DeleteRegKey HKCU "${MSD_REGKEY}"
    ${If} $MsdDataRoot != ""
      WriteRegStr HKCU "${MSD_REGKEY}" "DataRoot" "$MsdDataRoot"
    ${EndIf}
    ${If} $MsdModelsRoot != ""
      WriteRegStr HKCU "${MSD_REGKEY}" "ModelsRoot" "$MsdModelsRoot"
    ${EndIf}
    ; The template keeps Software\MuteScroll\MuteScroll Desktop (install folder, language)
    ; unless app data is deleted; 7.9 removes it.
    DeleteRegKey HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MSD_REGROOT_KEY}"
  ${EndIf}
  RMDir "$INSTDIR\runtime"
!macroend
