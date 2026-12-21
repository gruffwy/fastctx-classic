# FastCtx Classic: check Windows release inputs, provenance and attribution.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$cargoVersion = (Select-String -LiteralPath (Join-Path $root "Cargo.toml") -Pattern '^version = "([^"]+)"$').Matches[0].Groups[1].Value
$tracked = @(& git -C $root ls-files)
if ($LASTEXITCODE -ne 0) {
    throw "Cannot inspect the public git tree"
}
$privatePaths = @(
    $tracked |
        Where-Object {
            $_ -match '^DESIGN(?:-[^/]+)?\.md$' -or
            $_ -match '(^|/)(AGENTS|CLAUDE)\.md$' -or
            $_ -match '^\.sisyphus/' -or
            $_ -match '^dev-notes/'
        }
)
if ($privatePaths.Count -ne 0) {
    throw "Private design or agent files leaked into the public tree: $($privatePaths -join ', ')"
}

foreach ($name in @(
    "LICENSE-APACHE",
    "NOTICE",
    "THIRD_PARTY_LICENSES.md",
    "THIRD_PARTY_LICENSES_RUST.md"
)) {
    if (-not (Test-Path -LiteralPath (Join-Path $root $name) -PathType Leaf)) {
        throw "Missing release license file: $name"
    }
}

$releaseWorkflow = Get-Content -LiteralPath (Join-Path $root ".github/workflows/release.yml") -Raw
$buildWorkflow = Get-Content -LiteralPath (Join-Path $root ".github/workflows/build-windows.yml") -Raw
foreach ($required in @("cargo build --release --locked --target x86_64-pc-windows-msvc", "stage-release-archive.ps1", "finalize-release-assets.ps1", "verify-release-assets.ps1")) {
    if (-not $buildWorkflow.Contains($required)) { throw "Missing Windows build step: $required" }
}
foreach ($required in @(
    "verify-release-identity.ps1 -TagName `$env:GITHUB_REF_NAME",
    "verify-release-assets.ps1",
    "needs: verify",
    "gh release create",
    "--verify-tag",
    "gh run download",
    "sha256sum --check --strict"
)) {
    if (-not $releaseWorkflow.Contains($required)) { throw "Missing release step: $required" }
}
if ($releaseWorkflow -match 'gh release delete|--clobber|npm publish') { throw "Unexpected release operation" }

$identityVerifier = Join-Path $root "scripts/verify-release-identity.ps1"
$identityFixture = Join-Path ([System.IO.Path]::GetTempPath()) "fastctx-release-identity-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $identityFixture | Out-Null
try {
    Set-Content -LiteralPath (Join-Path $identityFixture "Cargo.toml") -Value @"
[package]
name = "release-identity-fixture"
version = "$cargoVersion"
"@
    Set-Content -LiteralPath (Join-Path $identityFixture "fixture.txt") -Value "release identity fixture"
    & git -C $identityFixture init --quiet
    if ($LASTEXITCODE -ne 0) { throw "Cannot initialize the release identity fixture" }
    & git -C $identityFixture config core.autocrlf false
    & git -C $identityFixture config user.name "FastCtx release identity fixture"
    & git -C $identityFixture config user.email "fixture@invalid.example"
    & git -C $identityFixture add Cargo.toml fixture.txt
    & git -C $identityFixture -c commit.gpgSign=false commit --quiet -m "release identity fixture"
    if ($LASTEXITCODE -ne 0) { throw "Cannot commit the release identity fixture" }
    $fixtureTag = "v$cargoVersion"
    & git -C $identityFixture -c tag.gpgSign=false tag -a $fixtureTag -m $fixtureTag
    if ($LASTEXITCODE -ne 0) { throw "Cannot create the annotated release identity fixture tag" }
    & $identityVerifier -RepositoryRoot $identityFixture -TagName $fixtureTag

    & git -C $identityFixture tag -d $fixtureTag | Out-Null
    & git -C $identityFixture tag $fixtureTag
    if ($LASTEXITCODE -ne 0) { throw "Cannot create the lightweight negative fixture tag" }
    $lightweightRejected = $false
    try {
        & $identityVerifier -RepositoryRoot $identityFixture -TagName $fixtureTag
    } catch {
        $lightweightRejected = $_.Exception.Message -eq "Release tag refs/tags/$fixtureTag must be an annotated tag"
    }
    if (-not $lightweightRejected) {
        throw "Release identity verification must reject a lightweight tag"
    }
} finally {
    Remove-Item -LiteralPath $identityFixture -Recurse -Force -ErrorAction SilentlyContinue
}

$forbiddenApiHost = "api" + ".github.com"
$networkContractFiles = @(
    (Join-Path $root "src"),
    (Join-Path $root "tests"),
    (Join-Path $root "scripts"),
    (Join-Path $root ".github"),
    (Join-Path $root "README.md"),
    (Join-Path $root "README.zh-CN.md")
)
foreach ($candidate in $networkContractFiles) {
    if (Test-Path -LiteralPath $candidate -PathType Container) {
        $matches = Get-ChildItem -LiteralPath $candidate -Recurse -File |
            Where-Object { $_.Extension -in @(".rs", ".ps1", ".yml", ".yaml", ".js", ".json", ".md") } |
            Select-String -SimpleMatch $forbiddenApiHost
    } else {
        $matches = Select-String -LiteralPath $candidate -SimpleMatch $forbiddenApiHost
    }
    if ($matches) {
        throw "The update path must never reference the rate-limited GitHub API host: $($matches.Path -join ', ')"
    }
}
