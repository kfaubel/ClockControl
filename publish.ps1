param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet("patch", "minor", "major")]
    [string]$Bump,

    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

function Invoke-Git {
    param(
        [Parameter(Mandatory = $true)]
        [string[]]$Args
    )

    & git @Args
    if ($LASTEXITCODE -ne 0) {
        throw "git command failed: git $($Args -join ' ')"
    }
}

function Invoke-External {
    param(
        [Parameter(Mandatory = $true)]
        [string]$FilePath,

        [Parameter(Mandatory = $true)]
        [string[]]$Arguments
    )

    & $FilePath @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed: $FilePath $($Arguments -join ' ')"
    }
}

$repoRoot = $PSScriptRoot
Set-Location -Path $repoRoot

Invoke-Git -Args @("rev-parse", "--is-inside-work-tree")

$status = & git status --porcelain --untracked-files=no
if ($LASTEXITCODE -ne 0) {
    throw "Unable to read git status."
}
if ($status) {
    throw "Working tree is not clean. Commit or stash tracked changes before publishing."
}

$cargoTomlPath = Join-Path $repoRoot "Cargo.toml"
if (-not (Test-Path -Path $cargoTomlPath)) {
    throw "Cargo.toml not found at $cargoTomlPath"
}

$content = Get-Content -Path $cargoTomlPath -Raw
$pattern = '(?ms)(^\[package\]\s*$.*?^version\s*=\s*")(?<major>\d+)\.(?<minor>\d+)\.(?<patch>\d+)(")'
$match = [regex]::Match($content, $pattern)

if (-not $match.Success) {
    throw "Could not find [package] version in Cargo.toml."
}

$major = [int]$match.Groups["major"].Value
$minor = [int]$match.Groups["minor"].Value
$patch = [int]$match.Groups["patch"].Value

switch ($Bump) {
    "patch" { $patch += 1 }
    "minor" { $minor += 1; $patch = 0 }
    "major" { $major += 1; $minor = 0; $patch = 0 }
    default { throw "Unsupported bump type: $Bump" }
}

$newVersion = "$major.$minor.$patch"
$tagName = "v$newVersion"
$releaseTitle = "Release $tagName"
$assetFileName = "clock-control-$tagName.bin"
$assetPath = Join-Path ([System.IO.Path]::GetTempPath()) $assetFileName
$buildReleaseScriptPath = Join-Path $repoRoot "build-release.ps1"

& git rev-parse -q --verify "refs/tags/$tagName" *> $null
if ($LASTEXITCODE -eq 0) {
    throw "Tag $tagName already exists."
}

if (-not $DryRun) {
    if (-not (Test-Path -Path $buildReleaseScriptPath)) {
        throw "build-release.ps1 not found at $buildReleaseScriptPath"
    }

    $ghCommand = Get-Command gh -ErrorAction SilentlyContinue
    if ($null -eq $ghCommand) {
        throw "GitHub CLI (gh) is required to create releases. Install from https://cli.github.com/ and run 'gh auth login'."
    }

    & gh auth status *> $null
    if ($LASTEXITCODE -ne 0) {
        throw "GitHub CLI is not authenticated. Run 'gh auth login' and retry."
    }

    & gh release view $tagName *> $null
    if ($LASTEXITCODE -eq 0) {
        throw "GitHub Release $tagName already exists."
    }
}

$updated = [regex]::Replace(
    $content,
    $pattern,
    {
        param($m)
        $m.Groups[1].Value + $newVersion + $m.Groups[5].Value
    },
    1
)

if ($DryRun) {
    Write-Host "Dry run only. No files or git history changed."
    Write-Host "Bump type: $Bump"
    Write-Host "New version: $newVersion"
    Write-Host "Tag: $tagName"
    Write-Host "Release title: $releaseTitle"
    Write-Host "Release asset path: $assetPath"
    exit 0
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$versionCommitted = $false

try {
    [System.IO.File]::WriteAllText($cargoTomlPath, $updated, $utf8NoBom)

    if (Test-Path -Path $assetPath) {
        Remove-Item -Path $assetPath -Force
    }

    Invoke-External -FilePath $buildReleaseScriptPath -Arguments @("-Output", $assetPath)

    Invoke-Git -Args @("add", "Cargo.toml")
    Invoke-Git -Args @("commit", "-m", "Bump version to $newVersion")
    $versionCommitted = $true
    Invoke-Git -Args @("tag", "-a", $tagName, "-m", "Release $tagName")
    Invoke-Git -Args @("push")
    Invoke-Git -Args @("push", "origin", $tagName)
    Invoke-External -FilePath "gh" -Arguments @(
        "release", "create", $tagName, $assetPath,
        "--title", $releaseTitle,
        "--generate-notes"
    )
}
catch {
    if (-not $versionCommitted) {
        [System.IO.File]::WriteAllText($cargoTomlPath, $content, $utf8NoBom)
    }
    throw
}

Write-Host "Publish complete."
Write-Host "Version: $newVersion"
Write-Host "Commit pushed and tag $tagName pushed to origin."
Write-Host "GitHub Release created with asset: $assetPath"
