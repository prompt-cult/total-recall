Unicode True
RequestExecutionLevel user

!define APPNAME "total-recall"
!ifndef VERSION
  !define VERSION "0.0.0-dev"
!endif
!define MUI_ICON "total-recall.ico"
!define MUI_UNICON "total-recall.ico"

Name "${APPNAME}"
OutFile "total-recall-${VERSION}-setup.exe"
InstallDir "$LOCALAPPDATA\total-recall"
InstallDirRegKey HKCU "Software\${APPNAME}" "InstallDir"

!include "MUI2.nsh"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "${APPNAME}" SecMain
  SetOutPath "$INSTDIR"
  File "..\..\target\release\total-recall.exe"
  WriteRegStr HKCU "Software\${APPNAME}" "InstallDir" "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortCut "$SMPROGRAMS\${APPNAME}.lnk" "$INSTDIR\total-recall.exe"
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\${APPNAME}.lnk"
  Delete "$INSTDIR\total-recall.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\${APPNAME}"
SectionEnd
