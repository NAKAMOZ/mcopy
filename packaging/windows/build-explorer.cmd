@echo off
setlocal
call "%~1\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
rc /nologo /i . /fo ExplorerCommand.res "%~dp0ExplorerCommand.rc"
if errorlevel 1 exit /b 1
cl /nologo /utf-8 /I. /std:c++17 /O2 /EHsc /MT /W4 /LD /DUNICODE /D_UNICODE /FI"%CD%\version.h" "%~dp0ExplorerCommand.cpp" ExplorerCommand.res /Fe:mcopyExplorer.dll /link /DYNAMICBASE /NXCOMPAT ole32.lib shell32.lib shlwapi.lib advapi32.lib uuid.lib runtimeobject.lib
if errorlevel 1 exit /b 1
cl /nologo /utf-8 /I. /std:c++17 /EHsc /MT /DUNICODE /D_UNICODE "%~dp0test-explorer.cpp" /Fe:test-explorer.exe /link ole32.lib
exit /b %ERRORLEVEL%
