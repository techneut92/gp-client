@echo off
rem Stands for the service and the service manager in the form for tests: writes down what it was asked, and fails
rem when the test wants that.
echo %1>>"%~dp0..\service.log"
echo service.cmd was asked to %1
if exist "%~dp0..\fail-%1" exit /b 7
exit /b 0
