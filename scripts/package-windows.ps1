param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version
)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $root

$compiler = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
if (!(Test-Path $compiler)) {
    throw "Inno Setup compiler not found: $compiler"
}

$binaries = @(
    "target\release\sim-display-gui.exe",
    "target\release\sim-display.exe"
)
foreach ($binary in $binaries) {
    if (!(Test-Path $binary)) {
        throw "Release binary missing: $binary"
    }
}

New-Item -ItemType Directory -Force "dist" | Out-Null
& $compiler "/DAppVersion=$Version" "setup.iss"
if ($LASTEXITCODE -ne 0) {
    throw "Inno Setup failed with exit code $LASTEXITCODE"
}

$portableDir = "portable"
New-Item -ItemType Directory -Force $portableDir | Out-Null
Copy-Item -Path ($binaries + @("README.md", "LICENSE")) -Destination $portableDir
$portableZip = "sim-display-portable-windows-x64.zip"
Compress-Archive -Path (Join-Path $portableDir "*") -DestinationPath $portableZip -Force

$assets = @("dist\sim-display-setup.exe", $portableZip)
$checksums = foreach ($asset in $assets) {
    if (!(Test-Path $asset)) {
        throw "Packaged download missing: $asset"
    }
    $hash = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path $asset -Leaf)"
}
$checksums | Set-Content -Encoding ascii "sim-display-checksums.sha256"
