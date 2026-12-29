@echo off
chcp 65001 >nul
set "EXE=%~dp0router-xray-panel-windows-x64.exe"
if not exist "%EXE%" set "EXE=%~dp0router-xray-panel.exe"
if not exist "%EXE%" set "EXE=%~dp0..\target\release\router-xray-panel.exe"
if not exist "%EXE%" (
    echo [ERROR] router-xray-panel.exe не найден рядом с этим .bat файлом!
    pause
    exit /b 1
)
"%EXE%" --cli
