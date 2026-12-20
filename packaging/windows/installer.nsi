; RhubarbPi Studio installer for Windows (NSIS 3, Unicode).
; Built by packaging/build-installer-windows.sh, which passes:
;   /DVERSION=x.y.z  /DSTAGE=<folder with rhubarbpi-studio.exe, rhubarbpi-commtest.exe, README.md, LICENSE, examples\>
;   /DOUTFILE=<setup.exe>
;
; Installs for every user into Program Files (asks for administrator rights),
; adds Start menu and optional desktop shortcuts, opens .piproj/.pilib files
; with the IDE, and registers an uninstaller in Settings > Apps. RhubarbPi
; CommTest, the Modbus TCP, OPC UA and Profinet test tool, is an optional part.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "x64.nsh"

!define APP       "RhubarbPi Studio"
!define EXE       "rhubarbpi-studio.exe"
!define CT        "RhubarbPi CommTest"
!define CTEXE     "rhubarbpi-commtest.exe"
!define REGKEY    "Software\Microsoft\Windows\CurrentVersion\Uninstall\RhubarbPiStudio"
!define PROGID    "RhubarbPiStudio.Project"
!define LIBPROGID "RhubarbPiStudio.Library"

Name "${APP} ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$PROGRAMFILES64\${APP}"
InstallDirRegKey HKLM "${REGKEY}" "InstallLocation"
RequestExecutionLevel admin
BrandingText "${APP} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP} installer"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_WELCOMEFINISHPAGE_BITMAP "wizard.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "wizard.bmp"
!define MUI_ICON "rhubarbpi-studio.ico"
!define MUI_UNICON "rhubarbpi-studio.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${APP}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${STAGE}\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Function .onInit
    ${IfNot} ${RunningX64}
        MessageBox MB_ICONSTOP "${APP} needs 64-bit Windows."
        Abort
    ${EndIf}
    SetRegView 64
FunctionEnd

Function un.onInit
    SetRegView 64
FunctionEnd

Section "${APP} (required)" SecMain
    SectionIn RO
    SetShellVarContext all
    SetOutPath "$INSTDIR"
    File "${STAGE}\${EXE}"
    File "${STAGE}\README.md"
    File "${STAGE}\LICENSE"
    SetOutPath "$INSTDIR\examples"
    File "${STAGE}\examples\*.piproj"

    WriteUninstaller "$INSTDIR\uninstall.exe"

    CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0

    ; Settings > Apps
    WriteRegStr   HKLM "${REGKEY}" "DisplayName" "${APP}"
    WriteRegStr   HKLM "${REGKEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr   HKLM "${REGKEY}" "Publisher" "RhubarbPi Studio"
    WriteRegStr   HKLM "${REGKEY}" "DisplayIcon" "$INSTDIR\${EXE},0"
    WriteRegStr   HKLM "${REGKEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr   HKLM "${REGKEY}" "URLInfoAbout" "https://github.com/gbilodeau007/rhubarbpi-studio"
    WriteRegStr   HKLM "${REGKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr   HKLM "${REGKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKLM "${REGKEY}" "NoModify" 1
    WriteRegDWORD HKLM "${REGKEY}" "NoRepair" 1
    ; Size in KB, as Settings shows it
    SectionGetSize ${SecMain} $0
    WriteRegDWORD HKLM "${REGKEY}" "EstimatedSize" $0
SectionEnd

Section "${CT}" SecCommTest
    SetShellVarContext all
    SetOutPath "$INSTDIR"
    File "${STAGE}\${CTEXE}"
    CreateShortcut "$SMPROGRAMS\${CT}.lnk" "$INSTDIR\${CTEXE}" "" "$INSTDIR\${CTEXE}" 0
    SectionGetSize ${SecMain} $0
    SectionGetSize ${SecCommTest} $1
    IntOp $0 $0 + $1
    WriteRegDWORD HKLM "${REGKEY}" "EstimatedSize" $0
SectionEnd

Section "Open .piproj and .pilib files with ${APP}" SecAssoc
    WriteRegStr HKLM "Software\Classes\.piproj" "" "${PROGID}"
    WriteRegStr HKLM "Software\Classes\.plcproj" "" "${PROGID}"
    WriteRegStr HKLM "Software\Classes\.pilib" "" "${LIBPROGID}"
    WriteRegStr HKLM "Software\Classes\${PROGID}" "" "${APP} project"
    WriteRegStr HKLM "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\${EXE},0"
    WriteRegStr HKLM "Software\Classes\${PROGID}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
    WriteRegStr HKLM "Software\Classes\${LIBPROGID}" "" "${APP} library"
    WriteRegStr HKLM "Software\Classes\${LIBPROGID}\DefaultIcon" "" "$INSTDIR\${EXE},0"
    WriteRegStr HKLM "Software\Classes\${LIBPROGID}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
    ; Tell Explorer, so the new icons show at once
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
SectionEnd

Section /o "Desktop shortcut" SecDesktop
    SetShellVarContext all
    CreateShortcut "$DESKTOP\${APP}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0
    ${If} ${FileExists} "$INSTDIR\${CTEXE}"
        CreateShortcut "$DESKTOP\${CT}.lnk" "$INSTDIR\${CTEXE}" "" "$INSTDIR\${CTEXE}" 0
    ${EndIf}
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
    !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "The IDE, a README and the Conveyor demo project, with a Start menu shortcut."
    !insertmacro MUI_DESCRIPTION_TEXT ${SecCommTest} "A Modbus TCP, OPC UA and Profinet test tool, to look at PLCs and other devices without the IDE, with a Start menu shortcut."
    !insertmacro MUI_DESCRIPTION_TEXT ${SecAssoc} "Double-clicking a project or library file opens it in ${APP}."
    !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Shortcuts on every user's desktop."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

Section "Uninstall"
    SetShellVarContext all
    Delete "$SMPROGRAMS\${APP}.lnk"
    Delete "$DESKTOP\${APP}.lnk"
    Delete "$SMPROGRAMS\${CT}.lnk"
    Delete "$DESKTOP\${CT}.lnk"

    ; Only remove the file types if they still point at this program
    ReadRegStr $0 HKLM "Software\Classes\.piproj" ""
    StrCmp $0 "${PROGID}" 0 +2
        DeleteRegKey HKLM "Software\Classes\.piproj"
    ReadRegStr $0 HKLM "Software\Classes\.plcproj" ""
    StrCmp $0 "${PROGID}" 0 +2
        DeleteRegKey HKLM "Software\Classes\.plcproj"
    ReadRegStr $0 HKLM "Software\Classes\.pilib" ""
    StrCmp $0 "${LIBPROGID}" 0 +2
        DeleteRegKey HKLM "Software\Classes\.pilib"
    DeleteRegKey HKLM "Software\Classes\${PROGID}"
    DeleteRegKey HKLM "Software\Classes\${LIBPROGID}"
    System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

    ; Only the files this installer put down: projects saved elsewhere are never touched
    Delete "$INSTDIR\${EXE}"
    Delete "$INSTDIR\${CTEXE}"
    Delete "$INSTDIR\README.md"
    Delete "$INSTDIR\LICENSE"
    Delete "$INSTDIR\examples\Conveyor_demo.piproj"
    RMDir "$INSTDIR\examples"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"

    DeleteRegKey HKLM "${REGKEY}"
SectionEnd
