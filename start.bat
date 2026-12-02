@echo off
setlocal
wsl -e bash -lc "cd \"$(wslpath '%~dp0')\" && ./run.sh %*"
