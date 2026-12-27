#requires -Version 7.0
<#
.SYNOPSIS
  "FC红白机2400个游戏合集" 损坏应用残留夹具：备份 / 恢复 / 移除 / 状态。

.DESCRIPTION
  该应用的安装目录 E:\FCgames 已不存在（unins000.exe 缺失，属于"损坏"安装），
  系统中只剩 HKLM 卸载注册表键。本脚本把该键保存为 .reg 文件并支持一键恢复，
  便于反复验证 Rust Yu 的卸载残留清理流程（删除后可还原再测）。

  注意：Restore / Remove 需要管理员权限，脚本会自动请求 UAC 提权。
#>
[CmdletBinding()]
param(
    [Parameter()]
    [ValidateSet('Status', 'Backup', 'Restore', 'Remove')]
    [string]$Action = 'Status'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$script:RegistryKey = 'HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\{68C12A6E-6C3C-4E2A-B299-155F8CBB86F6}_is1'
$script:RegFile = Join-Path $PSScriptRoot 'fc-broken-app.reg'

function Test-IsAdministrator {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# HKLM 写操作需要管理员；非管理员时带着 -NoElevate 标记自我提权重入，防止循环。
function Invoke-SelfElevation {
    $powershellExecutable = Get-Command pwsh.exe -CommandType Application -ErrorAction Stop |
        Select-Object -First 1 -ExpandProperty Source
    $arguments = @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath,
        '-Action', $Action, '-NoElevate'
    )
    $elevated = Start-Process -FilePath $powershellExecutable -ArgumentList $arguments -Verb RunAs -Wait -PassThru
    exit $elevated.ExitCode
}

# 非公开参数：自我提权重入时携带，避免二次弹 UAC。
if (-not $MyInvocation.BoundParameters.ContainsKey('NoElevate') -and $Action -in @('Restore', 'Remove')) {
    if (-not (Test-IsAdministrator)) {
        Write-Host "Fc-BrokenApp-Fixture $Action 需要管理员权限，正在请求 UAC..." -ForegroundColor Yellow
        Invoke-SelfElevation
    }
}

function Test-RegistryKeyExists {
    # 用 reg.exe query 而不是 Test-Path，保证与导出/导入使用同一视图（WOW6432Node）
    & reg.exe query $script:RegistryKey *> $null
    return ($LASTEXITCODE -eq 0)
}

switch ($Action) {
    'Status' {
        $keyExists = Test-RegistryKeyExists
        $fileExists = Test-Path -LiteralPath $script:RegFile -PathType Leaf
        Write-Host "注册表键: $(if ($keyExists) { '存在（损坏应用仍会出现在扫描结果中）' } else { '不存在（清理已生效或未恢复）' })"
        Write-Host "备份文件: $(if ($fileExists) { $script:RegFile } else { '缺失 - 请先运行 Backup' })"
        if ($keyExists) {
            $name = (& reg.exe query $script:RegistryKey /v DisplayName | Select-String DisplayName) -replace '.*REG_SZ\s+', ''
            Write-Host "DisplayName: $name".Trim()
        }
    }
    'Backup' {
        # 仅需读权限；把当前键内容覆盖写回 fc-broken-app.reg（UTF-16 .reg 格式，中文无损）
        & reg.exe export $script:RegistryKey $script:RegFile /y
        if ($LASTEXITCODE -ne 0) { throw "备份失败：注册表键不存在或无法读取。先运行 Restore 重建后再备份。" }
        Write-Host "已备份到 $script:RegFile" -ForegroundColor Green
    }
    'Restore' {
        if (-not (Test-Path -LiteralPath $script:RegFile -PathType Leaf)) {
            throw "找不到备份文件 $script:RegFile"
        }
        if (Test-RegistryKeyExists) {
            Write-Host "注册表键已存在，跳过导入（如需强制恢复请先 Remove）。" -ForegroundColor Yellow
        } else {
            # 恢复 = 导入 .reg；从 64 位 reg.exe 显式写 WOW6432Node 路径，落点与导出时一致
            & reg.exe import $script:RegFile
            if ($LASTEXITCODE -ne 0) { throw "reg import 失败：$LASTEXITCODE" }
            if (-not (Test-RegistryKeyExists)) { throw "导入后仍检测不到键，恢复异常。" }
            Write-Host "已恢复注册表键，可重新扫描验证。" -ForegroundColor Green
        }
    }
    'Remove' {
        if (-not (Test-RegistryKeyExists)) {
            Write-Host "注册表键不存在，无需移除。" -ForegroundColor Yellow
        } else {
            # 模拟"清理成功后的状态"；删除前要求备份文件存在，保证可回滚
            if (-not (Test-Path -LiteralPath $script:RegFile -PathType Leaf)) {
                throw "删除前必须先 Backup，保证可恢复。"
            }
            & reg.exe delete $script:RegistryKey /f
            if ($LASTEXITCODE -ne 0) { throw "reg delete 失败：$LASTEXITCODE" }
            Write-Host "已移除注册表键（模拟清理成功），随时可 Restore 还原。" -ForegroundColor Green
        }
    }
}
