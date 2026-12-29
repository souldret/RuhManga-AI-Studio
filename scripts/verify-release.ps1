param(
    [string]$OutDir = "dist\windows-x64"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$OutAbs = Join-Path $RepoRoot $OutDir

$ManifestPath = Join-Path $OutAbs "release-manifest.json"
$SumsPath     = Join-Path $OutAbs "SHA256SUMS.txt"

if (-not (Test-Path $ManifestPath)) { throw "Missing release-manifest.json at $ManifestPath" }
if (-not (Test-Path $SumsPath)) { throw "Missing SHA256SUMS.txt at $SumsPath" }

$manifest = Get-Content -Raw -LiteralPath $ManifestPath | ConvertFrom-Json
$verified = 0

foreach ($art in $manifest.artifacts) {
    $filePath = Join-Path $OutAbs $art.filename
    if (-not (Test-Path -LiteralPath $filePath)) {
        throw "Artifact listed in manifest is missing: $filePath"
    }
    $actualSize = (Get-Item -LiteralPath $filePath).Length
    $actualHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $filePath).Hash.ToLowerInvariant()
    if ($actualSize -ne $art.size_bytes) {
        throw "Size mismatch for $($art.filename): expected $($art.size_bytes), got $actualSize"
    }
    if ($actualHash -ne $art.sha256) {
        throw "SHA-256 mismatch for $($art.filename): expected $($art.sha256), got $actualHash"
    }

    if ($art.type -eq "installer") {
        $bytes = [System.IO.File]::ReadAllBytes($filePath)
        if ($bytes.Length -lt 2 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
            throw "Installer $($art.filename) does not have a valid Windows PE MZ header"
        }
    }
    elseif ($art.type -eq "portable_zip") {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [System.IO.Compression.ZipFile]::OpenRead($filePath)
        try {
            if ($zip.Entries.Count -lt 10) {
                throw "Portable ZIP has unexpectedly few entries: $($zip.Entries.Count)"
            }
            $names = @($zip.Entries | ForEach-Object { $_.FullName })
            foreach ($req in @("ruhmanga-desktop.exe", "ruhmanga-vision-worker.exe", "portable.toml", "README-TR.txt")) {
                if (-not ($names | Where-Object { $_ -like "*$req" })) {
                    throw "Portable ZIP missing required entry matching: $req"
                }
            }
            foreach ($entry in $zip.Entries) {
                if ($entry.FullName -match "\.\.") {
                    throw "Unsafe path traversal entry in portable ZIP: $($entry.FullName)"
                }
            }
            Write-Output "PORTABLE_ZIP_ENTRIES=$($zip.Entries.Count) VALID=True"
        }
        finally {
            $zip.Dispose()
        }
    }
    $verified++
    Write-Output "VERIFIED [$($art.type)] $($art.filename) ($actualSize B, sha256=$actualHash)"
}

Write-Output "RELEASE_VERIFICATION=PASS ARTIFACTS_VERIFIED=$verified"
