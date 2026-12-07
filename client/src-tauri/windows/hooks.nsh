; NovaDesk system service (service/ in the repo). The service itself is
; turned on from the app's settings; the installer only keeps it consistent.
;
; Updating by hand (running a newer installer) shows Tauri's "uninstall before
; installing" page, chosen by default: it runs the old uninstaller without
; /UPDATE, which looks like a real uninstall. So that uninstaller notes when it
; removed a service that was there, and the install that follows puts it back:
; before, every update by hand turned the service off.
;
; Only an uninstaller started by an installer writes the note. Tauri's installer
; runs it in place (`uninstall.exe _?=<install dir>`); started from Windows'
; "Installed apps" it first copies itself to %TEMP% and runs from there. So a
; real uninstall leaves nothing behind that could bring the service back.
; The note holds the wall-clock time (seconds): after a restart it still means
; the same thing, unlike the uptime counter used by 1.0.13. That one's uninstaller
; still writes the old note when 1.0.13 is updated by hand, so it is read too,
; with its own rule (uptime in milliseconds, no restart in between).

!define NOVADESK_SERVICE_KEY "SYSTEM\CurrentControlSet\Services\NovaDeskService"
!define NOVADESK_MARK_KEY "SOFTWARE\NovaDesk\Installer"
!define NOVADESK_MARK_VALUE "ServiceRemovedAt"
!define NOVADESK_OLD_MARK_VALUE "ServiceRemovedTick"
; Seconds: an install later than this after the uninstall is not an update
!define NOVADESK_MARK_MAX_S 600
; The same for the old note of 1.0.13, in milliseconds of uptime
!define NOVADESK_OLD_MARK_MAX_MS 600000

; Wall-clock seconds (since 1601) into $R9
!macro NOVADESK_NOW
  System::Call 'kernel32::GetSystemTimeAsFileTime(*l .R9)'
  System::Int64Op $R9 / 10000000
  Pop $R9
!macroend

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
  Push $R9
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_postinstall_done
    ; Removed by the old version's uninstaller moments ago: an update by hand
    ClearErrors
    ReadRegStr $1 HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_MARK_VALUE}"
    ${IfNot} ${Errors}
    ${AndIf} $1 != ""
      !insertmacro NOVADESK_NOW
      System::Int64Op $R9 - $1
      Pop $3
      ; 0 <= elapsed < limit (a clock set back gives a negative number)
      System::Int64Op $3 < ${NOVADESK_MARK_MAX_S}
      Pop $2
      System::Int64Op $3 > -1
      Pop $1
      ${If} $2 = 1
      ${AndIf} $1 = 1
        nsExec::Exec '"$INSTDIR\novadesk-service.exe" install'
        Pop $0
      ${EndIf}
    ${Else}
      ; Updating 1.0.13 by hand: its uninstaller wrote the uptime in milliseconds
      ClearErrors
      ReadRegStr $1 HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_OLD_MARK_VALUE}"
      ${IfNot} ${Errors}
      ${AndIf} $1 != ""
        System::Call 'kernel32::GetTickCount()i.r2'
        ; Wraps around like the counter does; after a restart it comes out huge
        IntOp $3 $2 - $1
        ${If} $3 U< ${NOVADESK_OLD_MARK_MAX_MS}
          nsExec::Exec '"$INSTDIR\novadesk-service.exe" install'
          Pop $0
        ${EndIf}
      ${EndIf}
    ${EndIf}
    DeleteRegValue HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_MARK_VALUE}"
    DeleteRegValue HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_OLD_MARK_VALUE}"
    DeleteRegKey /ifempty HKLM "${NOVADESK_MARK_KEY}"
    ; Starts it again after an update (does nothing if it is not installed)
    nsExec::Exec '"$INSTDIR\novadesk-service.exe" start'
    Pop $0
  novadesk_postinstall_done:
  Pop $R9
  Pop $3
  Pop $2
  Pop $1
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $1
  Push $R9
  IfFileExists "$INSTDIR\novadesk-service.exe" 0 novadesk_preuninstall_done
    ${If} $UpdateMode = 1
      ; Old version removed by the app's updater: keep the service, the new files restart it
      nsExec::Exec '"$INSTDIR\novadesk-service.exe" stop'
    ${Else}
      ; Started by an installer (run in place, see above): an update by hand.
      ; Note it if the service was there, so the install that follows puts it back
      ClearErrors
      ReadRegStr $1 HKLM "${NOVADESK_SERVICE_KEY}" "ImagePath"
      ${IfNot} ${Errors}
      ${AndIf} $1 != ""
      ${AndIf} $EXEDIR == $INSTDIR
        !insertmacro NOVADESK_NOW
        WriteRegStr HKLM "${NOVADESK_MARK_KEY}" "${NOVADESK_MARK_VALUE}" "$R9"
      ${EndIf}
      nsExec::Exec '"$INSTDIR\novadesk-service.exe" uninstall'
    ${EndIf}
    Pop $0
  novadesk_preuninstall_done:
  Pop $R9
  Pop $1
!macroend
