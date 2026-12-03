; OpenPotato installer hooks (Tauri NSIS).
; Uninstall: put back the Windows sound devices the user had before OpenPotato changed them,
; and remove the "start when I sign in" entry. Install changes nothing by itself: the app's
; first-run setup asks before it creates cables or changes default devices.

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\OpenPotato.exe" 0 +2
    ExecWait '"$INSTDIR\OpenPotato.exe" --restore-defaults'
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OpenPotato"
!macroend
