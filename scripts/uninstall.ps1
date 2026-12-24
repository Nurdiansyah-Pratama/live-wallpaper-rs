param(
    [switch]$PurgeConfig
)

$ErrorActionPreference = 'Stop'

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\LiveWallpaper'
$daemonExe = Join-Path $installDir 'wallpaper_daemon.exe'
$startMenuPrograms = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$mainShortcut = Join-Path $startMenuPrograms 'Live Wallpaper.lnk'
$startMenuSub = Join-Path $startMenuPrograms 'Live Wallpaper'
$commonShortcut = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Live Wallpaper.lnk'
$configDir = Join-Path $env:APPDATA 'LiveWallpaper'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

# Gracefully ask daemon to exit so tray icon disappears and desktop repaints cleanly
if (Test-Path $daemonExe) {
    Start-Process -FilePath $daemonExe -ArgumentList '--quit' -Wait -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 350
}
Get-Process -Name 'wallpaper_daemon','wallpaper_ui' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 200

# Remove Autostart registry entry
if (Get-ItemProperty -Path $runKey -Name 'LiveWallpaper' -ErrorAction SilentlyContinue) {
    Remove-ItemProperty -Path $runKey -Name 'LiveWallpaper' -ErrorAction SilentlyContinue
    Write-Host 'Removed Start with Windows entry.' -ForegroundColor Yellow
}

# Remove App Paths, FriendlyAppName, and Installed Apps registry keys
foreach ($regPath in @(
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\livewallpaper.exe',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\wallpaper_ui.exe',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths\wallpaper_daemon.exe',
    'HKCU:\Software\Classes\Applications\wallpaper_ui.exe',
    'HKCU:\Software\Classes\Applications\wallpaper_daemon.exe',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LiveWallpaper'
)) {
    if (Test-Path $regPath) {
        Remove-Item -Path $regPath -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Remove Start Menu shortcuts
if (Test-Path $mainShortcut) {
    Remove-Item -Path $mainShortcut -Force
    Write-Host "Removed Start Menu shortcut: $mainShortcut" -ForegroundColor Yellow
}
if (Test-Path $startMenuSub) {
    Remove-Item -Path $startMenuSub -Recurse -Force
    Write-Host "Removed Start Menu folder: $startMenuSub" -ForegroundColor Yellow
}
if (Test-Path $commonShortcut) {
    Remove-Item -Path $commonShortcut -Force -ErrorAction SilentlyContinue
}

# Remove installed binaries
if (Test-Path $installDir) {
    Remove-Item -Path $installDir -Recurse -Force
    Write-Host "Removed application directory: $installDir" -ForegroundColor Yellow
}

if ($PurgeConfig -and (Test-Path $configDir)) {
    Remove-Item -Path $configDir -Recurse -Force
    Write-Host "Removed configuration directory: $configDir" -ForegroundColor Yellow
}

# Refresh Windows Search cache
Stop-Process -Name 'SearchHost' -Force -ErrorAction SilentlyContinue

Write-Host 'Live Wallpaper has been uninstalled cleanly.' -ForegroundColor Green
