; CajitaRD for Windows: per-user install (no admin needed), Start menu + desktop shortcut, uninstaller.
Unicode true
!include "MUI2.nsh"
!ifndef VERSION
  !define VERSION "0.0.0"
!endif
Name "CajitaRD"
OutFile "CajitaRD-${VERSION}-windows-x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\CajitaRD"
RequestExecutionLevel user
SetCompressor /SOLID lzma
!define MUI_ICON "cajitard.ico"
!define MUI_UNICON "cajitard.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\CajitaRD.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Abrir CajitaRD"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Spanish"
!insertmacro MUI_LANGUAGE "English"
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_SPANISH} "ProductName" "CajitaRD"
VIAddVersionKey /LANG=${LANG_SPANISH} "FileDescription" "CajitaRD - punto de venta"
VIAddVersionKey /LANG=${LANG_SPANISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_SPANISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_SPANISH} "LegalCopyright" "CajitaRD"

Section "CajitaRD"
  SetOutPath "$INSTDIR"
  File "CajitaRD.exe"
  File "cajitard.ico"
  CreateDirectory "$SMPROGRAMS\CajitaRD"
  CreateShortcut "$SMPROGRAMS\CajitaRD\CajitaRD.lnk" "$INSTDIR\CajitaRD.exe" "" "$INSTDIR\cajitard.ico"
  CreateShortcut "$DESKTOP\CajitaRD.lnk" "$INSTDIR\CajitaRD.exe" "" "$INSTDIR\cajitard.ico"
  WriteUninstaller "$INSTDIR\Desinstalar.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "DisplayName" "CajitaRD"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "Publisher" "CajitaRD"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "DisplayIcon" "$INSTDIR\cajitard.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "UninstallString" "$\"$INSTDIR\Desinstalar.exe$\""
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD" "NoRepair" 1
SectionEnd

; Your sales data lives in %APPDATA%\CajitaRD and is NOT removed by the uninstaller.
Section "Uninstall"
  Delete "$INSTDIR\CajitaRD.exe"
  Delete "$INSTDIR\cajitard.ico"
  Delete "$INSTDIR\Desinstalar.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\CajitaRD\CajitaRD.lnk"
  RMDir "$SMPROGRAMS\CajitaRD"
  Delete "$DESKTOP\CajitaRD.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\CajitaRD"
SectionEnd
