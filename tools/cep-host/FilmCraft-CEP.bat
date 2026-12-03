@echo off
rem Opens FilmCraft (target\release\filmcraft.exe) with the CEP extensions panel host.
rem Extra arguments go to FilmCraft, e.g.:  FilmCraft-CEP.bat "D:\Projetos\meu.fcproj"
rem CEP_DISPLAY=2 puts the panels on the second screen (default: the primary one).
cd /d "%~dp0"
start "" "%~dp0node_modules\electron\dist\electron.exe" "%~dp0." %*
