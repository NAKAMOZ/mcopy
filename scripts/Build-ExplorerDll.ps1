# Generate the two Explorer labels from the same dictionaries as the Rust UI.
function Write-McopyMenuLabels {
    $dir = Join-Path (Split-Path -Parent $PSScriptRoot) 'locales'
    $rows = foreach ($file in Get-ChildItem -LiteralPath $dir -Filter '*.json' -File) {
        $json = Get-Content -LiteralPath $file.FullName -Raw -Encoding UTF8
        # The dictionaries contain case-sensitive keys such as Copy Failed and Copy failed.
        if ($PSVersionTable.PSVersion.Major -ge 6) {
            $messages = ConvertFrom-Json -InputObject $json -AsHashtable
        } else {
            Add-Type -AssemblyName System.Web.Extensions
            $messages = [System.Web.Script.Serialization.JavaScriptSerializer]::new().DeserializeObject($json)
        }
        $copy = $messages['Copy with mcopy']
        $paste = $messages['Paste with mcopy']
        if (!$copy -or !$paste -or $file.BaseName -cnotmatch '^[a-z]{2}(-[A-Z]{2})?$') {
            throw "Invalid Explorer labels in $($file.Name)"
        }
        # All generated strings are C++ literals, including quotes and backslashes.
        $labels = foreach ($text in $copy, $paste) {
            'L"' + $text.Replace('\', '\\').Replace('"', '\"') + '"'
        }
        '    {"' + $file.BaseName + '", ' + ($labels -join ', ') + '},'
    }
    $rows | Set-Content -LiteralPath 'menu-labels.inc' -Encoding UTF8
}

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
    Write-McopyMenuLabels
    & "$source\build-explorer.cmd" $vs
    if ($LASTEXITCODE) { throw 'Explorer DLL build failed.' }

    $classes = @($Manifest.GetElementsByTagName('com:Class') | ForEach-Object { '{' + $_.Id + '}' })
    foreach ($verb in $Manifest.SelectNodes("//*[local-name()='Verb']")) {
        if (('{' + $verb.Clsid + '}') -notin $classes) { throw "Unregistered CLSID for $($verb.Id)" }
    }
    & .\test-explorer.exe @classes
    if ($LASTEXITCODE) { throw 'Explorer COM activation test failed.' }
}
