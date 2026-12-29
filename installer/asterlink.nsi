; Instalador do ASTERLINK. Gerado por installer\gerar.ps1:
;   /DEXE=<asterlink.exe>  /DSAIDA=<instalador>  [/DSERVIDOR=<convite.txt>]
; Instala só para o usuário atual, sem pedir administrador.
Unicode true
!include "MUI2.nsh"

!ifndef VERSAO
  !define VERSAO "0.1.1"
!endif
!define REG "Software\Microsoft\Windows\CurrentVersion\Uninstall\AsterLink"

Name "ASTERLINK"
OutFile "${SAIDA}"
InstallDir "$LOCALAPPDATA\Programs\AsterLink"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "${__FILEDIR__}\..\src-tauri\icons\icon.ico"
!define MUI_UNICON "${__FILEDIR__}\..\src-tauri\icons\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\AsterLink.exe"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"

VIProductVersion "${VERSAO}.0"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "ProductName" "ASTERLINK"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "FileDescription" "Instalador do ASTERLINK"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "FileVersion" "${VERSAO}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "ProductVersion" "${VERSAO}"
VIAddVersionKey /LANG=${LANG_PORTUGUESEBR} "LegalCopyright" "MIT"

Section
  SetOutPath "$INSTDIR"
  File "/oname=AsterLink.exe" "${EXE}"
  ; Só o instalador dos amigos traz o endereço do servidor.
  !ifdef SERVIDOR
    File "/oname=servidor.txt" "${SERVIDOR}"
  !endif
  WriteUninstaller "$INSTDIR\desinstalar.exe"
  CreateShortcut "$SMPROGRAMS\ASTERLINK.lnk" "$INSTDIR\AsterLink.exe"
  CreateShortcut "$DESKTOP\ASTERLINK.lnk" "$INSTDIR\AsterLink.exe"
  WriteRegStr HKCU "${REG}" "DisplayName" "ASTERLINK"
  WriteRegStr HKCU "${REG}" "DisplayVersion" "${VERSAO}"
  WriteRegStr HKCU "${REG}" "DisplayIcon" "$INSTDIR\AsterLink.exe"
  WriteRegStr HKCU "${REG}" "UninstallString" '"$INSTDIR\desinstalar.exe"'
  WriteRegDWORD HKCU "${REG}" "NoModify" 1
  WriteRegDWORD HKCU "${REG}" "NoRepair" 1
SectionEnd

; Perfis e mods em %APPDATA%\AsterLink ficam.
Section "Uninstall"
  Delete "$INSTDIR\AsterLink.exe"
  Delete "$INSTDIR\servidor.txt"
  Delete "$INSTDIR\desinstalar.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\ASTERLINK.lnk"
  Delete "$DESKTOP\ASTERLINK.lnk"
  DeleteRegKey HKCU "${REG}"
SectionEnd
