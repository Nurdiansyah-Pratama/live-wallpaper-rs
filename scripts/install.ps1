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
$icoSrc = Join-Path $repoRoot 'assets\live-wallpaper.ico'
$uninstallSrc = Join-Path $PSScriptRoot 'uninstall.ps1'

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
$icoDst = Join-Path $installDir 'live-wallpaper.ico'
$uninstallDst = Join-Path $installDir 'uninstall.ps1'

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
if (Test-Path $icoSrc) {
    Copy-Item -Path $icoSrc -Destination $icoDst -Force
}
if (Test-Path $uninstallSrc) {
    Copy-Item -Path $uninstallSrc -Destination $uninstallDst -Force
}

# Helper for setting System.AppUserModel.ID on .lnk files & notifying Windows Shell / Search
Add-Type @"
using System;
using System.Runtime.InteropServices;

public static class ShellSearchHelper {
    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    public struct PROPERTYKEY {
        public Guid fmtid;
        public uint pid;
    }

    [StructLayout(LayoutKind.Explicit)]
    public struct PROPVARIANT {
        [FieldOffset(0)] public ushort vt;
        [FieldOffset(8)] public IntPtr pwszVal;
    }

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    public class ShellLink {}

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
    public interface IShellLinkW {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszFile, int cch, IntPtr pfd, uint fFlags);
        void GetIDList(out IntPtr ppidl);
        void SetIDList(IntPtr pidl);
        void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszName, int cch);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string pszName);
        void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszDir, int cch);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string pszDir);
        void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszArgs, int cch);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string pszArgs);
        void GetHotkey(out ushort pwHotkey);
        void SetHotkey(ushort wHotkey);
        void GetShowCmd(out int piShowCmd);
        void SetShowCmd(int iShowCmd);
        void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszIconPath, int cch, out int piIcon);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string pszIconPath, int iIcon);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string pszPathRel, uint dwReserved);
        void Resolve(IntPtr hwnd, uint fFlags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string pszFile);
    }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99")]
    public interface IPropertyStore {
        uint GetCount(out uint cProps);
        uint GetAt(uint iProp, out PROPERTYKEY pkey);
        uint GetValue(ref PROPERTYKEY key, out PROPVARIANT pv);
        uint SetValue(ref PROPERTYKEY key, ref PROPVARIANT pv);
        uint Commit();
    }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("0000010B-0000-0000-C000-000000000046")]
    public interface IPersistFile {
        void GetClassID(out Guid pClassID);
        [PreserveSig] int IsDirty();
        void Load([MarshalAs(UnmanagedType.LPWStr)] string pszFileName, uint dwMode);
        void Save([MarshalAs(UnmanagedType.LPWStr)] string pszFileName, [MarshalAs(UnmanagedType.Bool)] bool fRemember);
        void SaveCompleted([MarshalAs(UnmanagedType.LPWStr)] string pszFileName);
        void GetCurFile([MarshalAs(UnmanagedType.LPWStr)] out string ppszFileName);
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    public static extern void SHChangeNotify(uint wEventId, uint uFlags, string dwItem1, IntPtr dwItem2);

    public static void CreateShortcutWithAumid(
        string shortcutPath,
        string targetPath,
        string workingDir,
        string description,
        string iconPath,
        int iconIndex,
        string appUserModelId
    ) {
        var link = (IShellLinkW)new ShellLink();
        link.SetPath(targetPath);
        link.SetWorkingDirectory(workingDir);
        link.SetDescription(description);
        link.SetIconLocation(iconPath, iconIndex);

        var propStore = (IPropertyStore)link;
        var key = new PROPERTYKEY {
            fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"),
            pid = 5 // System.AppUserModel.ID
        };
        var pv = new PROPVARIANT {
            vt = 31, // VT_LPWSTR
            pwszVal = Marshal.StringToCoTaskMemUni(appUserModelId)
        };
        try {
            propStore.SetValue(ref key, ref pv);
            propStore.Commit();
        } finally {
            Marshal.FreeCoTaskMem(pv.pwszVal);
        }

        var file = (IPersistFile)link;
        file.Save(shortcutPath, true);
    }

    public static void NotifyShellSearch(string dir1, string dir2) {
        const uint SHCNE_UPDATEDIR = 0x00001000;
        const uint SHCNE_ASSOCCHANGED = 0x08000000;
        const uint SHCNF_PATHW = 0x0005;
        const uint SHCNF_IDLIST = 0x0000;
        SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, dir1, IntPtr.Zero);
        if (!string.IsNullOrEmpty(dir2)) {
            SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, dir2, IntPtr.Zero);
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, null, IntPtr.Zero);
    }
}
"@

# 1. Start Menu shortcuts:
#    - Top-level "Live Wallpaper.lnk" -> launches Settings UI (primary Windows Search match!)
#    - Subfolder "Live Wallpaper\Live Wallpaper Daemon.lnk" -> headless tray daemon
$startMenuPrograms = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$startMenuSub = Join-Path $startMenuPrograms 'Live Wallpaper'
New-Item -ItemType Directory -Path $startMenuSub -Force | Out-Null

# Remove legacy duplicate shortcuts from earlier installs
Remove-Item -Path (Join-Path $startMenuSub 'Live Wallpaper.lnk') -ErrorAction SilentlyContinue
Remove-Item -Path (Join-Path $startMenuSub 'Live Wallpaper Settings.lnk') -ErrorAction SilentlyContinue

$iconTarget = if (Test-Path $icoDst) { $icoDst } else { $uiDst }

$mainShortcut = Join-Path $startMenuPrograms 'Live Wallpaper.lnk'
[ShellSearchHelper]::CreateShortcutWithAumid(
    $mainShortcut,
    $uiDst,
    $installDir,
    'Ultra-lightweight native Windows Live Wallpaper',
    $iconTarget,
    0,
    'NurdiansyahPratama.LiveWallpaper'
)

$daemonShortcut = Join-Path $startMenuSub 'Live Wallpaper Daemon.lnk'
[ShellSearchHelper]::CreateShortcutWithAumid(
    $daemonShortcut,
    $daemonDst,
    $installDir,
    'Start Live Wallpaper background tray daemon',
    $iconTarget,
    0,
    'NurdiansyahPratama.LiveWallpaper.Daemon'
)

# If running as Administrator, also place shortcut in All Users Start Menu (indexed by WSearch)
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($isAdmin) {
    $commonShortcut = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Live Wallpaper.lnk'
    Copy-Item -Path $mainShortcut -Destination $commonShortcut -Force
}

# 2. Register HKCU App Paths (enables Win+R "livewallpaper" and improves Windows Search app resolution)
$appPathsRoot = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\App Paths'
foreach ($entry in @(
    @{ Key = 'livewallpaper.exe'; Target = $uiDst },
    @{ Key = 'wallpaper_ui.exe'; Target = $uiDst },
    @{ Key = 'wallpaper_daemon.exe'; Target = $daemonDst }
)) {
    $k = Join-Path $appPathsRoot $entry.Key
    New-Item -Path $k -Force | Out-Null
    Set-ItemProperty -Path $k -Name '(default)' -Value $entry.Target
    Set-ItemProperty -Path $k -Name 'Path' -Value $installDir
}

# 3. Register FriendlyAppName under HKCU\Software\Classes\Applications
$uiAppClass = 'HKCU:\Software\Classes\Applications\wallpaper_ui.exe'
New-Item -Path $uiAppClass -Force | Out-Null
Set-ItemProperty -Path $uiAppClass -Name 'FriendlyAppName' -Value 'Live Wallpaper'

$daemonAppClass = 'HKCU:\Software\Classes\Applications\wallpaper_daemon.exe'
New-Item -Path $daemonAppClass -Force | Out-Null
Set-ItemProperty -Path $daemonAppClass -Name 'FriendlyAppName' -Value 'Live Wallpaper Daemon'

# 4. Register in Installed Apps (HKCU Uninstall) so it shows up in Windows Settings -> Apps & Windows Search
$uninstallReg = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\LiveWallpaper'
New-Item -Path $uninstallReg -Force | Out-Null
$totalKb = [int][math]::Ceiling(((Get-Item $daemonDst).Length + (Get-Item $uiDst).Length) / 1KB)
Set-ItemProperty -Path $uninstallReg -Name 'DisplayName' -Value 'Live Wallpaper'
Set-ItemProperty -Path $uninstallReg -Name 'DisplayVersion' -Value '0.1.0'
Set-ItemProperty -Path $uninstallReg -Name 'Publisher' -Value 'Nurdiansyah Pratama'
Set-ItemProperty -Path $uninstallReg -Name 'InstallLocation' -Value $installDir
Set-ItemProperty -Path $uninstallReg -Name 'DisplayIcon' -Value "$uiDst,0"
Set-ItemProperty -Path $uninstallReg -Name 'UninstallString' -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$uninstallDst`""
Set-ItemProperty -Path $uninstallReg -Name 'URLInfoAbout' -Value 'https://github.com/Nurdiansyah-Pratama/live-wallpaper-rs'
Set-ItemProperty -Path $uninstallReg -Name 'EstimatedSize' -Type DWord -Value $totalKb
Set-ItemProperty -Path $uninstallReg -Name 'NoModify' -Type DWord -Value 1
Set-ItemProperty -Path $uninstallReg -Name 'NoRepair' -Type DWord -Value 1

if ($Autostart) {
    $runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    Set-ItemProperty -Path $runKey -Name 'LiveWallpaper' -Value "`"$daemonDst`""
    Write-Host 'Enabled Start with Windows (HKCU Run).' -ForegroundColor Green
}

# 5. Notify Shell & refresh Windows 11 SearchHost cache so "Live Wallpaper" appears immediately
[ShellSearchHelper]::NotifyShellSearch($startMenuPrograms, $startMenuSub)
Stop-Process -Name 'SearchHost' -Force -ErrorAction SilentlyContinue

Write-Host ''
Write-Host "Installed Live Wallpaper to: $installDir" -ForegroundColor Green
Get-Item $daemonDst, $uiDst | Select-Object Name, @{Name='SizeKB';Expression={[math]::Round($_.Length / 1KB, 2)}} | Format-Table -AutoSize
Write-Host "Windows Search / Start Menu shortcut: $mainShortcut" -ForegroundColor Green
Write-Host 'Registered in App Paths (Win+R: livewallpaper), Installed Apps, and refreshed Windows Search cache.' -ForegroundColor Green

if ($Launch) {
    Start-Process -FilePath $daemonDst -WorkingDirectory $installDir
    Write-Host 'Started wallpaper_daemon.exe in System Tray.' -ForegroundColor Cyan
}
