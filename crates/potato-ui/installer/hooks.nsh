; OpenPotato installer hooks (Tauri NSIS).
; Install: create OpenPotato's two system devices (OpenPotato Desktop and OpenPotato Mic, one
; Windows admin prompt) and make them Windows' default playback and recording devices, the way
; a mixing desk sits in front of Windows. Without the cable driver this does nothing and the
; app's first-run setup explains. The previous defaults are saved first.
; Uninstall: put those previous devices back, remove every OpenPotato cable, and remove the
; "start when I sign in" entry.

!macro NSIS_HOOK_POSTINSTALL
  IfFileExists "$INSTDIR\OpenPotato.exe" 0 +2
    ExecWait '"$INSTDIR\OpenPotato.exe" --install-system'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\OpenPotato.exe" 0 +2
    ExecWait '"$INSTDIR\OpenPotato.exe" --uninstall-system'
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OpenPotato"
!macroend
