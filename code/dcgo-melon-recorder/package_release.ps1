<#
.SYNOPSIS
    Packages a 1-click installer zip for distributing the passive DcgoRecorder mod
    with automatic background uploads enabled out of the box.

.EXAMPLE
    .\code\dcgo-melon-recorder\package_release.ps1 `
        -UploadToken "your-secret-token" `
        -UploadUrl "https://inbetweentheatre.duckdns.org/dcgo/recordings/upload" `
        -OutZip "dist\DcgoRecorder-Setup.zip"
#>
[CmdletBinding()]
param(
    [string]$GamePath = "$env:USERPROFILE\Documents\DCGO_Application\Game",
    [string]$UploadUrl = "https://inbetweentheatre.duckdns.org/dcgo/recordings/upload",
    [Parameter(Mandatory = $true)]
    [string]$UploadToken,
    [string]$Uploader = "",
    [string]$OutZip = "dist\DcgoRecorder-Setup.zip"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$ProjPath = Join-Path $PSScriptRoot "DcgoRecorder.csproj"

if (-not (Test-Path (Join-Path $GamePath "version.dll"))) {
    throw "MelonLoader version.dll not found under $GamePath"
}
if (-not (Test-Path (Join-Path $GamePath "MelonLoader\Il2CppAssemblies\Assembly-CSharp.dll"))) {
    throw "MelonLoader\Il2CppAssemblies not found under $GamePath — boot DCGO once with MelonLoader first."
}

Write-Host "[1/4] Building passive PUBLIC_RECORDER DcgoRecorder.dll..." -ForegroundColor Cyan
& dotnet build $ProjPath `
    -c Release `
    -p:GamePath="$GamePath" `
    -p:PublicRecorder=true `
    -p:SkipDeploy=true `
    -p:UploadUrl="$UploadUrl" `
    -p:UploadToken="$UploadToken" `
    -p:DefaultUploader="$Uploader"
if ($LASTEXITCODE -ne 0) { throw "dotnet build failed with exit code $LASTEXITCODE" }

$BuiltDll = Join-Path $PSScriptRoot "bin\Release\netstandard2.0\DcgoRecorder.dll"
if (-not (Test-Path $BuiltDll)) { throw "Built DLL missing at $BuiltDll" }

$Stage = Join-Path ([System.IO.Path]::GetTempPath()) ("DcgoRecorder-pkg-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
$Payload = Join-Path $Stage "payload"
New-Item -ItemType Directory -Force -Path (Join-Path $Payload "Mods") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $Payload "MelonLoader") | Out-Null

Write-Host "[2/4] Staging MelonLoader runtime + passive DcgoRecorder.dll..." -ForegroundColor Cyan
Copy-Item (Join-Path $GamePath "version.dll") (Join-Path $Payload "version.dll")
foreach ($sub in @("Dependencies", "net35", "net472", "net6")) {
    $src = Join-Path $GamePath "MelonLoader\$sub"
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $Payload "MelonLoader\$sub") -Recurse -Force
    }
}
# Strip cached Cpp2IL dump output so every installer zip stays compact & clean
$cppOut = Join-Path $Payload "MelonLoader\Dependencies\Il2CppAssemblyGenerator\Cpp2IL\cpp2il_out"
if (Test-Path $cppOut) { Remove-Item $cppOut -Recurse -Force }

Copy-Item $BuiltDll (Join-Path $Payload "Mods\DcgoRecorder.dll")

Write-Host "[3/4] Writing 1-click install.bat, install.ps1, and README.txt..." -ForegroundColor Cyan

$InstallBat = @'
@echo off
setlocal
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
pause
'@
Set-Content -Path (Join-Path $Stage "install.bat") -Value $InstallBat -Encoding Ascii

$InstallPs1 = @'
$ErrorActionPreference = "Stop"
Write-Host "=== DCGO Recorder Installer ===" -ForegroundColor Cyan

if (Get-Process -Name "DCGO" -ErrorAction SilentlyContinue) {
    Write-Host "Please close DCGO first, then run install.bat again." -ForegroundColor Red
    exit 1
}

$defaultGame = Join-Path $env:USERPROFILE "Documents\DCGO_Application\Game"
$gameDir = $defaultGame
if (-not (Test-Path (Join-Path $gameDir "DCGO.exe"))) {
    $gameDir = Read-Host "Enter path to your DCGO_Application\Game folder (containing DCGO.exe)"
}
if (-not (Test-Path (Join-Path $gameDir "DCGO.exe"))) {
    Write-Host "Could not find DCGO.exe in: $gameDir" -ForegroundColor Red
    exit 1
}

$payload = Join-Path $PSScriptRoot "payload"
Write-Host "Installing MelonLoader + DcgoRecorder into $gameDir ..." -ForegroundColor Yellow

Copy-Item (Join-Path $payload "version.dll") (Join-Path $gameDir "version.dll") -Force
Copy-Item (Join-Path $payload "MelonLoader") $gameDir -Recurse -Force
New-Item -ItemType Directory -Force -Path (Join-Path $gameDir "Mods") | Out-Null
Copy-Item (Join-Path $payload "Mods\DcgoRecorder.dll") (Join-Path $gameDir "Mods\DcgoRecorder.dll") -Force

# Create a convenient desktop shortcut that hides the MelonLoader console window
try {
    $desktop = [Environment]::GetFolderPath("Desktop")
    $lnkPath = Join-Path $desktop "DCGO (Recorded).lnk"
    $ws = New-Object -ComObject WScript.Shell
    $sc = $ws.CreateShortcut($lnkPath)
    $sc.TargetPath = Join-Path $gameDir "DCGO.exe"
    $sc.Arguments = "--melonloader.hideconsole"
    $sc.WorkingDirectory = $gameDir
    $sc.Save()
    Write-Host "Created desktop shortcut: $lnkPath" -ForegroundColor Green
} catch {
    Write-Host "Note: could not create desktop shortcut ($($_.Exception.Message)). You can still launch DCGO normally." -ForegroundColor DarkYellow
}

Write-Host ""
Write-Host "Installed! First launch takes ~60s while MelonLoader initializes." -ForegroundColor Green
Write-Host "After that, every completed match records and uploads automatically in the background." -ForegroundColor Green
'@
Set-Content -Path (Join-Path $Stage "install.ps1") -Value $InstallPs1 -Encoding UTF8

$Readme = @'
DCGO Recorder (Passive Replay Mod)
==================================

What this mod does:
  - Passively records completed DCGO matches (card IDs, legal moves, selections,
    and decklists) and automatically uploads compressed game logs in the
    background after each finished game for Digimon AI training.
  - Does NOT click buttons, automate gameplay, or send your Windows username.

How to install:
  1. Close DCGO if it is open.
  2. Unzip this folder anywhere and double-click install.bat.
  3. Launch DCGO (the first boot takes ~60 seconds while MelonLoader initializes).

How to pause/disable uploads or uninstall:
  - To disable uploads while keeping local recording, create:
      DCGO_Application\Game\UserData\DcgoRecorder\upload.json
    with:
      { "enabled": false }
  - To uninstall completely, delete:
      DCGO_Application\Game\Mods\DcgoRecorder.dll
      DCGO_Application\Game\version.dll
'@
Set-Content -Path (Join-Path $Stage "README.txt") -Value $Readme -Encoding UTF8

Write-Host "[4/4] Creating zip archive -> $OutZip ..." -ForegroundColor Cyan
$OutFull = if ([System.IO.Path]::IsPathRooted($OutZip)) { $OutZip } else { Join-Path $RepoRoot $OutZip }
New-Item -ItemType Directory -Force -Path (Split-Path $OutFull -Parent) | Out-Null
if (Test-Path $OutFull) { Remove-Item $OutFull -Force }
Compress-Archive -Path (Join-Path $Stage "*") -DestinationPath $OutFull -CompressionLevel Optimal
Remove-Item $Stage -Recurse -Force

$zipInfo = Get-Item $OutFull
Write-Host ("Done! Created {0} ({1:N1} MB)" -f $zipInfo.FullName, ($zipInfo.Length / 1MB)) -ForegroundColor Green
