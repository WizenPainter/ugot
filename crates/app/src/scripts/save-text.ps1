# @ugot.name: Save text to Downloads
# Saves each conversation as a text file. The file is named after the
# conversation's number, because a subject from a stranger is no safe file name.
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
$mail = [Console]::In.ReadToEnd() | ConvertFrom-Json
foreach ($c in $mail.conversations) {
  $text = @($c.subject)
  foreach ($m in $c.messages) { $text += "", "$($m.from.email), $($m.date)", "", $m.text }
  Set-Content -LiteralPath (Join-Path $HOME "Downloads\Ugot $([int64]$c.id).txt") -Value $text -Encoding UTF8
}
Write-Output "Saved in Downloads"
