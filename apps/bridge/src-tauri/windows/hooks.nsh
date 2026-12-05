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

; Claude on this PC (W-08; ADR-0057; docs/specs/desktop-app.md, "Claude on
; this PC"). The installer's last page (MUI2's finish page, under Run Refab
; and the desktop shortcut) gets one more checkbox, on by default:
; "Let Claude on this PC use Refab (Claude Code and Claude Desktop)".
; Leaving the page writes the choice, `on` or `off` and nothing else, to
; $INSTDIR\claude-on-this-pc.choice, before Run Refab starts the app (MUI2
; calls the page's own leave function first). The tray reads that file once
; at its next start, deletes it and applies the choice (the grant and the
; entries in Claude's settings files: apps/bridge/src-tauri/src/claude.rs).
; Passive installs and updates skip the finish page, so they write nothing
; and never change the person's choice. A silent install (/S) that is not an
; update writes `on`, the page's default (W-11, ADR-0060 item 10), in
; NSIS_HOOK_POSTINSTALL below.
;
; Tauri's template declares the finish page with MUI_PAGE_FINISH and its own
; PRE function, so this file wraps that macro: MUI2's MUI_PAGE_FINISH is
; exactly MUI_PAGE_INIT then MUI_PAGEDECLARATION_FINISH (NSIS 3,
; Contrib\Modern UI 2\Pages\Finish.nsh), and the wrapper adds the page's
; SHOW and LEAVE functions. The functions are defined inside it, after
; MUI_PAGE_INIT, so the interface's colours are known.
Var RefabClaudeCheck
Var RefabClaudeState
!define REFAB_CLAUDE_TEXT "Let Claude on this PC use Refab (Claude Code and Claude Desktop)"
!define REFAB_CLAUDE_CHOICE "claude-on-this-pc.choice"

!macroundef MUI_PAGE_FINISH
!macro MUI_PAGE_FINISH
  !verbose push
  !verbose ${MUI_VERBOSE}
  !insertmacro MUI_PAGE_INIT
  !ifndef REFAB_FINISH_FUNCTIONS
    !define REFAB_FINISH_FUNCTIONS
    Function RefabFinishShow
      ; Under the two checkboxes Tauri's page has (Run at 82u, the desktop
      ; shortcut at 102u), above the link area (175u).
      ${NSD_CreateCheckbox} 120u 122u 195u 20u "${REFAB_CLAUDE_TEXT}"
      Pop $RefabClaudeCheck
      SetCtlColors $RefabClaudeCheck "" "${MUI_BGCOLOR}"
      ${NSD_Check} $RefabClaudeCheck
    FunctionEnd
    Function RefabFinishLeave
      Push $0
      ${NSD_GetState} $RefabClaudeCheck $RefabClaudeState
      ClearErrors
      FileOpen $0 "$INSTDIR\${REFAB_CLAUDE_CHOICE}" w
      ${IfNot} ${Errors}
        ${If} $RefabClaudeState == ${BST_CHECKED}
          FileWrite $0 "on"
        ${Else}
          FileWrite $0 "off"
        ${EndIf}
        FileClose $0
      ${EndIf}
      Pop $0
    FunctionEnd
  !endif
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW RefabFinishShow
  !define MUI_PAGE_CUSTOMFUNCTION_LEAVE RefabFinishLeave
  !insertmacro MUI_PAGEDECLARATION_FINISH
  !verbose pop
!macroend

; Refab's Windows Firewall rules, with one administrator prompt (G-03,
; P1-22): `firewall add` adds every rule the server program lists, the
; remote link's inbound UDP rule included (W-09, ADR-0058; nothing answers
; on that port while Reach from anywhere is off). `firewall check` needs
; only the phones' and workers' rules, so an update never asks again for the
; remote link's rule once a person turned Reach from anywhere off.
!macro NSIS_HOOK_POSTINSTALL
  Push $0
  ; W-11 (ADR-0060 item 10): a silent install (/S) shows no finish page, so
  ; it writes the checkbox's default, `on`; an update ($UpdateMode) writes
  ; nothing and keeps the person's choice.
  ${If} ${Silent}
  ${AndIf} $UpdateMode <> 1
    ClearErrors
    FileOpen $0 "$INSTDIR\${REFAB_CLAUDE_CHOICE}" w
    ${IfNot} ${Errors}
      FileWrite $0 "on"
      FileClose $0
    ${EndIf}
  ${EndIf}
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
;
; Claude on this PC (W-08): Refab's own `refab` entries leave Claude Code's
; and Claude Desktop's settings files, through the tray's own merge
; (`refab-bridge.exe --remove-claude-entries`: it removes only an entry that
; is Refab's and starts nothing else), never by editing text here. Not
; during an update: the new version keeps them.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    Push $0
    nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --remove-claude-entries'
    Pop $0
    Delete "$INSTDIR\${REFAB_CLAUDE_CHOICE}"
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
