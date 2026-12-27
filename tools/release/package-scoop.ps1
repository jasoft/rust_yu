# Rust Yu Scoop 便携 GUI 打包脚本。保持 UTF-8 with BOM，兼容 Windows PowerShell 5.1 / PowerShell 7。
[CmdletBinding()]
param(
    [string]$BinaryPath = (Join-Path $PSScriptRoot "..\..\target\x86_64-pc-windows-msvc\release\rust-yu-tauri.exe"),
    [string]$OutputDirectory = (Join-Path $PSScriptRoot "..\..\dist\scoop"),
    [string]$ManifestPath = (Join-Path $PSScriptRoot "..\..\bucket\rust-yu.json"),
    [string]$Repo = "jasoft/rust_yu",
    [string]$Version = "",
    [switch]$SkipManifest,
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Read-TextFileUtf8 {
    param([Parameter(Mandatory = $true)][string]$Path)
    $encoding = New-Object System.Text.UTF8Encoding($false, $true)
    return [System.IO.File]::ReadAllText($Path, $encoding)
}

function Write-TextFileUtf8NoBom {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Content
    )
    $parent = Split-Path -Path $Path -Parent
    if (-not [string]::IsNullOrWhiteSpace($parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $encoding)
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

function Get-TauriConfigVersion {
    param([Parameter(Mandatory = $true)][string]$TauriConfigPath)
    $config = Read-TextFileUtf8 $TauriConfigPath | ConvertFrom-Json
    if (-not $config.version) { throw "无法从 tauri.conf.json 读取 version: $TauriConfigPath" }
    return [string]$config.version
}

function Resolve-PackageVersion {
    param([string]$RequestedVersion, [string]$RepoRoot)
    $rootCargo = Join-Path $RepoRoot "Cargo.toml"
    $tauriCargo = Join-Path $RepoRoot "src-tauri\Cargo.toml"
    $tauriConfig = Join-Path $RepoRoot "src-tauri\tauri.conf.json"

    if ((Test-Path -LiteralPath $rootCargo -PathType Leaf) -and
        (Test-Path -LiteralPath $tauriCargo -PathType Leaf) -and
        (Test-Path -LiteralPath $tauriConfig -PathType Leaf)) {
        $vRoot = Get-CargoPackageVersion $rootCargo
        $vTauri = Get-CargoPackageVersion $tauriCargo
        $vConfig = Get-TauriConfigVersion $tauriConfig
        $unique = @($vRoot, $vTauri, $vConfig) | Select-Object -Unique
        if (@($unique).Count -ne 1) {
            throw "仓库版本不一致: Cargo.toml=$vRoot, src-tauri/Cargo.toml=$vTauri, tauri.conf.json=$vConfig"
        }
        if (-not [string]::IsNullOrWhiteSpace($RequestedVersion) -and $RequestedVersion -ne $vRoot) {
            throw "指定版本 ($RequestedVersion) 与仓库版本 ($vRoot) 不一致"
        }
        return $vRoot
    }

    if ([string]::IsNullOrWhiteSpace($RequestedVersion)) {
        throw "无法自动确定版本号，请显式传入 -Version"
    }
    return $RequestedVersion
}

function Get-PeMachineType {
    param([Parameter(Mandatory = $true)][string]$FilePath)
    $stream = [System.IO.File]::OpenRead($FilePath)
    $reader = New-Object System.IO.BinaryReader($stream)
    try {
        if ($stream.Length -lt 64) {
            throw "文件过小，不是有效的 PE 可执行文件: $FilePath"
        }
        $mz = $reader.ReadUInt16()
        if ($mz -ne 0x5A4D) {
            throw "文件缺少 MZ 头，不是有效的 Windows EXE: $FilePath"
        }
        $stream.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peOffset = $reader.ReadUInt32()
        if ($peOffset -gt ($stream.Length - 6)) {
            throw "PE 头偏移越界: $FilePath"
        }
        $stream.Seek($peOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peSig = $reader.ReadUInt32()
        if ($peSig -ne 0x00004550) {
            throw "文件缺少 PE 签名: $FilePath"
        }
        return $reader.ReadUInt16()
    } finally {
        $reader.Dispose()
        $stream.Dispose()
    }
}

function Assert-Amd64Executable {
    param([Parameter(Mandatory = $true)][string]$FilePath)
    $machine = Get-PeMachineType -FilePath $FilePath
    if ($machine -ne 0x8664) {
        throw ("可执行文件架构不是 AMD64/x64 (0x8664)，实际为 0x{0:X4}: {1}" -f $machine, $FilePath)
    }
}

function New-ScoopManifestObject {
    param(
        [Parameter(Mandatory = $true)][string]$Version,
        [Parameter(Mandatory = $true)][string]$Repo,
        [Parameter(Mandatory = $true)][string]$ArchiveName,
        [Parameter(Mandatory = $true)][string]$Sha256,
        [Parameter(Mandatory = $true)][string]$Url
    )
    # 关键约束：bootstrap.rs 会拒绝便携版 data 目录为符号链接或 Junction，
    # 而 Scoop 的 persist 字段会创建 Junction。因此不能使用 persist: "data"，
    # 改用 pre_uninstall / post_install 在真实目录 $dir\data 与 $persist_dir\data 之间迁移。
    $postInstall = @(
        '$dataDir = Join-Path $dir "data"',
        '$savedData = Join-Path $persist_dir "data"',
        'if ((Test-Path -LiteralPath $savedData) -and -not (Test-Path -LiteralPath $dataDir)) {',
        '    Move-Item -LiteralPath $savedData -Destination $dataDir -Force',
        '} elseif (-not (Test-Path -LiteralPath $dataDir)) {',
        '    New-Item -ItemType Directory -Path $dataDir -Force | Out-Null',
        '}'
    )
    $preUninstall = @(
        '$dataDir = Join-Path $dir "data"',
        '$savedData = Join-Path $persist_dir "data"',
        'if (Test-Path -LiteralPath $dataDir) {',
        '    $item = Get-Item -LiteralPath $dataDir -Force',
        '    if (-not ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {',
        '        New-Item -ItemType Directory -Path $persist_dir -Force | Out-Null',
        '        if (Test-Path -LiteralPath $savedData) {',
        '            $backup = Join-Path $persist_dir ("data.prev-" + (Get-Date -Format "yyyyMMddHHmmss"))',
        '            Move-Item -LiteralPath $savedData -Destination $backup -Force',
        '        }',
        '        Move-Item -LiteralPath $dataDir -Destination $savedData -Force',
        '    }',
        '}'
    )
    # 用泛型 List 包裹二维数组，防止 PowerShell 在 ConvertTo-Json 时把单元素外层数组拍平。
    $binEntries = New-Object 'System.Collections.Generic.List[object]'
    $binEntries.Add([string[]]@("rust-yu.ps1", "rust-yu"))
    $shortcutEntries = New-Object 'System.Collections.Generic.List[object]'
    $shortcutEntries.Add([string[]]@("rust-yu-tauri.exe", "Rust Yu"))
    return [ordered]@{
        version      = $Version
        description  = "Modern Windows uninstaller GUI (Tauri v2 + Rust) for listing installed programs, scanning leftovers, and restoring backups."
        homepage     = "https://github.com/$Repo"
        license      = "MIT"
        architecture = [ordered]@{
            "64bit" = [ordered]@{
                url  = $Url
                hash = $Sha256
            }
        }
        bin          = $binEntries
        shortcuts    = $shortcutEntries
        post_install = $postInstall
        pre_uninstall = $preUninstall
        notes        = @(
            "Rust Yu runs in portable mode under Scoop and keeps data\ as a real directory (migrated across updates via Scoop hooks).",
            "Launching Rust Yu will request Windows UAC elevation because uninstall and registry cleanup require Administrator privileges.",
            "On older Windows 10 machines without Microsoft Edge WebView2 Runtime, run: scoop install extras/webview2 (or winget install Microsoft.EdgeWebView2Runtime)."
        )
        checkver     = [ordered]@{
            github = "https://github.com/$Repo"
        }
        autoupdate   = [ordered]@{
            architecture = [ordered]@{
                "64bit" = [ordered]@{
                    url = "https://github.com/$Repo/releases/download/v`$version/rust-yu-`$version-windows-x64.zip"
                }
            }
        }
    }
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$binary = (Resolve-Path -LiteralPath $BinaryPath -ErrorAction Stop).Path
if ([System.IO.Path]::GetExtension($binary) -ine ".exe") {
    throw "输入必须是 Windows EXE: $binary"
}
Assert-Amd64Executable -FilePath $binary

$resolvedVersion = Resolve-PackageVersion -RequestedVersion $Version -RepoRoot $repoRoot
$archiveName = "rust-yu-$resolvedVersion-windows-x64.zip"
$outputRoot = [System.IO.Path]::GetFullPath($OutputDirectory)
$archivePath = Join-Path $outputRoot $archiveName
$shaPath = "$archivePath.sha256"
$stageRoot = Join-Path $outputRoot ("staging-" + [Guid]::NewGuid().ToString("N"))

if ((Test-Path -LiteralPath $archivePath) -and -not $Force) {
    throw "Scoop 压缩包已存在，如需覆盖请传入 -Force: $archivePath"
}

New-Item -ItemType Directory -Path $outputRoot -Force | Out-Null
New-Item -ItemType Directory -Path $stageRoot -Force | Out-Null

try {
    Copy-Item -LiteralPath $binary -Destination (Join-Path $stageRoot "rust-yu-tauri.exe") -Force
    New-Item -ItemType File -Path (Join-Path $stageRoot "portable.flag") -Force | Out-Null

    # Scoop 的默认 .exe shim 使用 CreateProcess 启动，遇到 requireAdministrator 会报 740。
    # 通过 PowerShell Start-Process (ShellExecuteEx) 触发正常 UAC 提权对话框。
    $launcherContent = @(
        '$ErrorActionPreference = "Stop"',
        '$exe = Join-Path $PSScriptRoot "rust-yu-tauri.exe"',
        'if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {',
        '    throw "Rust Yu executable not found: $exe"',
        '}',
        'Start-Process -FilePath $exe -WorkingDirectory $PSScriptRoot'
    ) -join "`r`n"
    Write-TextFileUtf8NoBom -Path (Join-Path $stageRoot "rust-yu.ps1") -Content $launcherContent

    $readmeContent = @(
        "Rust Yu GUI (Scoop Portable Package) v$resolvedVersion",
        "",
        "Architecture: Windows x64 (AMD64, x86_64-pc-windows-msvc)",
        "Mode: Portable (portable.flag enabled; runtime state is stored in .\data\)",
        "",
        "Requirements:",
        "- Windows 10/11 x64 (or Windows 11 ARM64 via x64 emulation)",
        "- Microsoft Edge WebView2 Runtime (built into Windows 11; on older Windows 10 run: scoop install extras/webview2)",
        "- Administrator UAC approval when launching the GUI",
        "",
        "Usage:",
        "- Start Menu shortcut: Rust Yu",
        "- Command line (via Scoop shim): rust-yu",
        "- Direct launch: rust-yu-tauri.exe",
        "",
        "Notes:",
        "- Do not replace .\data\ with a symlink or junction; Rust Yu rejects reparse points for safety.",
        "- Scoop updates preserve .\data\ automatically via post_install/pre_uninstall hooks."
    ) -join "`r`n"
    Write-TextFileUtf8NoBom -Path (Join-Path $stageRoot "README.txt") -Content $readmeContent

    if (Test-Path -LiteralPath $archivePath) {
        Remove-Item -LiteralPath $archivePath -Force
    }
    Compress-Archive -Path (Join-Path $stageRoot "*") -DestinationPath $archivePath -CompressionLevel Optimal
} finally {
    if (Test-Path -LiteralPath $stageRoot) {
        Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

$sha256 = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
Write-TextFileUtf8NoBom -Path $shaPath -Content "$sha256  $archiveName`r`n"

$remoteUrl = "https://github.com/$Repo/releases/download/v$resolvedVersion/$archiveName"
if (-not $SkipManifest) {
    $manifestObject = New-ScoopManifestObject `
        -Version $resolvedVersion `
        -Repo $Repo `
        -ArchiveName $archiveName `
        -Sha256 $sha256 `
        -Url $remoteUrl
    $manifestJson = ($manifestObject | ConvertTo-Json -Depth 10) + "`r`n"
    Write-TextFileUtf8NoBom -Path $ManifestPath -Content $manifestJson
}

# 生成离线安装脚本与说明：把整个 dist\scoop 目录复制到另一台机器即可直接运行 install-local.ps1 通过 Scoop 安装。
$installLocalContent = @(
    '# 在本机或另一台 Windows 机器上，使用 Scoop 从当前目录的离线包安装 Rust Yu GUI。',
    '[CmdletBinding()]',
    'param(',
    '    [switch]$Update',
    ')',
    '',
    'Set-StrictMode -Version Latest',
    '$ErrorActionPreference = "Stop"',
    '',
    'if (-not (Get-Command scoop -ErrorAction SilentlyContinue)) {',
    '    throw "未找到 Scoop。请先安装 Scoop: https://scoop.sh/"',
    '}',
    '',
    '$packageDir = $PSScriptRoot',
    ('$archiveName = "' + $archiveName + '"'),
    ('$expectedHash = "' + $sha256 + '"'),
    ('$version = "' + $resolvedVersion + '"'),
    '$archivePath = Join-Path $packageDir $archiveName',
    'if (-not (Test-Path -LiteralPath $archivePath -PathType Leaf)) {',
    '    throw "未找到安装包: $archivePath"',
    '}',
    '',
    '$actualHash = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()',
    'if ($actualHash -ne $expectedHash) {',
    '    throw "SHA256 校验失败! 期望: $expectedHash, 实际: $actualHash"',
    '}',
    '',
    '$fileUri = ([System.Uri]$archivePath).AbsoluteUri',
    '$manifestPath = Join-Path $packageDir "rust-yu.json"',
    '$postInstall = @(',
    '    ''$dataDir = Join-Path $dir "data"'',',
    '    ''$savedData = Join-Path $persist_dir "data"'',',
    '    ''if ((Test-Path -LiteralPath $savedData) -and -not (Test-Path -LiteralPath $dataDir)) {'',',
    '    ''    Move-Item -LiteralPath $savedData -Destination $dataDir -Force'',',
    '    ''} elseif (-not (Test-Path -LiteralPath $dataDir)) {'',',
    '    ''    New-Item -ItemType Directory -Path $dataDir -Force | Out-Null'',',
    '    ''}''',
    ')',
    '$preUninstall = @(',
    '    ''$dataDir = Join-Path $dir "data"'',',
    '    ''$savedData = Join-Path $persist_dir "data"'',',
    '    ''if (Test-Path -LiteralPath $dataDir) {'',',
    '    ''    $item = Get-Item -LiteralPath $dataDir -Force'',',
    '    ''    if (-not ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {'',',
    '    ''        New-Item -ItemType Directory -Path $persist_dir -Force | Out-Null'',',
    '    ''        if (Test-Path -LiteralPath $savedData) {'',',
    '    ''            $backup = Join-Path $persist_dir ("data.prev-" + (Get-Date -Format "yyyyMMddHHmmss"))'',',
    '    ''            Move-Item -LiteralPath $savedData -Destination $backup -Force'',',
    '    ''        }'',',
    '    ''        Move-Item -LiteralPath $dataDir -Destination $savedData -Force'',',
    '    ''    }'',',
    '    ''}''',
    ')',
    '$binEntries = New-Object ''System.Collections.Generic.List[object]''',
    '$binEntries.Add([string[]]@("rust-yu.ps1", "rust-yu"))',
    '$shortcutEntries = New-Object ''System.Collections.Generic.List[object]''',
    '$shortcutEntries.Add([string[]]@("rust-yu-tauri.exe", "Rust Yu"))',
    '$manifest = [ordered]@{',
    '    version       = $version',
    '    description   = "Modern Windows uninstaller GUI (Tauri v2 + Rust) - offline Scoop package."',
    ('    homepage      = "https://github.com/' + $Repo + '"'),
    '    license       = "MIT"',
    '    architecture  = [ordered]@{',
    '        "64bit" = [ordered]@{',
    '            url  = $fileUri',
    '            hash = $expectedHash',
    '        }',
    '    }',
    '    bin           = $binEntries',
    '    shortcuts     = $shortcutEntries',
    '    post_install  = $postInstall',
    '    pre_uninstall = $preUninstall',
    '    notes         = @(',
    '        "Rust Yu runs in portable mode under Scoop and keeps data\ as a real directory (migrated across updates via Scoop hooks).",',
    '        "Launching Rust Yu will request Windows UAC elevation because uninstall and registry cleanup require Administrator privileges.",',
    '        "On older Windows 10 machines without Microsoft Edge WebView2 Runtime, run: scoop install extras/webview2 (or winget install Microsoft.EdgeWebView2Runtime)."',
    '    )',
    '}',
    '$utf8NoBom = New-Object System.Text.UTF8Encoding($false)',
    '[System.IO.File]::WriteAllText($manifestPath, (($manifest | ConvertTo-Json -Depth 10) + "`r`n"), $utf8NoBom)',
    '',
    'if ($Update) {',
    '    $installed = scoop list rust-yu 2>$null | Out-String',
    '    if ($installed -match "(?m)^rust-yu\s") {',
    '        scoop uninstall rust-yu',
    '        if ($LASTEXITCODE -ne 0) { throw "Scoop 卸载旧版本失败 (exit code: $LASTEXITCODE)" }',
    '    }',
    '}',
    'scoop install --no-update-scoop --arch 64bit $manifestPath',
    'if ($LASTEXITCODE -ne 0) { throw "Scoop 安装失败 (exit code: $LASTEXITCODE)" }',
    'Write-Host "已通过 Scoop 安装 Rust Yu v$version" -ForegroundColor Green'
) -join "`r`n"
$utf8BomEncoding = New-Object System.Text.UTF8Encoding($true)
[System.IO.File]::WriteAllText((Join-Path $outputRoot "install-local.ps1"), $installLocalContent, $utf8BomEncoding)

$bundleReadme = @(
    "Rust Yu GUI v$resolvedVersion - Scoop 离线/在线安装包说明",
    "",
    "文件说明:",
    "- $archiveName : 便携版 GUI 压缩包（AMD64/x64，包含 rust-yu-tauri.exe、portable.flag、rust-yu.ps1）",
    "- $archiveName.sha256 : 压缩包 SHA256 校验值",
    "- install-local.ps1 : 离线 Scoop 安装脚本（复制到任意 Windows 机器后直接运行）",
    "",
    "方式一：离线复制到另一台机器安装",
    "1. 将整个文件夹（至少包含 $archiveName 与 install-local.ps1）复制到目标 Windows 10/11 机器。",
    "2. 在目标机器运行: pwsh -ExecutionPolicy Bypass -File .\install-local.ps1",
    "   （Windows PowerShell 5.1 也可使用: powershell -ExecutionPolicy Bypass -File .\install-local.ps1）",
    '3. 安装完成后可通过开始菜单 [Rust Yu] 或在终端运行 rust-yu 启动。',
    "",
    "方式二：通过 GitHub Scoop Bucket 在线安装（需先推送 bucket/rust-yu.json 并发布 v$resolvedVersion Release）",
    "  scoop bucket add rust-yu https://github.com/$Repo",
    "  scoop install rust-yu",
    "",
    "运行依赖:",
    "- Windows 10/11 x64（或 ARM64 Windows 的 x64 仿真）",
    "- Microsoft Edge WebView2 Runtime（Windows 11 已自带；老版本 Windows 10 可运行 scoop install extras/webview2）",
    "- 启动 GUI 时会弹出 UAC 提权确认"
) -join "`r`n"
Write-TextFileUtf8NoBom -Path (Join-Path $outputRoot "README.txt") -Content $bundleReadme

Write-Host "Scoop 压缩包: $archivePath" -ForegroundColor Green
Write-Host "SHA256: $sha256" -ForegroundColor Green
Write-Host "离线安装脚本: $(Join-Path $outputRoot 'install-local.ps1')" -ForegroundColor Green
if (-not $SkipManifest) {
    Write-Host "Bucket 清单: $ManifestPath" -ForegroundColor Green
}
