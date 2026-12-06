<#
.SYNOPSIS
    Publish the zips of one larp version to that version's single GitHub release.

.DESCRIPTION
    One version = one release (tag vX.Y.Z) holding the zips of every build:
    larp-vX.Y.Z-windows-FULL.zip / -UPDATE.zip and
    larp-vX.Y.Z-linux-proton-FULL.zip / -UPDATE.zip (tools/release/package.py
    writes them). The release notes get a generated "Downloads" block with a
    link and the SHA-256 of every zip.

    It can be run again for the same version: zips are added to (or replaced in)
    the release that already exists and the Downloads block is rebuilt from what
    is attached. The hand-written part of the notes is kept unless -Notes is
    given.

    The tag vX.Y.Z must already exist on the remote: this script never creates
    or moves tags. After uploading it compares the size and SHA-256 of every zip
    with what GitHub serves.

    The release workflow (.github/workflows/release.yml) runs this on every
    version tag. Needs the GitHub CLI (gh), signed in with rights to publish
    releases. Runs in Windows PowerShell 5.1, the one that ships with Windows.

.PARAMETER Version
    The version, with or without the leading "v": 1.2.0 or v1.2.0. A test
    version adds a suffix (1.2.0-test1); publish those with -Prerelease.

.PARAMETER Assets
    Folder holding the zips to attach, named larp-vX.Y.Z-<build>-FULL.zip and
    larp-vX.Y.Z-<build>-UPDATE.zip. Leave it out to only rebuild the notes.

.PARAMETER Notes
    Markdown file with the hand-written notes (cache label, changes, install).
    They go under the generated Downloads block. Leave it out to keep the notes
    the release already has.

.PARAMETER Prerelease
    Marks the release as a pre-release. -Prerelease:$false makes a pre-release
    a normal release. Left out, a new release is a normal one and an existing
    one keeps what it is.

.PARAMETER Title
    Release title. Defaults to the tag.

.PARAMETER Repo
    owner/name of the repository to publish to.

.PARAMETER DryRun
    Show the notes and the gh commands, and change nothing.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\release\publish.ps1 -Version 1.2.0 -Assets dist -Notes notes.md -DryRun
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Assets,
    [string]$Notes,
    [switch]$Prerelease,
    [string]$Title,
    [string]$Repo = 'gamingwithhomie/larp',
    [switch]$DryRun
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

# The builds a release can hold, in the order the notes list them.
$Builds = [ordered]@{
    'windows'      = 'Windows (NVIDIA, AMD Radeon)'
    'linux-proton' = 'Linux / Proton'
}
$Kinds = @('FULL', 'UPDATE')
$BlockBegin = '<!-- downloads:begin -->'
$BlockEnd = '<!-- downloads:end -->'

function Invoke-Gh {
    # Runs gh and returns its exit code, stdout and stderr. Windows PowerShell
    # turns a native program's stderr into error records, so they are split out
    # here and never stop the script by themselves.
    param([string[]]$GhArgs, [switch]$AllowFail)
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $raw = @(& gh @GhArgs 2>&1) } finally { $ErrorActionPreference = $old }
    $code = $LASTEXITCODE
    $out = (@($raw | Where-Object { $_ -isnot [System.Management.Automation.ErrorRecord] } | ForEach-Object { "$_" })) -join "`n"
    $err = (@($raw | Where-Object { $_ -is [System.Management.Automation.ErrorRecord] } | ForEach-Object { "$_" })) -join "`n"
    if ($code -ne 0 -and -not $AllowFail) {
        throw "gh $($GhArgs -join ' ') failed (exit $code): $err"
    }
    [pscustomobject]@{ Code = $code; Out = $out; Err = $err }
}

function Get-GhJson {
    # GET an API path. Returns $null when the answer is 404.
    param([string]$Path)
    $r = Invoke-Gh -GhArgs @('api', $Path) -AllowFail
    if ($r.Code -eq 0) { return ($r.Out | ConvertFrom-Json) }
    if ($r.Err -match 'HTTP 404') { return $null }
    throw "gh api $Path failed (exit $($r.Code)): $($r.Err)"
}

function Remove-Block {
    # Release notes without the generated block.
    param([string]$Body)
    $pattern = '(?s)' + [regex]::Escape($BlockBegin) + '.*?' + [regex]::Escape($BlockEnd) + '\r?\n?'
    [regex]::Replace($Body, $pattern, '')
}

# gh writes UTF-8. Without this, Windows PowerShell reads it in the console's
# code page and the notes come back with their non-ASCII characters broken.
$oldEncoding = [Console]::OutputEncoding
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$notesFile = $null
try {
    if ($Version -notmatch '^v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z][0-9A-Za-z.]*)?)$') {
        throw "Version '$Version' is not MAJOR.MINOR.PATCH (for example 1.2.0) or MAJOR.MINOR.PATCH-suffix (a test version)."
    }
    $tag = 'v' + $Matches[1]
    if (-not $Title) { $Title = $tag }
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        throw 'The GitHub CLI (gh) is not installed or not on PATH: https://cli.github.com'
    }
    $namePattern = '^larp-' + [regex]::Escape($tag) + '-(?<build>' + ($Builds.Keys -join '|') + ')-(?<kind>' + ($Kinds -join '|') + ')\.zip$'

    # --- Local zips -----------------------------------------------------------
    $local = @{}
    if ($Assets) {
        if (-not (Test-Path -LiteralPath $Assets -PathType Container)) { throw "Assets folder not found: $Assets" }
        $zips = @(Get-ChildItem -LiteralPath $Assets -Filter *.zip -File | Sort-Object Name)
        if ($zips.Count -eq 0) { throw "No .zip files in $Assets" }
        $bad = @($zips | Where-Object { $_.Name -notmatch $namePattern } | ForEach-Object { $_.Name })
        if ($bad.Count -gt 0) {
            throw ("These files are not larp-$tag-<build>-FULL.zip / -UPDATE.zip for a known build " +
                "($($Builds.Keys -join ', ')): $($bad -join ', ')")
        }
        foreach ($z in $zips) {
            $local[$z.Name] = [pscustomobject]@{
                Name   = $z.Name
                Path   = $z.FullName
                Size   = [long]$z.Length
                Sha256 = (Get-FileHash -LiteralPath $z.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            }
        }
    }

    # --- What is on GitHub already --------------------------------------------
    if (-not (Get-GhJson "repos/$Repo/git/ref/tags/$tag")) {
        throw "Tag $tag does not exist on $Repo. Push the tag first; this script never creates tags."
    }
    # /commits/<tag> gives the commit for annotated tags too.
    $commit = Get-GhJson "repos/$Repo/commits/$tag"
    if (-not $commit) { throw "Could not read the commit of tag $tag." }
    $release = Get-GhJson "repos/$Repo/releases/tags/$tag"
    if (-not $release -and $local.Count -eq 0) {
        throw "There is no release $tag yet and no zips to attach. Pass -Assets."
    }

    # Every zip the release will hold: the ones attached now, replaced or joined
    # by the local ones.
    $files = @{}
    if ($release) {
        foreach ($a in @($release.assets)) {
            $sha = ''
            if ($a.PSObject.Properties['digest'] -and $a.digest -match '^sha256:(?<h>[0-9a-f]{64})$') { $sha = $Matches['h'] }
            $files[$a.name] = [pscustomobject]@{ Name = $a.name; Size = [long]$a.size; Sha256 = $sha }
        }
    }
    foreach ($f in $local.Values) { $files[$f.Name] = $f }

    # --- The generated Downloads block ----------------------------------------
    $rows = @()
    $hashes = @()
    foreach ($build in $Builds.Keys) {
        $links = @()
        foreach ($kind in $Kinds) {
            $name = "larp-$tag-$build-$kind.zip"
            if (-not $files.ContainsKey($name)) { continue }
            $f = $files[$name]
            $links += "[$kind](https://github.com/$Repo/releases/download/$tag/$name)"
            $shaText = 'not available'
            if ($f.Sha256) { $shaText = '`' + $f.Sha256.ToUpperInvariant() + '`' }
            $sizeText = $f.Size.ToString('N0', [Globalization.CultureInfo]::InvariantCulture)
            $hashes += "- ``$name`` ($sizeText B): $shaText"
        }
        if ($links.Count -eq 0) { $links = @('not in this release') }
        $rows += "| $($Builds[$build]) | $($links -join ', ') |"
    }
    foreach ($name in @($files.Keys | Where-Object { $_ -notmatch $namePattern } | Sort-Object)) {
        Write-Warning "The release has a file this script does not list and leaves alone: $name"
    }

    $block = @()
    $block += $BlockBegin
    $block += '### Downloads'
    $block += ''
    $block += '| For | Files |'
    $block += '|---|---|'
    $block += $rows
    $block += ''
    $block += 'FULL = first install (the complete `Larp\` folder). UPDATE = over an existing `Larp\` folder.'
    $block += ('Built from `' + $commit.sha.Substring(0, 7) + '`. SHA-256:')
    $block += $hashes
    $block += $BlockEnd

    $rest = ''
    if ($release -and $release.body) { $rest = Remove-Block ([string]$release.body) }
    if ($Notes) {
        if (-not (Test-Path -LiteralPath $Notes -PathType Leaf)) { throw "Notes file not found: $Notes" }
        $rest = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Notes).ProviderPath)
    }
    $body = (($block -join "`n") + "`n`n" + $rest.Trim()).Trim() + "`n"

    # --- Report ---------------------------------------------------------------
    $action = 'update'
    if (-not $release) { $action = 'create' }
    Write-Host "$Repo $tag -> $action"
    Write-Host "  attaching: $(if ($local.Count) { ($local.Keys | Sort-Object) -join ', ' } else { 'nothing' })"
    if (-not $rest.Trim()) { Write-Warning 'The release has no hand-written notes. Pass -Notes to add them.' }

    $notesFile = [IO.Path]::GetTempFileName()
    [IO.File]::WriteAllText($notesFile, $body, (New-Object System.Text.UTF8Encoding($false)))
    $paths = @($local.Values | Sort-Object Name | ForEach-Object { $_.Path })

    $commands = @()
    if (-not $release) {
        $create = @('release', 'create', $tag) + $paths + @('--repo', $Repo, '--verify-tag', '--title', $Title, '--notes-file', $notesFile)
        if ($Prerelease) { $create += '--prerelease' }
        $commands += , $create
    } else {
        if ($paths.Count -gt 0) {
            $commands += , (@('release', 'upload', $tag) + $paths + @('--repo', $Repo, '--clobber'))
        }
        $edit = @('release', 'edit', $tag, '--repo', $Repo, '--notes-file', $notesFile)
        if ($PSBoundParameters.ContainsKey('Title')) { $edit += @('--title', $Title) }
        if ($PSBoundParameters.ContainsKey('Prerelease')) { $edit += "--prerelease=$($Prerelease.IsPresent.ToString().ToLowerInvariant())" }
        $commands += , $edit
    }

    if ($DryRun) {
        Write-Host ''
        Write-Host '--- notes ---'
        Write-Host $body
        Write-Host '--- commands (not run) ---'
        foreach ($c in $commands) { Write-Host ('gh ' + ($c -join ' ')) }
        $global:LASTEXITCODE = 0
        return
    }

    foreach ($c in $commands) { [void](Invoke-Gh -GhArgs $c) }

    # --- Check what GitHub now serves -----------------------------------------
    $after = Get-GhJson "repos/$Repo/releases/tags/$tag"
    if (-not $after) { throw "Release $tag was not found after publishing." }
    foreach ($f in $local.Values) {
        $a = @($after.assets | Where-Object { $_.name -eq $f.Name })
        if ($a.Count -ne 1) { throw "$($f.Name) is not attached to $tag after the upload." }
        if ([long]$a[0].size -ne $f.Size) { throw "$($f.Name): GitHub has $($a[0].size) bytes, the local file has $($f.Size)." }
        $digest = if ($a[0].PSObject.Properties['digest']) { [string]$a[0].digest } else { '' }
        if (-not $digest) { throw "$($f.Name): GitHub reports no SHA-256 for the uploaded file, so it cannot be checked." }
        if ($digest -ne "sha256:$($f.Sha256)") {
            throw "$($f.Name): GitHub reports $digest, the local file is sha256:$($f.Sha256)."
        }
    }
    Write-Host "Done: $($after.html_url)"
    $global:LASTEXITCODE = 0
} finally {
    if ($notesFile -and (Test-Path -LiteralPath $notesFile)) { Remove-Item -LiteralPath $notesFile -Force }
    [Console]::OutputEncoding = $oldEncoding
}
