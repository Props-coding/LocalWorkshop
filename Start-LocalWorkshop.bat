@echo off
setlocal
cd /d "%~dp0"

:: Verify Python is available
where python >nul 2>nul
if errorlevel 1 (
    echo [LocalWorkshop] Error: Python was not found on your PATH.
    pause
    exit /b 1
)

:: Quick dependency check (auto-installs requirements on first run if needed)
python -c "import fastapi, uvicorn, webview, httpx, pydantic" >nul 2>nul
if errorlevel 1 (
    echo [LocalWorkshop] Installing required Python packages...
    python -m pip install -r requirements.txt
    if errorlevel 1 (
        echo [LocalWorkshop] Failed to install dependencies.
        pause
        exit /b 1
    )
)

:: Launch windowless via pythonw.exe so no CMD window stays open behind the app
where pythonw >nul 2>nul
if errorlevel 1 (
    python run.py
) else (
    start "" pythonw run.py
)
