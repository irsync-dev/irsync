# Install irsync on Windows: find the newest release for a channel and run
# its installer.
#
#   irm https://irsync.org/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://irsync.org/install.ps1))) -Beta
#
# Channels: stable by default; -Beta also allows beta releases; -Alpha allows
# alpha and beta. -RequireSignature fails if the installer's signature cannot
# be checked (no irsync with verify-signature, and no minisign) instead of
# only warning. -NoModifyPath, -Uninstall, -Client yes|no, -Daemon yes|no,
# -Yes and -NoService go to the release's own installer, which passes the
# last four to irsync setup. On Linux and macOS, use install.sh.
#
# The release's installer is checked, then run as a script block rather than
# as a file, so Windows' script execution policy does not stop it, as it
# does not stop this script under irm | iex. Nothing here calls exit, which
# would close the window: a failure is an error thrown.
#
# For maintainers only: -UntrustedReleaseTesting VERSION installs the draft
# release vVERSION before it is signed and published, with gh (logged in as a
# maintainer, who alone can see a draft). It checks no signature, since a
# draft has none yet, and says so loudly; the release installer still checks
# the zip against its checksum. It cannot go with -RequireSignature. See
# "Trying the draft" in book/src/contributing/releasing.md.
#
# For tests only: IRSYNC_INSTALL_RELEASES_FILE reads the releases JSON from a
# file instead of GitHub, IRSYNC_INSTALL_DRY_RUN=1 prints what would be
# installed instead of downloading it, IRSYNC_INSTALL_DOWNLOAD_DIR reads
# irsync-installer.ps1 and its signatures (.minisig, .minisig2) from that
# directory instead of downloading them, and IRSYNC_INSTALL_PUBLIC_KEYS and
# IRSYNC_INSTALL_PQ_PUBLIC_KEYS (one key per line) replace the built-in
# Ed25519 and post-quantum public keys.
[CmdletBinding()]
param(
    [switch]$Beta,
    [switch]$Alpha,
    [switch]$RequireSignature,
    [switch]$NoModifyPath,
    [switch]$Uninstall,
    [string]$UntrustedReleaseTesting,
    [ValidateSet('yes', 'no')]
    [string]$Client,
    [ValidateSet('yes', 'no')]
    [string]$Daemon,
    [switch]$Yes,
    [switch]$NoService
)

# HTTPS only, also after a redirect: a redirect to plain HTTP would let anyone
# on the network path swap the download. Returns the body's bytes.
function Get-IrsyncHttps([string]$url) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    for ($i = 0; $i -lt 10; $i++) {
        $uri = [Uri]$url
        if ($uri.Scheme -ne 'https') { throw "refusing a download that is not HTTPS: $url" }
        $req = [Net.HttpWebRequest]::Create($uri)
        $req.AllowAutoRedirect = $false
        # GitHub's API refuses a request without one.
        $req.UserAgent = 'irsync-installer'
        try { $resp = $req.GetResponse() }
        catch [Net.WebException] {
            if ($_.Exception.Response) { $resp = $_.Exception.Response } else { throw }
        }
        try {
            $code = [int]$resp.StatusCode
            if ($code -ge 300 -and $code -lt 400) {
                $url = (New-Object Uri($uri, $resp.Headers['Location'])).AbsoluteUri
                continue
            }
            if ($code -ne 200) { throw "HTTP $code" }
            $mem = New-Object IO.MemoryStream
            $resp.GetResponseStream().CopyTo($mem)
            return ,$mem.ToArray()
        } finally { $resp.Close() }
    }
    throw "too many redirects"
}

# -UntrustedReleaseTesting: install the draft release with gh. Called from
# Install-IrsyncRelease, whose variables and functions it sees.
function Install-IrsyncDraft {
    if ($RequireSignature) {
        Die "-UntrustedReleaseTesting installs a draft, which has no signatures yet; it cannot go with -RequireSignature"
    }
    $v = $UntrustedReleaseTesting
    if ($v.StartsWith('v')) { Die "give the version without the v: $($v.Substring(1))" }
    if ($v -cnotmatch '^[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}(-(alpha|beta)\.[0-9]{1,9})?$') {
        Die "$v is not a release version (X.Y.Z, X.Y.Z-beta.N or X.Y.Z-alpha.N)"
    }
    $tag = "v$v"
    $gh = Get-Command gh -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $gh) {
        Die "-UntrustedReleaseTesting needs gh, logged in to GitHub as a maintainer: only they can see a draft release"
    }
    $isDraft = & $gh.Source release view $tag --repo $repo --json isDraft --jq .isDraft
    if ($LASTEXITCODE -ne 0) {
        Die "could not find the release $tag (see gh's message above). Is gh logged in as a maintainer?"
    }
    if ("$isDraft".Trim() -ne 'true') {
        Die "$tag is published, not a draft: install it without -UntrustedReleaseTesting"
    }
    Say "WARNING: installing the DRAFT release $tag for testing."
    Say "WARNING: it is not signed yet, so NO SIGNATURE IS CHECKED. Only the checksums"
    Say "WARNING: in the draft's own installer are. Never use this on a machine you"
    Say "WARNING: care about, or for a release that is not yours to test."
    $pass = @{}
    if ($NoModifyPath) { $pass['NoModifyPath'] = $true }
    if ($Uninstall) { $pass['Uninstall'] = $true }
    if ($Client) { $pass['Client'] = $Client }
    if ($Daemon) { $pass['Daemon'] = $Daemon }
    if ($Yes) { $pass['Yes'] = $true }
    if ($NoService) { $pass['NoService'] = $true }
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("irsync-install." + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    $old = $env:IRSYNC_INSTALLER_ARCHIVE_DIR
    try {
        # The installer and every zip: the installer picks its own.
        & $gh.Source release download $tag --repo $repo --dir $tmp --pattern irsync-installer.ps1 --pattern 'irsync-*.zip' | Out-Null
        if ($LASTEXITCODE -ne 0) { Die "could not download the draft's files with gh" }
        $installer = Join-Path $tmp 'irsync-installer.ps1'
        if (-not (Test-Path -LiteralPath $installer)) { Die "the draft $tag has no irsync-installer.ps1" }
        $text = [IO.File]::ReadAllText($installer)
        $env:IRSYNC_INSTALLER_ARCHIVE_DIR = $tmp
        & ([scriptblock]::Create($text)) @pass
    } finally {
        $env:IRSYNC_INSTALLER_ARCHIVE_DIR = $old
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Everything runs inside the function, called on the last line, so a download
# cut short runs nothing: a script without its closing brace does not parse.
function Install-IrsyncRelease {
    param([switch]$Beta, [switch]$Alpha, [switch]$RequireSignature, [switch]$NoModifyPath,
          [switch]$Uninstall, [string]$UntrustedReleaseTesting, [string]$Client, [string]$Daemon,
          [switch]$Yes, [switch]$NoService)
    Set-StrictMode -Version 2.0
    $ErrorActionPreference = 'Stop'

    $repo = 'irsync-dev/irsync'
    $api = "https://api.github.com/repos/$repo/releases?per_page=100"
    $page = "https://github.com/$repo/releases"

    function Say([string]$msg) { [Console]::Error.WriteLine("irsync: $msg") }
    # The message as one plain line; the error thrown after it, which
    # PowerShell shows in its own colours and wrapping, only points to it.
    function Die([string]$msg) {
        [Console]::Error.WriteLine("irsync: $msg")
        throw "irsync: stopped (see the message above)"
    }

    # The public keys of irsync's release signatures, one per line: the key
    # lines of packaging/signing/release-keys.pub. A test keeps the two in
    # sync.
    $keys = 'RWR6ngoFwyY7D9i4MAL2T4n1UkGwrCdSGA/SMowtANaffYWkTZdrAtAZ'
    $pqKeys = 'U0yReumm9aZu5BRF+vrLUJPu/aBsSRrv9s1AwK7jTDD5gBtNyQOXOQG2'
    if ($env:IRSYNC_INSTALL_PUBLIC_KEYS) { $keys = $env:IRSYNC_INSTALL_PUBLIC_KEYS }
    if ($env:IRSYNC_INSTALL_PQ_PUBLIC_KEYS) { $pqKeys = $env:IRSYNC_INSTALL_PQ_PUBLIC_KEYS }
    $keys = @($keys -split '\s+' | Where-Object { $_ })
    $pqKeys = @($pqKeys -split '\s+' | Where-Object { $_ })

    # rank: alpha 0 < beta 1 < stable 2
    $channel = 2
    if ($Beta) { $channel = 1 }
    if ($Alpha) { $channel = 0 }

    $onWindows = $true
    if ($PSVersionTable.PSEdition -eq 'Core') { $onWindows = $IsWindows }
    if (-not $onWindows -and -not $env:IRSYNC_INSTALL_DRY_RUN -and -not $env:IRSYNC_INSTALL_DOWNLOAD_DIR) {
        Die "install.ps1 is for Windows. On Linux and macOS run: curl -LsSf https://irsync.org/install.sh | sh"
    }

    if ($UntrustedReleaseTesting) {
        Install-IrsyncDraft
        return
    }

    $unreachable = "could not reach GitHub to list releases. Check your network; GitHub also limits anonymous requests (the rate limit), so try again later. Releases are listed at $page"
    try {
        if ($env:IRSYNC_INSTALL_RELEASES_FILE) {
            $json = [IO.File]::ReadAllText($env:IRSYNC_INSTALL_RELEASES_FILE)
        } else {
            $json = [Text.Encoding]::UTF8.GetString((Get-IrsyncHttps $api))
        }
        $releases = @($json | ConvertFrom-Json)
    } catch { Die $unreachable }

    # Each tag of the shape vX.Y.Z or vX.Y.Z-(alpha|beta).N becomes a sortable
    # record; any other shape is ignored, and so are numbers longer than 9
    # digits.
    $best = $null
    $bestKey = $null
    foreach ($r in $releases) {
        if (-not ($r.PSObject.Properties.Name -contains 'tag_name')) { continue }
        $t = [string]$r.tag_name
        $m = [regex]::Match($t, '^v([0-9]{1,9})\.([0-9]{1,9})\.([0-9]{1,9})(-(alpha|beta)\.([0-9]{1,9}))?$')
        if (-not $m.Success) { continue }
        $rank = 2; $n = 0
        if ($m.Groups[4].Success) {
            if ($m.Groups[5].Value -eq 'alpha') { $rank = 0 } else { $rank = 1 }
            $n = [int]$m.Groups[6].Value
        }
        if ($rank -lt $channel) { continue }
        $key = @([int]$m.Groups[1].Value, [int]$m.Groups[2].Value, [int]$m.Groups[3].Value, $rank, $n)
        $newer = $false
        if ($null -eq $bestKey) { $newer = $true }
        else {
            for ($i = 0; $i -lt 5; $i++) {
                if ($key[$i] -ne $bestKey[$i]) { $newer = $key[$i] -gt $bestKey[$i]; break }
            }
        }
        if ($newer) { $best = $t; $bestKey = $key }
    }
    if (-not $best) {
        if ($channel -eq 2) {
            Die "no stable release yet. To install a pre-release, run again with -Alpha. Releases are listed at $page"
        }
        Die "no release found. Releases are listed at $page"
    }
    $tag = $best
    $url = "https://github.com/$repo/releases/download/$tag/irsync-installer.ps1"

    $pass = @{}
    if ($NoModifyPath) { $pass['NoModifyPath'] = $true }
    if ($Uninstall) { $pass['Uninstall'] = $true }
    if ($Client) { $pass['Client'] = $Client }
    if ($Daemon) { $pass['Daemon'] = $Daemon }
    if ($Yes) { $pass['Yes'] = $true }
    if ($NoService) { $pass['NoService'] = $true }

    if ($env:IRSYNC_INSTALL_DRY_RUN) {
        $line = "would install $tag $url"
        foreach ($k in ($pass.Keys | Sort-Object)) {
            $line += " -$k"
            if ($pass[$k] -is [string]) { $line += " $($pass[$k])" }
        }
        Write-Output $line
        return
    }

    # The releases from before the Windows build, by name: no arithmetic to
    # get wrong.
    if ($tag -match '^v0\.1\.0-alpha\.' -or $tag -match '^v0\.1\.0-beta\.[1-7]$') {
        Die "$tag has no Windows build; Windows builds start with the release after v0.1.0-beta.7. Releases are listed at $page"
    }

    # Every release from v0.1.0-beta.13 on also has a post-quantum signature,
    # .minisig2. The ones before it, by name: no arithmetic to get wrong.
    $pqRelease = -not ($tag -match '^v0\.1\.0-alpha\.' -or $tag -match '^v0\.1\.0-beta\.([1-9]|1[0-2])$')

    # Which tool checks the signature. First one that knows the post-quantum
    # kind: an irsync whose verify-signature names .minisig2, or minisign 2.
    # Then irsync if it has verify-signature (older ones do not), minisign
    # 0.x, else none.
    $verifier = 'none'
    $pqTool = $false
    $irsync = Get-Command irsync -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $minisign = Get-Command minisign -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $irsyncHelp = ''
    if ($irsync) { $irsyncHelp = & $irsync.Source verify-signature --help 2>&1 | Out-String }
    $minisignMajor = -1
    if ($minisign) {
        # "minisign 2.0.1", or "minisign 0.11"
        $minisignMajor = 0
        $v = & $minisign.Source -v 2>$null | Select-Object -First 1
        if ("$v" -match '^minisign ([0-9]+)\.') { $minisignMajor = [int]$Matches[1] }
    }
    if ($irsyncHelp -match '\.minisig2') {
        $verifier = 'irsync'
        $pqTool = $true
    } elseif ($minisignMajor -ge 2) {
        $verifier = 'minisign'
        $pqTool = $true
    } elseif ($irsyncHelp -match 'minisign') {
        $verifier = 'irsync'
    } elseif ($minisign) {
        $verifier = 'minisign'
    } elseif ($RequireSignature) {
        Die "cannot check the installer's signature: install minisign, or drop -RequireSignature"
    } else {
        Say "cannot check the installer's signature (install minisign to check it); relying on HTTPS and checksums"
    }

    Say "installing $tag"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("irsync-install." + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        function Get-Release([string]$u, [string]$file) {
            if ($env:IRSYNC_INSTALL_DOWNLOAD_DIR) {
                Copy-Item -LiteralPath (Join-Path $env:IRSYNC_INSTALL_DOWNLOAD_DIR ($u -replace '^.*/', '')) -Destination $file
            } else {
                [IO.File]::WriteAllBytes($file, (Get-IrsyncHttps $u))
            }
        }
        # A tool that knows the post-quantum kind checks only the .minisig2 of
        # a release that has one, against only the post-quantum keys: a good
        # .minisig is no stand-in for it (ADR-0076-minisign2-signatures, "The
        # rule every checker follows"). Everything else checks the .minisig.
        if ($pqTool -and $pqRelease) {
            $ext = '.minisig2'
            $checkKeys = $pqKeys
            $kind = 'post-quantum signature'
        } else {
            $ext = '.minisig'
            $checkKeys = $keys
            $kind = 'signature'
        }
        $installer = Join-Path $tmp 'irsync-installer.ps1'
        $sig = "$installer$ext"
        try { Get-Release $url $installer } catch { Die "could not download $url" }

        $bad = "the signature of $url does not match: not running it. Please report this at https://github.com/irsync-dev/irsync/blob/main/SECURITY.md"
        if ($verifier -ne 'none') {
            try { Get-Release "$url$ext" $sig } catch { Die "missing signature: could not download $url$ext" }
            if ($verifier -eq 'irsync') {
                $a = @('verify-signature')
                foreach ($k in $checkKeys) { $a += @('--public-key', $k) }
                $a += @('--trusted-comment', "irsync $tag", '--signature', $sig, $installer)
                # irsync's own message, if any, stays on stderr.
                & $irsync.Source @a | Out-Null
                $status = $LASTEXITCODE
            } else {
                $status = 1
                foreach ($k in $checkKeys) {
                    # -H: only a prehashed signature passes. Not -q: it hides the comment.
                    $out = & $minisign.Source -V -H -P $k -x $sig -m $installer 2>$null
                    if ($LASTEXITCODE -eq 0) {
                        # The check requires exactly this trusted comment, so it is the signed one.
                        if (@($out) -contains "Trusted comment: irsync $tag") { $status = 0 }
                        break
                    }
                }
            }
            # Exit 2 is irsync's usage error: it could not check, not a bad signature.
            if ($status -eq 2 -and $verifier -eq 'irsync') {
                Die "irsync could not check the signature (see above); install minisign, or update irsync, and run again"
            }
            if ($status -ne 0) { Die $bad }
            Say "good $kind on irsync-installer.ps1 (checked with $verifier), trusted comment: irsync $tag"
            if ($pqRelease -and -not $pqTool) {
                Say "this release also has a post-quantum signature; install minisign 2 or a newer irsync to check that one instead"
            }
        }
        $text = [IO.File]::ReadAllText($installer)
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
    & ([scriptblock]::Create($text)) @pass
}

# In braces: cut short anywhere in this line, the script does not parse.
& { Install-IrsyncRelease -Beta:$Beta -Alpha:$Alpha -RequireSignature:$RequireSignature -NoModifyPath:$NoModifyPath -Uninstall:$Uninstall -UntrustedReleaseTesting $UntrustedReleaseTesting -Client $Client -Daemon $Daemon -Yes:$Yes -NoService:$NoService }
