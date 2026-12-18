param(
    [switch]$PurgeConfig
)

$ErrorActionPreference = 'Stop'

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\LiveWallpaper'
$daemonExe = Join-Path $installDir 'wallpaper_daemon.exe'
$startMenuDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Live Wallpaper'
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

# Remove Start Menu shortcuts
if (Test-Path $startMenuDir) {
    Remove-Item -Path $startMenuDir -Recurse -Force
    Write-Host "Removed Start Menu shortcuts: $startMenuDir" -ForegroundColor Yellow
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

Write-Host 'Live Wallpaper has been uninstalled cleanly.' -ForegroundColor Green
