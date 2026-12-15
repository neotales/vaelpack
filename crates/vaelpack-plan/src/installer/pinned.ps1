
if ($Help) { Write-Output "Usage: install.ps1 $InstallOptions"; exit 0 }
$Destination = Get-Destination $Payload
if ($Check) { Write-Output "Download $PinnedUrl to $Destination"; exit 0 }
Assert-Destination $Destination $true
$Stage = New-DownloadStage
try {
    $File = [IO.Path]::Combine($Stage, 'payload')
    Save-Https $PinnedUrl $File 268435456
    Assert-Digest $File $ExpectedSha256
    Install-VerifiedPayload $File $Destination $true
} finally { [IO.Directory]::Delete($Stage, $true) }
