; Instalador do ASTERLINK. Gerado por installer\gerar.ps1:
;   /DEXE=<asterlink.exe>  /DSAIDA=<instalador>  [/DSERVIDOR=<convite.txt>]
; Instala só para o usuário atual, sem pedir administrador.
Unicode true
!include "MUI2.nsh"

!ifndef VERSAO
  !define VERSAO "1.6.0"
!endif
!define REG "Software\Microsoft\Windows\CurrentVersion\Uninstall\AsterLink"

!include "FileFunc.nsh"
; Ligado pelo botão "Atualizar" do app (/S /ATUALIZAR).
Var Atualizando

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

Function .onInit
  StrCpy $Atualizando 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ATUALIZAR" $1
  ${IfNot} ${Errors}
    StrCpy $Atualizando 1
  ${EndIf}
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  ; O app que pediu a atualização ainda está fechando: espera soltar o arquivo.
  ${If} $Atualizando == 1
    StrCpy $2 0
    ${Do}
      Delete "$INSTDIR\AsterLink.exe"
      ${IfNotThen} ${FileExists} "$INSTDIR\AsterLink.exe" ${|} ${ExitDo} ${|}
      IntOp $2 $2 + 1
      ${If} $2 > 60
        Abort
      ${EndIf}
      Sleep 500
    ${Loop}
  ${EndIf}
  File "/oname=AsterLink.exe" "${EXE}"
  ; Só o instalador dos amigos traz o endereço do servidor.
  !ifdef SERVIDOR
    File "/oname=servidor.txt" "${SERVIDOR}"
  !endif
  WriteUninstaller "$INSTDIR\desinstalar.exe"
  ; Numa atualização, não recria o atalho que a pessoa apagou.
  ${If} $Atualizando == 0
    CreateShortcut "$SMPROGRAMS\ASTERLINK.lnk" "$INSTDIR\AsterLink.exe"
    CreateShortcut "$DESKTOP\ASTERLINK.lnk" "$INSTDIR\AsterLink.exe"
  ${EndIf}
  WriteRegStr HKCU "${REG}" "DisplayName" "ASTERLINK"
  WriteRegStr HKCU "${REG}" "DisplayVersion" "${VERSAO}"
  WriteRegStr HKCU "${REG}" "DisplayIcon" "$INSTDIR\AsterLink.exe"
  WriteRegStr HKCU "${REG}" "UninstallString" '"$INSTDIR\desinstalar.exe"'
  WriteRegDWORD HKCU "${REG}" "NoModify" 1
  WriteRegDWORD HKCU "${REG}" "NoRepair" 1
  ${If} $Atualizando == 1
    Exec '"$INSTDIR\AsterLink.exe"'
  ${EndIf}
SectionEnd

; Perfis e mods em %APPDATA%\AsterLink ficam.
Section "Uninstall"
  ; Com o app na bandeja o arquivo fica preso e sobraria na pasta.
  ${Do}
    ClearErrors
    Delete "$INSTDIR\AsterLink.exe"
    ${IfNot} ${Errors}
      ${ExitDo}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Feche o ASTERLINK antes de continuar: clique com o direito no ícone perto do relógio e escolha Sair." /SD IDCANCEL IDRETRY +2
    Abort
  ${Loop}
  Delete "$INSTDIR\servidor.txt"
  Delete "$INSTDIR\desinstalar.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\br.asterlink.app"
  Delete "$SMPROGRAMS\ASTERLINK.lnk"
  Delete "$DESKTOP\ASTERLINK.lnk"
  DeleteRegKey HKCU "${REG}"
  ; Cache do WebView2 que a janela do instalador deixa.
  RMDir /r "$LOCALAPPDATA\br.asterlink.instalador"
SectionEnd
