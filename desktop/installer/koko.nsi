; koko v2.1.0 — Modern Windows User-Level Installer (NSIS Unicode / LZMA)
; Built cross-platform on Linux with makensis v3.09

Unicode true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"

!define APP_NAME "koko"
!define APP_VERSION "2.1.0"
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
!define MUI_WELCOMEPAGE_TEXT "koko is a tiny companion that lives in your tray. Say $\"Hey koko$\" and it talks to you about whatever is on your screen, in real time.$\r$\n$\r$\nThis will install koko for your account only. No administrator rights needed.$\r$\n$\r$\nClick Next to continue."
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_FINISHPAGE_TITLE "koko is installed"
!define MUI_FINISHPAGE_TEXT "Launch koko to finish a one-minute setup: your name, your Gemini key, a mic check and a voice.$\r$\n$\r$\nAfter setup koko waits silently in the tray:$\r$\n   Say $\"Hey koko$\"  or  press Ctrl+Alt+K"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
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
  Sleep 250

  SetOutPath "$INSTDIR"

  File "${DIST_DIR}\koko.exe"
  File "${DIST_DIR}\WebView2Loader.dll"
  File "${DIST_DIR}\koko-mcp.mjs"
  File "${DIST_DIR}\README.txt"

  ; Windows 10 may lack the WebView2 runtime koko draws with: fetch the small Microsoft bootstrapper
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${If} $0 == ""
    ReadRegStr $0 HKCU "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  ${EndIf}
  ${If} $0 == ""
    DetailPrint "Installing Microsoft WebView2 runtime (one time)…"
    NSISdl::download "https://go.microsoft.com/fwlink/p/?LinkId=2124703" "$TEMP\MicrosoftEdgeWebview2Setup.exe"
    Pop $1
    ${If} $1 == "success"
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

LangString DESC_Main ${LANG_ENGLISH} "koko, the tray companion, plus the Antigravity MCP bridge."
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
