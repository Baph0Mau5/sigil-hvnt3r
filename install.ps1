# Sigil-Hvnt3r, one line, Windows (PowerShell):
#   irm https://github.com/Baph0Mau5/sigil-hvnt3r/releases/latest/download/install.ps1 | iex
#
# Downloads the latest release and checks it, then waits for the Orbic (its Wi-Fi or USB), asks for its
# admin password and runs the installer. Downloading comes first: on the Orbic's Wi-Fi there is often no
# internet. The password can also come from $env:SIGIL_ADMIN_PASSWORD, a changed Orbic address from
# $env:SIGIL_ORBIC_IP.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is many times slower with its progress bar

$Repo = 'Baph0Mau5/sigil-hvnt3r'
$Orbic = if ($env:SIGIL_ORBIC_IP) { $env:SIGIL_ORBIC_IP } else { '192.168.1.1' }
$WaitS = 600

function Say($m) { Write-Host "==> $m" -ForegroundColor Green }
# throw, not exit: run through iex, exit would close the PowerShell window.
function Die($m) { Write-Host "Error: $m" -ForegroundColor Red; throw "Sigil-Hvnt3r install stopped: $m" }
function OrbicUp {
  try { Invoke-WebRequest -Uri "http://$Orbic/" -TimeoutSec 3 -UseBasicParsing | Out-Null; $true } catch { $false }
}

if (-not [Environment]::Is64BitOperatingSystem) { Die 'Sigil-Hvnt3r needs 64-bit Windows.' }

try {
  $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ 'User-Agent' = 'sigil-hvnt3r-install' }
} catch { Die "couldn't find the latest release (no internet?)." }
$Tag = $rel.tag_name
$Name = "rayhunter-$Tag-windows-x86_64"
$Dir = Join-Path ([IO.Path]::GetTempPath()) ("sigil-hvnt3r-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $Dir | Out-Null

try {
  Say "Downloading Sigil-Hvnt3r $Tag for Windows"
  $Url = "https://github.com/$Repo/releases/download/$Tag"
  Invoke-WebRequest -Uri "$Url/$Name.zip" -OutFile "$Dir\$Name.zip" -UseBasicParsing
  $sum = $rel.assets | Where-Object { $_.name -eq "$Name.zip.sha256" }
  if ($sum) {
    $want = ((Invoke-WebRequest -Uri "$Url/$Name.zip.sha256" -UseBasicParsing).Content -split '\s+')[0].ToLower()
    $got = (Get-FileHash -Algorithm SHA256 "$Dir\$Name.zip").Hash.ToLower()
    if ($want -ne $got) { Die "the download is damaged (checksum doesn't match). Try again." }
    Say 'Checksum OK'
  }
  Expand-Archive -Path "$Dir\$Name.zip" -DestinationPath $Dir -Force
  $Installer = Get-ChildItem -Path $Dir -Recurse -Filter 'installer.exe' | Select-Object -First 1
  if (-not $Installer) { Die 'the download has no installer in it.' }

  # The Orbic: its admin page answers on 192.168.1.1 once this computer is on its Wi-Fi or USB.
  if (-not (OrbicUp)) {
    Say 'Now connect to the Orbic: turn it on (hold power), then join its Wi-Fi or plug it in over USB.'
    Say "Waiting for it at $Orbic (Ctrl-C to stop)..."
    $n = 0
    while (-not (OrbicUp)) {
      $n += 3; if ($n -ge $WaitS) { Die "no Orbic at $Orbic after $($WaitS / 60) minutes." }
      Start-Sleep -Seconds 3
    }
  }
  Say 'Found the Orbic'

  $Password = $env:SIGIL_ADMIN_PASSWORD
  if (-not $Password) {
    $s = Read-Host -AsSecureString 'Orbic admin password (the one for its web page, usually under the battery)'
    $Password = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($s))
    if (-not $Password) { Die 'no password given.' }
  }

  Say 'Installing. Leave the Orbic plugged in and on until it reboots.'
  Push-Location $Installer.DirectoryName
  try { & $Installer.FullName orbic --admin-ip $Orbic --admin-password $Password } finally { Pop-Location }
  if ($LASTEXITCODE -ne 0) { Die 'the installer stopped with an error (see above).' }
  Say 'Done. When the Orbic restarts, leave its buttons alone for 5 seconds and Sigil-Hvnt3r takes the screen.'
} finally {
  Remove-Item -Recurse -Force $Dir -ErrorAction SilentlyContinue
}
