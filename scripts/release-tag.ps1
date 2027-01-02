# Release trigger (pure ASCII for Windows PowerShell 5.1+ compatibility).
# Every push to main is packaged ahead of time by .github/workflows/prebuild-release.yml. Pushing a `vX.Y.Z` tag
# makes release.yml verify, sign and publish the packages of that exact commit, or compile from source when
# no usable packages exist. The full CI of that commit must have passed; no switch skips this check.
#
#   release-tag.ps1                      push the branch, check the packages, then tag the version in tauri.conf.json
#   release-tag.ps1 -AllowSourceBuild    tag even if the packages are not ready (release compiles from source)
#   release-tag.ps1 -DryRun              only print the version and package status
#   release-tag.ps1 -BumpNext [-Version X.Y.Z]   after a release, move the repo to the next version (default: patch + 1)
param(
  [string]$Version = '',
  [switch]$AllowDirty,
  [switch]$AllowSourceBuild,
  [switch]$BumpNext,
  [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $repo
try {
  if (-not $AllowDirty) {
    $dirty = @(git status --porcelain)
    if ($dirty.Count -gt 0) {
      throw "Working tree has uncommitted changes. Commit or stash first (or pass -AllowDirty)."
    }
  }

  $confPath = Join-Path $repo 'apps/desktop/src-tauri/tauri.conf.json'
  $projectVer = [string](Get-Content -LiteralPath $confPath -Raw -Encoding UTF8 | ConvertFrom-Json).version
  if ($projectVer -notmatch '^\d+\.\d+\.\d+([.-][0-9A-Za-z.-]+)?$') {
    throw "Invalid version in tauri.conf.json: '$projectVer' (expected X.Y.Z)"
  }
  $cleanVer = $Version.Trim()
  if ($cleanVer.StartsWith('v')) {
    $cleanVer = $cleanVer.Substring(1)
  }

  if ($BumpNext) {
    if ($cleanVer -eq '') {
      $m = [regex]::Match($projectVer, '^(\d+)\.(\d+)\.(\d+)$')
      if (-not $m.Success) {
        throw "Cannot auto-increment non-standard version '$projectVer'. Pass -Version X.Y.Z explicitly."
      }
      $cleanVer = '{0}.{1}.{2}' -f $m.Groups[1].Value, $m.Groups[2].Value, ([int]$m.Groups[3].Value + 1)
    }
    if ($DryRun) {
      Write-Output "[MOSS Release] DRY RUN: next version $projectVer -> $cleanVer"
      exit 0
    }
    & node scripts/bump-version.mjs $cleanVer
    if ($LASTEXITCODE -ne 0) { throw "Failed to bump version to '$cleanVer'" }
    Write-Output "[MOSS Release] Version files updated to $cleanVer. Review, commit and push them to main now."
    exit 0
  }

  if ($cleanVer -ne '' -and $cleanVer -ne $projectVer) {
    throw "Version mismatch: -Version '$cleanVer' but tauri.conf.json is '$projectVer'. Packages embed their version, so change the repo first: release-tag.ps1 -BumpNext -Version $cleanVer"
  }
  $cleanVer = $projectVer

  $tag = "v$cleanVer"
  $existing = @(git tag --list $tag)
  if ($existing.Count -gt 0) {
    throw "Tag '$tag' already exists locally. Run release-tag.ps1 -BumpNext, commit and push, then release the new version."
  }

  $branch = (git rev-parse --abbrev-ref HEAD).Trim()
  $commit = (git rev-parse HEAD).Trim()
  # Read the configured URL: `git remote get-url` would apply local url.insteadOf rewrites.
  $remoteUrl = (git config --get remote.origin.url).Trim()
  $slugMatch = [regex]::Match($remoteUrl, 'github\.com[:/]([^/]+/[^/]+?)(?:\.git)?/?$')
  if (-not $slugMatch.Success) {
    throw "Cannot find the GitHub repository in origin URL."
  }
  $repoSlug = $slugMatch.Groups[1].Value

  if (-not $DryRun) {
    Write-Output "[MOSS Release] Pushing branch '$branch' to origin..."
    & git push origin $branch
    if ($LASTEXITCODE -ne 0) { throw "Failed to push branch '$branch'" }
  }

  & node scripts/release-prebuilt.mjs check-ci --repo $repoSlug --commit $commit
  $ciStatus = $LASTEXITCODE
  if ($ciStatus -eq 0) {
    Write-Output "[MOSS Release] Full CI PASSED at $commit."
  } else {
    Write-Output "[MOSS Release] Full CI has NOT passed at $commit (reason above)."
    Write-Output "[MOSS Release] Progress: https://github.com/$repoSlug/actions/workflows/ci.yml"
  }

  $sidecarReady = 'false'
  & node scripts/voice-helper/check-sidecar-license-gate.mjs --platform macos --require-complete | Out-Null
  if ($LASTEXITCODE -eq 0) { $sidecarReady = 'true' }

  # Exit codes: 0 = ready, 3 = not ready, anything else = the check itself failed.
  & node scripts/release-prebuilt.mjs find --repo $repoSlug --commit $commit --version $cleanVer --sidecar-ready $sidecarReady
  $status = $LASTEXITCODE
  if ($status -eq 0) {
    Write-Output "[MOSS Release] Prebuilt packages are READY for $tag at $commit. Publishing should take a few minutes."
  } elseif ($status -eq 3) {
    Write-Output "[MOSS Release] Prebuilt packages are NOT READY for $tag at $commit (reason above)."
    Write-Output "[MOSS Release] Progress: https://github.com/$repoSlug/actions/workflows/prebuild-release.yml"
  } else {
    Write-Output "[MOSS Release] Could not check prebuilt packages (error above)."
  }

  # Information only: never blocks the release. 5 runs keep the anonymous quota (60 requests per hour) for the checks above.
  if ($DryRun -or ($ciStatus -eq 0 -and ($status -eq 0 -or $AllowSourceBuild))) {
    Write-Output "[MOSS Release] Tests that recently passed only on retry:"
    & node scripts/flaky-tests.mjs --repo $repoSlug --runs 5
    if ($LASTEXITCODE -ne 0) {
      Write-Output "[MOSS Release] Could not read the unstable test list (error above). This does not block the release."
    }
  }

  if ($DryRun) {
    Write-Output "[MOSS Release] DRY RUN: branch=$branch tag=$tag version=$cleanVer"
    exit 0
  }
  if ($ciStatus -ne 0) {
    throw "Tag '$tag' was NOT created. The full CI of this commit must pass first."
  }
  if ($status -ne 0 -and -not $AllowSourceBuild) {
    throw "Tag '$tag' was NOT created. Wait for the prebuild and run this again, or pass -AllowSourceBuild to compile from source (about 30 minutes)."
  }

  Write-Output "[MOSS Release] Creating and pushing tag '$tag'..."
  & git tag -a $tag -m "MOSS $tag" $commit
  if ($LASTEXITCODE -ne 0) { throw "Failed to create tag '$tag'" }

  & git push origin $tag
  if ($LASTEXITCODE -ne 0) { throw "Failed to push tag '$tag'" }

  Write-Output "[MOSS Release] Tag '$tag' pushed."
  Write-Output "[MOSS Release] Actions progress : https://github.com/$repoSlug/actions"
  Write-Output "[MOSS Release] Release page     : https://github.com/$repoSlug/releases/tag/$tag"
  Write-Output "[MOSS Release] After it is published: run release-tag.ps1 -BumpNext, commit and push to main."
} finally {
  Pop-Location
}
