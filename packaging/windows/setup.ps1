# Run by the installer, as administrator: everything that is not copying files.
param([switch]$Subtitles, [switch]$Drivers, [switch]$Stop, [switch]$Remove)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$app = $PSScriptRoot
$task = 'Stremio Central Server'
$data = Join-Path $env:ProgramData 'Stremio Central Server'
$url = 'http://127.0.0.1:11470'
$repo = 'emanique/stremio-native-central-server'

function Stop-Server {
  # Disabled first, or the repeating trigger starts it again while files are being replaced.
  Disable-ScheduledTask $task -ErrorAction SilentlyContinue | Out-Null
  Stop-ScheduledTask $task -ErrorAction SilentlyContinue
  # Only what was started from this folder: another Stremio on this computer is left alone.
  Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$app\") } | Stop-Process -Force -ErrorAction SilentlyContinue
  Start-Sleep 1
}

if ($Stop) { Stop-Server; exit 0 }
if ($Remove) {
  Stop-Server
  Unregister-ScheduledTask $task -Confirm:$false -ErrorAction SilentlyContinue
  Unregister-ScheduledTask "$task update" -Confirm:$false -ErrorAction SilentlyContinue
  Get-NetFirewallRule -Group $task -ErrorAction SilentlyContinue | Remove-NetFirewallRule
  exit 0
}

function Get-Model($from, $to, $sha) {
  if ((Test-Path $to) -and (Get-Item $to).Length -gt 0) { return }
  "Downloading $(Split-Path $to -Leaf)"
  New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
  & curl.exe --fail --location --silent --show-error --retry 5 --output "$to.part" $from
  if ($LASTEXITCODE) { throw "download failed: $from" }
  if ($sha -and (Get-FileHash "$to.part" -Algorithm SHA256).Hash -ne $sha) { Remove-Item "$to.part"; throw "damaged download: $from" }
  Move-Item -Force "$to.part" $to
}

function Install-Models {
  $hf = 'https://huggingface.co'
  $m = "$app\subtitles\whisper\models"
  Get-Model "$hf/ggerganov/whisper.cpp/resolve/main/ggml-small.bin" "$m\ggml-small.bin" '1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b'
  Get-Model "$hf/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin" "$m\ggml-base.en.bin" 'a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002'
  Get-Model "$hf/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin" "$m\ggml-silero-v6.2.0.bin" '2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987'
  $opus = "$app\subtitles\models\opus-en-pt"
  if (-not (Test-Path "$opus\model.bin")) {
    Get-Model "https://github.com/$repo/releases/download/models-1/opus-en-pt-int8.tar.gz" "$opus\opus.tar.gz"
    & tar.exe -xzf "$opus\opus.tar.gz" -C $opus
    if ($LASTEXITCODE) { throw 'the translation model could not be unpacked' }
    Remove-Item "$opus\opus.tar.gz"
  }
}

# Windows normally installs these by itself. This is for a card still on the basic display driver.
function Install-Drivers {
  $basic = Get-CimInstance Win32_VideoController | Where-Object { $_.Name -match 'Basic Display|Básico' -or $_.ConfigManagerErrorCode -eq 28 }
  if (-not $basic) { 'Graphics driver already installed'; return }
  $session = New-Object -ComObject Microsoft.Update.Session
  $found = $session.CreateUpdateSearcher().Search("IsInstalled=0 and Type='Driver'").Updates
  $wanted = New-Object -ComObject Microsoft.Update.UpdateColl
  foreach ($u in $found) { if ($u.DriverClass -eq 'Display') { if (-not $u.EulaAccepted) { $u.AcceptEula() }; [void]$wanted.Add($u); $u.Title } }
  if ($wanted.Count -eq 0) { 'Windows Update has no driver for this card'; return }
  $d = $session.CreateUpdateDownloader(); $d.Updates = $wanted; [void]$d.Download()
  $i = $session.CreateUpdateInstaller(); $i.Updates = $wanted; "Result: $($i.Install().ResultCode)"
}

function Install-Server {
  # The account "LocalService" has few rights: it may only write in the data folder.
  & icacls.exe $data /grant '*S-1-5-19:(OI)(CI)M' /Q | Out-Null
  $settings = "$data\config\stremio-server\settings.json"
  $first = -not (Test-Path $settings)
  $busy = Get-NetTCPConnection -State Listen -LocalPort 11470, 12470 -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($busy) { throw "port $($busy.LocalPort) is already used by $((Get-Process -Id $busy.OwningProcess).Name)" }
  $action = New-ScheduledTaskAction -Execute "$app\server.exe" -Argument "--no-tray --auto-https --data-dir `"$data`"" -WorkingDirectory $app
  $always = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 99 -RestartInterval (New-TimeSpan -Minutes 1) -MultipleInstances IgnoreNew -Priority 5
  # Task Scheduler does not restart a program that crashed. A trigger every minute does,
  # and is ignored while the server is running (MultipleInstances IgnoreNew).
  $every = New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)
  Register-ScheduledTask $task -Force -Action $action -Trigger (New-ScheduledTaskTrigger -AtStartup), $every -Settings $always `
    -Principal (New-ScheduledTaskPrincipal -UserId 'S-1-5-19' -LogonType ServiceAccount) | Out-Null
  Get-NetFirewallRule -Group $task -ErrorAction SilentlyContinue | Remove-NetFirewallRule
  foreach ($protocol in 'TCP', 'UDP') {
    New-NetFirewallRule -DisplayName "$task ($protocol)" -Group $task -Direction Inbound -Action Allow -Protocol $protocol -Program "$app\server.exe" -Profile Private, Domain | Out-Null
  }
  # Does the updates asked for in the web player. Left as it is when it exists: during an update it
  # is the one running this installer.
  if (-not (Get-ScheduledTask "$task update" -ErrorAction SilentlyContinue)) {
    $update = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File `"$app\update.ps1`""
    $minute = New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)
    Register-ScheduledTask "$task update" -Action $update -Trigger $minute -User 'SYSTEM' -RunLevel Highest `
      -Settings (New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Hours 8) -MultipleInstances IgnoreNew) | Out-Null
  }
  Start-ScheduledTask $task
  for ($n = 0; ; $n++) {
    try { [void](Invoke-WebRequest -UseBasicParsing "$url/settings" -TimeoutSec 5); break } catch { if ($n -ge 60) { throw 'the server did not start' }; Start-Sleep 1 }
  }
  if ($first) {
    # 50 GB of cache, never more than half of the free disk, in whole GB (the server's own rule).
    $free = (Get-PSDrive ([IO.Path]::GetPathRoot($data).Substring(0, 1))).Free
    $size = [long][Math]::Max(1, [Math]::Min(50, [Math]::Floor($free / 2GB))) * 1GB
    $body = @{ cacheSize = $size; proxyStreamsEnabled = $true; btMaxConnections = 400 } | ConvertTo-Json
    [void](Invoke-WebRequest -UseBasicParsing -Method Post "$url/settings" -ContentType 'application/json' -Body $body)
  }
}

New-Item -ItemType Directory -Force $data | Out-Null
$log = "$data\setup.log"
$failed = $false
& {
  Get-Date
  try {
    Stop-Server
    if ($Drivers) { try { Install-Drivers } catch { "Drivers: $_" } }
    # Without the models everything else works, so a failed download is not a failed installation.
    if ($Subtitles) { try { Install-Models } catch { "Subtitles: $_" } }
    Install-Server
    $address = "$data\config\stremio-server\https-address.txt"
    for ($n = 0; $n -lt 20 -and -not (Test-Path $address); $n++) { Start-Sleep 1 }
    if (Test-Path $address) { "HTTPS: $(Get-Content $address)" } else { 'HTTPS: waiting for the certificate, it turns on by itself' }
    'Ready'
  } catch { "FAILED: $_"; $script:failed = $true }
} *>&1 | Out-File -Encoding utf8 $log
if ($failed) { exit 1 }
exit 0
