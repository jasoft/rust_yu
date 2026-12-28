#requires -Version 7.0

[CmdletBinding()]
param(
    [ValidateSet("Single", "Batch", "Both")]
    [string]$Mode = "Both",
    [string[]]$Fixtures = @(),
    [ValidateRange(30, 120)]
    [int]$StartupTimeoutSeconds = 120,
    [switch]$CleanupOnly,
    [switch]$FixturesOnlyCleanup,
    [switch]$SkipElevation
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$DebugPort = 9223
$scriptPath = [IO.Path]::GetFullPath($PSCommandPath)
$initializeScript = Join-Path $repoRoot "tools\dev\Initialize-Worktree.ps1"
$runnerPath = Join-Path $repoRoot "tools\test\all-fixtures-matrix.e2e.mjs"
$artifactRoot = Join-Path $repoRoot ("target\test-logs\all-fixtures-matrix\" + (Get-Date -Format "yyyyMMdd-HHmmss"))
$tauriLog = Join-Path $artifactRoot "tauri-dev.log"
$tauriErrorLog = Join-Path $artifactRoot "tauri-dev.error.log"
$hostProcess = $null
$previousBrowserArguments = [Environment]::GetEnvironmentVariable("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "Process")

$allFixtureIds = @(
    "xplorer-msi",
    "legacy-inno",
    "inno-dirty",
    "deep-nsis-machine",
    "deep-nsis-user",
    "deep-nsis-sparse",
    "leftover-machine",
    "leftover-user",
    "leftover-sparse"
)

if ($Fixtures.Count -eq 0) {
    $selectedFixtures = $allFixtureIds
} else {
    $selectedFixtures = @($Fixtures | ForEach-Object { $_ -split "," } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    foreach ($id in $selectedFixtures) {
        if ($id -notin $allFixtureIds) {
            throw "未知 fixture id: $id。允许值：$($allFixtureIds -join ', ')"
        }
    }
}

$fixtureRelativePaths = @{
    "xplorer-msi"       = ".resources\Xplorer_0.3.1_x64.msi"
    "legacy-inno"       = ".resources\inno-legacy-test\output\RustYuLegacyTestSetup.exe"
    "inno-dirty"        = ".resources\inno-dirty-traces\output\RustYuDirtyTracesSetup.exe"
    "deep-nsis-machine" = ".resources\nsis-random-fixtures\output\RustYuDeepScanMachineSetup.exe"
    "deep-nsis-user"    = ".resources\nsis-random-fixtures\output\RustYuDeepScanUserSetup.exe"
    "deep-nsis-sparse"  = ".resources\nsis-random-fixtures\output\RustYuDeepScanSparseSetup.exe"
    "leftover-machine"  = ".resources\leftover-trace-fixtures\Install-LeftoverFixtures.ps1"
    "leftover-user"     = ".resources\leftover-trace-fixtures\Install-LeftoverFixtures.ps1"
    "leftover-sparse"   = ".resources\leftover-trace-fixtures\Install-LeftoverFixtures.ps1"
}

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Assert-X64RustToolchain {
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if (Test-Path -LiteralPath $cargoBin -PathType Container) {
        $env:PATH = "$cargoBin;$env:PATH"
    }
    $x64Rustc = Join-Path $cargoBin "rustc.exe"
    if (-not (Test-Path -LiteralPath $x64Rustc -PathType Leaf)) {
        throw "未找到 x64 rustc 代理：$x64Rustc"
    }
    $versionOutput = & $x64Rustc -vV
    if ($LASTEXITCODE -ne 0) { throw "执行 rustc -vV 失败" }
    $versionText = ($versionOutput -join "`n")
    if ($versionText -notmatch "(?m)^host:\s*x86_64-pc-windows-msvc\s*$") {
        throw "rustc host 不是 x86_64-pc-windows-msvc：$($versionOutput -join ' | ')"
    }
}

function Assert-FixturesAvailable([string[]]$Ids) {
    foreach ($id in $Ids) {
        $fullPath = Join-Path $repoRoot $fixtureRelativePaths[$id]
        if (-not (Test-Path -LiteralPath $fullPath -PathType Leaf)) {
            throw "夹具文件缺失（$id）：$fullPath"
        }
    }
}

function Stop-TrackedProcessTree([int]$RootProcessId) {
    $processes = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId)
    $children = @{}
    foreach ($process in $processes) {
        $parentId = [int]$process.ParentProcessId
        if (-not $children.ContainsKey($parentId)) {
            $children[$parentId] = [Collections.Generic.List[int]]::new()
        }
        $children[$parentId].Add([int]$process.ProcessId)
    }

    $ordered = [Collections.Generic.List[int]]::new()
    function Add-Descendants([int]$ProcessId) {
        if ($children.ContainsKey($ProcessId)) {
            foreach ($childId in $children[$ProcessId]) {
                Add-Descendants $childId
            }
        }
        $ordered.Add($ProcessId)
    }
    Add-Descendants $RootProcessId
    foreach ($processId in $ordered) {
        Stop-Process -Id $processId -Force -ErrorAction SilentlyContinue
    }
}

function Stop-ExistingCheckoutDevSession {
    $runGuiScript = Join-Path $repoRoot "tools\dev\Run-Gui.ps1"
    $runGuiProcesses = @(Get-CimInstance Win32_Process -Filter "Name = 'pwsh.exe'" | Where-Object {
        $_.CommandLine -and $_.CommandLine.Contains($runGuiScript, [StringComparison]::OrdinalIgnoreCase)
    })
    foreach ($runGuiProcess in $runGuiProcesses) {
        Write-Warning "检测到当前 checkout 的旧 Run-Gui 进程树，正在终止。"
        Stop-TrackedProcessTree $runGuiProcess.ProcessId
    }

    $expectedExecutable = Join-Path $repoRoot "target\x86_64-pc-windows-msvc\debug\rust-yu-tauri.exe"
    $matchingApps = @(Get-CimInstance Win32_Process -Filter "Name = 'rust-yu-tauri.exe'" | Where-Object {
        $_.ExecutablePath -and [IO.Path]::GetFullPath($_.ExecutablePath) -eq [IO.Path]::GetFullPath($expectedExecutable)
    })
    foreach ($app in $matchingApps) {
        Write-Warning "检测到当前 checkout 的旧 Rust Yu 开发窗口，正在关闭。"
        Stop-Process -Id $app.ProcessId -Force -ErrorAction Stop
    }

    $listeners = @(Get-NetTCPConnection -LocalPort 11000 -State Listen -ErrorAction SilentlyContinue)
    foreach ($listener in $listeners) {
        $owner = Get-CimInstance Win32_Process -Filter "ProcessId = $($listener.OwningProcess)" -ErrorAction Stop
        $commandLine = [string]$owner.CommandLine
        if ($commandLine -notlike "*$repoRoot*" -and $commandLine -notmatch "vite(?:\\|/)bin(?:\\|/)vite\.js") {
            throw "WebUI 端口 11000 被非当前 checkout 的进程占用（PID $($listener.OwningProcess)），拒绝结束。"
        }
        Write-Warning "检测到当前 checkout 的旧 Vite 服务，正在关闭。"
        Stop-Process -Id $listener.OwningProcess -Force -ErrorAction Stop
    }

    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while ((Get-NetTCPConnection -LocalPort 11000 -State Listen -ErrorAction SilentlyContinue) -and [DateTime]::UtcNow -lt $deadline) {
        Start-Sleep -Milliseconds 200
    }
    if (Get-NetTCPConnection -LocalPort 11000 -State Listen -ErrorAction SilentlyContinue) {
        throw "当前 checkout 的旧开发会话未能释放 WebUI 端口 11000。"
    }
}

function Remove-SafeDirectory([string]$DirectoryPath) {
    $fullPath = [IO.Path]::GetFullPath($DirectoryPath)
    if (-not [string]::Equals($fullPath, $DirectoryPath, [StringComparison]::OrdinalIgnoreCase)) {
        throw "收尾目录不是预期绝对路径：$DirectoryPath"
    }
    if (-not (Test-Path -LiteralPath $fullPath -PathType Container)) { return }
    $item = Get-Item -LiteralPath $fullPath -Force
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "收尾目录是重解析点，拒绝递归删除：$fullPath"
    }
    Remove-Item -LiteralPath $fullPath -Recurse -Force -ErrorAction SilentlyContinue
}

function Remove-AllTestFixtures {
    # 1. Xplorer MSI
    $xplorerProductCode = "{93CA8C7C-F9B0-4FA3-B0EE-7DFDE701112A}"
    $xplorerKeys = @(
        "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$xplorerProductCode",
        "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\$xplorerProductCode"
    )
    if ($xplorerKeys | Where-Object { Test-Path -LiteralPath $_ }) {
        $cleanup = Start-Process -FilePath "msiexec.exe" -ArgumentList @("/x", $xplorerProductCode, "/qn", "/norestart") -Wait -PassThru -WindowStyle Hidden
        if ($cleanup.ExitCode -notin @(0, 1605, 1614, 1641, 3010)) {
            Write-Warning "Xplorer 收尾卸载退出代码：$($cleanup.ExitCode)"
        }
    }

    # 2. Legacy Inno
    $legacyUninstaller = Join-Path $env:ProgramFiles "RustYu Legacy Test App\unins000.exe"
    if (Test-Path -LiteralPath $legacyUninstaller -PathType Leaf) {
        $cleanup = Start-Process -FilePath $legacyUninstaller -ArgumentList @("/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART") -Wait -PassThru -WindowStyle Hidden
        if ($cleanup.ExitCode -notin @(0, 1641, 3010)) {
            Write-Warning "Legacy Inno 收尾卸载退出代码：$($cleanup.ExitCode)"
        }
    }
    Remove-SafeDirectory ([IO.Path]::Combine($env:ProgramFiles, "RustYu Legacy Test App"))
    Remove-SafeDirectory ([IO.Path]::Combine($env:LOCALAPPDATA, "RustYuLegacyTest"))

    # 3. Inno Dirty Traces（调用夹具自带的精确重置脚本）
    $resetDirtyScript = Join-Path $repoRoot ".resources\inno-dirty-traces\Reset-DirtyTracesFixture.ps1"
    if (Test-Path -LiteralPath $resetDirtyScript -PathType Leaf) {
        $sysPs = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
        & $sysPs -NoProfile -ExecutionPolicy Bypass -File $resetDirtyScript | Out-Null
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "Reset-DirtyTracesFixture.ps1 退出代码：$LASTEXITCODE"
        }
    }

    # 4. 三套 NSIS 深扫夹具（先调用各自卸载器，再按精确键名与目录兜底）
    $nsisSpecs = @(
        @{
            Key = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RustYuDeepScanMachine"
            Dir = [IO.Path]::Combine($env:ProgramFiles, "RustYu Deep Scan Machine")
        },
        @{
            Key = "Registry::HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RustYuDeepScanUser"
            Dir = [IO.Path]::Combine($env:LOCALAPPDATA, "Programs\RustYu Deep Scan User")
        },
        @{
            Key = "Registry::HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RustYuDeepScanSparse"
            Dir = [IO.Path]::Combine($env:LOCALAPPDATA, "Programs\RustYu Deep Scan Sparse")
        }
    )
    foreach ($spec in $nsisSpecs) {
        $uninstaller = Join-Path $spec.Dir "uninstall.exe"
        if (Test-Path -LiteralPath $uninstaller -PathType Leaf) {
            Start-Process -FilePath $uninstaller -ArgumentList @("/S") -Wait -WindowStyle Hidden -ErrorAction SilentlyContinue | Out-Null
            Start-Sleep -Milliseconds 400
        }
        Remove-SafeDirectory $spec.Dir
        if (Test-Path -LiteralPath $spec.Key) {
            Remove-Item -LiteralPath $spec.Key -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    # 5. 三套 leftover-trace 脚本夹具
    $leftoverScript = Join-Path $repoRoot ".resources\leftover-trace-fixtures\Install-LeftoverFixtures.ps1"
    if (Test-Path -LiteralPath $leftoverScript -PathType Leaf) {
        $sysPs = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
        & $sysPs -NoProfile -ExecutionPolicy Bypass -File $leftoverScript -FixtureIds "leftover-machine,leftover-user,leftover-sparse" -Cleanup | Out-Null
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "Install-LeftoverFixtures.ps1 -Cleanup 退出代码：$LASTEXITCODE"
        }
    }
}

if (-not $SkipElevation -and -not (Test-IsAdministrator)) {
    Write-Host "全量 fixtures 矩阵 E2E 需要管理员权限，正在请求提权..." -ForegroundColor Yellow
    $pwsh = Get-Command pwsh.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1 -ExpandProperty Source
    $elevatedArguments = @(
        "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", ('"' + $scriptPath + '"'),
        "-Mode", $Mode,
        "-StartupTimeoutSeconds", $StartupTimeoutSeconds
    )
    if ($Fixtures.Count -gt 0) {
        $elevatedArguments += @("-Fixtures", ($selectedFixtures -join ","))
    }
    if ($CleanupOnly) { $elevatedArguments += "-CleanupOnly" }
    if ($FixturesOnlyCleanup) { $elevatedArguments += "-FixturesOnlyCleanup" }
    $elevated = Start-Process -FilePath $pwsh -ArgumentList $elevatedArguments -WorkingDirectory $repoRoot -Verb RunAs -Wait -PassThru
    exit $elevated.ExitCode
}

if ($FixturesOnlyCleanup) {
    Remove-AllTestFixtures
    Write-Host "Fixtures 残留精确清理完成。" -ForegroundColor Green
    exit 0
}

if ($CleanupOnly) {
    Stop-ExistingCheckoutDevSession
    Remove-AllTestFixtures
    Write-Host "全量 fixtures 测试环境收尾完成。" -ForegroundColor Green
    exit 0
}

New-Item -ItemType Directory -Path $artifactRoot -Force | Out-Null
$transcriptPath = Join-Path $artifactRoot "driver-transcript.log"
Start-Transcript -Path $transcriptPath -Force | Out-Null

try {
    Assert-X64RustToolchain
    Assert-FixturesAvailable -Ids $selectedFixtures

    if (Get-NetTCPConnection -LocalPort $DebugPort -State Listen -ErrorAction SilentlyContinue) {
        throw "调试端口 $DebugPort 已被占用。"
    }

    Stop-ExistingCheckoutDevSession
    Remove-AllTestFixtures

    $tauriX64Binding = Join-Path $repoRoot "src-tauri\node_modules\@tauri-apps\cli-win32-x64-msvc\cli.win32-x64-msvc.node"
    $webuiX64Binding = Join-Path $repoRoot "src-tauri\src-frontends\webui\node_modules\@rolldown\binding-win32-x64-msvc\rolldown-binding.win32-x64-msvc.node"
    if ((Test-Path -LiteralPath $tauriX64Binding -PathType Leaf) -and (Test-Path -LiteralPath $webuiX64Binding -PathType Leaf)) {
        & $initializeScript -SkipFrontend -SkipCheck
    } else {
        & $initializeScript -SkipCheck
    }
    if (-not $?) { throw "X64 worktree initialization failed" }

    [Environment]::SetEnvironmentVariable("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--remote-debugging-port=$DebugPort", "Process")
    $npx = Get-Command npx.cmd -CommandType Application -ErrorAction Stop | Select-Object -First 1 -ExpandProperty Source
    $hostProcess = Start-Process -FilePath $npx -ArgumentList @("tauri", "dev", "--no-watch", "--config", "tauri.e2e.conf.json") `
        -WorkingDirectory (Join-Path $repoRoot "src-tauri") `
        -RedirectStandardOutput $tauriLog -RedirectStandardError $tauriErrorLog `
        -WindowStyle Hidden -PassThru

    $nodeArgs = @(
        $runnerPath,
        "--mode", $Mode.ToLowerInvariant(),
        "--fixtures", ($selectedFixtures -join ","),
        "--port", $DebugPort,
        "--artifacts", $artifactRoot,
        "--startup-timeout-ms", ($StartupTimeoutSeconds * 1000)
    )
    & node @nodeArgs
    if ($LASTEXITCODE -ne 0) {
        throw "全量 fixtures 矩阵 E2E 失败，Node 退出代码：$LASTEXITCODE。证据目录：$artifactRoot"
    }

    Write-Host "全量 fixtures 矩阵 E2E 已通过。证据目录：$artifactRoot" -ForegroundColor Green
} finally {
    if ($null -ne $hostProcess -and -not $hostProcess.HasExited) {
        Stop-TrackedProcessTree $hostProcess.Id
    }
    Remove-AllTestFixtures
    [Environment]::SetEnvironmentVariable("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", $previousBrowserArguments, "Process")
    Stop-Transcript | Out-Null
}
