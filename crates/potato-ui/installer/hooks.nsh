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

!macro NSIS_HOOK_POSTINSTALL
  ${If} $UpdateMode <> 1
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +2
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --install-system'
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    IfFileExists "$INSTDIR\${MAINBINARYNAME}.exe" 0 +2
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall-system'
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OpenPotato"
  ${EndIf}
!macroend
