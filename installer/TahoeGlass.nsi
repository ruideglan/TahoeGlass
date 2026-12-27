!include "MUI2.nsh"

Name "TahoeGlass"
OutFile "..\TahoeGlass-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\TahoeGlass"
RequestExecutionLevel user
Unicode true
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\TahoeGlass.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Iniciar TahoeGlass agora"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "PortugueseBR"

Section "TahoeGlass" SecMain
  SectionIn RO

  ; Fecha instancia anterior se estiver aberta
  nsExec::ExecToStack 'taskkill /IM TahoeGlass.exe /F'
  Sleep 400

  SetOutPath "$INSTDIR"
  File "..\dist\TahoeGlass.exe"
  File "..\dist\LICENSE"
  File "..\dist\README.md"

  SetOutPath "$INSTDIR\tahoe-icons"
  File "..\dist\tahoe-icons\*.png"

  ; Atalhos
  CreateDirectory "$SMPROGRAMS\TahoeGlass"
  CreateShortcut "$SMPROGRAMS\TahoeGlass\TahoeGlass.lnk" "$INSTDIR\TahoeGlass.exe"
  CreateShortcut "$SMPROGRAMS\TahoeGlass\Restaurar Barra do Windows.lnk" "$INSTDIR\TahoeGlass.exe" "--restore"
  CreateShortcut "$SMPROGRAMS\TahoeGlass\Desinstalar TahoeGlass.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\TahoeGlass.lnk" "$INSTDIR\TahoeGlass.exe"

  ; Persistencia na inicializacao do Windows (HKCU Run)
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TahoeGlass" '"$INSTDIR\TahoeGlass.exe"'

  ; Registro no Adicionar/Remover Programas (usuario atual)
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "DisplayName" "TahoeGlass"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "DisplayVersion" "0.3.0"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "Publisher" "TahoeGlass"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass" "NoRepair" 1

  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  ; Encerra e restaura a barra do Windows com seguranca
  nsExec::ExecToStack 'taskkill /IM TahoeGlass.exe /F'
  Sleep 300
  ExecWait '"$INSTDIR\TahoeGlass.exe" --restore'

  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "TahoeGlass"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\TahoeGlass"

  Delete "$DESKTOP\TahoeGlass.lnk"
  Delete "$SMPROGRAMS\TahoeGlass\TahoeGlass.lnk"
  Delete "$SMPROGRAMS\TahoeGlass\Restaurar Barra do Windows.lnk"
  Delete "$SMPROGRAMS\TahoeGlass\Desinstalar TahoeGlass.lnk"
  RMDir "$SMPROGRAMS\TahoeGlass"

  Delete "$INSTDIR\tahoe-icons\*.png"
  RMDir "$INSTDIR\tahoe-icons"
  Delete "$INSTDIR\TahoeGlass.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
