# Build the Windows 11 shell extension and an external-location identity package.
# An unsigned output is for CI validation only. Never install a trust root here.
[CmdletBinding()]
param(
    [string]$CertificateThumbprint,
    [string]$Publisher,
    [string]$Configuration = 'release',
    [string]$TimestampUrl
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path -Parent $PSScriptRoot
$source = Join-Path $root 'packaging\windows'
$out = Join-Path $root 'target\explorer'
$exe = Join-Path $root "target\$Configuration\mcopy.exe"
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value
. "$PSScriptRoot\Build-ExplorerDll.ps1"
. "$PSScriptRoot\WindowsSigning.ps1"
$sdk = Get-McopyWindowsSdk
New-Item -ItemType Directory -Path $out -Force | Out-Null
Push-Location $out
try {
    [xml]$manifest = Get-Content "$source\AppxManifest.xml" -Raw
    Build-McopyExplorerDll -Version $version -Manifest $manifest
    $identity = $manifest.Package.Identity
    $identity.Version = "$version.0"
    if ($Publisher) { $identity.Publisher = $Publisher }
    if ($CertificateThumbprint) {
        $cert = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint"
        if (!$cert.HasPrivateKey) { throw 'A signing key is required.' }
        $identity.Publisher = $cert.Subject
    }
    # Pack only the manifest. The executable, COM server and logo live outside.
    $stage = New-Item -ItemType Directory -Path (Join-Path $out ([guid]::NewGuid().ToString()))
    $manifest.Save("$stage\AppxManifest.xml")
    try {
        & "$sdk\makeappx.exe" pack /o /nv /d $stage.FullName /p mcopy.msix
        if ($LASTEXITCODE) { throw 'MakeAppx failed.' }
    } finally {
        Remove-Item -LiteralPath "$stage\AppxManifest.xml"
        Remove-Item -LiteralPath $stage.FullName
    }

    # Preserve GPUI's DPI awareness and Common Controls dependency.
    Copy-Item -LiteralPath $exe -Destination "$out\mcopy.exe" -Force
    & "$sdk\mt.exe" -nologo '-inputresource:mcopy.exe;#1' '-out:app.manifest'
    if ($LASTEXITCODE) { throw 'Could not extract the executable manifest.' }
    [xml]$app = Get-Content app.manifest -Raw
    $node = $app.CreateElement('msix', 'urn:schemas-microsoft-com:msix.v1')
    $node.SetAttribute('publisher', $identity.Publisher)
    $node.SetAttribute('packageName', $identity.Name)
    $node.SetAttribute('applicationId', $manifest.Package.Applications.Application.Id)
    $app.DocumentElement.AppendChild($node) | Out-Null
    $app.Save("$out\app.manifest")
    & "$sdk\mt.exe" -nologo -manifest app.manifest '-outputresource:mcopy.exe;#1'
    if ($LASTEXITCODE) { throw 'Could not embed package identity.' }

    Add-Type -AssemblyName System.Drawing
    $icon = [Drawing.Icon]::new("$root\logo.ico", 256, 256)
    $bitmap = $icon.ToBitmap()
    try { $bitmap.Save("$out\Logo.png", [Drawing.Imaging.ImageFormat]::Png) }
    finally { $bitmap.Dispose(); $icon.Dispose() }

    if ($CertificateThumbprint) {
        Invoke-McopySigning -Files 'mcopy.exe','mcopyExplorer.dll','mcopy.msix' -Publisher $cert.Subject -CertificateThumbprint $cert.Thumbprint -TimestampUrl $TimestampUrl
    } elseif ($Publisher) {
        Write-Host 'Prepared the Explorer files for external signing.'
    } else {
        Write-Warning 'Unsigned Explorer build for validation only.'
    }
} finally { Pop-Location }
