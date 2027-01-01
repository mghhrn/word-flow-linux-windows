# Dictates into real apps on a Windows machine that has a virtual sound cable: what is played is what the microphone
# hears. For CI.
#   try-dictation.ps1 -Installer Word-Flow-Setup-0.1.0.exe -Out pictures
param([string]$Installer, [string]$Out)
$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path $Installer).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$exe = "$env:LOCALAPPDATA\Programs\Word Flow\word-flow.exe"
$settingsFile = "$env:APPDATA\Word Flow\settings.json"
. $PSScriptRoot\try-helpers.ps1
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$began = Get-Date

# Holds the key while a recording plays.
function Dictate([string]$recording, [string]$picture) {
    $player = New-Object System.Media.SoundPlayer (Resolve-Path $recording).Path
    $player.Load()
    [Native]::Down(0xA3, $true)
    Start-Sleep -Milliseconds 700
    if ($picture) {
        $player.Play()
        Start-Sleep -Milliseconds 2500
        Picture $picture
        $seconds = ((Get-Item $recording).Length - 44) / 32000
        Start-Sleep -Milliseconds ([int]([math]::Max(0, $seconds - 2.0) * 1000))
    } else {
        $player.PlaySync()
    }
    Start-Sleep -Milliseconds 400
    [Native]::Up(0xA3, $true)
}
function Words([string]$text) { ($text.ToLowerInvariant() -replace '[^\p{L}\p{M}\p{N}\u200c ]', ' ' -replace '\s+', ' ').Trim() }
function HasFocus([string]$title) { WaitFor { [Native]::Title() -match $title } 40 }
function FocusedText {
    $element = [System.Windows.Automation.AutomationElement]::FocusedElement
    $pattern = $null
    if ($element.TryGetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern, [ref]$pattern)) {
        return $pattern.DocumentRange.GetText(-1)
    }
    if ($element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        return $pattern.Current.Value
    }
    return ''
}

$install = Start-Process $Installer '/S' -Wait -PassThru
Check 'installed' ($install.ExitCode -eq 0)
New-Item -ItemType Directory -Force (Split-Path $settingsFile) | Out-Null
$english = 'ask not what your country can do for you'
Set-Clipboard 'copied before'

# The first thing a person does: the field in setup, which belongs to Word Flow itself.
Start-Process $exe
if (HasFocus '^Word Flow$') {
    Start-Sleep 3
    Dictate testdata/jfk.wav
    Check 'English in the field of setup' (WaitFor { (Words (FocusedText)) -match $english })
    Picture '19-setup'
    Tap 0x12, 0x73
    Check 'setup closes, and Word Flow stays' ((WaitFor { [Native]::Title() -ne 'Word Flow' } 5) -and (Running).Count -eq 1)
} else { Check 'setup opens' $false }

# Notepad: English twice, then Persian.
Start-Process notepad
if (HasFocus 'Notepad') {
    Start-Sleep 2
    Dictate testdata/jfk.wav '20-recording'
    Check 'English in Notepad' (WaitFor { (Words (FocusedText)) -match $english })
    Check 'the clipboard is as before' (WaitFor { (Get-Clipboard -Raw) -eq 'copied before' } 5)
    Dictate testdata/jfk.wav
    Check 'a second time, after a space' (WaitFor { ([regex]::Matches((Words (FocusedText)), $english)).Count -eq 2 -and (FocusedText) -match '[.!?] \p{Lu}' })
    Tap 0x11, 0x12, 0x4C
    Start-Sleep 2
    $persian = Get-ChildItem testdata/fa/*.wav | Select-Object -First 1
    Dictate $persian.FullName
    $expected = (Words (Get-Content ($persian.FullName -replace 'wav$', 'txt') -Raw -Encoding UTF8)).Split(' ')
    WaitFor { (FocusedText) -match '\p{IsArabic}' } | Out-Null
    $heard = (Words (FocusedText)).Split(' ')
    $found = @($expected | Where-Object { $heard -contains $_ }).Count
    Check "Persian in Notepad, $found of $($expected.Count) words" ($found -ge 0.7 * $expected.Count)
    Write-Host (FocusedText)
    Picture '21-notepad'
    Tap 0x11, 0x12, 0x4C
    Start-Sleep 2
} else { Check 'Notepad opens' $false }
Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force

# A terminal. Nothing may run by itself, so the text stays on the line.
Start-Process cmd '/k title try terminal'
if (HasFocus 'try terminal') {
    Start-Sleep 3
    Dictate testdata/jfk.wav
    Check 'English in a terminal' (WaitFor { (Words (FocusedText)) -match 'ask not what your' })
    Check 'the terminal ran nothing' (-not ((FocusedText) -match 'not recognized'))
    Picture '23-terminal'
    1..130 | ForEach-Object { Tap 0x08 }
    Get-Process cmd -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $began } | Stop-Process -Force
    Start-Sleep 2
} else { Check 'a terminal opens' $false; Picture '23-terminal' }

# Browsers. The page shows in its title what its field holds, and what was typed into the password field.
$page = "$env:TEMP\try.html"
Set-Content $page -Encoding UTF8 @'
<!doctype html><meta charset=utf-8><title>try</title>
<textarea id=a autofocus style="position:fixed;inset:0;width:100%;height:60%;font-size:24px"></textarea>
<input id=b type=password style="position:fixed;left:0;top:70%;width:100%;height:25%;font-size:40px">
<script>
const show = () => document.title = "try " + document.activeElement.id + " [" + a.value + "] [" + b.value.length + "]"
a.oninput = b.oninput = onfocus = a.onfocus = b.onfocus = show; show()
</script>
'@
$browsers = @(
    @('Edge', "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", @("--user-data-dir=$env:TEMP\try-edge", '--no-first-run')),
    @('Chrome', "$env:ProgramFiles\Google\Chrome\Application\chrome.exe", @("--user-data-dir=$env:TEMP\try-chrome", '--no-first-run', '--no-default-browser-check')),
    @('Firefox', "$env:ProgramFiles\Mozilla Firefox\firefox.exe", @('-profile', "$env:TEMP\try-firefox", '-no-remote'))
)
New-Item -ItemType Directory -Force "$env:TEMP\try-firefox" | Out-Null
# Without the welcome page, which covers everything in a new profile.
Set-Content "$env:TEMP\try-firefox\user.js" @'
user_pref("browser.preonboarding.enabled", false);
user_pref("termsofuse.bypassNotification", true);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("browser.aboutwelcome.enabled", false);
'@
foreach ($browser in $browsers) {
    $name, $program, $arguments = $browser
    if (-not (Test-Path $program)) { Write-Host "no $name here"; continue }
    $process = Start-Process $program ($arguments + "file:///$($page -replace '\\', '/')") -PassThru
    if (-not (HasFocus '^try ')) { Check "$name opens" $false; Picture "22-$name"; continue }
    Start-Sleep 3
    $area = New-Object Native+Area
    [Native]::GetWindowRect([Native]::GetForegroundWindow(), [ref]$area) | Out-Null
    $middle = [int](($area.Left + $area.Right) / 2)
    $height = $area.Bottom - $area.Top
    [Native]::Click($middle, $area.Top + [int]($height * 0.45))
    Start-Sleep 1
    Dictate testdata/jfk.wav
    Check "English in $name" (WaitFor { (Words ([Native]::Title())) -match $english })
    [Native]::Click($middle, $area.Top + [int]($height * 0.87))
    Check "the password field of $name has the cursor" (WaitFor { [Native]::Title() -match '^try b ' } 5)
    Start-Sleep 1
    $player = New-Object System.Media.SoundPlayer (Resolve-Path testdata/jfk.wav).Path
    $player.Play()
    [Native]::Down(0xA3, $true); Start-Sleep -Milliseconds 1500
    Picture "22-$name-password"
    Start-Sleep -Milliseconds 1500; [Native]::Up(0xA3, $true)
    $player.Stop()
    Start-Sleep 3
    Check "nothing in the password field of $name" ([Native]::Title() -match '\[0\]')
    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    Get-Process msedge, chrome, firefox -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep 2
}

Start-Process $exe '--report' -Wait -RedirectStandardOutput "$Out\report-after-dictations.txt"
$report = Get-Content "$Out\report-after-dictations.txt" -Raw -Encoding UTF8
Write-Host $report
Check 'the report holds nothing that was said' (-not ($report -match 'country|americans'))
Start-Process "$env:LOCALAPPDATA\Programs\Word Flow\uninstall.exe" '/S' -Wait
Finish
