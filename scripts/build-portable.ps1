param(
    [string]$Version = "1.0.0-rc.1",
    [string]$OutDir = "dist\windows-x64",
    [switch]$IncludeNativeRuntimes
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

$ReleaseDir = Join-Path $RepoRoot "target\release"
$DesktopExe = Join-Path $ReleaseDir "ruhmanga-desktop.exe"
$WorkerExe  = Join-Path $ReleaseDir "ruhmanga-vision-worker.exe"
$CliExe     = Join-Path $ReleaseDir "ruhmanga.exe"

foreach ($f in @($DesktopExe, $WorkerExe, $CliExe)) {
    if (-not (Test-Path -LiteralPath $f)) {
        throw "Required release executable missing: $f. Build with `cargo build --workspace --release --locked` first."
    }
}

$OutAbs = Join-Path $RepoRoot $OutDir
New-Item -ItemType Directory -Force -Path $OutAbs | Out-Null

$StageRoot = Join-Path $env:TEMP ("ruhmanga_portable_stage_" + [guid]::NewGuid().ToString("N"))
$BundleDir = Join-Path $StageRoot "RuhManga-AI-Studio-Portable"
New-Item -ItemType Directory -Force -Path $BundleDir | Out-Null

try {
    Copy-Item -LiteralPath $DesktopExe -Destination (Join-Path $BundleDir "ruhmanga-desktop.exe")
    Copy-Item -LiteralPath $WorkerExe  -Destination (Join-Path $BundleDir "ruhmanga-vision-worker.exe")
    Copy-Item -LiteralPath $CliExe     -Destination (Join-Path $BundleDir "ruhmanga.exe")

    # Portable mode marker (isolates data/ alongside executable; optional models_dir override)
    @"
# RuhManga AI Studio — Portable Mode Configuration
# Presence of this file stores settings, SQLite database, jobs, previews, and caches in .\data\
# To reuse an existing verified model directory without copying weights, uncomment and set:
# models_dir = "C:\\Path\\To\\models"
portable = true
"@ | Set-Content -Encoding UTF8 -LiteralPath (Join-Path $BundleDir "portable.toml")

    # Bundled assets, manifests, prompt templates, licenses, and Turkish guide
    Copy-Item -Recurse -Force (Join-Path $RepoRoot "assets\fonts") (Join-Path $BundleDir "assets\fonts")
    Copy-Item -Recurse -Force (Join-Path $RepoRoot "manifests\models") (Join-Path $BundleDir "manifests\models")
    Copy-Item -Recurse -Force (Join-Path $RepoRoot "prompts\translation") (Join-Path $BundleDir "prompts\translation")
    Copy-Item -Recurse -Force (Join-Path $RepoRoot "licenses") (Join-Path $BundleDir "licenses")
    Copy-Item -LiteralPath (Join-Path $RepoRoot "docs\user-guide\README-TR.txt") -Destination (Join-Path $BundleDir "README-TR.txt")
    Copy-Item -LiteralPath (Join-Path $RepoRoot "RELEASE_NOTES.md") -Destination (Join-Path $BundleDir "RELEASE_NOTES.md")

    # Optional native runtimes (core ONNX Runtime CPU/CUDA DLLs + llama-server)
    $RuntimeEntries = @()
    if ($IncludeNativeRuntimes) {
        $OrtLibSrc = Join-Path $RepoRoot "runtime\onnxruntime-win-x64-gpu_cuda13-1.31.0\lib"
        if (Test-Path $OrtLibSrc) {
            $OrtDst = Join-Path $BundleDir "runtime\onnxruntime-win-x64-gpu_cuda13-1.31.0\lib"
            New-Item -ItemType Directory -Force -Path $OrtDst | Out-Null
            foreach ($dll in @("onnxruntime.dll", "onnxruntime_providers_shared.dll", "onnxruntime_providers_cuda.dll")) {
                $srcDll = Join-Path $OrtLibSrc $dll
                if (Test-Path $srcDll) {
                    $dstDll = Join-Path $OrtDst $dll
                    Copy-Item -LiteralPath $srcDll -Destination $dstDll
                    $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $dstDll).Hash.ToLowerInvariant()
                    $len = (Get-Item -LiteralPath $dstDll).Length
                    $RuntimeEntries += [ordered]@{
                        component_id = "onnxruntime-1.31.0"
                        version = "1.31.0"
                        architecture = "x86_64"
                        relative_path = "runtime/onnxruntime-win-x64-gpu_cuda13-1.31.0/lib/$dll"
                        size_bytes = $len
                        sha256 = $h
                        license = "MIT"
                        required = ($dll -ne "onnxruntime_providers_cuda.dll")
                        cuda_compatible = ($dll -eq "onnxruntime_providers_cuda.dll")
                    }
                }
            }
        }

        $LlamaSrc = Join-Path $RepoRoot "runtime\llama-b13721-win-cuda-13.5-x64"
        if (Test-Path $LlamaSrc) {
            $LlamaDst = Join-Path $BundleDir "runtime\llama-b13721-win-cuda-13.5-x64"
            New-Item -ItemType Directory -Force -Path $LlamaDst | Out-Null
            $llamaFiles = @("llama-server.exe", "llama.dll", "llama-common.dll", "ggml.dll", "ggml-base.dll", "ggml-cpu-x64.dll", "ggml-cpu-haswell.dll", "ggml-cpu-skylakex.dll", "ggml-cpu-zen4.dll", "ggml-cuda.dll", "libomp.dll", "cudart64_13.dll", "cublas64_13.dll", "cublasLt64_13.dll")
            foreach ($lf in $llamaFiles) {
                $srcLf = Join-Path $LlamaSrc $lf
                if (Test-Path $srcLf) {
                    $dstLf = Join-Path $LlamaDst $lf
                    Copy-Item -LiteralPath $srcLf -Destination $dstLf
                    $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $dstLf).Hash.ToLowerInvariant()
                    $len = (Get-Item -LiteralPath $dstLf).Length
                    $RuntimeEntries += [ordered]@{
                        component_id = "llama-cpp-b13721"
                        version = "b13721"
                        architecture = "x86_64"
                        relative_path = "runtime/llama-b13721-win-cuda-13.5-x64/$lf"
                        size_bytes = $len
                        sha256 = $h
                        license = if ($lf -match "^(cudart|cublas)") { "NVIDIA CUDA EULA" } else { "MIT" }
                        required = ($lf -in @("llama-server.exe", "ggml.dll", "ggml-base.dll"))
                        cuda_compatible = ($lf -match "(cuda|cublas)")
                    }
                }
            }
        }
    }

    $RuntimeManifestPath = Join-Path $OutAbs "runtime-manifest.json"
    $runtimeManifest = [ordered]@{
        schema_version = 1
        application = "RuhManga AI Studio"
        version = $Version
        target = "windows-x86_64"
        bundled_in_portable = [bool]$IncludeNativeRuntimes
        components = $RuntimeEntries
    }
    $runtimeManifest | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 -LiteralPath $RuntimeManifestPath
    Copy-Item -LiteralPath $RuntimeManifestPath -Destination (Join-Path $BundleDir "runtime-manifest.json")

    $ZipName = "RuhManga-AI-Studio-v$Version-windows-x64-portable.zip"
    $ZipPath = Join-Path $OutAbs $ZipName
    $TempZip = Join-Path $OutAbs "$ZipName.tmp"
    if (Test-Path $TempZip) { Remove-Item -Force $TempZip }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($BundleDir, $TempZip, [System.IO.Compression.CompressionLevel]::Optimal, $true)

    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Move-Item -LiteralPath $TempZip -Destination $ZipPath

    $zipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $ZipPath).Hash.ToLowerInvariant()
    $zipLen  = (Get-Item -LiteralPath $ZipPath).Length
    Write-Output "PORTABLE_ZIP=$ZipPath"
    Write-Output "PORTABLE_SIZE_BYTES=$zipLen"
    Write-Output "PORTABLE_SHA256=$zipHash"
}
finally {
    if (Test-Path $StageRoot) {
        Remove-Item -Recurse -Force $StageRoot -ErrorAction SilentlyContinue
    }
}
