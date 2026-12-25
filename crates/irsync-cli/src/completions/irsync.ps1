# Tab completion for irsync, printed by `irsync completions`. On each Tab it
# runs `irsync --tab-complete`, which reads irsync's config file and never the
# network. The first line of the answer is `files` when a file can go here; each
# further line is one match.

Register-ArgumentCompleter -Native -CommandName 'irsync' -ScriptBlock {
    param($typed, $line, $cursor)

    $words = @($line.CommandElements | Where-Object { $_.Extent.EndOffset -lt $cursor } | ForEach-Object {
        if ($_ -is [System.Management.Automation.Language.StringConstantExpressionAst]) { $_.Value } else { $_.Extent.Text }
    })
    if ($words.Count -eq 0) { return }
    $words[0] = 'irsync'
    $last = "$typed"
    # Before PowerShell 7.3 an empty argument is dropped, unless it is quoted.
    if ($last -eq '' -and (-not $PSNativeCommandArgumentPassing -or "$PSNativeCommandArgumentPassing" -eq 'Legacy')) {
        $last = '""'
    }
    $irsync = Get-Command irsync -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $irsync) { return }
    # irsync writes UTF-8, whatever the console is set to.
    $before = $null
    try {
        $before = [Console]::OutputEncoding
        [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
    } catch { }
    try {
        $answer = @(& $irsync --tab-complete @words $last 2>$null)
    } finally {
        if ($before) { try { [Console]::OutputEncoding = $before } catch { } }
    }
    $found = @($answer | Select-Object -Skip 1)
    # With no match PowerShell would offer files: keep the word as it is.
    if ($found.Count -eq 0 -and $answer.Count -gt 0 -and $answer[0] -ne 'files' -and $typed) { $found = @("$typed") }
    $found | ForEach-Object {
        $text = $_
        if ($text -notmatch '^[\w./:=-]+$') { $text = "'" + $text.Replace("'", "''") + "'" }
        [System.Management.Automation.CompletionResult]::new($text, $_, 'ParameterValue', $_)
    }
    # Files too when irsync has no answer.
    if ($answer.Count -eq 0 -or $answer[0] -eq 'files') {
        $flag = ''
        $path = "$typed"
        if ($path -match '^(--[^=]+=)(.*)$') { $flag = $Matches[1]; $path = $Matches[2] }
        [System.Management.Automation.CompletionCompleters]::CompleteFilename($path) | ForEach-Object {
            [System.Management.Automation.CompletionResult]::new($flag + $_.CompletionText, $_.ListItemText, $_.ResultType, $_.ToolTip)
        }
    }
}
