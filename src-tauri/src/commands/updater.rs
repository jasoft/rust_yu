use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

use super::CommandError;

const GITHUB_OWNER: &str = "jasoft";
const GITHUB_REPO: &str = "rust_yu";
const UPDATE_PROGRESS_EVENT: &str = "update:download-progress";
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "codeload.github.com",
];
const MAX_DOWNLOAD_BYTES: u64 = 300 * 1024 * 1024;
const REQUEST_TIMEOUT_SECONDS: u64 = 20;
const DOWNLOAD_TIMEOUT_SECONDS: u64 = 300;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAssetKind {
    Exe,
    Zip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub has_update: bool,
    pub current_version: String,
    pub latest_version: String,
    pub release_name: Option<String>,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub asset_kind: Option<UpdateAssetKind>,
    pub download_url: Option<String>,
    pub sha256_url: Option<String>,
    pub sha256_digest: Option<String>,
    pub can_auto_update: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateDownloadProgress {
    pub phase: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateDownloadResult {
    pub version: String,
    pub exe_path: String,
    pub sha256: String,
    pub verified_sha256: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DownloadUpdateRequest {
    pub version: String,
    pub download_url: String,
    pub asset_name: String,
    pub asset_kind: UpdateAssetKind,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub sha256_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn build_http_client(timeout_seconds: u64) -> Result<reqwest::Client, CommandError> {
    reqwest::Client::builder()
        .user_agent(format!("rust-yu/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(timeout_seconds))
        .build()
        .map_err(|error| CommandError::with_code("update_http_client", error.to_string()))
}

fn normalize_version_str(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_version_str(raw).split('-').next()?;
    let core = core.split('+').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

/// 严格校验下载地址必须为 HTTPS 且属于 GitHub 官方资产域名，防止劫持或误跳到任意站点。
fn validate_download_url(raw: &str) -> Result<reqwest::Url, CommandError> {
    let url = reqwest::Url::parse(raw)
        .map_err(|error| CommandError::with_code("update_invalid_url", error.to_string()))?;
    if url.scheme() != "https" {
        return Err(CommandError::with_code(
            "update_insecure_url",
            "更新下载地址必须使用 HTTPS",
        ));
    }
    let host = url
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| CommandError::with_code("update_invalid_url", "更新下载地址缺少主机名"))?;
    let allowed = ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed_host| host == *allowed_host);
    if !allowed {
        return Err(CommandError::with_code(
            "update_untrusted_host",
            format!("拒绝从非 GitHub 域名下载更新: {host}"),
        ));
    }
    Ok(url)
}

fn sanitize_path_segment(raw: &str, fallback: &str) -> String {
    let sanitized: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .collect();
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        fallback.to_string()
    } else {
        sanitized
    }
}

fn parse_sha256_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    let candidate = without_prefix
        .split_whitespace()
        .next()?
        .trim_matches('*');
    if candidate.len() == 64 && candidate.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Some(candidate.to_ascii_lowercase())
    } else {
        None
    }
}

fn select_update_asset(assets: &[GitHubAsset]) -> Option<(&GitHubAsset, UpdateAssetKind, Option<&GitHubAsset>)> {
    // 优先选择单可执行文件（排除 setup 安装器和 uninstall 文件），其次兼容旧版 portable zip。
    let exe_asset = assets.iter().find(|asset| {
        let lower = asset.name.to_ascii_lowercase();
        lower.ends_with(".exe")
            && !lower.contains("setup")
            && !lower.contains("uninstall")
            && (lower.contains("x64") || lower.contains("rust-yu"))
    });
    let (chosen, kind) = if let Some(exe) = exe_asset {
        (exe, UpdateAssetKind::Exe)
    } else {
        let zip_asset = assets.iter().find(|asset| {
            let lower = asset.name.to_ascii_lowercase();
            lower.ends_with(".zip") && lower.contains("rust-yu") && lower.contains("windows")
        })?;
        (zip_asset, UpdateAssetKind::Zip)
    };

    let expected_sha_name = format!("{}.sha256", chosen.name.to_ascii_lowercase());
    let sha_asset = assets
        .iter()
        .find(|asset| asset.name.to_ascii_lowercase() == expected_sha_name);

    Some((chosen, kind, sha_asset))
}

fn emit_progress(app: &AppHandle, phase: &str, downloaded: u64, total: Option<u64>) {
    let percent = total
        .filter(|t| *t > 0)
        .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8);
    let _ = app.emit(
        UPDATE_PROGRESS_EVENT,
        UpdateDownloadProgress {
            phase: phase.to_string(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            percent,
        },
    );
}

fn validate_pe_x64(path: &Path) -> Result<(), CommandError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| CommandError::with_code("update_invalid_binary", error.to_string()))?;
    let mut header = [0u8; 64];
    file.read_exact(&mut header)
        .map_err(|_| CommandError::with_code("update_invalid_binary", "下载的文件过小，不是有效的 EXE"))?;
    if &header[0..2] != b"MZ" {
        return Err(CommandError::with_code(
            "update_invalid_binary",
            "下载的文件不是有效的 Windows 可执行文件",
        ));
    }
    let pe_offset = u32::from_le_bytes([header[60], header[61], header[62], header[63]]) as u64;
    let mut pe_header = [0u8; 6];
    use std::io::Seek;
    file.seek(std::io::SeekFrom::Start(pe_offset))
        .map_err(|_| CommandError::with_code("update_invalid_binary", "无法读取 PE 头偏移"))?;
    file.read_exact(&mut pe_header)
        .map_err(|_| CommandError::with_code("update_invalid_binary", "PE 头损坏"))?;
    if &pe_header[0..4] != b"PE\0\0" {
        return Err(CommandError::with_code("update_invalid_binary", "无效的 PE 签名"));
    }
    let machine = u16::from_le_bytes([pe_header[4], pe_header[5]]);
    if machine != 0x8664 {
        return Err(CommandError::with_code(
            "update_wrong_arch",
            format!("下载的可执行文件不是 x64/AMD64 架构 (machine=0x{machine:04x})"),
        ));
    }
    Ok(())
}

fn extract_exe_from_zip(zip_path: &Path, output_dir: &Path) -> Result<PathBuf, CommandError> {
    let file = std::fs::File::open(zip_path)
        .map_err(|error| CommandError::with_code("update_extract_failed", error.to_string()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| CommandError::with_code("update_extract_failed", error.to_string()))?;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|error| CommandError::with_code("update_extract_failed", error.to_string()))?;
        let Some(safe_name) = entry.enclosed_name() else {
            continue;
        };
        let file_name = safe_name
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if entry.is_file() && file_name.ends_with(".exe") && !file_name.contains("uninstall") {
            let target_name = sanitize_path_segment(
                safe_name
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("rust-yu-tauri.exe"),
                "rust-yu-tauri.exe",
            );
            let target_path = output_dir.join(target_name);
            let mut out = std::fs::File::create(&target_path)
                .map_err(|error| CommandError::with_code("update_extract_failed", error.to_string()))?;
            std::io::copy(&mut entry, &mut out)
                .map_err(|error| CommandError::with_code("update_extract_failed", error.to_string()))?;
            return Ok(target_path);
        }
    }

    Err(CommandError::with_code(
        "update_extract_failed",
        "更新压缩包中未找到可执行文件",
    ))
}

fn update_temp_dir(version: &str) -> PathBuf {
    std::env::temp_dir()
        .join("rust-yu-update")
        .join(sanitize_path_segment(version, "latest"))
}

fn ps_single_quote(value: &str) -> String {
    value.replace('\'', "''")
}

/// 检查 GitHub Releases 最新版本，供启动自动弹框和“关于”页手动检查复用。
#[tauri::command]
pub async fn check_for_updates() -> Result<UpdateCheckResult, CommandError> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let api_url = format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest");
    let client = build_http_client(REQUEST_TIMEOUT_SECONDS)?;
    let response = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| CommandError::with_code("update_check_failed", format!("检查更新失败: {error}")))?;

    if !response.status().is_success() {
        return Err(CommandError::with_code(
            "update_check_http",
            format!("GitHub API 返回异常状态: {}", response.status()),
        ));
    }

    let release: GitHubRelease = response
        .json()
        .await
        .map_err(|error| CommandError::with_code("update_parse_failed", format!("解析版本信息失败: {error}")))?;

    let latest_version = normalize_version_str(&release.tag_name).to_string();
    let has_update = is_newer_version(&current_version, &latest_version);
    let selected = select_update_asset(&release.assets);

    let (asset_name, asset_size, asset_kind, download_url, sha256_url, sha256_digest) =
        match selected {
            Some((asset, kind, sha_asset)) => (
                Some(asset.name.clone()),
                Some(asset.size),
                Some(kind),
                Some(asset.browser_download_url.clone()),
                sha_asset.map(|s| s.browser_download_url.clone()),
                asset.digest.as_deref().and_then(parse_sha256_value),
            ),
            None => (None, None, None, None, None, None),
        };

    let can_auto_update = has_update && download_url.is_some() && asset_kind.is_some();

    tracing::info!(
        current_version = %current_version,
        latest_version = %latest_version,
        has_update = has_update,
        can_auto_update = can_auto_update,
        asset = ?asset_name,
        "完成 GitHub Release 更新检查"
    );

    Ok(UpdateCheckResult {
        has_update,
        current_version,
        latest_version,
        release_name: release.name,
        release_url: release.html_url,
        release_notes: release.body.unwrap_or_default(),
        published_at: release.published_at,
        asset_name,
        asset_size,
        asset_kind,
        download_url,
        sha256_url,
        sha256_digest,
        can_auto_update,
    })
}

/// 下载新版发布资产，并通过事件实时上报进度、校验 SHA-256 与 PE 架构。
#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    request: DownloadUpdateRequest,
) -> Result<UpdateDownloadResult, CommandError> {
    let download_url = validate_download_url(&request.download_url)?;
    let client = build_http_client(DOWNLOAD_TIMEOUT_SECONDS)?;

    // 若 Release 未直接提供 digest，但提供了 .sha256 资产，则优先拉取校验和。
    let mut expected_sha256 = request
        .expected_sha256
        .as_deref()
        .and_then(parse_sha256_value);
    if expected_sha256.is_none() {
        if let Some(sha_url_raw) = request.sha256_url.as_deref() {
            if let Ok(sha_url) = validate_download_url(sha_url_raw) {
                if let Ok(resp) = client.get(sha_url).send().await {
                    if resp.status().is_success() {
                        if let Ok(text) = resp.text().await {
                            expected_sha256 = parse_sha256_value(&text);
                        }
                    }
                }
            }
        }
    }

    let temp_dir = update_temp_dir(&request.version);
    tokio::fs::create_dir_all(&temp_dir)
        .await
        .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;

    let safe_file_name = sanitize_path_segment(&request.asset_name, "rust-yu-update.bin");
    let download_path = temp_dir.join(&safe_file_name);

    emit_progress(&app, "downloading", 0, None);

    let response = client
        .get(download_url)
        .send()
        .await
        .map_err(|error| CommandError::with_code("update_download_failed", format!("下载更新失败: {error}")))?;
    if !response.status().is_success() {
        return Err(CommandError::with_code(
            "update_download_http",
            format!("下载更新返回异常状态: {}", response.status()),
        ));
    }

    let total_bytes = response.content_length();
    if let Some(total) = total_bytes {
        if total > MAX_DOWNLOAD_BYTES {
            return Err(CommandError::with_code(
                "update_too_large",
                "更新文件超过允许的最大大小限制",
            ));
        }
    }

    let mut file = std::fs::File::create(&download_path)
        .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emitted_percent: Option<u8> = None;
    let mut stream = response.bytes_stream();

    while let Some(chunk_result) = stream.next().await {
        let chunk = chunk_result
            .map_err(|error| CommandError::with_code("update_download_failed", format!("读取下载数据失败: {error}")))?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > MAX_DOWNLOAD_BYTES {
            let _ = std::fs::remove_file(&download_path);
            return Err(CommandError::with_code(
                "update_too_large",
                "更新文件超过允许的最大大小限制",
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;

        let current_percent = total_bytes
            .filter(|t| *t > 0)
            .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8);
        if current_percent != last_emitted_percent || total_bytes.is_none() {
            last_emitted_percent = current_percent;
            emit_progress(&app, "downloading", downloaded, total_bytes);
        }
    }

    file.flush()
        .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;
    drop(file);

    emit_progress(&app, "verifying", downloaded, Some(downloaded));
    let actual_sha256 = format!("{:x}", hasher.finalize());
    let verified_sha256 = if let Some(expected) = expected_sha256 {
        if actual_sha256 != expected {
            let _ = std::fs::remove_file(&download_path);
            return Err(CommandError::with_code(
                "update_checksum_mismatch",
                "下载文件 SHA-256 校验不匹配，已放弃更新",
            ));
        }
        true
    } else {
        tracing::warn!("更新资产未提供 SHA-256 校验值，将仅执行 PE 架构校验");
        false
    };

    let exe_path = match request.asset_kind {
        UpdateAssetKind::Exe => download_path.clone(),
        UpdateAssetKind::Zip => {
            emit_progress(&app, "extracting", downloaded, Some(downloaded));
            let extracted_dir = temp_dir.join("extracted");
            if extracted_dir.exists() {
                let _ = std::fs::remove_dir_all(&extracted_dir);
            }
            std::fs::create_dir_all(&extracted_dir)
                .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;
            extract_exe_from_zip(&download_path, &extracted_dir)?
        }
    };

    validate_pe_x64(&exe_path)?;
    emit_progress(&app, "ready", downloaded, Some(downloaded));

    tracing::info!(
        version = %request.version,
        exe_path = %exe_path.display(),
        verified_sha256 = verified_sha256,
        "更新包下载并校验完成"
    );

    Ok(UpdateDownloadResult {
        version: request.version,
        exe_path: exe_path.to_string_lossy().into_owned(),
        sha256: actual_sha256,
        verified_sha256,
    })
}

/// 生成外部 PowerShell 替换脚本：等待当前进程退出后备份旧 EXE、原子覆盖新 EXE、失败回滚，最后自动重启。
#[tauri::command]
pub fn apply_update_and_restart(
    app: AppHandle,
    downloaded_exe_path: String,
) -> Result<(), CommandError> {
    let source = PathBuf::from(&downloaded_exe_path);
    if !source.is_file() {
        return Err(CommandError::with_code(
            "update_file_missing",
            "找不到已下载的更新文件",
        ));
    }
    validate_pe_x64(&source)?;

    let current_exe = std::env::current_exe()
        .map_err(|error| CommandError::with_code("update_current_exe", error.to_string()))?;
    let temp_root = std::env::temp_dir().join("rust-yu-update");
    std::fs::create_dir_all(&temp_root)
        .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;

    let script_path = temp_root.join("apply-update.ps1");
    let pid = std::process::id();
    let backup_path = PathBuf::from(format!("{}.bak", current_exe.to_string_lossy()));

    let script = format!(
        r#"# Rust Yu automatic self-update script
$ErrorActionPreference = 'Stop'
$targetPid = {pid}
$sourceExe = '{source}'
$targetExe = '{target}'
$backupExe = '{backup}'

for ($i = 0; $i -lt 60; $i++) {{
    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{
        break
    }}
    Start-Sleep -Milliseconds 500
}}

if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {{
    exit 1
}}

try {{
    if (Test-Path -LiteralPath $backupExe) {{
        Remove-Item -LiteralPath $backupExe -Force -ErrorAction SilentlyContinue
    }}
    if (Test-Path -LiteralPath $targetExe -PathType Leaf) {{
        Move-Item -LiteralPath $targetExe -Destination $backupExe -Force
    }}
    Copy-Item -LiteralPath $sourceExe -Destination $targetExe -Force
    Remove-Item -LiteralPath $backupExe -Force -ErrorAction SilentlyContinue
}} catch {{
    if ((Test-Path -LiteralPath $backupExe -PathType Leaf) -and -not (Test-Path -LiteralPath $targetExe -PathType Leaf)) {{
        Move-Item -LiteralPath $backupExe -Destination $targetExe -Force -ErrorAction SilentlyContinue
    }}
    exit 2
}}

Start-Process -FilePath $targetExe
Remove-Item -LiteralPath $sourceExe -Force -ErrorAction SilentlyContinue
"#,
        pid = pid,
        source = ps_single_quote(&source.to_string_lossy()),
        target = ps_single_quote(&current_exe.to_string_lossy()),
        backup = ps_single_quote(&backup_path.to_string_lossy()),
    );

    // 使用 UTF-8 BOM 写入，确保 PowerShell 5.1 正确识别中文路径。
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    std::fs::write(&script_path, bytes)
        .map_err(|error| CommandError::with_code("update_io_error", error.to_string()))?;

    tracing::info!(
        current_exe = %current_exe.display(),
        source_exe = %source.display(),
        script_path = %script_path.display(),
        "启动自更新替换脚本并准备重启"
    );

    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .spawn()
        .map_err(|error| CommandError::with_code("update_spawn_failed", format!("启动更新脚本失败: {error}")))?;

    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_detects_newer_versions() {
        assert!(is_newer_version("0.1.3", "0.1.4"));
        assert!(is_newer_version("0.1.3", "v0.2.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.1.3", "0.1.3"));
        assert!(!is_newer_version("0.1.4", "0.1.3"));
        assert!(!is_newer_version("0.1.3", "not-a-version"));
    }

    #[test]
    fn download_url_only_allows_https_github_hosts() {
        assert!(validate_download_url(
            "https://github.com/jasoft/rust_yu/releases/download/v0.1.4/rust-yu-0.1.4-windows-x64.exe"
        )
        .is_ok());
        assert!(validate_download_url(
            "https://release-assets.githubusercontent.com/some/asset.exe"
        )
        .is_ok());
        assert!(validate_download_url("http://github.com/jasoft/rust_yu/a.exe").is_err());
        assert!(validate_download_url("https://evil.example.com/rust-yu.exe").is_err());
    }

    #[test]
    fn asset_selector_prefers_single_exe_over_zip_and_skips_setup() {
        let assets = vec![
            GitHubAsset {
                name: "rust-yu-0.1.4-windows-x64-setup.exe".into(),
                size: 100,
                browser_download_url: "https://github.com/a/setup.exe".into(),
                digest: None,
            },
            GitHubAsset {
                name: "rust-yu-0.1.4-windows-x64.zip".into(),
                size: 200,
                browser_download_url: "https://github.com/a/app.zip".into(),
                digest: None,
            },
            GitHubAsset {
                name: "rust-yu-0.1.4-windows-x64.exe".into(),
                size: 300,
                browser_download_url: "https://github.com/a/app.exe".into(),
                digest: Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            },
            GitHubAsset {
                name: "rust-yu-0.1.4-windows-x64.exe.sha256".into(),
                size: 64,
                browser_download_url: "https://github.com/a/app.exe.sha256".into(),
                digest: None,
            },
        ];

        let (chosen, kind, sha) = select_update_asset(&assets).expect("should choose exe");
        assert_eq!(chosen.name, "rust-yu-0.1.4-windows-x64.exe");
        assert_eq!(kind, UpdateAssetKind::Exe);
        assert_eq!(
            sha.map(|s| s.name.as_str()),
            Some("rust-yu-0.1.4-windows-x64.exe.sha256")
        );
    }

    #[test]
    fn asset_selector_falls_back_to_windows_zip() {
        let assets = vec![GitHubAsset {
            name: "rust-yu-0.1.3-windows-x64.zip".into(),
            size: 200,
            browser_download_url: "https://github.com/a/app.zip".into(),
            digest: None,
        }];

        let (chosen, kind, _) = select_update_asset(&assets).expect("should fallback to zip");
        assert_eq!(chosen.name, "rust-yu-0.1.3-windows-x64.zip");
        assert_eq!(kind, UpdateAssetKind::Zip);
    }

    #[test]
    fn parses_github_digest_and_sha256_file_formats() {
        let expected = "af800a238fb227aaa64e8010a69e090aab7d9ff68aa7cb6033e4fed2b77f6f44";
        assert_eq!(
            parse_sha256_value(&format!("sha256:{expected}")).as_deref(),
            Some(expected)
        );
        assert_eq!(
            parse_sha256_value(&format!("{expected}  rust-yu-0.1.3-windows-x64.zip\n")).as_deref(),
            Some(expected)
        );
        assert!(parse_sha256_value("invalid-digest").is_none());
    }
}
