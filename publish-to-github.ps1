# Publishes this project to your GitHub account with a release page.
# Right-click > Run with PowerShell (or: powershell -ExecutionPolicy Bypass -File publish-to-github.ps1)
#
# What it does:
#  1. installs the GitHub command-line tool if it's missing (winget), and signs you in (browser)
#  2. creates the repository on your account (you choose the name and public/private)
#  3. uploads the code (only what's committed here: no build output, screenshots or local paths)
#  4. creates release v2.0.0 with RELEASE_NOTES.md and the program zip from dist\
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$version = 'v2.0.0'
$zip = Join-Path $PSScriptRoot 'dist\ptz-control-2.0.0-windows-x64.zip'

if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    Write-Host 'Installing the GitHub command-line tool...'
    winget install --id GitHub.cli -e --accept-source-agreements --accept-package-agreements
    $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
}
gh auth status 2>$null
if ($LASTEXITCODE -ne 0) {
    Write-Host 'Signing in to GitHub (a browser window opens)...'
    gh auth login --hostname github.com --git-protocol https --web
    if ($LASTEXITCODE -ne 0) { throw 'GitHub sign-in did not finish.' }
}
gh auth setup-git

if (-not (Test-Path $zip)) { throw "Release zip not found: $zip" }

# First commit, as your GitHub account (its private no-reply e-mail address, so your real address
# isn't published).
if (-not (Test-Path .git)) { git init -b main | Out-Null }
git rev-parse --verify HEAD 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) {
    $me = gh api user | ConvertFrom-Json
    git config user.name $(if ($me.name) { $me.name } else { $me.login })
    git config user.email "$($me.id)+$($me.login)@users.noreply.github.com"
    git add -A
    git commit -q -m "PTZ Camera Control 2.0.0" -m "Rust rewrite of the PTZOptics Control App for Windows: live camera sync, presets at any speed, keyboard shortcuts and an OBS link." -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
    if ($LASTEXITCODE -ne 0) { throw 'Committing failed.' }
}

$name = Read-Host 'Repository name [ptz-camera-control]'
if ([string]::IsNullOrWhiteSpace($name)) { $name = 'ptz-camera-control' }
$vis = Read-Host 'Public or private? [private]'
$visFlag = if ($vis -match '^\s*pub') { '--public' } else { '--private' }

$hasRemote = (git remote) -contains 'origin'
if (-not $hasRemote) {
    gh repo create $name $visFlag --source . --remote origin --push --description 'Windows controller for PTZOptics / VISCA-over-IP PTZ cameras, with live sync, presets at any speed, keyboard shortcuts and an OBS link.'
    if ($LASTEXITCODE -ne 0) { throw 'Creating the repository failed.' }
} else {
    git push -u origin HEAD
}

gh release create $version $zip --title "PTZ Camera Control $($version.TrimStart('v'))" --notes-file RELEASE_NOTES.md
if ($LASTEXITCODE -ne 0) { throw 'Creating the release failed.' }

$url = gh repo view --json url -q .url
Write-Host ''
Write-Host "Done: $url"
Write-Host "Release page: $url/releases/tag/$version"
Read-Host 'Press Enter to close'
