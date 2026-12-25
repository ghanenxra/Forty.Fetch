# FortyFetch Installer Script for Windows
# Usage: irm https://ghanenxra.github.io/Forty.Fetch/install.ps1 | iex

$ErrorActionPreference = 'Stop'

$repo = 'ghanenxra/Forty.Fetch'
$apiUrl = "https://api.github.com/repos/$repo/releases/latest"

Write-Host ''
Write-Host '  FortyFetch Installer' -ForegroundColor White
Write-Host '  --------------------' -ForegroundColor DarkGray

try {
    $release = Invoke-RestMethod -Uri $apiUrl -Headers @{ 'User-Agent' = 'FortyFetch-Installer' }
} catch {
    Write-Host "  Failed to fetch latest release info: $_" -ForegroundColor Red
    exit 1
}

$tag = $release.tag_name
$asset = $release.assets | Where-Object { $_.name -match 'Setup\.exe$' } | Select-Object -First 1
if (-not $asset) {
    $asset = $release.assets | Where-Object { $_.name -match '\.exe$' } | Select-Object -First 1
}
if (-not $asset) {
    Write-Host '  No Windows executable found in the latest release.' -ForegroundColor Red
    exit 1
}

$sizeMb = [math]::Round($asset.size / 1MB, 1)
$tempFile = Join-Path $env:TEMP $asset.name

Write-Host "  Downloading $tag ($($asset.name), $sizeMb MB)..." -ForegroundColor Cyan
Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $tempFile -UseBasicParsing

$installDir = Join-Path $env:LOCALAPPDATA 'FortyFetch'
$targetExe = Join-Path $installDir 'FortyFetch.exe'

if ($asset.name -match 'Setup\.exe$') {
    Write-Host '  Installing silently...' -ForegroundColor Cyan
    $proc = Start-Process -FilePath $tempFile -ArgumentList '/SILENT' -Wait -PassThru
    Remove-Item -LiteralPath $tempFile -Force -ErrorAction SilentlyContinue
    if ($proc.ExitCode -ne 0) {
        Write-Host "  Installer exited with code $($proc.ExitCode)." -ForegroundColor Red
        exit $proc.ExitCode
    }
} else {
    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
    Move-Item -LiteralPath $tempFile -Destination $targetExe -Force
}

Write-Host "  Installed FortyFetch $tag to $installDir" -ForegroundColor Green
Write-Host "  Launch anytime from the Desktop or Start Menu shortcut." -ForegroundColor Gray
Write-Host ''
if (Test-Path $targetExe) {
    Start-Process -FilePath $targetExe
}
