# Does the installer give an app that starts and stays? Installs it without a
# question, lets it run for a minute and takes a picture of its window.
#
#   scripts/try-windows.ps1 -Installer moru_2.2.0_x64-setup.exe -Version 2.2.0 `
#     -Before moru_2.1.1_x64-setup.exe -Out pictures
#
# With -Before that version is installed first, used, and replaced the way the
# app's own updater replaces it. For a throwaway computer: it removes moru and
# its data between the two.
param(
    [Parameter(Mandatory)] [string] $Installer,
    [Parameter(Mandatory)] [string] $Version,
    [string] $Before,
    [string] $Out = 'pictures',
    [int] $Seconds = 60
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\moru 2'
$Data = Join-Path $env:LOCALAPPDATA 'gg.moru.workbench'
New-Item -ItemType Directory -Force $Out | Out-Null

Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Window {
    [StructLayout(LayoutKind.Sequential)] public struct Box { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Box box);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr canvas, uint how);
}
'@

function Install([string] $File, [string[]] $How) {
    Write-Host "Installing $(Split-Path $File -Leaf) $How"
    $setup = Start-Process $File -ArgumentList $How -PassThru
    [void] $setup.Handle # Without it the exit code is lost.
    # -Wait would also wait for the app the installer starts again.
    if (-not $setup.WaitForExit(180000)) { throw 'the installer did not end in three minutes' }
    if ($setup.ExitCode -ne 0) { throw "the installer ended with $($setup.ExitCode)" }
}

function Get-Program {
    $folder = (Get-ItemProperty $Entry).InstallLocation.Trim('"')
    Join-Path $folder 'moru2.exe'
}

function Assert-Version([string] $Expected) {
    $shown = (Get-ItemProperty $Entry).DisplayVersion
    if ($shown -ne $Expected) { throw "installed is $shown, not $Expected" }
}

# The whole window, also what lies outside a small screen. A window nothing
# was drawn into has one colour or two.
function Save-Picture([Diagnostics.Process] $App, [string] $Name) {
    $box = New-Object Window+Box
    [void] [Window]::GetWindowRect($App.MainWindowHandle, [ref] $box)
    $picture = New-Object Drawing.Bitmap ($box.Right - $box.Left), ($box.Bottom - $box.Top)
    $canvas = [Drawing.Graphics]::FromImage($picture)
    $device = $canvas.GetHdc()
    $drawn = [Window]::PrintWindow($App.MainWindowHandle, $device, 2)
    $canvas.ReleaseHdc($device)
    $picture.Save((Join-Path (Resolve-Path $Out) "$Name.png"))
    $colours = @{}
    for ($x = 4; $x -lt $picture.Width; $x += 6) {
        for ($y = 40; $y -lt $picture.Height; $y += 6) { $colours[$picture.GetPixel($x, $y).ToArgb()] = $true }
    }
    Write-Host "$Name`: $($picture.Width)x$($picture.Height), $($colours.Count) colours"
    if (-not $drawn -or $colours.Count -lt 12) { throw "$Name`: nothing is drawn in the window" }
}

# Runs on for $For seconds, shows a window and answers.
function Watch-App([Diagnostics.Process] $App, [string] $Name, [int] $For) {
    for ($second = 0; $second -lt $For; $second++) {
        Start-Sleep 1
        $App.Refresh()
        if ($App.HasExited) { throw "$Name`: ended by itself after $second s" }
    }
    if ($App.MainWindowHandle -eq [IntPtr]::Zero) { throw "$Name`: no window after $For s" }
    if (-not $App.Responding) { throw "$Name`: does not answer" }
    Save-Picture $App $Name
}

function Close-App([Diagnostics.Process] $App) {
    [void] $App.CloseMainWindow()
    if (-not $App.WaitForExit(15000)) { $App.Kill(); $App.WaitForExit() }
}

# A panic doesn't always end the app.
function Assert-Log([string] $Name) {
    $log = Join-Path $Data 'logs\moru.log'
    if (-not (Test-Path $log)) { throw "$Name`: wrote no log" }
    Copy-Item $log (Join-Path $Out "$Name.log")
    Get-Content $log -Tail 40 | Write-Host
    if (Select-String -Path $log -Pattern 'panicked at' -Quiet) { throw "$Name`: panicked" }
}

try {
    if ($Before) {
        Install $Before '/S'
        $app = Start-Process (Get-Program) -PassThru
        Watch-App $app 'before' 20
        Close-App $app

        # What a person chose has to be there afterwards.
        $file = Join-Path $Data 'workbench.json'
        $kept = Get-Content $file -Raw | ConvertFrom-Json
        $kept.settings.ui_locale = 'ja'
        [IO.File]::WriteAllText($file, ($kept | ConvertTo-Json -Depth 32))

        # The updater runs the installer with these; /R starts the app again.
        Install $Installer '/P', '/R', '/UPDATE'
        Assert-Version $Version
        $app = $null
        for ($second = 0; $second -lt 30 -and -not $app; $second++) {
            Start-Sleep 1
            $app = Get-Process moru2 -ErrorAction SilentlyContinue | Select-Object -First 1
        }
        if (-not $app) { throw 'updated: did not start again' }
        Watch-App $app 'updated' $Seconds
        Close-App $app
        Assert-Log 'updated'
        $now = Get-Content $file -Raw | ConvertFrom-Json
        if ($now.settings.ui_locale -ne 'ja' -or $now.installation_id -ne $kept.installation_id) {
            throw 'updated: the settings are gone'
        }

        Start-Process (Join-Path (Split-Path (Get-Program)) 'uninstall.exe') -ArgumentList '/S' -Wait
        for ($second = 0; $second -lt 30 -and (Test-Path $Entry); $second++) { Start-Sleep 1 }
        Remove-Item -Recurse -Force $Data
    }

    Install $Installer '/S'
    Assert-Version $Version
    $app = Start-Process (Get-Program) -PassThru
    Watch-App $app 'installed' $Seconds
    Close-App $app
    Assert-Log 'installed'
    Write-Host 'It starts, stays and shows its window.'
}
catch {
    # What the screen shows says more than the message.
    $screen = New-Object Drawing.Bitmap 1920, 1080
    [Drawing.Graphics]::FromImage($screen).CopyFromScreen(0, 0, 0, 0, $screen.Size)
    $screen.Save((Join-Path (Resolve-Path $Out) 'screen.png'))
    $log = Join-Path $Data 'logs\moru.log'
    if (Test-Path $log) { Copy-Item $log $Out; Get-Content $log -Tail 40 | Write-Host }
    throw
}
