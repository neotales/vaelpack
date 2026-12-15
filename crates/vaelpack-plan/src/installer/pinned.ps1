
function Test-PinnedInstaller {
    $Stage = New-InstallerStage
    try {
        $Sample = [IO.Path]::Combine($Stage, 'sample')
        $Digest = '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824'
        [IO.File]::WriteAllText($Sample, 'hello')
        Assert-Digest $Sample $Digest
        [IO.File]::WriteAllText($Sample, 'tampered')
        Assert-SelfTestRejection { Assert-Digest $Sample $Digest } 'SHA-256 mismatch'
        Assert-SelfTestRejection {
            Save-Https 'http://127.0.0.1:1/sample' ([IO.Path]::Combine($Stage, 'download')) 1024
        } 'Download and redirect URLs must use HTTPS without credentials or fragments'
        Test-LinkedBinDirectory $Stage
        Write-Output 'Self-test passed (SHA-256, HTTPS and symlinks)'
    } finally { [IO.Directory]::Delete($Stage, $true) }
}

if ($Help) { Write-Output "Usage: install.ps1 $InstallOptions"; exit 0 }
if ($SelfTest) {
    if ($Check) { throw 'Use either -Check or -SelfTest' }
    Test-PinnedInstaller
    exit 0
}
$Destination = Get-Destination $Payload
if ($Check) { Write-Output "Download $PinnedUrl to $Destination"; exit 0 }
Assert-Destination $Destination $true
$Stage = New-InstallerStage
try {
    $File = [IO.Path]::Combine($Stage, 'payload')
    Save-Https $PinnedUrl $File 268435456
    Assert-Digest $File $ExpectedSha256
    Install-VerifiedPayload $File $Destination $true
} finally { [IO.Directory]::Delete($Stage, $true) }
