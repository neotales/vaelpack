
$OnWindows = [Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT
$InstallOptions = '[-Prefix DIR] [-InstallDir DIR | -BinDir DIR] [-System | -Global] [-BinName NAME] [-Check | -DryRun | -SelfTest]'

function Get-AppEnv([string]$Key) {
    [Environment]::GetEnvironmentVariable("${App}_$Key")
}

function Test-BinName([string]$Name) {
    if ($Name -cnotmatch '\A[a-zA-Z0-9._-]+\z' -or $Name -in @('.','..')) { return $false }
    !$OnWindows -or (!$Name.EndsWith('.') -and
        $Name -notmatch '\A(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(\.|\z)')
}

function Get-Destination([string]$DefaultName) {
    $Dir = $InstallDir
    if (!$Dir) {
        if ($Prefix) { $Dir = [IO.Path]::Combine($Prefix, 'bin') }
        elseif ($System) {
            $Dir = Get-AppEnv 'SYSTEM_BIN_DIR'
            if (!$Dir) {
                if ($OnWindows) {
                    if (!$env:ProgramFiles) { throw 'ProgramFiles is not set' }
                    $Dir = [IO.Path]::Combine($env:ProgramFiles, 'bin')
                } else { $Dir = '/usr/local/bin' }
            }
        } else {
            $Dir = Get-AppEnv 'INSTALL_DIR'
            if (!$Dir) { $Dir = $env:XDG_BIN_HOME }
            if (!$Dir) {
                if ($OnWindows -and $env:LOCALAPPDATA) {
                    $Dir = [IO.Path]::Combine($env:LOCALAPPDATA, 'Programs\bin')
                } elseif (!$HOME) { throw 'HOME is not set' }
                elseif ($OnWindows) { $Dir = [IO.Path]::Combine($HOME, 'AppData\Local\Programs\bin') }
                else { $Dir = [IO.Path]::Combine($HOME, '.local/bin') }
            }
        }
    }
    $Name = $BinName
    if (!$Name) { $Name = Get-AppEnv 'BIN_NAME' }
    if (!$Name) { $Name = $DefaultName }
    if (!(Test-BinName $Name)) { throw 'Invalid executable name' }
    if (![IO.Path]::IsPathRooted($Dir)) {
        if ($PWD.Provider.Name -ne 'FileSystem') { throw 'Relative install directories require a filesystem location' }
        $Dir = [IO.Path]::Combine($PWD.ProviderPath, $Dir)
    }
    [IO.Path]::GetFullPath([IO.Path]::Combine($Dir, $Name))
}

function Get-InstallItem([string]$Path) {
    try { Get-Item -LiteralPath $Path -Force -ErrorAction Stop }
    catch [System.Management.Automation.ItemNotFoundException] { return }
}

function Assert-Destination([string]$Path, [bool]$Replace) {
    $Item = Get-InstallItem $Path
    if ($Item -and ($Item.PSIsContainer -or ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint))) {
        throw 'Destination is a directory or reparse point'
    }
    if ($Item -and !$Replace) { throw 'Destination exists (use -Force to replace)' }
    $Bin = [IO.Path]::GetDirectoryName($Path)
    $Dir = $Bin
    while ($Dir) {
        $Item = Get-InstallItem $Dir
        if ($Item) {
            if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                $MacAlias = $IsMacOS -and $Dir -cne $Bin -and $Dir -cin @('/tmp','/var','/etc')
                if (!$MacAlias -or $Item.LinkTarget -cnotin @("private$Dir", "/private$Dir")) {
                    throw 'Bin path is a reparse point'
                }
            }
            if (!$Item.PSIsContainer) { throw 'Bin path is not a directory' }
        }
        $Dir = [IO.Path]::GetDirectoryName($Dir)
    }
}

function New-InstallerStage {
    $Temp = [IO.Path]::GetTempPath()
    if (!$OnWindows) {
        $Dir = & mktemp -d -- ([IO.Path]::Combine($Temp, 'vpack.XXXXXXXXXX'))
        if ($LASTEXITCODE -ne 0) { throw 'Cannot create staging directory' }
        return $Dir
    }
    $Dir = [IO.Path]::Combine($Temp, ('vpack-' + [Guid]::NewGuid().ToString('N')))
    $Acl = [Security.AccessControl.DirectorySecurity]::new()
    $Acl.SetAccessRuleProtection($true, $false)
    $Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    try {
        $Acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
            $Identity.User, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow'))
    } finally { $Identity.Dispose() }
    if ($PSVersionTable.PSEdition -eq 'Desktop') {
        [void][IO.Directory]::CreateDirectory($Dir, $Acl)
    } else {
        [IO.FileSystemAclExtensions]::Create([IO.DirectoryInfo]::new($Dir), $Acl)
    }
    $Dir
}

function Assert-SelfTestRejection([scriptblock]$Action, [string]$ExpectedError) {
    try { & $Action }
    catch {
        if ($_.Exception.Message -ceq $ExpectedError) { return }
        throw
    }
    throw "Self-test expected rejection: $ExpectedError"
}

function Test-LinkedBinDirectory([string]$Stage) {
    $Real = [IO.Path]::Combine($Stage, 'real')
    $Link = [IO.Path]::Combine($Stage, 'bin')
    [void][IO.Directory]::CreateDirectory($Real)
    if ($OnWindows) {
        # A junction exercises the same reparse guard without symlink privileges.
        New-Item -ItemType Junction -Path $Link -Value $Real | Out-Null
    } else {
        & ln -s -- real $Link
        if ($LASTEXITCODE -ne 0) { throw 'Cannot create self-test symlink' }
    }
    try {
        Assert-SelfTestRejection { Assert-Destination ([IO.Path]::Combine($Link, 'sample')) $true } 'Bin path is a reparse point'
    } finally { [IO.Directory]::Delete($Link) }
}

function Install-Payload([string]$Source, [string]$Destination, [bool]$Replace) {
    # The destination and its parents must not be concurrently modified by untrusted users.
    Assert-Destination $Destination $Replace
    $Dir = [IO.Path]::GetDirectoryName($Destination)
    [void][IO.Directory]::CreateDirectory($Dir)
    $Staged = [IO.Path]::Combine($Dir, ('.vpack-' + [Guid]::NewGuid().ToString('N')))
    try {
        # Unlike Copy-Item, File.Copy requires a new, literal staging file.
        [IO.File]::Copy($Source, $Staged)
        if (!$OnWindows) {
            & chmod 755 -- $Staged
            if ($LASTEXITCODE -ne 0) { throw 'Cannot set executable permissions' }
        }
        Assert-Destination $Destination $Replace
        if ($Replace -and [IO.File]::Exists($Destination)) {
            [IO.File]::Replace($Staged, $Destination, [NullString]::Value)
        } else { [IO.File]::Move($Staged, $Destination) }
        Write-Output "Installed $Destination"
    } finally {
        [IO.File]::Delete($Staged)
    }
}
