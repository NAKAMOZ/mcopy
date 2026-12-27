$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Version.Build -lt 22000) { exit 0 }
$root = $env:MCOPY_PACKAGE_ROOT
$package = Join-Path $root 'mcopy.msix'
if ($env:MCOPY_PACKAGE_ACTION -eq 'install') {
    Add-AppxPackage -Path $package -ExternalLocation $root
} elseif ($env:MCOPY_PACKAGE_ACTION -eq 'remove') {
    # Only remove this publisher's registration for the current user.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($package)
    try {
        $xml = [xml]::new()
        $xml.Load($zip.GetEntry('AppxManifest.xml').Open())
        $publisher = $xml.Package.Identity.Publisher
    } finally { $zip.Dispose() }
    Get-AppxPackage -Name 'io.github.nakamoz.mcopy' |
        Where-Object { $_.Publisher -eq $publisher } |
        ForEach-Object { Remove-AppxPackage -Package $_.PackageFullName }
}
