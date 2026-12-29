<#
.SYNOPSIS
    Rust Yu 单可执行文件编译与 GitHub Release 发布脚本（Windows PowerShell 5.1 兼容）。
.DESCRIPTION
    1. 强制校验 x86_64-pc-windows-msvc 工具链。
    2. 支持指定 -Version 或自动递增 patch 版本（若当前 tag 已存在）。
    3. 构建 WebUI 静态资源并内嵌到单个 rust-yu-tauri.exe（无需外置安装包/依赖文件）。
    4. 校验产物 PE 架构为 AMD64 (0x8664)，生成 SHA-256 校验文件。
    5. 提交版本改动、创建 tag、推送到 origin 并发布到 GitHub Release。
.EXAMPLE
    .\tools\release\publish-single-exe.ps1 -Version 0.1.4
.EXAMPLE
    .\tools\release\publish-single-exe.ps1 -DryRun -AllowDirty
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$Repo = "jasoft/rust_yu",
    [string]$Branch = "main",
    [string]$NotesFile = "",
    [switch]$SkipBuild,
    [switch]$SkipPush,
    [switch]$SkipRelease,
    [switch]$DryRun,
    [switch]$AllowDirty
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$script:DryRunMode = [bool]$DryRun

function Write-Step {
    param([string]$Message)
    Write-Host ""
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Ensure-CommandAvailable {
    param([Parameter(Mandatory = $true)][string]$Name)
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw "未找到命令: $Name"
    }
}

function Enable-X64ToolchainPath {
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if (-not (Test-Path -LiteralPath $cargoBin -PathType Container)) {
        throw "未找到 Rustup 目录: $cargoBin"
    }
    if (-not ($env:PATH.StartsWith($cargoBin + ";", [System.StringComparison]::OrdinalIgnoreCase))) {
        $env:PATH = "$cargoBin;$env:PATH"
    }
    $rustc = Join-Path $cargoBin "rustc.exe"
    $cargo = Join-Path $cargoBin "cargo.exe"
    if (-not (Test-Path -LiteralPath $rustc -PathType Leaf) -or -not (Test-Path -LiteralPath $cargo -PathType Leaf)) {
        throw "未找到 x64 rustc/cargo 代理: $cargoBin"
    }
    $rustcVersion = (& $rustc -vV 2>&1 | Out-String)
    if ($LASTEXITCODE -ne 0 -or $rustcVersion -notmatch 'host:\s*x86_64-pc-windows-msvc') {
        throw "强制 x64 编译链校验失败：rustc host 必须为 x86_64-pc-windows-msvc`n$rustcVersion"
    }
    return [pscustomobject]@{
        Cargo = $cargo
        Rustc = $rustc
    }
}

function Test-PeAmd64 {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    $stream = [System.IO.File]::OpenRead($ExePath)
    try {
        $header = New-Object byte[] 64
        if ($stream.Read($header, 0, 64) -ne 64) { return $false }
        if ($header[0] -ne 0x4D -or $header[1] -ne 0x5A) { return $false }
        $peOffset = [System.BitConverter]::ToUInt32($header, 60)
        $null = $stream.Seek($peOffset, [System.IO.SeekOrigin]::Begin)
        $peHeader = New-Object byte[] 6
        if ($stream.Read($peHeader, 0, 6) -ne 6) { return $false }
        if ($peHeader[0] -ne 0x50 -or $peHeader[1] -ne 0x45 -or $peHeader[2] -ne 0 -or $peHeader[3] -ne 0) {
            return $false
        }
        $machine = [System.BitConverter]::ToUInt16($peHeader, 4)
        return $machine -eq 0x8664
    } finally {
        $stream.Dispose()
    }
}

function Format-ArgumentForDisplay {
    param([string]$Value)
    if ($Value -match '\s') { return '"' + $Value.Replace('"', '\"') + '"' }
    return $Value
}

function Invoke-ExternalCommand {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$Arguments = @(),
        [switch]$CaptureOutput,
        [switch]$IgnoreExitCode
    )
    $displayArgs = ($Arguments | ForEach-Object { Format-ArgumentForDisplay $_ }) -join " "
    $displayCommand = if ([string]::IsNullOrWhiteSpace($displayArgs)) { $FilePath } else { "$FilePath $displayArgs" }
    if ($script:DryRunMode -and -not $CaptureOutput) {
        Write-Host "[dry-run] $displayCommand"
        return
    }
    if ($CaptureOutput) {
        $prevErrorAction = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $output = & $FilePath @Arguments 2>&1
            $exitCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevErrorAction
        }
        if (-not $IgnoreExitCode -and $exitCode -ne 0) {
            throw "命令执行失败($exitCode): $displayCommand`n$(($output | Out-String).Trim())"
        }
        return ($output | Out-String).Trim()
    }
    & $FilePath @Arguments
    $exitCode = $LASTEXITCODE
    if (-not $IgnoreExitCode -and $exitCode -ne 0) {
        throw "命令执行失败($exitCode): $displayCommand"
    }
}

function Read-TextFileUtf8 {
    param([Parameter(Mandatory = $true)][string]$Path)
    $encoding = New-Object System.Text.UTF8Encoding($false, $true)
    return [System.IO.File]::ReadAllText($Path, $encoding)
}

function Write-TextFileUtf8 {
    param([Parameter(Mandatory = $true)][string]$Path, [Parameter(Mandatory = $true)][string]$Content)
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $encoding)
}

function Get-RepoRoot {
    if ($PSScriptRoot) { return (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path }
    return (Get-Location).Path
}

function Get-CargoPackageVersion {
    param([Parameter(Mandatory = $true)][string]$CargoTomlPath)
    $insidePackage = $false
    foreach ($line in (Read-TextFileUtf8 $CargoTomlPath) -split "`r?`n") {
        if ($line -match '^\s*\[package\]\s*$') { $insidePackage = $true; continue }
        if ($insidePackage -and $line -match '^\s*\[') { break }
        if ($insidePackage -and $line -match '^\s*version\s*=\s*"([^"]+)"\s*$') { return $matches[1] }
    }
    throw "无法从 Cargo.toml 读取 package.version: $CargoTomlPath"
}

function Set-CargoPackageVersion {
    param([Parameter(Mandatory = $true)][string]$CargoTomlPath, [Parameter(Mandatory = $true)][string]$NewVersion)
    $content = Read-TextFileUtf8 $CargoTomlPath
    $lines = $content -split "`r?`n"
    $inside = $false
    $updated = $false
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i] -match '^\s*\[package\]\s*$') { $inside = $true; continue }
        if ($inside -and $lines[$i] -match '^\s*\[') { break }
        if ($inside -and $lines[$i] -match '^\s*version\s*=\s*"[^"]+"\s*$') {
            $lines[$i] = $lines[$i] -replace '"[^"]+"', ('"' + $NewVersion + '"')
            $updated = $true
            break
        }
    }
    if (-not $updated) { throw "无法更新 Cargo.toml 中的 package.version: $CargoTomlPath" }
    $newline = if ($content.Contains("`r`n")) { "`r`n" } else { "`n" }
    Write-TextFileUtf8 $CargoTomlPath ($lines -join $newline)
}

function Set-TauriConfigVersion {
    param([Parameter(Mandatory = $true)][string]$TauriConfigPath, [Parameter(Mandatory = $true)][string]$NewVersion)
    $content = Read-TextFileUtf8 $TauriConfigPath
    $updated = [regex]::Replace(
        $content,
        '(?m)^(\s*"version"\s*:\s*")([^"]+)(")',
        { param($m) $m.Groups[1].Value + $NewVersion + $m.Groups[3].Value },
        1
    )
    if ($updated -eq $content) { throw "无法更新 tauri.conf.json 中的 version: $TauriConfigPath" }
    Write-TextFileUtf8 $TauriConfigPath $updated
}

function Set-CargoLockPackageVersions {
    param([Parameter(Mandatory = $true)][string]$CargoLockPath, [Parameter(Mandatory = $true)][string]$NewVersion)
    if (-not (Test-Path -LiteralPath $CargoLockPath)) { return }
    $content = Read-TextFileUtf8 $CargoLockPath
    $updated = [regex]::Replace(
        $content,
        '(?ms)(\[\[package\]\]\r?\nname = "(?:rust-yu|rust-yu-tauri)"\r?\nversion = ")([^"]+)(")',
        { param($m) $m.Groups[1].Value + $NewVersion + $m.Groups[3].Value }
    )
    if ($updated -eq $content) { throw "无法更新 Cargo.lock 中的本地包版本: $CargoLockPath" }
    Write-TextFileUtf8 $CargoLockPath $updated
}

function Get-NextPatchVersion {
    param([Parameter(Mandatory = $true)][string]$CurrentVersion)
    if ($CurrentVersion -notmatch '^(\d+)\.(\d+)\.(\d+)$') {
        throw "仅支持 major.minor.patch 形式的版本号: $CurrentVersion"
    }
    return "$([int]$matches[1]).$([int]$matches[2]).$([int]$matches[3] + 1)"
}

function Test-ReleaseTagExists {
    param([Parameter(Mandatory = $true)][string]$RepoRoot, [Parameter(Mandatory = $true)][string]$TagName)
    $local = Invoke-ExternalCommand git @("-C", $RepoRoot, "rev-parse", "-q", "--verify", "refs/tags/$TagName") -CaptureOutput -IgnoreExitCode
    if (-not [string]::IsNullOrWhiteSpace($local)) { return $true }
    $remote = Invoke-ExternalCommand git @("-C", $RepoRoot, "ls-remote", "--tags", "origin", "refs/tags/$TagName") -CaptureOutput -IgnoreExitCode
    return -not [string]::IsNullOrWhiteSpace($remote)
}

function Assert-ValidSemver {
    param([Parameter(Mandatory = $true)][string]$Value)
    if ($Value -notmatch '^\d+\.\d+\.\d+$') {
        throw "版本号必须是 major.minor.patch 格式，例如 0.1.4，实际为: $Value"
    }
}

$repoRoot = Get-RepoRoot
$rootCargo = Join-Path $repoRoot "Cargo.toml"
$tauriCargo = Join-Path $repoRoot "src-tauri\Cargo.toml"
$tauriConfig = Join-Path $repoRoot "src-tauri\tauri.conf.json"
$cargoLock = Join-Path $repoRoot "Cargo.lock"
$webuiDir = Join-Path $repoRoot "src-tauri\src-frontends\webui"
$trackedVersionFiles = @("Cargo.toml", "src-tauri/Cargo.toml", "src-tauri/tauri.conf.json", "Cargo.lock")

Write-Step "检查工具与强制 x64 Rust 环境"
Ensure-CommandAvailable git
Ensure-CommandAvailable npm
Ensure-CommandAvailable gh
$toolchain = Enable-X64ToolchainPath
Write-Host "rustc: $($toolchain.Rustc) (host: x86_64-pc-windows-msvc)" -ForegroundColor Green

if (-not $AllowDirty) {
    $status = Invoke-ExternalCommand git @("-C", $repoRoot, "status", "--short") -CaptureOutput
    if (-not [string]::IsNullOrWhiteSpace($status)) {
        throw "工作区不干净，请先提交改动或传入 -AllowDirty：`n$status"
    }
}

if (-not $SkipRelease -and -not $DryRun) {
    Invoke-ExternalCommand gh @("auth", "status") | Out-Null
}

$currentVersion = Get-CargoPackageVersion $tauriCargo
$releaseVersion = $Version.Trim().TrimStart('v', 'V')
if ([string]::IsNullOrWhiteSpace($releaseVersion)) {
    $releaseVersion = $currentVersion
    while (Test-ReleaseTagExists $repoRoot "v$releaseVersion") {
        $releaseVersion = Get-NextPatchVersion $releaseVersion
    }
}
Assert-ValidSemver $releaseVersion
$tagName = "v$releaseVersion"
Write-Step "目标发布版本: $tagName (当前仓库版本: $currentVersion)"

if ($releaseVersion -ne $currentVersion) {
    if ($DryRun) {
        Write-Host "[dry-run] 同步版本号到 ${releaseVersion}: Cargo.toml, src-tauri/Cargo.toml, src-tauri/tauri.conf.json, Cargo.lock"
    } else {
        Set-CargoPackageVersion $rootCargo $releaseVersion
        Set-CargoPackageVersion $tauriCargo $releaseVersion
        Set-TauriConfigVersion $tauriConfig $releaseVersion
        Set-CargoLockPackageVersions $cargoLock $releaseVersion
    }
}

$releaseDir = Join-Path $repoRoot "dist\release"
$exeAssetName = "rust-yu-$releaseVersion-windows-x64.exe"
$exeAssetPath = Join-Path $releaseDir $exeAssetName
$shaAssetPath = "$exeAssetPath.sha256"
$builtExePath = Join-Path $repoRoot "src-tauri\target\x86_64-pc-windows-msvc\release\rust-yu-tauri.exe"

if (-not $SkipBuild) {
    Write-Step "构建前端 WebUI 静态资源"
    Push-Location $webuiDir
    try {
        Invoke-ExternalCommand npm @("run", "build")
    } finally {
        Pop-Location
    }

    Write-Step "编译单个 x64 可执行文件 (rust-yu-tauri.exe，内嵌前端资源)"
    Invoke-ExternalCommand $toolchain.Cargo @(
        "build",
        "--manifest-path", $tauriCargo,
        "--release",
        "--target", "x86_64-pc-windows-msvc",
        "--bin", "rust-yu-tauri",
        "--features", "tauri/custom-protocol"
    )
}

if ($DryRun) {
    Write-Host "[dry-run] 校验 PE AMD64: $builtExePath"
    Write-Host "[dry-run] 复制单文件到: $exeAssetPath"
    Write-Host "[dry-run] 生成 SHA-256: $shaAssetPath"
} else {
    if (-not (Test-Path -LiteralPath $builtExePath -PathType Leaf)) {
        throw "未找到编译产物: $builtExePath"
    }
    if (-not (Test-PeAmd64 $builtExePath)) {
        throw "PE 架构校验失败：产物不是 AMD64/x64 可执行文件: $builtExePath"
    }
    New-Item -ItemType Directory -Force -Path $releaseDir | Out-Null
    Copy-Item -LiteralPath $builtExePath -Destination $exeAssetPath -Force
    $hash = (Get-FileHash -LiteralPath $exeAssetPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-TextFileUtf8 $shaAssetPath "$hash  $exeAssetName`n"
    $sizeMb = [Math]::Round((Get-Item -LiteralPath $exeAssetPath).Length / 1MB, 2)
    Write-Host "产物就绪: $exeAssetPath ($sizeMb MB)" -ForegroundColor Green
    Write-Host "SHA-256: $hash" -ForegroundColor Green
}

if (-not $DryRun) {
    $versionDirty = Invoke-ExternalCommand git (@("-C", $repoRoot, "status", "--short", "--") + $trackedVersionFiles) -CaptureOutput
    if (-not [string]::IsNullOrWhiteSpace($versionDirty)) {
        Write-Step "提交版本号更新"
        Invoke-ExternalCommand git (@("-C", $repoRoot, "add", "--") + $trackedVersionFiles)
        Invoke-ExternalCommand git @("-C", $repoRoot, "commit", "-m", "chore: release $tagName")
    }
    $existingTag = Invoke-ExternalCommand git @("-C", $repoRoot, "rev-parse", "-q", "--verify", "refs/tags/$tagName^{commit}") -CaptureOutput -IgnoreExitCode
    if ([string]::IsNullOrWhiteSpace($existingTag)) {
        Invoke-ExternalCommand git @("-C", $repoRoot, "tag", "-a", $tagName, "-m", "Release $tagName")
    }
}

if (-not $SkipPush) {
    Write-Step "推送分支与 tag 到 origin"
    Invoke-ExternalCommand git @("-C", $repoRoot, "push", "origin", $Branch)
    Invoke-ExternalCommand git @("-C", $repoRoot, "push", "origin", $tagName)
} else {
    Write-Host "[skip] 跳过 git push"
}

if (-not $SkipRelease) {
    Write-Step "发布单文件到 GitHub Release ($Repo / $tagName)"
    $releaseCheck = Invoke-ExternalCommand gh @("release", "view", $tagName, "--repo", $Repo) -CaptureOutput -IgnoreExitCode
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($releaseCheck)) {
        $createArgs = @("release", "create", $tagName, $exeAssetPath, $shaAssetPath, "--repo", $Repo, "--title", $tagName, "--latest")
        if ([string]::IsNullOrWhiteSpace($NotesFile)) {
            $createArgs += "--generate-notes"
        } else {
            $createArgs += @("--notes-file", $NotesFile)
        }
        Invoke-ExternalCommand gh $createArgs
    } else {
        if (-not [string]::IsNullOrWhiteSpace($NotesFile)) {
            Invoke-ExternalCommand gh @("release", "edit", $tagName, "--repo", $Repo, "--title", $tagName, "--notes-file", $NotesFile)
        }
        Invoke-ExternalCommand gh @("release", "upload", $tagName, $exeAssetPath, $shaAssetPath, "--repo", $Repo, "--clobber")
    }
} else {
    Write-Host "[skip] 跳过 GitHub Release 上传"
}

Write-Host ""
Write-Host "发布流程完成: $tagName -> $exeAssetPath" -ForegroundColor Green
