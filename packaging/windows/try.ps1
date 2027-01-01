# Installs the app on a Windows machine nobody else uses, tries it, takes pictures and removes it again. For CI.
#   try.ps1 -Installer Word-Flow-Setup-0.1.0.exe -Out pictures [-Dev dev.exe]
param([string]$Installer, [string]$Out, [string]$Dev)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path $Installer).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$app = "$env:LOCALAPPDATA\Programs\Word Flow"
$exe = "$app\word-flow.exe"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.mghhrn.wordflow'
$script:failed = @()

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Native {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    public static void Down(byte key, bool extended) { keybd_event(key, 0, extended ? 1u : 0u, UIntPtr.Zero); }
    public static void Up(byte key, bool extended) { keybd_event(key, 0, extended ? 3u : 2u, UIntPtr.Zero); }
}
'@
[Native]::SetProcessDPIAware() | Out-Null

function Check([string]$what, [bool]$ok) {
    Write-Host ("{0}  {1}" -f $(if ($ok) { 'ok    ' } else { 'FAILED' }), $what)
    if (-not $ok) { $script:failed += $what }
}
function Picture([string]$name) {
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    $graphics = [System.Drawing.Graphics]::FromImage($picture)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $picture.Save("$Out\$name.png")
    $graphics.Dispose(); $picture.Dispose()
}
function WaitFor([scriptblock]$condition, [int]$seconds = 20) {
    $until = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $until) { if (& $condition) { return $true }; Start-Sleep -Milliseconds 200 }
    return $false
}
function Running { @(Get-Process word-flow -ErrorAction SilentlyContinue) }
function Tap([byte[]]$keys) {
    foreach ($key in $keys) { [Native]::Down($key, $false) }
    [array]::Reverse($keys)
    foreach ($key in $keys) { [Native]::Up($key, $false) }
}

# What a person sees first.
$wizard = Start-Process $Installer -PassThru
Start-Sleep 4
Picture '01-installer'
Stop-Process -Id $wizard.Id -Force
Start-Sleep 1

$install = Start-Process $Installer '/S' -Wait -PassThru
Check 'the installer ends well' ($install.ExitCode -eq 0)
foreach ($file in 'word-flow.exe', 'licences.txt', 'uninstall.exe', 'models\en-ru-uk.tzf', 'models\fa.tzf', 'models\silero_vad.onnx', 'test\jfk.wav') {
    Check "installed: $file" (Test-Path "$app\$file")
}
Check 'it is in the Start menu' (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Word Flow.lnk")
Check 'it is in the list of apps' ((Get-ItemProperty $entry).DisplayName -eq 'Word Flow')

# Does the engine in this build, with the installed models, write what the Mac app writes?
if ($Dev) {
    $env:WORDFLOW_MODELS = "$app\models"
    & $Dev same testdata; Check 'the same text as the Mac app, English' ($LASTEXITCODE -eq 0)
    & $Dev same testdata/fa fa; Check 'the same text as the Mac app, Persian' ($LASTEXITCODE -eq 0)
}

# The first start opens the setup.
Start-Process $exe
Check 'setup opens' (WaitFor { [Native]::FindWindow('WordFlowWindow', 'Word Flow') -ne [IntPtr]::Zero })
Start-Sleep 3
Picture '02-setup'
Start-Process $exe
Start-Sleep 2
Check 'only one copy runs' ((Running).Count -eq 1)

# Without a microphone there is only a message. It has to appear above everything.
[Native]::Down(0xA3, $true); Start-Sleep -Milliseconds 800; [Native]::Up(0xA3, $true)
Start-Sleep -Milliseconds 400
Picture '03-hold-key'

# What it does while nobody uses it.
Start-Sleep 5
$process = (Running)[0]
$before = $process.TotalProcessorTime
Start-Sleep 10
$process.Refresh()
$used = ($process.TotalProcessorTime - $before).TotalMilliseconds
Write-Host "idle: $used ms of processor time in 10 s, $([int]($process.WorkingSet64 / 1MB)) MB of memory"
Check 'it rests while nobody uses it' ($used -lt 200)
$connections = @(Get-NetTCPConnection -OwningProcess $process.Id -ErrorAction SilentlyContinue) +
    @(Get-NetUDPEndpoint -OwningProcess $process.Id -ErrorAction SilentlyContinue)
Check 'it has no network connection' ($connections.Count -eq 0)

# Stays away from its files while they are replaced.
$install = Start-Process $Installer '/S' -Wait -PassThru
Check 'installing over a running copy works' ($install.ExitCode -eq 0 -and (Running).Count -eq 0)

# The settings, page by page.
New-Item -ItemType Directory -Force "$env:APPDATA\Word Flow" | Out-Null
$settings = '{"hasFinishedSetup": true, "words": ["TinyASR", "Ghaharian"], "appMethods": {"c:\\windows\\system32\\notepad.exe": "type"}, "usedLanguages": ["en", "fa"]}'
[IO.File]::WriteAllText("$env:APPDATA\Word Flow\settings.json", $settings)
Start-Process $exe
Check 'settings open' (WaitFor { [Native]::FindWindow('WordFlowWindow', 'Word Flow Settings') -ne [IntPtr]::Zero })
Start-Sleep 2
$window = [Native]::FindWindow('WordFlowWindow', 'Word Flow Settings')
[Native]::SetForegroundWindow($window) | Out-Null
foreach ($page in '04-general', '05-languages', '06-words', '07-apps', '08-about') {
    Start-Sleep 1
    Picture $page
    Tap 0x11, 0x09
}
# The language shortcut, which also shows the capsule.
Tap 0x11, 0x12, 0x4C
Start-Sleep -Milliseconds 700
Picture '09-switched-language'
Start-Sleep 1
Check 'Ctrl+Alt+L switches to Persian' ((Get-Content "$env:APPDATA\Word Flow\settings.json" -Raw) -match '"language": "fa"')

# The report, from the running copy and from the command line.
$report = Start-Process $exe '--report' -Wait -PassThru -RedirectStandardOutput "$Out\report.txt"
$text = Get-Content "$Out\report.txt" -Raw -Encoding UTF8
Write-Host $text
Check 'the report is complete' ($text -match 'SPEED' -and $text -match '4 threads: \d+ ms' -and $text -match 'hook working: true')
Check 'the report names nobody' (-not ($text -match [regex]::Escape($env:USERNAME)) -and -not ($text -match [regex]::Escape($env:COMPUTERNAME)))

# Gone without a trace.
Start-Process "$app\uninstall.exe" '/S' -Wait
Check 'the program folder is gone' (WaitFor { -not (Test-Path $app) })
Check 'the running copy ended' ((Running).Count -eq 0)
Check 'the settings are gone' (-not (Test-Path "$env:APPDATA\Word Flow"))
Check 'the languages are gone' (-not (Test-Path "$env:LOCALAPPDATA\Word Flow"))
Check 'the Start menu entry is gone' (-not (Test-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Word Flow.lnk"))
Check 'the entry in the list of apps is gone' (-not (Test-Path $entry))
$reporting = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\Windows Error Reporting\ExcludedApplications' -ErrorAction SilentlyContinue
Check 'nothing is left in the registry' ($null -eq $reporting.'word-flow.exe')

if ($script:failed) { Write-Host "`nFailed:"; $script:failed | ForEach-Object { Write-Host "  $_" }; exit 1 }
