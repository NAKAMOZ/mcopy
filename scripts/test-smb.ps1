#Requires -Version 7.2
<#
.SYNOPSIS
    Test both Windows builds against temporary Samba storage or a scratch UNC path.
.EXAMPLE
    ./scripts/test-smb.ps1
.EXAMPLE
    ./scripts/test-smb.ps1 -Share '\\server\scratch'
#>
param([string]$Share)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Test-McopyRoundTrip([string]$Path) {
    if (-not $Path.StartsWith('\\') -or !(Test-Path -LiteralPath $Path -PathType Container)) {
        throw "Expected a reachable UNC test directory, got $Path"
    }
    $env:MCOPY_TEST_SHARE = $Path
    $test = @('--test', 'cli_conflicts', 'unc_copy_round_trip', '--', '--ignored', '--exact')
    cargo test --locked @test
    if ($LASTEXITCODE) { throw 'Standalone SMB test failed.' }
    cargo test --locked --features microsoft-store @test
    if ($LASTEXITCODE) { throw 'Store SMB test failed.' }
}

if (!$IsWindows) { throw 'The UNC test needs a Windows client.' }
$previousShare = $env:MCOPY_TEST_SHARE
$container = $null
$mapping = $null
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if ($Share) {
        Test-McopyRoundTrip $Share
        return
    }

    if (!(Get-Command New-SmbMapping).Parameters.ContainsKey('TcpPort')) {
        throw 'Use Windows 11 24H2 or Windows Server 2025 or later, or pass -Share.'
    }
    $remote = '\\127.0.0.1\mcopy'
    if (Get-SmbMapping | Where-Object RemotePath -EQ $remote) {
        throw "$remote is already mapped. Pass -Share to use an existing test share."
    }
    $image = docker build --quiet ./ci/smb
    if ($LASTEXITCODE) { throw 'Could not build the Samba fixture.' }
    $container = docker run --rm --detach --label mcopy.test=smb --publish 127.0.0.1::445 $image
    if ($LASTEXITCODE) { throw 'Could not start Samba.' }

    # Send the disposable password over stdin. Keep it out of the image and Docker arguments.
    $password = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
    $password, $password | docker exec -i $container sh -c 'tr -d "\r" | smbpasswd -s -a mcopy'
    if ($LASTEXITCODE) { throw 'Could not configure the temporary Samba account.' }
    $credential = [pscredential]::new('mcopy', (ConvertTo-SecureString $password -AsPlainText -Force))
    $endpoint = docker port $container 445/tcp
    if ($LASTEXITCODE -or $endpoint -notmatch '^127\.0\.0\.1:(\d+)$') {
        throw "Unexpected Samba endpoint: $endpoint"
    }
    $port = [uint16]$Matches[1]
    $marker = [guid]::NewGuid().ToString('N')
    docker exec $container touch "/share/$marker"
    if ($LASTEXITCODE) { throw 'Could not mark the Docker test share.' }

    $options = @{
        RemotePath = $remote
        TcpPort = $port
        Credential = $credential
        RequirePrivacy = $true
        Persistent = $false
    }
    $mapping = New-SmbMapping @options -ErrorAction Stop
    if (!(Test-Path -LiteralPath "$remote\$marker")) {
        throw 'The UNC path does not reach this Samba container.'
    }
    Test-McopyRoundTrip $remote
}
finally {
    $env:MCOPY_TEST_SHARE = $previousShare
    try {
        if ($mapping) {
            # Deviceless mappings have no drive letter. Remove by UNC path.
            Remove-SmbMapping -RemotePath $remote -Force -ErrorAction Stop
        }
    }
    finally {
        Pop-Location
        if ($container) {
            docker stop --timeout 3 $container | Out-Null
            if ($LASTEXITCODE) { throw "Could not stop test container $container." }
        }
    }
}
