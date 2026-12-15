
function Test-LocalInstaller {
    $Stage = New-InstallerStage
    try {
        $InstallDir = ''
        $Prefix = $Stage
        $BinName = 'sample'
        $Destination = Get-Destination 'unused'
        if ($Destination -cne [IO.Path]::Combine($Stage, 'bin', 'sample')) {
            throw 'Destination resolution self-test failed'
        }
        Assert-Destination $Destination $true
        if ([IO.Directory]::Exists([IO.Path]::GetDirectoryName($Destination))) {
            throw 'Destination self-test wrote to bin directory'
        }
        $BinName = '../escape'
        Assert-SelfTestRejection { Get-Destination 'unused' } 'Invalid executable name'
        Test-LinkedBinDirectory $Stage
        Write-Output 'Self-test passed (destination, executable name and symlinks)'
    } finally { [IO.Directory]::Delete($Stage, $true) }
}

if ($Help) { Write-Output "Usage: install.ps1 $InstallOptions"; exit 0 }
if ($SelfTest) {
    if ($Check) { throw 'Use either -Check or -SelfTest' }
    Test-LocalInstaller
    exit 0
}
$Destination = Get-Destination $Payload
if ($Check) { Write-Output "Install $Payload to $Destination"; exit 0 }
Install-Payload ([IO.Path]::Combine($PSScriptRoot, $Payload)) $Destination $true
