<#
.SYNOPSIS
    Build the mcopy Windows installer.

.DESCRIPTION
    Compiles a release binary if one is not present, then runs Inno Setup to
    produce dist\mcopy-setup-<version>-x86_64.exe.

    The version is read from Cargo.toml so there is exactly one place to bump it.

.PARAMETER SkipBuild
    Use the existing target\release\mcopy.exe instead of rebuilding.

.PARAMETER CertificateThumbprint
    Sign and include the Windows 11 Explorer extension using a trusted code
    signing certificate in the current user's Personal store.

.PARAMETER TimestampUrl
    Optional RFC 3161 timestamp service for SignTool.

.PARAMETER LocalTest
    Use the local mcopy test certificate and isolate output in dist\local-test.

.PARAMETER SignedPayloadPublisher
    Verify files returned by the external signer before building an installer
    for a second signing request.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$LocalTest,
    [string]$SignedPayloadPublisher,
    [string]$CertificateThumbprint,
    [string]$TimestampUrl
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot\WindowsSigning.ps1"
if ($SignedPayloadPublisher -and ($CertificateThumbprint -or $LocalTest)) {
    throw 'Select either a local certificate or externally signed files.'
}
if ($LocalTest -and !$CertificateThumbprint) {
    $localCert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
        Where-Object { $_.Subject -eq 'CN=mcopy Local Test' -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) -and (Test-Path "Cert:\LocalMachine\TrustedPeople\$($_.Thumbprint)") } |
        Sort-Object NotAfter -Descending | Select-Object -First 1
    if (!$localCert) { throw 'No trusted local mcopy test certificate found.' }
    $CertificateThumbprint = $localCert.Thumbprint
}
if ($CertificateThumbprint) {
    $certificate = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint"
    if ($certificate.Issuer -eq $certificate.Subject) { $LocalTest = $true }
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $cargoToml = Join-Path $repoRoot 'Cargo.toml'
    if (-not (Test-Path $cargoToml)) {
        throw "Cargo.toml not found at $cargoToml"
    }

    # Read package.version, not any dependency's version: stop at the first
    # match, which is inside [package].
    $version = (Select-String -Path $cargoToml -Pattern '^version = "(.*)"' |
        Select-Object -First 1).Matches[0].Groups[1].Value
    if ([string]::IsNullOrWhiteSpace($version)) {
        throw 'Could not read package.version from Cargo.toml'
    }
    Write-Host "Packaging mcopy $version"

    $exePath = Join-Path $repoRoot 'target\release\mcopy.exe'
    if (-not $SkipBuild) {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    }
    if (-not (Test-Path $exePath)) {
        throw "Release binary not found at $exePath"
    }

    $iscc = Get-McopyInnoCompiler

    $output = Join-Path $repoRoot 'dist'
    if ($LocalTest) { $output = Join-Path $output 'local-test' }
    New-Item -ItemType Directory -Force -Path $output | Out-Null

    $script = Join-Path $repoRoot 'packaging\windows\mcopy.iss'

    # The script carries a non-ASCII copyright holder. Inno Setup 6 decodes a
    # BOM-less file in the system ANSI codepage, which would silently ship a
    # mangled name, so fail loudly if an editor has stripped the BOM.
    $prefix = [System.IO.File]::ReadAllBytes($script)[0..2]
    if (($prefix -join ',') -ne '239,187,191') {
        throw "packaging\windows\mcopy.iss lost its UTF-8 BOM; re-save it as UTF-8 with BOM"
    }
    $defines = @("/DAppVersion=$version", "/O$output")
    if ($CertificateThumbprint) {
        & "$PSScriptRoot\package-explorer.ps1" -CertificateThumbprint $CertificateThumbprint -TimestampUrl $TimestampUrl
        $defines += '/DModernExplorer'
    } elseif ($SignedPayloadPublisher) {
        Invoke-McopySigning -Files 'target\explorer\mcopy.exe','target\explorer\mcopyExplorer.dll','target\explorer\mcopy.msix' -Publisher $SignedPayloadPublisher
        $defines += '/DModernExplorer'
    } else {
        Write-Warning 'No signing certificate supplied. Packaging classic Explorer verbs only.'
    }
    & $iscc @defines $script
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed ($LASTEXITCODE)" }

    $installer = Join-Path $output "mcopy-setup-$version-x86_64.exe"
    if (-not (Test-Path $installer)) {
        throw "Expected installer not produced at $installer"
    }

    if ($CertificateThumbprint) {
        Invoke-McopySigning -Files $installer -Publisher $certificate.Subject -CertificateThumbprint $CertificateThumbprint -TimestampUrl $TimestampUrl
    }
    Write-Host "wrote $installer"
}
finally {
    Pop-Location
}
