; OpenPotato installer hooks (Tauri NSIS).
; Install: in Windows test mode, add the bundled cable driver ($INSTDIR\driver) to the driver
; store if missing, create OpenPotato's two system devices (OpenPotato Desktop and OpenPotato
; Mic; one Windows admin prompt for all of it) and make them Windows' default playback and
; recording devices, the way a mixing desk sits in front of Windows. With test mode off this
; does nothing and the app explains. The previous defaults are saved first.
; Uninstall: put those previous devices back, remove every OpenPotato cable and the cable
; driver, and remove the "start when I sign in" entry.
; Auto-updates run the old uninstaller and the new installer with /UPDATE ($UpdateMode = 1):
; then both steps are skipped, so an update never touches the user's cables or sound devices.

;; Close a running OpenPotato before Tauri's own "is it running?" check (which can only end processes
; at the installer's own permission level, and then says "Insufficient permissions to close"). This
; copy of the app asks every OpenPotato to quit through a named event, waits, ends what is left, and
; reports anything it cannot end (an app or helper that was started as administrator). Then the user
; is asked whether to close it as administrator (one Windows prompt); silent updates just continue.
!macro OP_CLOSE_APP QUITEXE
  Delete "$PLUGINSDIR\op-left.txt"
  ExecWait '"${QUITEXE}" --quit "$INSTDIR" "$PLUGINSDIR\op-left.txt"' $0
  ${If} $0 <> 0
    StrCpy $2 "OpenPotato.exe"
    ClearErrors
    FileOpen $1 "$PLUGINSDIR\op-left.txt" r
    ${IfNot} ${Errors}
      FileRead $1 $2
      FileClose $1
    ${EndIf}
    MessageBox MB_YESNO|MB_ICONEXCLAMATION "OpenPotato is still running ($2) and Windows won't let this installer close it, usually because it was started as administrator.$\r$\n$\r$\nClose it for you? Windows will ask for administrator permission." /SD IDNO IDNO op_close_done
    ExecShell "runas" "$SYSDIR\taskkill.exe" "/F /IM OpenPotato.exe" SW_HIDE
    Sleep 2500
    op_close_done:
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  InitPluginsDir
  ; The new build's own exe does the closing: an older installed one does not know --quit.
  File "/oname=$PLUGINSDIR\op-quit.exe" "${MAINBINARYSRCPATH}"
  !insertmacro OP_CLOSE_APP "$PLUGINSDIR\op-quit.exe"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ${If} $UpdateMode <> 1
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +2
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-system'
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  InitPluginsDir
  IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +3
    CopyFiles /SILENT "$INSTDIR\${MAINBINARYNAME}.exe" "$PLUGINSDIR\op-quit.exe"
    !insertmacro OP_CLOSE_APP "$PLUGINSDIR\op-quit.exe"
  ${If} $UpdateMode <> 1
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +2
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall-system'
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OpenPotato"
  ${EndIf}
!macroend
