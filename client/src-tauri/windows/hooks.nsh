; NovaDesk system service (service/ in the repo). The service itself is
; turned on from the app's settings; the installer only keeps it consistent.
;
; Updating by hand (running a newer installer) shows Tauri's "uninstall before
; installing" page, chosen by default: it runs the old uninstaller without
; /UPDATE, which looks like a real uninstall. So the uninstaller notes when it
; removed a service that was there, and an install within ten minutes puts it
; back: before, every update by hand turned the service off.

!define NOVADESK_SERVICE_KEY "SYSTEM\CurrentControlSet\Services\NovaDeskService"
!define NOVADESK_MARK_KEY "SOFTWARE\NovaDesk\Installer"
!define NOVADESK_MARK_VALUE "ServiceRemovedTick"
; GetTickCount milliseconds: a reinstall later than this is not an update
!define NOVADESK_MARK_MAX_MS 600000

!macro NSIS_HOOK_PREINSTALL
  ; The running service locks novadesk-service.exe: stop it before replacing files
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_preinstall_done
    nsExec::Exec '"$INSTDIR\novadesk-service.exe" stop'
    Pop $0
  novadesk_preinstall_done:
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Push $1
  Push $2
  Push $3
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_postinstall_done
    ; Removed by the old version's uninstaller moments ago: an update by hand
    ClearErrors
    ReadRegStr $1 HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_MARK_VALUE}"
    ${IfNot} ${Errors}
    ${AndIf} $1 != ""
      DeleteRegValue HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_MARK_VALUE}"
      DeleteRegKey /ifempty HKLM "${NOVADESK_MARK_KEY}"
      System::Call 'kernel32::GetTickCount()i.r2'
      ; Wraps around like the counter does; after a restart it comes out huge
      IntOp $3 $2 - $1
      ${If} $3 U< ${NOVADESK_MARK_MAX_MS}
        nsExec::Exec '"$INSTDIR\novadesk-service.exe" install'
        Pop $0
      ${EndIf}
    ${EndIf}
    ; Starts it again after an update (does nothing if it is not installed)
    nsExec::Exec '"$INSTDIR\novadesk-service.exe" start'
    Pop $0
  novadesk_postinstall_done:
  Pop $3
  Pop $2
  Pop $1
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $1
  Push $2
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_preuninstall_done
    ${If} $UpdateMode = 1
      ; Old version removed by the app's updater: keep the service, the new files restart it
      nsExec::Exec '"$INSTDIR\novadesk-service.exe" stop'
    ${Else}
      ; Maybe an update by hand: note it, in case an install follows (see above)
      ClearErrors
      ReadRegStr $1 HKLM "${NOVADESK_SERVICE_KEY}" "ImagePath"
      ${IfNot} ${Errors}
      ${AndIf} $1 != ""
        System::Call 'kernel32::GetTickCount()i.r2'
        WriteRegStr HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_MARK_VALUE}" "$2"
      ${EndIf}
      nsExec::Exec '"$INSTDIR\novadesk-service.exe" uninstall'
    ${EndIf}
    Pop $0
  novadesk_preuninstall_done:
  Pop $2
  Pop $1
!macroend
