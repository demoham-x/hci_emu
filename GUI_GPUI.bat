@echo off
setlocal
REM Launch the RSCode-style Rust + GPUI HCIEMU Workbench
REM (Auto-spawns the Python Bumble JSON-RPC daemon in the background and stops it on exit)

set "REPO_DIR=%~dp0"
set "PATH=C:\Program Files\Rust stable MSVC 1.100\bin;%PATH%"

if exist "%REPO_DIR%ui-gpui\target\release\hciemu-gpui.exe" (
    "%REPO_DIR%ui-gpui\target\release\hciemu-gpui.exe"
) else if exist "%REPO_DIR%ui-gpui\target\debug\hciemu-gpui.exe" (
    "%REPO_DIR%ui-gpui\target\debug\hciemu-gpui.exe"
) else (
    cargo run --manifest-path "%REPO_DIR%ui-gpui\Cargo.toml"
)
endlocal
