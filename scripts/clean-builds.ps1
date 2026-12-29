#Requires -Version 7.0
# Run from the Rupora checkout. Inspect by default. Never touch release or QA files.
[CmdletBinding()]
param(
    [switch]$Apply,
    [ValidateRange(1, 720)][int]$KeepHours = 2
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:GIT_DIR -or $env:GIT_WORK_TREE -or $env:GIT_INDEX_FILE) {
    throw 'Run from the checkout without Git directory or index overrides.'
}
$root = Get-Item -LiteralPath .
$checkout = git rev-parse --show-toplevel
if ($LASTEXITCODE -or [IO.Path]::GetFullPath($checkout) -cne $root.FullName) {
    throw 'Run from the Rupora repository root.'
}
$tracked = git ls-files -- target/debug
if ($LASTEXITCODE -or $tracked) { throw 'Expected an untracked target/debug directory.' }
$cutoff = [datetime]::UtcNow.AddHours(-$KeepHours)
$reparse = [IO.FileAttributes]::ReparsePoint
if (!(Test-Path -LiteralPath 'Cargo.toml' -PathType Leaf) -or
    !(Select-String -LiteralPath 'Cargo.toml' -Pattern '^name = "rupora"$' -Quiet) -or
    !(Test-Path -LiteralPath 'native/src/lib.rs' -PathType Leaf)) {
    throw 'Run from the Rupora repository root.'
}

function Get-RuporaWorkspaceBytes {
    $pending = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    $pending.Push($root)
    $bytes = 0L
    while ($pending.Count) {
        foreach ($item in $pending.Pop().EnumerateFileSystemInfos()) {
            if ($item.Attributes -band $reparse) { continue }
            if ($item -is [IO.DirectoryInfo]) { $pending.Push($item) }
            else { $bytes += $item.Length }
        }
    }
    return $bytes
}

function Assert-RuporaChild([IO.FileSystemInfo]$Item, [IO.DirectoryInfo]$Parent) {
    $Item.Refresh()
    if (!$Item.Exists -or ($Item.Attributes -band $reparse) -or
        [IO.Path]::GetDirectoryName($Item.FullName) -cne $Parent.FullName -or
        (Resolve-Path -LiteralPath $Item.FullName).Path -cne $Item.FullName) {
        throw "Unexpected build path $($Item.FullName)"
    }
}

# A rustc incremental directory contains only session locks and data directories.
# Leave the entire crate cache alone if any part is recent or unfamiliar.
function Get-RuporaCacheBytes([IO.DirectoryInfo]$Cache) {
    if ($Cache.LastWriteTimeUtc -ge $cutoff) { return 0L }
    $bytes = 0L
    $locks = 0
    foreach ($entry in $Cache.EnumerateFileSystemInfos()) {
        if (($entry.Attributes -band $reparse) -or $entry.LastWriteTimeUtc -ge $cutoff) { return 0L }
        if ($entry -is [IO.FileInfo]) {
            if ($entry.Name -cnotmatch '^s-[a-z0-9]+-[a-z0-9]+\.lock$') { return 0L }
            $locks++
            $bytes += $entry.Length
            continue
        }
        if ($entry.Name -cnotmatch '^s-[a-z0-9]+-[a-z0-9]+-[a-z0-9]+$') { return 0L }
        foreach ($file in $entry.EnumerateFileSystemInfos()) {
            if ($file -isnot [IO.FileInfo] -or ($file.Attributes -band $reparse) -or
                $file.LastWriteTimeUtc -ge $cutoff -or
                $file.Name -cnotmatch '^([0-9a-z]{25}\.o|(dep-graph|query-cache|work-products)\.bin|metadata\.rmeta)$') {
                return 0L
            }
            $bytes += $file.Length
        }
    }
    if ($locks) { return $bytes }
    return 0L
}

$before = Get-RuporaWorkspaceBytes
$eligible = 0L
$pairs = 0
$caches = 0
if (Test-Path -LiteralPath 'target/debug/.cargo-lock' -PathType Leaf) {
    $targetDir = Get-Item -LiteralPath 'target' -Force
    Assert-RuporaChild $targetDir $root
    $debug = Get-Item -LiteralPath 'target/debug' -Force
    Assert-RuporaChild $debug $targetDir
    $lockFile = Get-Item -LiteralPath 'target/debug/.cargo-lock' -Force
    Assert-RuporaChild $lockFile $debug
    # An active Cargo build must never race a cleanup. Also cover running tests
    # after the compiler releases the build lock.
    if ($Apply -and (Get-Process | Where-Object {
        $_.Path -and $_.Path.StartsWith($debug.FullName + [IO.Path]::DirectorySeparatorChar,
            [StringComparison]::OrdinalIgnoreCase)
    })) { throw 'A debug executable is running. Retry after it exits.' }
    $lock = if ($Apply) { [IO.File]::Open($lockFile.FullName, 'Open', 'ReadWrite', 'None') }
    try {
        foreach ($name in 'deps','examples') {
            $path = Join-Path $debug.FullName $name
            if (!(Test-Path -LiteralPath $path -PathType Container)) { continue }
            $binDir = Get-Item -LiteralPath $path -Force
            Assert-RuporaChild $binDir $debug
            foreach ($exe in $binDir.GetFiles('*.exe')) {
                if ($exe.BaseName -cnotmatch '^[a-zA-Z0-9_-]+-[a-f0-9]{16}$') { continue }
                $pdb = [IO.FileInfo]::new([IO.Path]::ChangeExtension($exe.FullName, 'pdb'))
                $dep = [IO.FileInfo]::new([IO.Path]::ChangeExtension($exe.FullName, 'd'))
                if (!$pdb.Exists -or !$dep.Exists) { continue }
                foreach ($file in $exe,$pdb,$dep) { Assert-RuporaChild $file $binDir }
                if ($exe.LastWriteTimeUtc -ge $cutoff -or $pdb.LastWriteTimeUtc -ge $cutoff -or
                    $dep.LastWriteTimeUtc -ge $cutoff) { continue }
                $rule = Get-Content -LiteralPath $dep.FullName -TotalCount 1 -Encoding utf8
                if (!$rule -or !$rule.StartsWith($dep.FullName + ': ', [StringComparison]::Ordinal) -or
                    $rule -cnotmatch '\.rs(?:\s|$)') { continue }
                $pairs++
                $eligible += $exe.Length + $pdb.Length
                if ($Apply) { Remove-Item -LiteralPath $exe.FullName,$pdb.FullName -ErrorAction Stop }
            }
        }
        $path = Join-Path $debug.FullName 'incremental'
        if (Test-Path -LiteralPath $path -PathType Container) {
            $inc = Get-Item -LiteralPath $path -Force
            Assert-RuporaChild $inc $debug
            foreach ($cache in $inc.GetDirectories()) {
                if ($cache.Name -cnotmatch '^[a-zA-Z0-9_]+-[a-z0-9]{13}$') { continue }
                Assert-RuporaChild $cache $inc
                $bytes = Get-RuporaCacheBytes $cache
                if (!$bytes) { continue }
                $caches++
                $eligible += $bytes
                if ($Apply) {
                    Assert-RuporaChild $cache $inc
                    Remove-Item -LiteralPath $cache.FullName -Recurse -Force -ErrorAction Stop
                }
            }
        }
    } finally {
        if ($lock) { $lock.Dispose() }
    }
}
$after = if ($Apply) { Get-RuporaWorkspaceBytes } else { $before }
[pscustomobject]@{
    Applied = $Apply.IsPresent
    BeforeBytes = $before
    EligibleBytes = $eligible
    BinaryPairs = $pairs
    IncrementalCaches = $caches
    AfterBytes = $after
    CleanupRecommended = $after -ge 75000000000L
    BelowLimit = $after -lt 100000000000L
}
