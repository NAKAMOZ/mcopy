# Shared by the Explorer build and the installer build.
function Get-McopyInnoCompiler {
    $command = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    foreach ($major in 7, 6) {
        foreach ($dir in $env:ProgramFiles, ${env:ProgramFiles(x86)}, "$env:LOCALAPPDATA\Programs") {
            $path = "$dir\Inno Setup $major\ISCC.exe"
            if (Test-Path -LiteralPath $path) { return $path }
        }
    }
    throw 'Install Inno Setup 6 or 7 to build the Windows installer.'
}

function Get-McopyWindowsSdk {
    $kits = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots').KitsRoot10
    $sdk = Get-ChildItem "$kits\bin\10.*\x64" -Directory |
        Where-Object { [version]$_.Parent.Name -ge [version]'10.0.22621.0' -and (Test-Path "$_\makeappx.exe") -and (Test-Path "$_\signtool.exe") } |
        Sort-Object { [version]$_.Parent.Name } -Descending | Select-Object -First 1
    if (!$sdk) { throw 'Install the Windows 11 SDK with MakeAppx and SignTool.' }
    return $sdk.FullName
}

function Invoke-McopySigning {
    param(
        [Parameter(Mandatory)][string[]]$Files,
        [Parameter(Mandatory)][string]$Publisher,
        [string]$CertificateThumbprint,
        [string]$TimestampUrl
    )
    $signTool = Join-Path (Get-McopyWindowsSdk) 'signtool.exe'
    foreach ($file in $Files) {
        # External signing services return already signed files.
        if ($CertificateThumbprint) {
            $options = @('/sha1', $CertificateThumbprint, '/fd', 'SHA256')
            if ($TimestampUrl) { $options += @('/tr', $TimestampUrl, '/td', 'SHA256') }
            & $signTool sign @options $file
            if ($LASTEXITCODE) { throw "Signing $file failed." }
        }
        & $signTool verify /pa $file
        if ($LASTEXITCODE) { throw "Verification of $file failed." }
        $signer = (Get-AuthenticodeSignature -LiteralPath $file).SignerCertificate
        if (!$signer -or $signer.Subject -ne $Publisher) { throw "Unexpected publisher for $file." }
        if (!$CertificateThumbprint -and $signer.Subject -eq $signer.Issuer) {
            throw "A self-signed file cannot be used for a public release: $file"
        }
        if ($CertificateThumbprint -and $signer.Thumbprint -ne $CertificateThumbprint) {
            throw "Unexpected signing certificate for $file."
        }
    }
}
