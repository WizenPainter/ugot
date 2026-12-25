# Signs Windows programs and checks the result: sign.ps1 FILE...
# UGOT_SIGN says with what, in signtool's own words, and is set by one step of .github/workflows/windows-sign.yml:
#   /sha1 THUMBPRINT               a certificate in the user's store, also one that a cloud service such as SimplySign puts there
#   /dlib DLL /dmdf METADATA.json  Azure Artifact Signing
# UGOT_TIMESTAMP is the RFC 3161 server that goes with it. Paths in UGOT_SIGN may have no spaces.
$ErrorActionPreference = 'Stop'
if (-not $env:UGOT_SIGN) { throw 'UGOT_SIGN is not set' }
$time = if ($env:UGOT_TIMESTAMP) { $env:UGOT_TIMESTAMP } else { 'http://timestamp.digicert.com' }
$tool = (Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\10.*\x64\signtool.exe' | Sort-Object { [version]$_.Directory.Parent.Name })[-1].FullName
foreach ($file in $args) {
  # The server of the time is sometimes busy.
  foreach ($try in 1..4) {
    & $tool sign /fd SHA256 /tr $time /td SHA256 /d Ugot /du https://ugotmai.co ($env:UGOT_SIGN -split ' ') $file
    if (-not $LASTEXITCODE) { break }
    if ($try -eq 4) { throw "$file could not be signed" }
    Start-Sleep (5 * $try)
  }
  # /tw: a missing timestamp counts too.
  & $tool verify /pa /tw $file; if ($LASTEXITCODE) { throw "$file is signed, but Windows does not accept it" }
}
exit 0
