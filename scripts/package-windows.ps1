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

$portableDir = Join-Path ([System.IO.Path]::GetTempPath()) (
    "sim-display-portable-$PID-$([guid]::NewGuid().ToString('N'))"
)
$portableFiles = $binaries + @("README.md", "LICENSE")
$portableZip = Join-Path "dist" "sim-display-portable-windows-x64.zip"
New-Item -ItemType Directory $portableDir | Out-Null
try {
    Copy-Item -Path $portableFiles -Destination $portableDir
    Compress-Archive -Path (Join-Path $portableDir "*") -DestinationPath $portableZip -Force
}
finally {
    Remove-Item -LiteralPath $portableDir -Recurse -Force
}

$assets = @("dist\sim-display-setup.exe", $portableZip)
$checksums = @("# version: $Version")

foreach ($asset in $assets) {
    if (!(Test-Path $asset)) {
        throw "Packaged download missing: $asset"
    }
    $hash = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToLowerInvariant()
    $checksums += "$hash  $(Split-Path $asset -Leaf)"
}
$checksums | Set-Content -Encoding ascii (Join-Path "dist" "sim-display-checksums.sha256")
