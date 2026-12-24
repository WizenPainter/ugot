# @ugot.name: Copy as quote
# Puts the newest message of the conversation on the clipboard, as a quote.
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
$mail = [Console]::In.ReadToEnd() | ConvertFrom-Json
$last = @($mail.conversations[0].messages)[-1]
$quote = @("$($last.from.email) wrote:") + ($last.text -split "\r?\n" | ForEach-Object { "> $_" })
Set-Clipboard -Value ($quote -join "`r`n")
Write-Output "Copied as a quote"
