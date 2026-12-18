param(
    [switch]$Rebuild,
    [switch]$Autostart,
    [switch]$Launch
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $repoRoot 'target\release'
$daemonSrc = Join-Path $releaseDir 'wallpaper_daemon.exe'
$uiSrc = Join-Path $releaseDir 'wallpaper_ui.exe'

if ($Rebuild -or -not (Test-Path $daemonSrc) -or -not (Test-Path $uiSrc)) {
    Write-Host 'Building optimized release binaries...' -ForegroundColor Cyan
    Push-Location $repoRoot
    try {
        cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\LiveWallpaper'
$daemonDst = Join-Path $installDir 'wallpaper_daemon.exe'
$uiDst = Join-Path $installDir 'wallpaper_ui.exe'

# Gracefully stop any running instance before replacing binaries
if (Test-Path $daemonDst) {
    Start-Process -FilePath $daemonDst -ArgumentList '--quit' -Wait -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}
Get-Process -Name 'wallpaper_daemon','wallpaper_ui' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 200

New-Item -ItemType Directory -Path $installDir -Force | Out-Null
Copy-Item -Path $daemonSrc -Destination $daemonDst -Force
Copy-Item -Path $uiSrc -Destination $uiDst -Force

# Create Start Menu shortcuts
$startMenuDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Live Wallpaper'
New-Item -ItemType Directory -Path $startMenuDir -Force | Out-Null

$wsh = New-Object -ComObject WScript.Shell

$daemonLink = $wsh.CreateShortcut((Join-Path $startMenuDir 'Live Wallpaper.lnk'))
$daemonLink.TargetPath = $daemonDst
$daemonLink.WorkingDirectory = $installDir
$daemonLink.Description = 'Ultra-lightweight Live Wallpaper Daemon'
$daemonLink.Save()

$uiLink = $wsh.CreateShortcut((Join-Path $startMenuDir 'Live Wallpaper Settings.lnk'))
$uiLink.TargetPath = $uiDst
$uiLink.WorkingDirectory = $installDir
$uiLink.Description = 'Configure Live Wallpaper video, FPS, volume, and Smart Pause'
$uiLink.Save()

if ($Autostart) {
    $runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    Set-ItemProperty -Path $runKey -Name 'LiveWallpaper' -Value "`"$daemonDst`""
    Write-Host 'Enabled Start with Windows (HKCU Run).' -ForegroundColor Green
}

Write-Host ''
Write-Host "Installed Live Wallpaper to: $installDir" -ForegroundColor Green
Get-Item $daemonDst, $uiDst | Select-Object Name, @{Name='SizeKB';Expression={[math]::Round($_.Length / 1KB, 2)}} | Format-Table -AutoSize
Write-Host "Start Menu shortcuts created in: $startMenuDir" -ForegroundColor Green

if ($Launch) {
    Start-Process -FilePath $daemonDst -WorkingDirectory $installDir
    Write-Host 'Started wallpaper_daemon.exe in System Tray.' -ForegroundColor Cyan
}
