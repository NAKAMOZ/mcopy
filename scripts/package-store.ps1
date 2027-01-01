# Build a full, unsigned MSIX submission for Microsoft Store certification.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot\WindowsSigning.ps1"
. "$PSScriptRoot\Build-ExplorerDll.ps1"
. "$PSScriptRoot\StoreIdentity.ps1"

$root = Split-Path -Parent $PSScriptRoot
$source = Join-Path $root 'packaging\windows'
$sdk = Get-McopyWindowsSdk
$out = Join-Path $root 'target\msix'
$dist = Join-Path $root 'dist\store'
New-Item -ItemType Directory -Path $out,$dist -Force | Out-Null
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(\d+\.\d+\.\d+)"').Matches[0].Groups[1].Value
$v = [version]$version
# Store reserves the fourth component and requires a nonzero first component.
$storeVersion = "$($v.Major + 1).$($v.Minor).$($v.Build).0"
$package = "$dist\mcopy-$storeVersion-x64.msix"

[xml]$manifest = Get-Content "$source\store\AppxManifest.xml" -Raw -Encoding UTF8
$product = Get-Content "$source\store\Product.json" -Raw -Encoding UTF8 | ConvertFrom-Json
$identity = $manifest.Package.Identity
$identity.Version = $storeVersion
$family, $sid = [McopyStoreIdentity]::Read($identity.Name, $identity.Publisher)
if ($family -cne $product.family -or $sid -cne $product.sid) {
    throw "Package identity does not match Store product $($product.storeId)."
}

# Share only the registrations. A Store package contains the executable and DLL.
[xml]$sparse = Get-Content "$source\AppxManifest.xml" -Raw -Encoding UTF8
$extensions = $manifest.Package.Applications.Application.Extensions
foreach ($node in $sparse.Package.Applications.Application.Extensions.ChildNodes) {
    if ($node.LocalName -eq 'Extension') {
        $extensions.AppendChild($manifest.ImportNode($node, $true)) | Out-Null
    }
}
$manifest.Save("$out\AppxManifest.xml")

Push-Location $root
try {
    cargo build --locked --features microsoft-store --profile store --bin mcopy
    if ($LASTEXITCODE) { throw 'Store build failed.' }
    $target = if ($env:CARGO_TARGET_DIR) { Resolve-Path $env:CARGO_TARGET_DIR } else { "$root\target" }
    $exe = "$target\store\mcopy.exe"
    $help = & $exe --help | Out-String
    if ($LASTEXITCODE -or $help -notmatch '--on-conflict' -or $help -match 'shell-install') {
        throw 'Expected the Microsoft Store build of mcopy.exe.'
    }
    Set-Location $out
    Build-McopyExplorerDll -Version $version -Manifest $manifest -StoreFamily $family

    # An explicit file map keeps build tools, old files and signing material out.
    $files = [ordered]@{
        'AppxManifest.xml' = "$out\AppxManifest.xml"
        'mcopy.exe' = $exe
        'mcopyExplorer.dll' = "$out\mcopyExplorer.dll"
        'LICENSE.txt' = "$root\LICENSE"
        'Inter-LICENSE.txt' = "$root\assets\fonts\Inter-LICENSE.txt"
    }
    Add-Type -AssemblyName System.Drawing
    $icon = [Drawing.Icon]::new("$root\logo.ico", 256, 256)
    $image = $icon.ToBitmap()
    try {
        foreach ($size in 44,50,150) {
            $name = if ($size -eq 50) { 'StoreLogo.png' } else { "Square$($size)x$($size)Logo.png" }
            $bitmap = [Drawing.Bitmap]::new($image, $size, $size)
            try { $bitmap.Save("$out\$name", [Drawing.Imaging.ImageFormat]::Png) }
            finally { $bitmap.Dispose() }
            $files["Assets\$name"] = "$out\$name"
        }
    } finally { $image.Dispose(); $icon.Dispose() }

    @(
        '[Files]'
        foreach ($file in $files.GetEnumerator()) { '"{0}" "{1}"' -f $file.Value, $file.Key }
    ) | Set-Content -LiteralPath "$out\mapping.txt" -Encoding UTF8
    & "$sdk\makeappx.exe" pack /o /f "$out\mapping.txt" /p $package
    if ($LASTEXITCODE) { throw 'Store MSIX validation or packaging failed.' }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($package)
    try {
        foreach ($path in $files.Keys) {
            $entry = $archive.GetEntry($path.Replace('\','/'))
            if (!$entry -or !$entry.Length) { throw "Missing or empty MSIX entry $path" }
        }
        $stream = $archive.GetEntry('AppxManifest.xml').Open()
        $packed = [xml]::new()
        try { $packed.Load($stream) } finally { $stream.Dispose() }

        # English is built in. Match regional catalogs (zh-TW) before
        # falling back to the base code (zh-CN uses zh, pt-BR uses pt).
        $catalogs = @('en') + @(Get-ChildItem -LiteralPath "$root\locales" -Filter '*.json' -File |
            Select-Object -ExpandProperty BaseName)
        $languages = @($packed.Package.Resources.Resource | ForEach-Object { $_.Language })
        $declared = @(foreach ($tag in $languages) {
            if ($catalogs -contains $tag) { $tag } else { $tag.Split('-')[0] }
        })
        if ($languages[0] -ne 'en-US' -or (Compare-Object $catalogs $declared)) {
            throw "Store languages must start with en-US and match the app catalogs. Found: $($languages -join ', ')"
        }

        if ($archive.GetEntry('AppxSignature.p7x') -or
            $packed.GetElementsByTagName('uap10:AllowExternalContent').Count -or
            $packed.GetElementsByTagName('com:Class').Count -ne 3 -or
            $packed.SelectNodes("//*[local-name()='Verb']").Count -ne 5 -or
            $packed.GetElementsByTagName('uap5:ExecutionAlias')[0].Alias -cne 'mcopy.exe' -or
            $packed.Package.Identity.Version -ne $storeVersion) {
            throw 'Unexpected Store package content or registrations.'
        }
    } finally { $archive.Dispose() }
    Write-Host "Partner Center upload for $($product.storeId) ($family): $package"
} finally { Pop-Location }
