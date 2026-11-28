@echo off
rem keypen: lanzador portable de Windows que vive en la raíz del pendrive.
rem Uso:  E:\keypen.cmd <comando>   (E: = la letra de tu pendrive)
rem
rem Se ejecuta SIEMPRE una copia del programa (nunca de las credenciales) desde
rem una carpeta privada del usuario: si corriera desde el pendrive, al sacarlo
rem Windows terminaría keypen antes de que pudiera cerrar los procesos con
rem credenciales. Cada vez con un nombre distinto, porque Windows no deja
rem reemplazar un programa que está en marcha (p. ej. el vigilante de keypen-load).
setlocal
set "BIN=%~dp0.keypen\bin\keypen-windows-x86_64.exe"
if not exist "%BIN%" (
  echo keypen: falta %BIN% en el pendrive 1>&2
  exit /b 1
)
set "CACHE=%LOCALAPPDATA%\keypen\cache"
if not exist "%CACHE%" mkdir "%CACHE%" || exit /b 1
rem Copias de otras veces (las que siguen en marcha no se pueden borrar y se quedan).
del /q "%CACHE%\keypen-*.exe" >nul 2>&1
set "EXE=%CACHE%\keypen-%RANDOM%%RANDOM%.exe"
copy /y "%BIN%" "%EXE%" >nul || exit /b 1
set "KEYPEN_HOME=%~dp0"
"%EXE%" %*
set "RC=%ERRORLEVEL%"
del /q "%EXE%" >nul 2>&1
exit /b %RC%
