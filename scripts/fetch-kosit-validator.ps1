# Fetch the KoSIT validator 1.6.3 and the XRechnung 3.0.2 configuration
# (2026-08-31) into target\xrechnung-validator for the ignored store test
# `kosit_validator_accepts_xrechnung_export`. Needs Java 11+ to run the test.
#
#   .\scripts\fetch-kosit-validator.ps1
#   cargo test -p billcraft-store -- --ignored
#
# Files already present are kept. Sources (GitHub releases of itplr-kosit):
#   validator v1.6.3:            validator-1.6.3-standalone.jar (about 10.6 MB)
#   validator-configuration-xrechnung v2026-08-31:
#                                xrechnung-3.0.2-validator-configuration-2026-08-31.zip (about 0.5 MB)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $repo 'target\xrechnung-validator'
$config = Join-Path $dest 'config'
New-Item -ItemType Directory -Force -Path $config | Out-Null

$jar = Join-Path $dest 'validator-1.6.3-standalone.jar'
if (-not (Test-Path $jar)) {
    Write-Host 'Downloading validator-1.6.3-standalone.jar'
    Invoke-WebRequest -UseBasicParsing -OutFile $jar `
        -Uri 'https://github.com/itplr-kosit/validator/releases/download/v1.6.3/validator-1.6.3-standalone.jar'
}

$scenarios = Join-Path $config 'scenarios.xml'
if (-not (Test-Path $scenarios)) {
    $zip = Join-Path $dest 'xrechnung-config.zip'
    Write-Host 'Downloading xrechnung-3.0.2-validator-configuration-2026-08-31.zip'
    Invoke-WebRequest -UseBasicParsing -OutFile $zip `
        -Uri 'https://github.com/itplr-kosit/validator-configuration-xrechnung/releases/download/v2026-08-31/xrechnung-3.0.2-validator-configuration-2026-08-31.zip'
    Expand-Archive -Path $zip -DestinationPath $config -Force
    Remove-Item $zip
    if (-not (Test-Path $scenarios)) {
        # Some releases nest everything in one folder.
        $nested = Get-ChildItem $config -Recurse -Filter 'scenarios.xml' | Select-Object -First 1
        if ($null -eq $nested) { throw 'scenarios.xml not found in the configuration zip' }
        Get-ChildItem $nested.Directory.FullName | Move-Item -Destination $config -Force
    }
}

Write-Host "KoSIT validator ready in $dest"
Write-Host 'Run: cargo test -p billcraft-store -- --ignored'
