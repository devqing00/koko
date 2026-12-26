; koko v2.0.0 — Modern Windows User-Level Installer (NSIS Unicode / LZMA)
; Built cross-platform on Linux with makensis v3.09

Unicode true
SetCompressor /SOLID lzma

!include "MUI2.nsh"

!define APP_NAME "koko"
!define APP_VERSION "2.0.0"
!define APP_PUBLISHER "koko"
!define APP_EXE "koko.exe"
!define DIST_DIR "/home/antigravity/koko/dist-windows"
!define ICON_PATH "/home/antigravity/koko/desktop/src-tauri/icons/icon.ico"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\koko"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "/home/antigravity/koko/koko-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\koko"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
BrandingText "koko — Windows Screen Companion"

; Modern UI styling
!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_TITLE "koko is ready"
!define MUI_FINISHPAGE_TEXT "Launch koko now to complete your 1-minute setup (name, Gemini API key, mic check, and voice).$\r$\n$\r$\nShortcuts after setup:$\r$\n• Hey koko — wake phrase$\r$\n• Ctrl+Alt+K — summon & talk$\r$\n• Ctrl+Shift+K — circle screen$\r$\n• Ctrl+Shift+E — explain selected text"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch koko now"

; Installer pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller pages
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Install koko" SecMain
  SectionIn RO

  ; Stop any running instance cleanly so files can be overwritten
  nsExec::ExecToLog 'taskkill /F /IM koko.exe'
  Sleep 250

  SetOutPath "$INSTDIR"

  File "${DIST_DIR}\koko.exe"
  File "${DIST_DIR}\WebView2Loader.dll"
  File "${DIST_DIR}\koko-mcp.mjs"
  File "${DIST_DIR}\README.txt"

  ; Write uninstaller
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Create Start Menu & Desktop shortcuts
  CreateDirectory "$SMPROGRAMS\koko"
  CreateShortCut "$SMPROGRAMS\koko\koko.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\koko\Uninstall koko.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0
  CreateShortCut "$DESKTOP\koko.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  ; Register Apps & Features metadata (per-user, zero admin prompt)
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "koko"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  ; Close running koko instance first
  nsExec::ExecToLog 'taskkill /F /IM koko.exe'
  Sleep 250

  ; Remove autostart entry if enabled
  DeleteRegValue HKCU "${RUN_KEY}" "koko"

  ; Remove shortcuts
  Delete "$DESKTOP\koko.lnk"
  Delete "$SMPROGRAMS\koko\koko.lnk"
  Delete "$SMPROGRAMS\koko\Uninstall koko.lnk"
  RMDir "$SMPROGRAMS\koko"

  ; Remove installed files
  Delete "$INSTDIR\koko.exe"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\koko-mcp.mjs"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ; Clean registry metadata
  DeleteRegKey HKCU "${UNINST_KEY}"
SectionEnd
