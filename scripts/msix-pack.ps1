# Builds the Microsoft Store package (MSIX) from the release binaries.
#
#   pwsh scripts/msix-pack.ps1 -BinDir dist/win32-x64 -Version 0.1.2612085 -OutDir dist-msix
#
# The package is unsigned on purpose: the Store signs it with Microsoft's certificate. To try it
# locally before submitting, enable Developer Mode, unzip the .msix into a folder and run
#   Add-AppxPackage -Register <folder>\AppxManifest.xml
#
# Needs makeappx.exe and makepri.exe from the Windows 10/11 SDK (preinstalled on GitHub's Windows runners).
param(
    [Parameter(Mandatory)] [string] $BinDir,
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $OutDir,
    # Placeholders until the name is reserved in Partner Center; the Store rejects a mismatch.
    [string] $IdentityName = 'KLANI.DirectorySize',
    [string] $Publisher = 'CN=00000000-0000-0000-0000-000000000000',
    [string] $PublisherDisplay = 'K-LANI',
    [string] $DisplayName = 'K-LANI DirectorySize',
    # Folder with THIRD-PARTY-LICENSES.txt etc. (from scripts/third-party-licenses.py)
    [string] $NoticesDir = ''
)
$ErrorActionPreference = 'Stop'

# MSIX versions are four numbers of at most 65535, the last one 0 for the Store:
# 0.1.2612085 (= 0.1.YYMMDD + N) -> (0*100+1).YYMM.(DD*100+N).0 = 1.2612.805.0, which keeps rising.
if ($Version -notmatch '^(\d+)\.(\d+)\.(\d{2})(\d{2})(\d{2})(\d{1,2})$') {
    throw "Unexpected version '$Version' (expected MAJOR.MINOR.YYMMDDN)"
}
$msixVersion = '{0}.{1}.{2}.0' -f ([int]$Matches[1] * 100 + [int]$Matches[2]),
    [int]($Matches[3] + $Matches[4]), ([int]$Matches[5] * 100 + [int]$Matches[6])
Write-Host "MSIX version $msixVersion (from $Version)"

$sdkBin = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Directory |
    Where-Object { $_.Name -match '^10\.' -and (Test-Path "$($_.FullName)\x64\makeappx.exe") } |
    Sort-Object { [version]$_.Name } | Select-Object -Last 1
if (-not $sdkBin) { throw 'Windows SDK (makeappx.exe) not found' }
$makeappx = "$($sdkBin.FullName)\x64\makeappx.exe"
$makepri = "$($sdkBin.FullName)\x64\makepri.exe"
Write-Host "SDK tools: $($sdkBin.FullName)\x64"

$root = Split-Path -Parent $PSScriptRoot
$work = Join-Path ([IO.Path]::GetTempPath()) "k-dirsize-msix-$PID"
$layout = Join-Path $work 'layout'
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $layout, $OutDir | Out-Null

Copy-Item (Join-Path $BinDir 'k-dirsize.exe'), (Join-Path $BinDir 'k-dirsize-gui.exe') $layout
Copy-Item -Recurse (Join-Path $root 'packaging/msix/Assets') (Join-Path $layout 'Assets')
Copy-Item (Join-Path $root 'LICENSE-MIT'), (Join-Path $root 'LICENSE-APACHE') $layout
if ($NoticesDir) { Copy-Item (Join-Path $NoticesDir '*') $layout }

$esc = { param($s) [System.Security.SecurityElement]::Escape($s) }
$manifest = (Get-Content -Raw (Join-Path $root 'packaging/msix/AppxManifest.xml.in')).
    Replace('@IDENTITY_NAME@', (& $esc $IdentityName)).
    Replace('@PUBLISHER@', (& $esc $Publisher)).
    Replace('@PUBLISHER_DISPLAY@', (& $esc $PublisherDisplay)).
    Replace('@DISPLAY_NAME@', (& $esc $DisplayName)).
    Replace('@VERSION@', $msixVersion)
if ($manifest -match '@[A-Z_]+@') { throw "Unfilled placeholder: $($Matches[0])" }
[IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

# resources.pri lets Windows pick the right icon size (and the unplated taskbar icons).
$priConfig = Join-Path $work 'priconfig.xml'
& $makepri createconfig /cf $priConfig /dq en-US_de-DE /pv 10.0.0 /o
if ($LASTEXITCODE) { throw "makepri createconfig failed ($LASTEXITCODE)" }
& $makepri new /pr $layout /cf $priConfig /mn (Join-Path $layout 'AppxManifest.xml') /of (Join-Path $layout 'resources.pri') /o
if ($LASTEXITCODE) { throw "makepri new failed ($LASTEXITCODE)" }

$msix = Join-Path $OutDir "k-dirsize-v$Version-windows-x64.msix"
& $makeappx pack /d $layout /p $msix /o
if ($LASTEXITCODE) { throw "makeappx pack failed ($LASTEXITCODE)" }

Remove-Item -Recurse -Force $work
Get-Item $msix | Format-Table Name, Length
