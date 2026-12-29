; A throw-away installer that shows the skin on the stock Modern UI pages. It installs one text file into a
; temporary folder and is only ever run under Wine by scripts/installer/test-skin.sh.
Unicode true
!addplugindir /x86-unicode "${PLUGINS}"
!include MUI2.nsh
!include LogicLib.nsh

Name "NOIR"
OutFile "${OUT}"
InstallDir "$TEMP\noir-skin-test"
RequestExecutionLevel user
ManifestDPIAware true
BrandingText "Copyright (c) 2026 NOIR contributors"

!define MUI_ICON "${NSISDIR}\Contrib\Graphics\Icons\modern-install.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${NSISDIR}\Contrib\Graphics\Wizard\win.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "${NSISDIR}\Contrib\Graphics\Header\nsis.bmp"
!define MUI_CUSTOMFUNCTION_GUIINIT GuiInit
; MUI_PAGE_CUSTOMFUNCTION_SHOW is forgotten after each page macro, so it is set again in front of every page
!define MUI_PAGE_CUSTOMFUNCTION_SHOW SkinShow
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_SHOW SkinShow
!insertmacro MUI_PAGE_DIRECTORY
!define MUI_PAGE_CUSTOMFUNCTION_SHOW SkinShow
!insertmacro MUI_PAGE_INSTFILES
!define MUI_PAGE_CUSTOMFUNCTION_SHOW SkinShow
!define MUI_FINISHPAGE_RUN "$INSTDIR\hello.txt"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Create desktop shortcut"
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\hello.txt"
!define MUI_FINISHPAGE_LINK "Read the NOIR guide"
!define MUI_FINISHPAGE_LINK_LOCATION "https://example.invalid/"
!insertmacro MUI_PAGE_FINISH
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.GuiInit
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.SkinShow
!insertmacro MUI_UNPAGE_CONFIRM
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.SkinShow
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function GuiInit
  noirskin::Init
  noirskin::Size 660 480
  noirskin::Chrome 64 56
  noirskin::Dump "$TEMP\skin-dump.txt"
FunctionEnd

Function SkinShow
  noirskin::Skin $HWNDPARENT
  noirskin::Dump "$TEMP\skin-dump.txt"
FunctionEnd

Function un.GuiInit
  noirskin::Init
  noirskin::Size 660 480
  noirskin::Chrome 64 56
  noirskin::Dump "$TEMP\skin-undump.txt"
FunctionEnd

Function un.SkinShow
  noirskin::Skin $HWNDPARENT
  noirskin::Dump "$TEMP\skin-undump.txt"
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  FileOpen $0 "$INSTDIR\hello.txt" w
  FileWrite $0 "hello$\r$\n"
  FileClose $0
  WriteUninstaller "$INSTDIR\uninstall.exe"
  Sleep 300
SectionEnd

Section Uninstall
  Delete "$INSTDIR\hello.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Sleep 300
SectionEnd
