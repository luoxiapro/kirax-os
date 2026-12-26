; KiraX Studio — Windows 安装器（NSIS）
; 深空星球主题图标；产物 KiraXStudio_Setup.exe
; 用法：makensis -DSRCROOT=C:\path\to\space-os installer.nsi
Unicode True
RequestExecutionLevel admin

!ifndef SRCROOT
  !define SRCROOT "."
!endif

!define APP_NAME "KiraX Studio"
!define APP_EXE "KiraXStudio.exe"
!define APP_VERSION "0.1.0"

Name "${APP_NAME}"
OutFile "dist\KiraXStudio_${APP_VERSION}_setup.exe"
InstallDir "$PROGRAMFILES64\KiraXStudio"
InstallDirRegKey HKLM "Software\KiraXStudio" "InstallDir"
SetCompressor /SOLID lzma

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  SetOutPath "$INSTDIR"
  File "${SRCROOT}\space-studio\src-tauri\target\x86_64-pc-windows-gnu\release\${APP_EXE}"
  File "${SRCROOT}\space-studio\src-tauri\dist\WebView2Loader.dll"
  File "${SRCROOT}\README.md"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\KiraX Studio"
  CreateShortCut "$SMPROGRAMS\KiraX Studio\KiraX Studio.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$DESKTOP\KiraX Studio.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiraXStudio" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiraXStudio" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiraXStudio" "Publisher" "KiraX OS"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiraXStudio" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiraXStudio" "UninstallString" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\WebView2Loader.dll"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\KiraX Studio\KiraX Studio.lnk"
  Delete "$DESKTOP\KiraX Studio.lnk"
  RMDir "$SMPROGRAMS\KiraX Studio"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiraXStudio"
  DeleteRegKey HKLM "Software\KiraXStudio"
SectionEnd
