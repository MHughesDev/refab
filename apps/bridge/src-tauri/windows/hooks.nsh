; Refab's NSIS installer hooks (tauri.conf.json, bundle > windows > nsis >
; installerHooks; Tauri inserts them into its own installer.nsi).
;
; Refab's Windows Firewall rules (P1-22, G-03; ADR-0042, ADR-0048;
; docs/specs/worker-protocol.md, "The firewall rules"): the workers' outbound
; blocks, and the server's inbound rule for phones (TCP on the phones'
; listener's port, Private profile only, the local subnet only; never Public
; or Domain). The install is per user, without administrator rights, so the
; rules are added by `refab-api firewall add` through Windows' administrator
; prompt, one prompt for all of them, and only when `refab-api firewall
; check` (which needs no administrator) finds any missing. An update into the same folder finds
; them in place and asks nothing. The program run as administrator is the
; one just installed, in $INSTDIR, and it acts only on the folder it runs
; from. The rule list itself is in Rust (services/api/src/workers/firewall.rs),
; never here.

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  nsExec::Exec '"$INSTDIR\refab-api.exe" firewall check'
  Pop $0
  ${If} $0 != 0
    ClearErrors
    ExecShellWait "runas" "$INSTDIR\refab-api.exe" "firewall add" SW_HIDE
    nsExec::Exec '"$INSTDIR\refab-api.exe" firewall check'
    Pop $0
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "Refab is installed, but its Windows Firewall rules were not added: phones cannot connect to this PC, and designs and scans stay off. Printing on this PC works as usual. To add them, press Fix in Refab under Home, This PC, or run this installer again, and allow the administrator prompt." /SD IDOK
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend

; Not when the uninstaller runs as part of an update ($UpdateMode): the new
; version keeps the same rules. `remove` removes the workers' rules and the
; server's rule for phones. A declined prompt leaves rules for programs that
; no longer exist, which is harmless.
;
; The remote link's rule (ADR-0055; R-03) is the tray's own, added when a
; person turns Reach from anywhere on and removed when they turn it off
; (apps/bridge/src-tauri/src/firewall.rs). If it is still there (the link
; was left on), it is removed by its name with its own administrator prompt.
; Reading it needs no administrator.
!define REFAB_REMOTE_RULE "Refab remote link: refab-api.exe"
!define REFAB_POWERSHELL "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    Push $0
    nsExec::Exec '"$INSTDIR\refab-api.exe" firewall present'
    Pop $0
    ${If} $0 == 0
      ExecShellWait "runas" "$INSTDIR\refab-api.exe" "firewall remove" SW_HIDE
    ${EndIf}
    nsExec::Exec `"${REFAB_POWERSHELL}" -NoProfile -NonInteractive -Command "if (Get-NetFirewallRule -DisplayName '${REFAB_REMOTE_RULE}' -ErrorAction SilentlyContinue) { exit 0 } else { exit 1 }"`
    Pop $0
    ${If} $0 == 0
      ExecShellWait "runas" "${REFAB_POWERSHELL}" `-NoProfile -NonInteractive -WindowStyle Hidden -Command "Remove-NetFirewallRule -DisplayName '${REFAB_REMOTE_RULE}'"` SW_HIDE
    ${EndIf}
    Pop $0
  ${EndIf}
!macroend

; The scan engine (ADR-0043, P1-26): the tray adds it into
; $INSTDIR\engines\, so the installer's own list of files does not name it;
; an uninstall removes the folder, with any download or staging folder the
; tray left. Never during an update: the pack stays for the new version,
; which offers `Update the scan engine` if its pack differs. The installer
; template tried to remove $INSTDIR before this hook, while engines\ was in
; it: the second RMDir removes it now if it is empty (never with /r).
;
; The data folder (ADR-0044) is beside the install folder, never in it, and
; no uninstall touches it: say where it is. Not during an update; silent
; uninstalls (/S) take the default answer and show nothing.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    RMDir /r "$INSTDIR\engines"
    RMDir "$INSTDIR"
  ${EndIf}
  ${If} $UpdateMode <> 1
  ${AndIf} ${FileExists} "$LOCALAPPDATA\Refab Data\*.*"
    MessageBox MB_OK|MB_ICONINFORMATION "Your Refab data (printers, jobs, projects and their files) is kept in $LOCALAPPDATA\Refab Data. Installing Refab again uses it. To remove it, delete that folder." /SD IDOK
  ${EndIf}
!macroend
