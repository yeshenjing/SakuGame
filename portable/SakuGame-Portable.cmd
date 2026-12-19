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

rem ---- WebView2 Runtime check (silent/fast path when already installed) ----
set "WV2_GUID={F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
reg query "HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\%WV2_GUID%" /v pv >nul 2>nul
if not errorlevel 1 goto :launch
reg query "HKCU\Software\Microsoft\EdgeUpdate\Clients\%WV2_GUID%" /v pv >nul 2>nul
if not errorlevel 1 goto :launch

echo [SakuGame] Microsoft Edge WebView2 Runtime was not found.
echo SakuGame needs WebView2 Runtime to display its window.
echo.
set "WV2_SETUP=%APP_DIR%SakuRuntime\MicrosoftEdgeWebview2Setup.exe"
if not exist "%WV2_SETUP%" goto :webview2_download
choice /C YN /M "Install WebView2 Runtime now with the bundled installer"
if errorlevel 2 goto :webview2_download
echo Installing WebView2 Runtime, please wait...
start "" /wait "%WV2_SETUP%" /silent /install
goto :webview2_recheck

:webview2_download
choice /C YN /M "Open the official WebView2 download page in your browser"
if errorlevel 2 goto :webview2_missing
start "" "https://developer.microsoft.com/en-us/microsoft-edge/webview2/"
goto :webview2_missing

:webview2_recheck
reg query "HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\%WV2_GUID%" /v pv >nul 2>nul
if not errorlevel 1 goto :launch
reg query "HKCU\Software\Microsoft\EdgeUpdate\Clients\%WV2_GUID%" /v pv >nul 2>nul
if not errorlevel 1 goto :launch

:webview2_missing
echo.
echo WebView2 Runtime is still not installed.
echo Please install WebView2 Runtime, then run SakuGame again.
pause
exit /b 1

:launch
pushd "%APP_DIR%" >nul
start "" "%APP_DIR%SakuGame.exe"
popd >nul
endlocal
