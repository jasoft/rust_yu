$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$scriptPath = Join-Path $repoRoot "tools\release\package-scoop.ps1"

$parseErrors = $null
[void][System.Management.Automation.Language.Parser]::ParseFile($scriptPath, [ref]$null, [ref]$parseErrors)
if (@($parseErrors).Count -gt 0) {
    throw "package-scoop.ps1 解析失败: $($parseErrors | Out-String)"
}

function Write-MinimalPe {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][uint16]$Machine
    )
    $bytes = New-Object byte[] 128
    # DOS MZ signature
    $bytes[0] = 0x4D
    $bytes[1] = 0x5A
    # e_lfanew = 0x40
    $bytes[0x3C] = 0x40
    # PE\0\0 signature
    $bytes[0x40] = 0x50
    $bytes[0x41] = 0x45
    $bytes[0x42] = 0x00
    $bytes[0x43] = 0x00
    # COFF Machine (little endian)
    $machineBytes = [System.BitConverter]::GetBytes($Machine)
    $bytes[0x44] = $machineBytes[0]
    $bytes[0x45] = $machineBytes[1]
    [System.IO.File]::WriteAllBytes($Path, $bytes)
}

$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("rust-yu-scoop-test-" + [Guid]::NewGuid().ToString("N"))
try {
    New-Item -ItemType Directory -Path $tempRoot -Force | Out-Null

    # 1. 拒绝 ARM64 可执行文件
    $arm64Exe = Join-Path $tempRoot "arm64.exe"
    Write-MinimalPe -Path $arm64Exe -Machine 0xAA64
    $rejectedArm64 = $false
    try {
        & $scriptPath -BinaryPath $arm64Exe -OutputDirectory (Join-Path $tempRoot "out-arm64") -SkipManifest -Version "9.9.9"
    } catch {
        if ($_.Exception.Message -match "AMD64/x64") {
            $rejectedArm64 = $true
        } else {
            throw
        }
    }
    if (-not $rejectedArm64) {
        throw "未拒绝非 AMD64 可执行文件"
    }

    # 2. 正常打包 AMD64 可执行文件
    $x64Exe = Join-Path $tempRoot "rust-yu-tauri.exe"
    Write-MinimalPe -Path $x64Exe -Machine 0x8664
    $outputDir = Join-Path $tempRoot "out"
    $manifestPath = Join-Path $tempRoot "bucket\rust-yu.json"

    & $scriptPath -BinaryPath $x64Exe -OutputDirectory $outputDir -ManifestPath $manifestPath -Version "0.1.3"

    $archivePath = Join-Path $outputDir "rust-yu-0.1.3-windows-x64.zip"
    $shaPath = "$archivePath.sha256"
    $installLocalPath = Join-Path $outputDir "install-local.ps1"
    foreach ($required in @($archivePath, $shaPath, $installLocalPath, $manifestPath, (Join-Path $outputDir "README.txt"))) {
        if (-not (Test-Path -LiteralPath $required -PathType Leaf)) {
            throw "缺少输出文件: $required"
        }
    }

    # 解析生成的 install-local.ps1
    $installErrors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($installLocalPath, [ref]$null, [ref]$installErrors)
    if (@($installErrors).Count -gt 0) {
        throw "install-local.ps1 解析失败: $($installErrors | Out-String)"
    }

    # 检查压缩包内容
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($archivePath)
    try {
        $entries = @($zip.Entries | ForEach-Object { $_.FullName })
    } finally {
        $zip.Dispose()
    }
    foreach ($entry in @("rust-yu-tauri.exe", "portable.flag", "rust-yu.ps1", "README.txt")) {
        if ($entries -notcontains $entry) {
            throw "压缩包缺少条目: $entry (实际: $($entries -join ', '))"
        }
    }

    # 检查 manifest JSON 与 hash 一致性，且不包含 persist（避免 Junction 被 bootstrap 拒绝）
    $expectedHash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    if ($manifest.version -ne "0.1.3") { throw "manifest version 错误: $($manifest.version)" }
    if ($manifest.architecture."64bit".hash -ne $expectedHash) { throw "manifest hash 不匹配" }
    if ($manifest.PSObject.Properties.Name -contains "persist") { throw "manifest 不应包含 persist（Junction 会被 bootstrap.rs 拒绝）" }
    if (-not $manifest.post_install -or -not $manifest.pre_uninstall) { throw "manifest 缺少数据迁移 hook" }
    # 确保 bin 和 shortcuts 是二维数组，而不是被 PowerShell 拍平的一维数组
    if ($manifest.bin.Count -ne 1 -or -not ($manifest.bin[0] -is [System.Array]) -or $manifest.bin[0][0] -ne "rust-yu.ps1" -or $manifest.bin[0][1] -ne "rust-yu") {
        throw "manifest bin 必须是二维数组: $($manifest.bin | ConvertTo-Json -Compress)"
    }
    if ($manifest.shortcuts.Count -ne 1 -or -not ($manifest.shortcuts[0] -is [System.Array]) -or $manifest.shortcuts[0][0] -ne "rust-yu-tauri.exe" -or $manifest.shortcuts[0][1] -ne "Rust Yu") {
        throw "manifest shortcuts 必须是二维数组: $($manifest.shortcuts | ConvertTo-Json -Compress)"
    }
} finally {
    Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "Scoop package script tests passed" -ForegroundColor Green
