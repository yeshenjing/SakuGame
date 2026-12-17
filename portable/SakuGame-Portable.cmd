@echo off
setlocal
set "APP_DIR=%~dp0"

rem 首次运行若缺少便携标记则补上
if not exist "%APP_DIR%portable.flag" type nul > "%APP_DIR%portable.flag"

rem 把启动器所在盘的根目录映射为 Z:，让数据库里的 Z:\... 路径跨机器可用
if not exist "Z:\" (
  subst Z: "%~d0\"
  if errorlevel 1 (
    echo [SakuGame] Failed to map Z: to %~d0\.
    echo If Z: is already in use, edit this launcher and choose another drive letter.
    pause
    exit /b 1
  )
)

if not exist "%APP_DIR%SakuData" mkdir "%APP_DIR%SakuData"
if not defined WEBVIEW2_USER_DATA_FOLDER set "WEBVIEW2_USER_DATA_FOLDER=%APP_DIR%SakuData\WebView2"

pushd "%APP_DIR%" >nul
start "" "%APP_DIR%SakuGame.exe"
popd >nul
endlocal
