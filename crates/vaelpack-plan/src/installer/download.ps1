
function New-DownloadStage {
    $Temp = [IO.Path]::GetTempPath()
    if (!$OnWindows) {
        $Dir = & mktemp -d -- ([IO.Path]::Combine($Temp, 'vpack.XXXXXXXXXX'))
        if ($LASTEXITCODE -ne 0) { throw 'Cannot create staging directory' }
        return $Dir
    }
    $Dir = [IO.Path]::Combine($Temp, ('vpack-' + [Guid]::NewGuid().ToString('N')))
    [IO.Directory]::CreateDirectory($Dir).FullName
}

function Save-Https([Uri]$Uri, [string]$Path, [long]$Limit) {
    # Unlike Invoke-WebRequest's automatic redirects, validate every hop before sending.
    Add-Type -AssemblyName System.Net.Http
    $Handler = [Net.Http.HttpClientHandler]::new()
    $Handler.AllowAutoRedirect = $false
    if ($PSVersionTable.PSEdition -eq 'Desktop') {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    } else {
        $Handler.SslProtocols = [Security.Authentication.SslProtocols]::Tls12 -bor
            [Security.Authentication.SslProtocols]::Tls13
    }
    $Client = [Net.Http.HttpClient]::new($Handler)
    $Client.Timeout = [TimeSpan]::FromMinutes(3)
    $Client.MaxResponseContentBufferSize = $Limit
    try {
        for ($Hop = 0; $Hop -le 5; $Hop++) {
            if (!$Uri.IsAbsoluteUri -or $Uri.Scheme -ne 'https' -or !$Uri.Host -or $Uri.UserInfo -or $Uri.Fragment) {
                throw 'Download and redirect URLs must use HTTPS without credentials or fragments'
            }
            $Response = $Client.GetAsync($Uri).GetAwaiter().GetResult()
            try {
                $Status = [int]$Response.StatusCode
                if ($Status -in @(301,302,303,307,308) -and $Response.Headers.Location) {
                    $Uri = [Uri]::new($Uri, $Response.Headers.Location)
                    continue
                }
                if ($Status -ne 200) { throw "Download failed (HTTP $Status)" }
                $File = [IO.File]::Open($Path, [IO.FileMode]::CreateNew)
                try { $Response.Content.CopyToAsync($File).GetAwaiter().GetResult() | Out-Null }
                finally { $File.Dispose() }
                return
            } finally { $Response.Dispose() }
        }
        throw 'Too many HTTPS redirects'
    } finally { $Client.Dispose() }
}

function Assert-Digest([string]$Path, [string]$Expected) {
    $Actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($Actual -ne $Expected) { throw 'SHA-256 mismatch' }
}

function Install-VerifiedPayload([string]$Path, [string]$Destination, [bool]$Replace) {
    if ($OnWindows) { Unblock-File -LiteralPath $Path }
    Install-Payload $Path $Destination $Replace
}
