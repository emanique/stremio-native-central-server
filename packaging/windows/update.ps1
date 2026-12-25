# Run every minute by a task of the system. It does nothing until someone asks for an update in the
# web player; what is installed is always the latest release of the repository below.
$ErrorActionPreference = 'Stop'
$repo = 'emanique/stremio-native-central-server'
$app = $PSScriptRoot
$request = Join-Path $env:ProgramData 'Stremio Central Server\config\stremio-server\update-request'
$status = "$app\update-status.txt"
if (-not (Test-Path -LiteralPath $request -PathType Leaf)) { exit 0 }

function Test-Idle {
  if (Get-CimInstance Win32_Process -Filter "Name like 'python%'" | Where-Object { $_.CommandLine -match 'central_subs\.py' }) { return $false }
  try { $d = Invoke-RestMethod 'http://127.0.0.1:11470/dashboard.json' -TimeoutSec 20 } catch { return $true }
  return -not ($d.playing.Count -or $d.transcoding.hlsSessions)
}

try {
  [IO.File]::Delete($request)
  $url = & curl.exe -sIL -o NUL -w '%{url_effective}' "https://github.com/$repo/releases/latest"
  if ($url -notmatch '/tag/v(\d+\.\d+\.\d+)$') { throw 'the latest version could not be read' }
  $latest = $Matches[1]
  $current = (Get-Content "$app\VERSION").Trim()
  if ([version]$latest -le [version]$current) { Remove-Item $status -ErrorAction SilentlyContinue; exit 0 }

  # Nothing is interrupted: a film being watched or a subtitle being made is waited for (6 hours).
  Set-Content $status 'waiting'
  for ($i = 0; $i -lt 720 -and -not (Test-Idle); $i++) { Start-Sleep 30 }
  if (-not (Test-Idle)) { Set-Content $status 'failed: the server was still in use'; exit 0 }

  Set-Content $status 'installing'
  $name = "stremio-central-server-$latest-windows-x86_64.exe"
  $from = "https://github.com/$repo/releases/download/v$latest"
  $dir = "$app\update"
  New-Item -ItemType Directory -Force $dir | Out-Null
  foreach ($file in $name, "$name.sha256") {
    & curl.exe --fail --location --silent --show-error --retry 5 --output "$dir\$file" "$from/$file"
    if ($LASTEXITCODE) { throw "download failed: $file" }
  }
  $wanted = ((Get-Content "$dir\$name.sha256") -split '\s+')[0]
  if ((Get-FileHash "$dir\$name" -Algorithm SHA256).Hash -ne $wanted) { throw 'the download is damaged' }
  # The same folder and choices as the first time (subtitles, drivers).
  $done = Start-Process "$dir\$name" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
  if ($done.ExitCode) { throw "the installer ended with $($done.ExitCode)" }
  Remove-Item -Recurse -Force $dir, $status -ErrorAction SilentlyContinue
} catch {
  Set-Content $status "failed: $_"
}
