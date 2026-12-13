# Runs inside the real ConPTY in Windows PowerShell, without profiles.
$ErrorActionPreference = 'Stop'
$server = [System.Diagnostics.Process]::GetProcessById([int]$env:TUI_LIPAN_SERVER_PID)
$loaded = @($server.Modules | Where-Object { $_.ModuleName -ieq 'conpty.dll' })
if ($loaded.Count -ne 1 -or $loaded[0].FileName -ine $env:TUI_LIPAN_CONPTY_DLL) {
    throw 'The server did not load the staged conpty.dll.'
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ProbeConsole {
    [DllImport("kernel32.dll")] public static extern IntPtr GetStdHandle(int id);
    [DllImport("kernel32.dll")] public static extern bool GetConsoleMode(IntPtr handle, out uint mode);
    [DllImport("kernel32.dll")] public static extern bool SetConsoleMode(IntPtr handle, uint mode);
}
'@
$stdout = [ProbeConsole]::GetStdHandle(-11)
[uint32]$mode = 0
if (-not [ProbeConsole]::GetConsoleMode($stdout, [ref]$mode)) { throw 'GetConsoleMode failed' }
# ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING
if (-not [ProbeConsole]::SetConsoleMode($stdout, ($mode -bor 5))) { throw 'SetConsoleMode failed' }
[Console]::WriteLine('READY')
$line = [Console]::ReadLine()
[Console]::Write($env:TUI_LIPAN_TEST_IMAGE)
[Console]::WriteLine("ACK-$line-$([Console]::WindowHeight) $([Console]::WindowWidth)")
$line = [Console]::ReadLine()
[Console]::WriteLine("DONE-$line")
