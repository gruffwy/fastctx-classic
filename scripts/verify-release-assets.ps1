# FastCtx Classic: validate the single Windows x64 archive and its executable.
param(
    [string]$ReleaseDirectory = "dist/release"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$releasePath = Join-Path $root $ReleaseDirectory
$version = (Select-String -LiteralPath (Join-Path $root "Cargo.toml") -Pattern '^version = "([^"]+)"$').Matches[0].Groups[1].Value
$archives = [ordered]@{
    "fastctx-x86_64-pc-windows-msvc.zip" = "fastctx.exe"
}
$releaseFiles = @($archives.Keys) + @("SHA256SUMS")
# Declared independently of the staging scripts on purpose: sharing one source
# would make this check confirm the packer against itself instead of against the
# distribution contract.
$licenseFiles = @(
    "LICENSE-APACHE",
    "NOTICE",
    "THIRD_PARTY_LICENSES.md",
    "THIRD_PARTY_LICENSES_RUST.md"
)
function Assert-ExactFiles([string]$Directory, [string[]]$Expected, [string]$Label) {
    if (-not (Test-Path -LiteralPath $Directory -PathType Container)) {
        throw "$Label directory does not exist: $Directory"
    }
    $actual = @(
        Get-ChildItem -LiteralPath $Directory -File |
            ForEach-Object { $_.Name } |
            Sort-Object
    )
    $sortedExpected = @($Expected | Sort-Object)
    if ((Compare-Object -ReferenceObject $sortedExpected -DifferenceObject $actual).Count -ne 0) {
        throw "$Label file set mismatch. Expected [$($sortedExpected -join ', ')]; got [$($actual -join ', ')]."
    }
}

Assert-ExactFiles $releasePath $releaseFiles "Release"

$checksumLines = Get-Content -LiteralPath (Join-Path $releasePath "SHA256SUMS")
$checksums = @{}
foreach ($line in $checksumLines) {
    if ($line -notmatch '^([0-9a-f]{64})  ([^/\\]+)$') {
        throw "Invalid SHA256SUMS line: $line"
    }
    if ($checksums.ContainsKey($Matches[2])) {
        throw "Duplicate SHA256SUMS entry: $($Matches[2])"
    }
    $checksums[$Matches[2]] = $Matches[1]
}
if ((Compare-Object -ReferenceObject @($archives.Keys | Sort-Object) -DifferenceObject @($checksums.Keys | Sort-Object)).Count -ne 0) {
    throw "SHA256SUMS does not cover exactly the published release archives"
}
foreach ($name in $archives.Keys) {
    $actualHash = (Get-FileHash -LiteralPath (Join-Path $releasePath $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($checksums[$name] -ne $actualHash) {
        throw "SHA-256 mismatch for $name"
    }
}

$workspace = Join-Path ([System.IO.Path]::GetTempPath()) ("fastctx-release-verify-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $workspace | Out-Null
try {
    foreach ($archive in $archives.GetEnumerator()) {
        $destination = Join-Path $workspace ([System.IO.Path]::GetFileNameWithoutExtension($archive.Key))
        New-Item -ItemType Directory -Path $destination | Out-Null
        $assetPath = Join-Path $releasePath $archive.Key
        Expand-Archive -LiteralPath $assetPath -DestinationPath $destination
        $expectedContents = @($archive.Value) + $licenseFiles
        $actualContents = @(
            Get-ChildItem -LiteralPath $destination -Recurse -File |
                ForEach-Object { [System.IO.Path]::GetRelativePath($destination, $_.FullName).Replace("\", "/") } |
                Sort-Object
        )
        if ((Compare-Object -ReferenceObject @($expectedContents | Sort-Object) -DifferenceObject $actualContents).Count -ne 0) {
            throw "Archive content mismatch for $($archive.Key): [$($actualContents -join ', ')]"
        }
        $directories = @(Get-ChildItem -LiteralPath $destination -Recurse -Directory)
        if ($directories.Count -ne 0) {
            throw "Release archive $($archive.Key) contains a directory; contents must be flat"
        }
        foreach ($file in $licenseFiles) {
            if ((Get-FileHash -LiteralPath (Join-Path $root $file)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $destination $file)).Hash) {
                throw "License inventory mismatch: $file"
            }
        }
        if ($IsWindows) {
            $actual = & (Join-Path $destination $archive.Value) --version
            if ($LASTEXITCODE -ne 0 -or "$actual".Trim() -ne "fastctx $version") {
                throw "Executable version mismatch: expected fastctx $version, got $actual"
            }
        }
    }
} finally {
    Remove-Item -LiteralPath $workspace -Recurse -Force -ErrorAction SilentlyContinue
}
