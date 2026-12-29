param(
    [string]$Version = "1.0.0-rc.1",
    [switch]$SkipTests,
    [switch]$IncludeNativeRuntimesInPortable
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

# 1. Disk space guard (>= 10 GiB free required)
$drive = Get-PSDrive C
$freeGiB = [math]::Round($drive.Free / 1GB, 2)
Write-Output "FREE_DISK_GIB=$freeGiB"
if ($drive.Free -lt (10GB)) {
    throw "Insufficient free disk space ($freeGiB GiB < 10 GiB reserve). Aborting release build."
}

# 2. Optional full verification gates
if (-not $SkipTests) {
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

# 3. Frontend verification + build
Push-Location (Join-Path $RepoRoot "apps\desktop")
try {
    npm.cmd run typecheck
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm.cmd run lint
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if (-not $SkipTests) {
        npm.cmd run test
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    npm.cmd run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
finally {
    Pop-Location
}

# 4. Build workspace release executables (including ruhmanga-vision-worker.exe & ruhmanga.exe)
cargo build --workspace --release --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 5. Build NSIS Windows installer via Tauri 2 CLI
Push-Location (Join-Path $RepoRoot "apps\desktop")
try {
    npx.cmd tauri build --bundles nsis -- --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
finally {
    Pop-Location
}

# 6. Collect release artifacts into dist/windows-x64/
$OutDir = Join-Path $RepoRoot "dist\windows-x64"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$NsisDir = Join-Path $RepoRoot "target\release\bundle\nsis"
$SetupSrc = Get-ChildItem -Path $NsisDir -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $SetupSrc) {
    throw "NSIS setup executable not found under $NsisDir"
}

$SetupName = "RuhManga-AI-Studio-v$Version-windows-x64-setup.exe"
$SetupDst  = Join-Path $OutDir $SetupName
Copy-Item -Force -LiteralPath $SetupSrc.FullName -Destination $SetupDst

# 7. Build Portable ZIP
$portableArgs = @{ Version = $Version; OutDir = "dist\windows-x64" }
if ($IncludeNativeRuntimesInPortable) { $portableArgs.IncludeNativeRuntimes = $true }
& (Join-Path $PSScriptRoot "build-portable.ps1") @portableArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 8. Copy user docs & licenses into release directory
Copy-Item -Force (Join-Path $RepoRoot "RELEASE_NOTES.md") (Join-Path $OutDir "RELEASE_NOTES.md")
Copy-Item -Force (Join-Path $RepoRoot "docs\user-guide\README-TR.txt") (Join-Path $OutDir "README-TR.txt")
Copy-Item -Force (Join-Path $RepoRoot "docs\user-guide\KULLANIM_KILAVUZU.md") (Join-Path $OutDir "KULLANIM_KILAVUZU.md")
Copy-Item -Force (Join-Path $RepoRoot "licenses\THIRD_PARTY_LICENSES.txt") (Join-Path $OutDir "THIRD_PARTY_LICENSES.txt")

# 9. Write SHA256SUMS.txt & release-manifest.json
$PortableName = "RuhManga-AI-Studio-v$Version-windows-x64-portable.zip"
$PortableDst  = Join-Path $OutDir $PortableName

$artifacts = @()
$sumLines  = @()
foreach ($pair in @(
    @{ type = "installer";    path = $SetupDst;    name = $SetupName },
    @{ type = "portable_zip"; path = $PortableDst; name = $PortableName }
)) {
    $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $pair.path).Hash.ToLowerInvariant()
    $sz = (Get-Item -LiteralPath $pair.path).Length
    $artifacts += [ordered]@{
        type = $pair.type
        filename = $pair.name
        size_bytes = $sz
        sha256 = $h
    }
    $sumLines += "$h  $($pair.name)"
}
$sumLines | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $OutDir "SHA256SUMS.txt")

$gitCommit = (git rev-parse --short HEAD).Trim()
$rustcVer  = (rustc --version).Trim()
$manifest = [ordered]@{
    schema_version = 1
    application = "RuhManga AI Studio"
    version = $Version
    target = "windows-x86_64"
    release_channel = if ($Version -like "*-rc*") { "release_candidate" } else { "stable" }
    code_signed = $false
    git_commit = $gitCommit
    build_timestamp_utc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    rust_version = $rustcVer
    tauri_version = "2.13.1"
    worker_protocol_version = 1
    database_schema_version = 7
    runtime_components = [ordered]@{
        onnx_runtime = "1.31.0 (load-dynamic, api-31)"
        llama_cpp = "b13721 (CUDA 13.5 + CPU)"
        webview2 = "Evergreen bootstrapper"
        vcredist = "Visual C++ 2015-2022 x64"
    }
    artifacts = $artifacts
}
$manifest | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $OutDir "release-manifest.json")

# 10. Verify all final release artifacts
& (Join-Path $PSScriptRoot "verify-release.ps1") -OutDir "dist\windows-x64"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
