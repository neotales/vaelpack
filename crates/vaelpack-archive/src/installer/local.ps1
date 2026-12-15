
if ($Help) { Write-Output "Usage: install.ps1 $InstallOptions"; exit 0 }
$Destination = Get-Destination $Payload
if ($Check) { Write-Output "Install $Payload to $Destination"; exit 0 }
Install-Payload ([IO.Path]::Combine($PSScriptRoot, $Payload)) $Destination $true
