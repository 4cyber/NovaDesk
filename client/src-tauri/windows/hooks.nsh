; NovaDesk system service (service/ in the repo). The service itself is
; turned on from the app's settings; the installer only keeps it consistent.

!macro NSIS_HOOK_PREINSTALL
  ; The running service locks novadesk-service.exe: stop it before replacing files
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_preinstall_done
    nsExec::Exec '"$INSTDIR\novadesk-service.exe" stop'
    Pop $0
  novadesk_preinstall_done:
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Starts it again after an update (does nothing if it is not installed)
  nsExec::Exec '"$INSTDIR\novadesk-service.exe" start'
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_preuninstall_done
    ${If} $UpdateMode = 1
      ; Old version removed by an update: keep the service, the new files restart it
      nsExec::Exec '"$INSTDIR\novadesk-service.exe" stop'
    ${Else}
      nsExec::Exec '"$INSTDIR\novadesk-service.exe" uninstall'
    ${EndIf}
    Pop $0
  novadesk_preuninstall_done:
!macroend
