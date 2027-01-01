; The installer: for the current user only, without administrator rights.
; build-installer.sh passes STAGE, VERSION, SIZE and OUTPUT.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh

!define NAME "Word Flow"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define APPROVED "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.mghhrn.wordflow"

Name "${NAME}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\Word Flow"
BrandingText "${NAME} ${VERSION}"
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "Mahdi Ghaharian"
VIAddVersionKey "LegalCopyright" "Copyright 2026 Mahdi Ghaharian. Apache License 2.0"

!define MUI_ICON "${STAGE}\word-flow.ico"
!define MUI_UNICON "${STAGE}\word-flow.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${STAGE}\welcome.bmp"
!define MUI_WELCOMEPAGE_TITLE "Word Flow ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "Hold a key, speak, and the text appears where your cursor is.$\r$\n$\r$\nYour voice and text never leave this computer.$\r$\n$\r$\nWord Flow is installed for you only and needs no administrator rights."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\word-flow.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start Word Flow"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Windows, or a virus scanner, can hold the program for a moment after it ended. Tries for 15 s.
!macro DeleteProgram
  StrCpy $0 0
  ${Do}
    ClearErrors
    Delete "$INSTDIR\word-flow.exe"
    ${IfNot} ${FileExists} "$INSTDIR\word-flow.exe"
      ${Break}
    ${EndIf}
    Sleep 250
    IntOp $0 $0 + 1
  ${LoopUntil} $0 >= 60
!macroend

Function .onInit
  ${IfNot} ${AtLeastWin10}
  ${OrIfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "Word Flow needs 64-bit Windows 10 or 11." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
FunctionEnd

Section
  ; An older copy may be running, and its files could not be replaced.
  ${If} ${FileExists} "$INSTDIR\word-flow.exe"
    ExecWait '"$INSTDIR\word-flow.exe" --quit'
    !insertmacro DeleteProgram
  ${EndIf}
  SetOutPath "$INSTDIR"
  File "${STAGE}\word-flow.exe"
  File "${STAGE}\licences.txt"
  SetOutPath "$INSTDIR\models"
  File "${STAGE}\models\*.*"
  SetOutPath "$INSTDIR\test"
  File "${STAGE}\test\jfk.wav"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\word-flow.exe"

  WriteRegStr HKCU "${ENTRY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${ENTRY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${ENTRY}" "DisplayIcon" "$INSTDIR\word-flow.exe"
  WriteRegStr HKCU "${ENTRY}" "Publisher" "Mahdi Ghaharian"
  WriteRegStr HKCU "${ENTRY}" "URLInfoAbout" "https://github.com/mghhrn/word-flow-linux-windows"
  WriteRegStr HKCU "${ENTRY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ENTRY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${ENTRY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${ENTRY}" "EstimatedSize" ${SIZE}
  WriteRegDWORD HKCU "${ENTRY}" "NoModify" 1
  WriteRegDWORD HKCU "${ENTRY}" "NoRepair" 1
SectionEnd

Section Uninstall
  ; Ends the app, and takes back what it wrote into the registry by itself.
  ExecWait '"$INSTDIR\word-flow.exe" --forget'
  DeleteRegValue HKCU "${RUN}" "${NAME}"
  DeleteRegValue HKCU "${APPROVED}" "${NAME}"

  ; Only what was installed, in case something else is in the folder.
  !insertmacro DeleteProgram
  Delete "$INSTDIR\licences.txt"
  Delete "$INSTDIR\test\jfk.wav"
  !include "${STAGE}\models.nsh"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR\models"
  RMDir "$INSTDIR\test"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${ENTRY}"

  MessageBox MB_YESNO|MB_ICONQUESTION "Remove your settings and downloaded languages too?" /SD IDYES IDNO keep
    Delete "$APPDATA\Word Flow\settings.json"
    Delete "$APPDATA\Word Flow\settings.json.unreadable"
    Delete "$APPDATA\Word Flow\settings.json.partial"
    RMDir "$APPDATA\Word Flow"
    Delete "$LOCALAPPDATA\Word Flow\*.tzf"
    RMDir /r "$LOCALAPPDATA\Word Flow\.partial"
    RMDir "$LOCALAPPDATA\Word Flow"
  keep:
SectionEnd
