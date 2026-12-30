; koko v2.5.0 — Modern Windows User-Level Installer (NSIS Unicode / LZMA)
; Built cross-platform on Linux with makensis v3.09

Unicode true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define APP_NAME "koko"
!define APP_VERSION "2.5.0"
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
!define MUI_WELCOMEFINISHPAGE_BITMAP "/home/antigravity/koko/desktop/installer/welcome.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "/home/antigravity/koko/desktop/installer/welcome.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "/home/antigravity/koko/desktop/installer/header.bmp"
!define MUI_HEADERIMAGE_RIGHT
!define MUI_WELCOMEPAGE_TITLE "Install koko"
!define MUI_WELCOMEPAGE_TEXT "koko is a tiny companion that lives in your tray. Say $\"Hey koko$\" or $\"koko$\" and it talks to you about whatever is on your screen, in real time.$\r$\n$\r$\nIncludes the offline neural wake-word model with AGC, noise filtering, and instant barge-in.$\r$\n$\r$\nThis installs for your account only. No administrator rights needed."
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_FINISHPAGE_TITLE "koko is installed"
!define MUI_FINISHPAGE_TEXT "Launch koko to review your setup (name, Gemini key, mic check, voice, and offline wake word).$\r$\n$\r$\nAfter setup koko waits silently in the tray:$\r$\n   Say $\"Hey koko$\" / $\"koko$\"  or  press Ctrl+Alt+K$\r$\n   Say $\"Stop koko$\" while speaking to dismiss"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_PARAMETERS "--from-installer"
!define MUI_FINISHPAGE_RUN_TEXT "Launch koko now"

; Installer pages
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; Uninstaller pages
!insertmacro MUI_UNPAGE_WELCOME
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "koko (required)" SecMain
  SectionIn RO

  ; Stop any running instance cleanly so files can be overwritten
  nsExec::ExecToLog 'taskkill /F /IM koko.exe'
  Sleep 600

  SetOutPath "$INSTDIR"
  SetOverwrite on

  File "${DIST_DIR}\koko.exe"
  File "${DIST_DIR}\WebView2Loader.dll"
  File "${DIST_DIR}\koko-mcp.mjs"
  File "${DIST_DIR}\README.txt"

  ; Bundle offline Zipformer neural wake-word model (Apache-2.0, zero extra download)
  SetOutPath "$INSTDIR\models\kws"
  File /r "${DIST_DIR}\models\kws\*.*"
  SetOutPath "$INSTDIR"

  ; Windows 10 may lack the WebView2 runtime koko draws with: fetch Microsoft bootstrapper over HTTPS
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  ${If} $0 == ""
    DetailPrint "Installing Microsoft WebView2 runtime (one time)…"
    nsExec::ExecToLog 'curl.exe -fsSL -o "$TEMP\MicrosoftEdgeWebview2Setup.exe" "https://go.microsoft.com/fwlink/p/?LinkId=2124703"'
    Pop $1
    ${If} $1 != 0
      nsExec::ExecToLog 'powershell -NoProfile -ExecutionPolicy Bypass -Command "Invoke-WebRequest -UseBasicParsing -Uri ''https://go.microsoft.com/fwlink/p/?LinkId=2124703'' -OutFile ''$TEMP\MicrosoftEdgeWebview2Setup.exe''"'
      Pop $1
    ${EndIf}
    ${If} $1 == 0
      ExecWait '"$TEMP\MicrosoftEdgeWebview2Setup.exe" /silent /install'
      Delete "$TEMP\MicrosoftEdgeWebview2Setup.exe"
    ${Else}
      MessageBox MB_OK|MB_ICONEXCLAMATION "koko needs the Microsoft WebView2 runtime and it could not be downloaded ($1). Install it from microsoft.com/edge/webview2 and run koko again."
    ${EndIf}
  ${EndIf}

  ; Write uninstaller
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Create Start Menu & Desktop shortcuts
  CreateDirectory "$SMPROGRAMS\koko"
  CreateShortCut "$SMPROGRAMS\koko\koko.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\koko\Uninstall koko.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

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

Section "Desktop shortcut" SecDesktop
  CreateShortCut "$DESKTOP\koko.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
SectionEnd

Section "Start koko when I sign in" SecAutostart
  WriteRegStr HKCU "${RUN_KEY}" "koko" '"$INSTDIR\${APP_EXE}" --minimized'
SectionEnd

LangString DESC_Main ${LANG_ENGLISH} "koko, the tray companion, offline Zipformer wake model, and Antigravity MCP bridge."
LangString DESC_Desktop ${LANG_ENGLISH} "Put a koko icon on your desktop."
LangString DESC_Auto ${LANG_ENGLISH} "Wait silently in the tray after sign-in, so Hey koko always works."
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} $(DESC_Main)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} $(DESC_Desktop)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutostart} $(DESC_Auto)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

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

  ; Remove bundled offline KWS model
  Delete "$INSTDIR\models\kws\*.*"
  RMDir "$INSTDIR\models\kws"
  RMDir "$INSTDIR\models"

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
