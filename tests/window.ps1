# Opens the real window with a small project, visits every page, tries the effects and saves pictures.
# Build it first with: cargo build --features driver
# -Desktop also takes pictures from the screen, which is the only way to see the glass.
param([string]$Out = "$([IO.Path]::GetTempPath())rovora-window", [string]$Program = 'target\debug\rovora-studio.exe', [switch]$Desktop)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$root = Join-Path $Out "run-$PID"
$project = "$root\Demo"
New-Item -ItemType Directory -Force $root | Out-Null
Copy-Item tests\demo $project -Recurse
Rename-Item "$project\rovora" '.rovora'

$env:ROVORA_DATA = "$root\data"
$env:ROVORA_LIBRARY = "$root\library"
$env:GPUI_KIT_DRIVER = 'stdin'
$env:GPUI_KIT_DRIVER_SIZE = '1360x860'
$start = New-Object Diagnostics.ProcessStartInfo (Resolve-Path $Program).Path
$start.Arguments = "--project `"$project`""
$start.UseShellExecute = $false
$start.RedirectStandardInput = $true
$start.RedirectStandardOutput = $true
$app = [Diagnostics.Process]::Start($start)
$script:failed = 0
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
# Smaller screens get a smaller window.
$width = [Math]::Min(1360, [Windows.Forms.Screen]::PrimaryScreen.Bounds.Width)

function Send-Step([string]$step) {
    $app.StandardInput.WriteLine($step)
    $answer = $app.StandardOutput.ReadLineAsync()
    if (-not $answer.Wait(30000)) { throw "No answer to: $step" }
    if ($answer.Result -notmatch '^\{"ok":true') { $script:failed++; Write-Host "FAILED $step -> $($answer.Result)" }
}
function Save-Picture([string]$name) {
    Send-Step "screenshot $("$root\$name.png".Replace('\', '/'))"
    if ($Desktop) {
        $area = [Windows.Forms.Screen]::PrimaryScreen.Bounds
        $picture = New-Object Drawing.Bitmap $area.Width, $area.Height
        [Drawing.Graphics]::FromImage($picture).CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
        $picture.Save("$root\$name-desktop.png")
    }
}
function Test-Changed([string]$one, [string]$two) {
    if ((Get-FileHash "$root\$one.png").Hash -eq (Get-FileHash "$root\$two.png").Hash) { $script:failed++; Write-Host "FAILED $one and $two look the same" }
}

try {
    Send-Step 'wait 4000'
    Save-Picture 'home'
    foreach ($page in 'Chat', 'Design', 'Assets', 'Code', 'Live Studio', 'Changes', 'Tests', 'Skills') {
        Send-Step "click label:`"$page`""
        Send-Step 'wait 900'
        Save-Picture $page.ToLower().Replace(' ', '-')
    }
    # The first card on Design, and the first file on Code.
    Send-Step 'click label:"Design"'
    Send-Step 'wait 600'
    Send-Step 'click 397 223'
    Send-Step 'wait 1200'
    Save-Picture 'design-open'
    Send-Step 'click label:"Code"'
    Send-Step 'wait 600'
    Send-Step 'click 274 104'
    Send-Step 'wait 900'
    Save-Picture 'code-open'
    Send-Step 'click label:"Settings"'
    Send-Step 'wait 600'
    foreach ($glass in 'Solid', 'Low', 'Medium', 'High') {
        Send-Step "click label:`"$glass`""
        Send-Step 'wait 500'
        Save-Picture "glass-$($glass.ToLower())"
    }
    Send-Step 'click label:"Assets"'
    Send-Step 'wait 600'
    Send-Step 'click 320 240'
    Send-Step 'wait 1500'
    Save-Picture 'model'
    Send-Step "drag $($width - 150) 240 $($width - 230) 200"
    Send-Step 'wait 400'
    Save-Picture 'model-turned'
    Test-Changed 'model' 'model-turned'
    Send-Step 'key escape'
    Send-Step 'key ctrl-k'
    Send-Step 'wait 500'
    Save-Picture 'palette'
    Send-Step 'key escape'
    Send-Step 'wait 400'
    Send-Step 'key ctrl-b'
    Send-Step 'wait 60'
    Save-Picture 'sidebar-sliding'
    Send-Step 'wait 600'
    Save-Picture 'no-sidebar'
    Test-Changed 'sidebar-sliding' 'no-sidebar'
    Send-Step 'key ctrl-b'
    Send-Step 'resize 940 600'
    Send-Step 'wait 600'
    Save-Picture 'small'
}
finally {
    if (-not $app.HasExited) { $app.StandardInput.WriteLine('quit'); if (-not $app.WaitForExit(8000)) { $app.Kill() } }
}
if ($app.ExitCode) { $script:failed++; Write-Host "FAILED the program ended with $($app.ExitCode)" }
if ($script:failed) { throw "$($script:failed) checks failed. Pictures: $root" }
Write-Host "The window works. Pictures: $root"
