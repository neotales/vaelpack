
function Test-AssetName([string]$Name) {
    $Name -cmatch '\A[a-zA-Z0-9][a-zA-Z0-9._+-]{0,239}\z' -and !$Name.EndsWith('.')
}

function Get-ReleaseVersion([string]$Value) {
    if ($Value.StartsWith('v', [StringComparison]::Ordinal)) { $Value = $Value.Substring(1) }
    if (!(Test-AssetName $Value)) { throw 'Invalid release version' }
    $Value
}

function Get-LatestUrl {
    if ($BaseUrl.EndsWith('/releases/download', [StringComparison]::Ordinal)) {
        $BaseUrl.Substring(0, $BaseUrl.Length - 9) + "/latest/download/$LatestFile"
    } else {
        "$BaseUrl/$LatestFile"
    }
}

function Get-ArchiveName([string]$ResolvedVersion) {
    $Name = $ArchiveTemplate.Replace('{name}', $ReleaseName).Replace('{version}', $ResolvedVersion).
        Replace('{os}', $Os).Replace('{arch}', $Arch).Replace('{libc}', $Libc).
        Replace('{libc_suffix}', $Suffix).Replace('{ext}', $Ext)
    if (!(Test-AssetName $Name)) { throw 'Invalid archive filename' }
    $Name
}

function Get-ManifestDigest([string]$Manifest, [string]$ArchiveName) {
    $Digest = $null
    foreach ($Line in [IO.File]::ReadLines($Manifest)) {
        if ($Line -cmatch '\A([a-fA-F0-9]{64}) [ *](.+)\z' -and $Matches[2] -ceq $ArchiveName) {
            if ($Digest) { throw 'Duplicate archive digest' }
            $Digest = $Matches[1]
        }
    }
    if (!$Digest) { throw 'Archive digest not found' }
    $Digest
}

function Assert-EntryPath([string]$EntryPath) {
    $Relative = $EntryPath -creplace '\A(\./)+', ''
    if ($EntryPath -cne './' -and ($Relative -cnotmatch '\A[a-zA-Z0-9._+-]+(/[a-zA-Z0-9._+-]+)*/?\z' -or
        $Relative -cmatch '(^|/)\.\.?(/|\z)')) {
        throw 'Unsafe archive path (possible traversal)'
    }
}

function Assert-ZipEntry([IO.Compression.ZipArchiveEntry]$Entry, [string]$Root) {
    # Unix upper mode bits and DOS reparse flag; only files and directories are allowed.
    $Kind = ($Entry.ExternalAttributes -shr 16) -band 0xf000
    if (($Entry.ExternalAttributes -band 0x400) -or $Kind -notin @(0,0x4000,0x8000)) {
        throw 'ZIP contains a link or special entry'
    }
    Assert-EntryPath $Entry.FullName
    $FullPath = [IO.Path]::GetFullPath([IO.Path]::Combine($Root, $Entry.FullName))
    $Comparison = [StringComparison]::Ordinal
    if ($OnWindows) { $Comparison = [StringComparison]::OrdinalIgnoreCase }
    if (!$FullPath.StartsWith($Root, $Comparison) -or $FullPath.Length -le $Root.Length) {
        throw 'ZIP entry is not strictly inside staging directory'
    }
}

function Save-PayloadStream([IO.Stream]$Stream, [string]$Stage) {
    $File = [IO.File]::Open([IO.Path]::Combine($Stage, 'payload'), [IO.FileMode]::CreateNew)
    try {
        $Buffer = [byte[]]::new(65536)
        while (($Bytes = $Stream.Read($Buffer, 0, $Buffer.Length)) -gt 0) {
            if ($File.Length + $Bytes -gt 268435456) { throw 'Executable exceeds size limit' }
            $File.Write($Buffer, 0, $Bytes)
        }
        if (!$File.Length) { throw 'Empty archive executable' }
    } finally { $File.Dispose() }
}

function Read-ZipPayload([string]$Archive, [string]$Stage, [string]$ExpectedBin) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $Root = $Stage + [IO.Path]::DirectorySeparatorChar
    $Zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        $Member = $null
        if ($Zip.Entries.Count -gt 10000) { throw 'Too many ZIP entries' }
        foreach ($Entry in $Zip.Entries) {
            Assert-ZipEntry $Entry $Root
            if (($Entry.FullName -csplit '/')[-1] -ceq $ExpectedBin) {
                if ($Member) { throw 'Ambiguous archive executable' }
                $Member = $Entry
            }
        }
        if (!$Member -or $Member.Length -le 0 -or $Member.Length -gt 268435456) {
            throw 'Missing or invalid ZIP executable'
        }
        # Never use an archive-supplied path as a filesystem destination.
        $Stream = $Member.Open()
        try { Save-PayloadStream $Stream $Stage }
        finally { $Stream.Dispose() }
    } finally { $Zip.Dispose() }
}

function Get-TarPath {
    if ($OnWindows -and $env:SystemRoot) {
        $SystemTar = [IO.Path]::Combine($env:SystemRoot, 'System32\tar.exe')
        if ([IO.File]::Exists($SystemTar)) { return $SystemTar }
    }
    $Cmd = Get-Command tar -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($Cmd) { return $Cmd.Source }
    return $null
}

function Read-TarLines([string]$TarPath, [string]$Stage, [string]$Arguments) {
    # Use a bare filename with $Stage as working directory so even a
    # non-System32 GNU tar on Windows never sees a 'C:\' drive prefix
    # (MSYS2/Git tar treats 'C:' as a remote host). Stream the listing and
    # kill tar on overflow so a listing bomb cannot exhaust memory first.
    $Info = [Diagnostics.ProcessStartInfo]::new($TarPath, $Arguments)
    $Info.WorkingDirectory = $Stage
    $Info.UseShellExecute = $false
    $Info.RedirectStandardOutput = $true
    $Process = [Diagnostics.Process]::new()
    $Process.StartInfo = $Info
    $Mem = [IO.MemoryStream]::new()
    $Lines = [Collections.Generic.List[string]]::new()
    try {
        [void]$Process.Start()
        $Buffer = [byte[]]::new(8192)
        $TotalBytes = 0L
        $LineCount = 0
        $InLine = $false
        while (($Read = $Process.StandardOutput.BaseStream.Read($Buffer, 0, $Buffer.Length)) -gt 0) {
            $TotalBytes += $Read
            if ($TotalBytes -gt 4194304) {
                try { $Process.Kill() } catch {}
                $Process.WaitForExit()
                throw 'Archive listing exceeds size limit'
            }
            $Pos = 0
            while ($Pos -lt $Read) {
                $Next = [Array]::IndexOf($Buffer, [byte]10, $Pos, $Read - $Pos)
                if ($Next -lt 0) {
                    $InLine = $true
                    break
                }
                if ($Next -gt $Pos) { $InLine = $true }
                $LineCount++
                if ($LineCount -gt 10000) {
                    try { $Process.Kill() } catch {}
                    $Process.WaitForExit()
                    throw 'Too many archive entries'
                }
                $InLine = $false
                $Pos = $Next + 1
            }
            $Mem.Write($Buffer, 0, $Read)
        }
        if ($InLine) {
            $LineCount++
            if ($LineCount -gt 10000) {
                try { $Process.Kill() } catch {}
                $Process.WaitForExit()
                throw 'Too many archive entries'
            }
        }
        $Process.WaitForExit()
        if ($Process.ExitCode -ne 0) { throw 'Cannot list archive' }
        $Mem.Position = 0
        $Reader = [IO.StreamReader]::new($Mem, [Text.Encoding]::UTF8, $true)
        try {
            while ($null -ne ($Line = $Reader.ReadLine())) { $Lines.Add($Line) }
        } finally { $Reader.Dispose() }
    } finally {
        try {
            if (!$Process.HasExited) {
                $Process.Kill()
                $Process.WaitForExit()
            }
        } catch {}
        $Process.Dispose()
        $Mem.Dispose()
    }
    return ,$Lines.ToArray()
}

function Read-TarPayload([string]$Stage, [string]$ExpectedBin) {
    $TarPath = Get-TarPath
    if (!$TarPath) { throw 'tar is required to extract tar.gz archives' }
    $Names = Read-TarLines $TarPath $Stage '-tPf archive'
    $Types = Read-TarLines $TarPath $Stage '-tvPf archive'
    if ($Names.Count -ne $Types.Count -or $Names.Count -gt 10000) {
        throw 'Invalid archive listings'
    }
    $Member = $null
    for ($I = 0; $I -lt $Names.Count; $I++) {
        $Name = $Names[$I]
        Assert-EntryPath $Name
        if ($Types[$I] -cnotmatch '^[d-]' -or $Types[$I] -cmatch ' (link to|->) ') {
            throw 'Archive contains a link or special entry'
        }
        if ($Types[$I].StartsWith('-') -and ($Name -csplit '/')[-1] -ceq $ExpectedBin) {
            if ($Member) { throw 'Ambiguous archive executable' }
            $Member = $Name
        }
    }
    if (!$Member) { throw 'Executable not found in archive' }
    # PowerShell 5.1 redirects native stdout as text. Stream bytes with .NET instead.
    $Info = [Diagnostics.ProcessStartInfo]::new($TarPath, "-xOPf archive -- $Member")
    $Info.WorkingDirectory = $Stage
    $Info.UseShellExecute = $false
    $Info.RedirectStandardOutput = $true
    $Process = [Diagnostics.Process]::Start($Info)
    try {
        Save-PayloadStream $Process.StandardOutput.BaseStream $Stage
        $Process.WaitForExit()
        if ($Process.ExitCode -ne 0) { throw 'Cannot extract executable' }
    } finally {
        if (!$Process.HasExited) { $Process.Kill(); $Process.WaitForExit() }
        $Process.Dispose()
    }
}

function Expand-VerifiedPayload([string]$Stage, [string]$Digest, [string]$Format, [string]$ExpectedBin) {
    $Archive = [IO.Path]::Combine($Stage, 'archive')
    Assert-Digest $Archive $Digest
    if ($Format -eq 'zip') { Read-ZipPayload $Archive $Stage $ExpectedBin }
    else { Read-TarPayload $Stage $ExpectedBin }
}

function Test-StagedArchive([string]$Stage, [string]$Format, [string]$Rejection) {
    $Archive = [IO.Path]::Combine($Stage, 'archive')
    $PayloadPath = [IO.Path]::Combine($Stage, 'payload')
    $Digest = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash
    if ($Rejection) {
        Assert-SelfTestRejection { Expand-VerifiedPayload $Stage $Digest $Format 'sample' } $Rejection
        if ([IO.File]::Exists($PayloadPath)) { throw 'Rejected archive produced a payload' }
    } else {
        Assert-SelfTestRejection { Expand-VerifiedPayload $Stage ('0' * 64) $Format 'sample' } 'SHA-256 mismatch'
        if ([IO.File]::Exists($PayloadPath)) { throw 'Checksum failure produced a payload' }
        Expand-VerifiedPayload $Stage $Digest $Format 'sample'
        Assert-Digest $PayloadPath '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824'
        [IO.File]::Delete($PayloadPath)
    }
    [IO.File]::Delete($Archive)
}

function Test-ZipArchives([string]$Stage) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $Sample = [IO.Path]::Combine($Stage, 'sample')
    [IO.File]::WriteAllText($Sample, 'hello')
    foreach ($Name in @('', '../escape', '/abs', 'C:/drive', 'dir\evil', 'link')) {
        $Archive = [IO.Path]::Combine($Stage, 'archive')
        $Zip = [IO.Compression.ZipFile]::Open($Archive, [IO.Compression.ZipArchiveMode]::Create)
        $Rejection = ''
        try {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($Zip, $Sample, 'wrapped/sample')
            if ($Name) {
                $Entry = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($Zip, $Sample, $Name)
                $Rejection = 'Unsafe archive path (possible traversal)'
                if ($Name -eq 'link') {
                    $Entry.ExternalAttributes = -1610612736 # Unix symlink mode
                    $Rejection = 'ZIP contains a link or special entry'
                }
            }
        } finally { $Zip.Dispose() }
        Test-StagedArchive $Stage 'zip' $Rejection
    }
}

function Test-TarArchive([string]$Stage, [string]$Hex, [string]$Rejection) {
    # Decode the embedded gzip fixture without requiring APIs newer than .NET Framework.
    $Bytes = [byte[]]::new($Hex.Length / 2)
    for ($I = 0; $I -lt $Bytes.Length; $I++) {
        $Bytes[$I] = [Convert]::ToByte($Hex.Substring(2 * $I, 2), 16)
    }
    [IO.File]::WriteAllBytes([IO.Path]::Combine($Stage, 'archive'), $Bytes)
    Test-StagedArchive $Stage 'tar.gz' $Rejection
}

function Test-Installer {
    $Stage = New-InstallerStage
    try {
        Test-ZipArchives $Stage
        $Tar = Get-TarPath
        if (!$Tar) { throw 'tar is required for tar.gz archive self-test' }
        Test-TarArchive $Stage $TestTarGood ''
        Test-TarArchive $Stage $TestTarTraversal 'Unsafe archive path (possible traversal)'
        Test-TarArchive $Stage $TestTarAbsolute 'Unsafe archive path (possible traversal)'
        Test-TarArchive $Stage $TestTarLink 'Archive contains a link or special entry'
        Test-TarArchive $Stage $TestTarHardlink 'Archive contains a link or special entry'
        Write-Output 'Self-test passed (SHA-256 and archive paths)'
    } finally { [IO.Directory]::Delete($Stage, $true) }
}

if ($Help) {
    Write-Output "Usage: install.ps1 $InstallOptions"
    Write-Output '  [-Version VERSION] [-Arch ARCH] [-Os OS] [-Libc LIBC] [-BaseUrl HTTPS_URL] [-Force]'
    exit 0
}
if ($SelfTest) {
    if ($Check) { throw 'Use either -Check or -SelfTest' }
    Test-Installer
    exit 0
}
if (!$BaseUrl) { $BaseUrl = Get-AppEnv 'BASE_URL' }
if (!$BaseUrl) { $BaseUrl = $ReleaseBase }
$BaseUri = $null
if ($BaseUrl.Length -gt 2048 -or $BaseUrl -cnotmatch '\Ahttps://[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)*(:[0-9]{1,5})?(/[a-zA-Z0-9._~+/-]*)?\z' -or
    "$BaseUrl/" -cmatch '/\.\.?/' -or ![Uri]::TryCreate($BaseUrl, [UriKind]::Absolute, [ref]$BaseUri) -or
    $BaseUri.Scheme -ne 'https' -or $BaseUri.Port -eq 0) { throw 'Invalid HTTPS base URL' }
$BaseUrl = $BaseUrl.TrimEnd('/')
if (!$Version) { $Version = Get-AppEnv 'VERSION' }
if (!$Version) { $Version = $ReleaseVersion }
if ($Version -cne 'latest') { $Version = Get-ReleaseVersion $Version }
if (!$Os) { $Os = Get-AppEnv 'OS' }
if (!$Os) {
    if ($OnWindows) { $Os = 'windows' }
    elseif ($IsMacOS) { $Os = 'macos' }
    elseif ($IsLinux) { $Os = 'linux' }
    else { throw 'Unsupported host OS' }
}
$Os = $Os.ToLowerInvariant()
if ($Os -notin @('linux','macos','windows')) { throw 'Unsupported release OS' }
if (!$Arch) { $Arch = $env:ARCH }
if (!$Arch) { $Arch = Get-AppEnv 'ARCH' }
if (!$Arch) {
    if ($PSVersionTable.PSEdition -eq 'Desktop') {
        $Arch = $env:PROCESSOR_ARCHITEW6432
        if (!$Arch) { $Arch = $env:PROCESSOR_ARCHITECTURE }
    } else { $Arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString() }
}
$Arch = switch -Regex ($Arch) {
    '\A(x86_64|x64|amd64)\z' { 'amd64' }
    '\A(aarch64|arm64)\z' { 'arm64' }
    '\A(i686|i386|x86|386|amd32)\z' { 'amd32' }
    '\A(armv7l|armv7|armhf|arm32|arm)\z' { 'arm32' }
    default { throw 'Unsupported release architecture' }
}
if (!$PSBoundParameters.ContainsKey('Libc')) {
    $Libc = Get-AppEnv 'LIBC'
    if ($null -eq $Libc) { $Libc = $LinuxLibc }
}
if ($Libc -cnotin @('glibc','musl','')) { throw 'Unsupported release libc' }
if ($Os -ne 'linux') { $Libc = '' }
$Suffix = ''
if ($Libc) { $Suffix = "-$Libc" }
$Target = "$Os-$Arch$Suffix"
if ($ReleaseTargets -and $Target -cnotin ($ReleaseTargets -split ' ')) { throw "Unsupported release target: $Target" }
$Ext = 'tar.gz'
if ($Os -eq 'windows') {
    $Ext = 'zip'
    if ($AutoExe -eq '1' -and $ArchiveBin -notmatch '\.exe\z') { $ArchiveBin += '.exe' }
}
$Destination = Get-Destination $ArchiveBin
if ($Check) {
    if ($Version -ceq 'latest') { Write-Output "Version lookup: $(Get-LatestUrl) (offline; latest unresolved)" }
    Write-Output "Target: $Target"
    Write-Output "Archive: $BaseUrl/v$Version/$(Get-ArchiveName $Version)"
    Write-Output "Destination: $Destination"
    exit 0
}
Assert-Destination $Destination $Force.IsPresent
$Stage = New-InstallerStage
try {
    if ($Version -ceq 'latest') {
        $Pointer = [IO.Path]::Combine($Stage, 'latest')
        Save-Https "$(Get-LatestUrl)" $Pointer 1024
        $Version = Get-ReleaseVersion ([IO.File]::ReadAllText($Pointer) -creplace '\r?\n\z','')
        if ($Version -ceq 'latest') { throw 'Invalid latest version' }
    }
    $ArchiveName = Get-ArchiveName $Version
    $ReleaseUrl = "$BaseUrl/v$Version"
    $Manifest = [IO.Path]::Combine($Stage, 'sums')
    $Archive = [IO.Path]::Combine($Stage, 'archive')
    Save-Https "$ReleaseUrl/$ChecksumsFile" $Manifest 1048576
    $Expected = Get-ManifestDigest $Manifest $ArchiveName
    Save-Https "$ReleaseUrl/$ArchiveName" $Archive 268435456
    Expand-VerifiedPayload $Stage $Expected $Ext $ArchiveBin
    Install-VerifiedPayload ([IO.Path]::Combine($Stage, 'payload')) $Destination $Force.IsPresent
} finally { [IO.Directory]::Delete($Stage, $true) }
