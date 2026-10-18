@echo off
title NovaDesk Ultra - Remote Desktop
cd /d "%~dp0"

echo ========================================================
echo           AVVIO NOVADESK ULTRA (ZERO LIMITI)
echo ========================================================
echo.
echo Controllo ambiente Python...
python --version >nul 2>&1
if %errorlevel% neq 0 (
    echo [ERRORE] Python non e installato o non e presente nel PATH!
    pause
    exit /b 1
)

echo Avvio del server NovaDesk in corso...
start http://localhost:7860
python server.py

pause
