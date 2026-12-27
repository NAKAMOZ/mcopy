# Build and test the native shell extension in the caller's build folder.
function Build-McopyExplorerDll {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][xml]$Manifest,
        [string]$StoreFamily
    )
    $source = Join-Path (Split-Path -Parent $PSScriptRoot) 'packaging\windows'
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'Install Visual C++ x64 build tools.' }

    @(
        ('#define MCOPY_VERSION "' + $Version + '"')
        ('#define MCOPY_NUMERIC_VERSION ' + $Version.Replace('.', ',') + ',0')
        if ($StoreFamily) {
            '#define MCOPY_STORE_FAMILY L"' + $StoreFamily + '"'
            '#define MCOPY_STORE_APP L"' + $Manifest.Package.Applications.Application.Id + '"'
        }
    ) | Set-Content -LiteralPath 'version.h' -Encoding Ascii
    & "$source\build-explorer.cmd" $vs
    if ($LASTEXITCODE) { throw 'Explorer DLL build failed.' }

    $classes = @($Manifest.GetElementsByTagName('com:Class') | ForEach-Object { '{' + $_.Id + '}' })
    foreach ($verb in $Manifest.SelectNodes("//*[local-name()='Verb']")) {
        if (('{' + $verb.Clsid + '}') -notin $classes) { throw "Unregistered CLSID for $($verb.Id)" }
    }
    & .\test-explorer.exe @classes
    if ($LASTEXITCODE) { throw 'Explorer COM activation test failed.' }
}
