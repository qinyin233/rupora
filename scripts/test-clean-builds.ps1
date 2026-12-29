#Requires -Version 7.0
# Use a disposable local checkout, never the caller's real build outputs.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$clean = Join-Path $PSScriptRoot 'clean-builds.ps1'
$project = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
if ($env:GIT_DIR -or $env:GIT_WORK_TREE -or $env:GIT_INDEX_FILE) {
    throw 'The fixture needs an isolated Git environment.'
}
$base = $project
foreach ($part in 'target','quality') {
    $base = [IO.Directory]::CreateDirectory((Join-Path $base $part)).FullName
    if ((Get-Item -LiteralPath $base).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Unexpected fixture parent.'
    }
}
$root = (New-Item -ItemType Directory -Path (Join-Path $base "rupora-test-$([guid]::NewGuid())")).FullName

function Write-TestArtifact([string]$Name, [string]$Text = 'x') {
    $path = Join-Path $root $Name
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    [IO.File]::WriteAllText($path, $Text)
}

$junction = $null
Push-Location -LiteralPath $root
try {
    git init --quiet
    if ($LASTEXITCODE) { throw 'Test repository initialization failed.' }
    Write-TestArtifact 'Cargo.toml' 'name = "rupora"'
    Write-TestArtifact 'native/src/lib.rs'
    $empty = & $clean -Apply
    if ($empty.EligibleBytes -ne 0 -or !$empty.BelowLimit) { throw 'Unexpected empty checkout.' }
    Write-TestArtifact 'target/debug/.cargo-lock'
    $stem = 'rupora-1234567890abcdef'
    foreach ($p in 'debug/deps','debug/examples','release/deps','quality','debug') {
        Write-TestArtifact "target/$p/$stem.exe"
        Write-TestArtifact "target/$p/$stem.pdb"
        $dep = [IO.Path]::GetFullPath((Join-Path $root "target/$p/$stem.d"))
        Write-TestArtifact "target/$p/$stem.d" "${dep}: native/src/main.rs"
    }
    Write-TestArtifact "target/debug/deps/$stem.rlib"
    Write-TestArtifact 'target/debug/deps/other-0000000000000000.exe'
    Write-TestArtifact 'target/debug/deps/other-0000000000000000.pdb'
    Write-TestArtifact 'target/debug/deps/other-0000000000000000.d' 'foreign/other-0000000000000000.d: src/lib.rs'
    $decoy = 'target/debug/deps/notes-0000000000000000'
    Write-TestArtifact "$decoy.exe"
    Write-TestArtifact "$decoy.pdb"
    $dep = [IO.Path]::GetFullPath((Join-Path $root "$decoy.d"))
    Write-TestArtifact "$decoy.d" "${dep}: notes.rst"
    $inc = 'target/debug/incremental'
    $suffix = '1234567890abc'
    $session = 's-test-hash'
    foreach ($name in 'old','mixed','other','linked') {
        Write-TestArtifact "$inc/$name-$suffix/$session.lock"
        Write-TestArtifact "$inc/$name-$suffix/$session-abc/dep-graph.bin"
    }
    Write-TestArtifact "$inc/other-$suffix/$session-abc/notes.bin"
    Write-TestArtifact 'outside/keep.md'
    $junction = Join-Path $root "$inc/linked-$suffix/$session-xyz"
    if ($IsWindows) {
        [void](New-Item -ItemType Junction -Path $junction -Target (Join-Path $root 'outside'))
    } else {
        [void](New-Item -ItemType SymbolicLink -Path $junction -Target (Join-Path $root 'outside'))
    }
    $old = [datetime]::UtcNow.AddDays(-1)
    Get-ChildItem -LiteralPath target -Recurse -Force | ForEach-Object {
        if (!($_.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $_.LastWriteTimeUtc = $old }
    }
    (Get-Item -LiteralPath "target/debug/examples/$stem.pdb").LastWriteTimeUtc = [datetime]::UtcNow
    (Get-Item -LiteralPath "$inc/mixed-$suffix/$session-abc/dep-graph.bin").LastWriteTimeUtc = [datetime]::UtcNow

    if ((& $clean -KeepHours 48).EligibleBytes) { throw 'Retention interval was ignored.' }
    $preview = & $clean
    if ($preview.Applied -or $preview.BinaryPairs -ne 1 -or $preview.IncrementalCaches -ne 1 -or
        $preview.EligibleBytes -ne 4 -or !(Test-Path -LiteralPath "target/debug/deps/$stem.exe")) {
        throw "Unexpected preview $preview"
    }
    $lock = [IO.File]::Open((Resolve-Path -LiteralPath 'target/debug/.cargo-lock').Path, 'Open', 'ReadWrite', 'None')
    try {
        $blocked = $false
        try { & $clean -Apply } catch [IO.IOException] { $blocked = $true }
        if (!$blocked -or !(Test-Path -LiteralPath "$inc/old-$suffix")) { throw 'Ignored Cargo lock.' }
    } finally {
        $lock.Dispose()
    }

    $result = & $clean -Apply
    if (!$result.Applied -or $result.BeforeBytes - $result.AfterBytes -ne 4 -or
        (Test-Path -LiteralPath "target/debug/deps/$stem.exe") -or
        (Test-Path -LiteralPath "target/debug/deps/$stem.pdb") -or
        (Test-Path -LiteralPath "$inc/old-$suffix")) { throw "Incorrect cleanup $result" }
    foreach ($p in "debug/deps/$stem.d","debug/deps/$stem.rlib","debug/examples/$stem.exe",
        "release/deps/$stem.pdb","quality/$stem.exe","debug/$stem.exe",
        'debug/deps/other-0000000000000000.pdb','debug/deps/notes-0000000000000000.exe') {
        if (!(Test-Path -LiteralPath "target/$p")) { throw "Removed $p" }
    }
    foreach ($name in 'mixed','other','linked') {
        if (!(Test-Path -LiteralPath "$inc/$name-$suffix/$session-abc/dep-graph.bin")) { throw "Removed $name" }
    }
    if (!(Test-Path -LiteralPath 'outside/keep.md') -or (& $clean -Apply).EligibleBytes) { throw 'Unsafe second pass.' }
    git add --force -- "target/debug/deps/$stem.d"
    if ($LASTEXITCODE) { throw 'Unable to prepare tracked-file case.' }
    $blocked = $false
    try { & $clean -Apply } catch { $blocked = $_.Exception.Message -match 'untracked target/debug' }
    if (!$blocked) { throw 'Did not protect a tracked artifact.' }
    Write-Output 'Build cleanup checks passed.'
} finally {
    Pop-Location
    $dir = Get-Item -LiteralPath $root
    if ((Resolve-Path -LiteralPath $root).Path -cne $dir.FullName -or
        $dir.Parent.FullName -cne $base -or
        $dir.Name -notmatch '^rupora-test-[0-9a-f-]{36}$' -or
        ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Unexpected fixture path.' }
    if ($junction -and $junction.StartsWith($dir.FullName + [IO.Path]::DirectorySeparatorChar) -and
        (Test-Path -LiteralPath $junction)) {
        Remove-Item -LiteralPath $junction -Force
    }
    Remove-Item -LiteralPath $dir.FullName -Recurse -Force
}
