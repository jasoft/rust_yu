//! 程序信息持久化存储模块
//!
//! 用于：
//! - 在卸载程序前保存注册表信息（供卸载后搜索残留）
//! - 使用 SQLite 缓存安装软件扫描结果，减少重复全量扫描

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};

use crate::modules::common::error::UninstallerError;

use super::models::{InstallSourceSelector, InstalledProgram};

const STORAGE_DIR_ENV: &str = "RUST_YU_STORAGE_DIR";
const SNAPSHOT_FILE_NAME: &str = "programs.json";
const SCAN_CACHE_DB_FILE_NAME: &str = "installed_programs_cache_v6.sqlite3";
const ICON_CACHE_DIR_NAME: &str = "icon-cache";
const CACHE_TABLE_NAME: &str = "installed_programs_cache";
const CACHE_METADATA_TABLE_NAME: &str = "cache_metadata";
const META_KEY_SCHEMA_VERSION: &str = "schema_version";
const META_KEY_GENERATED_AT: &str = "generated_at";
// 程序 ID 已改为稳定的注册表项路径；递增版本以淘汰旧的随机 UUID 缓存。
// v10：图标缓存由 32/48 改为 32/128（高清档），字段名同步改为 _large。
pub const CACHE_SCHEMA_VERSION: u32 = 10;
pub const DEFAULT_CACHE_TTL_SECONDS: i64 = 86_400;

#[cfg(test)]
// 统一互斥锁：凡是测试中改写 RUST_YU_STORAGE_DIR（或依赖它定位备份/存储）
// 的代码都必须先拿这把锁——包括 startup 模块（其 TEST_STARTUP_ENV_LOCK 是
// 本锁的别名）。历史上 startup 用过独立的锁，与 cleaner/backup 并行时互相
// 偷换全局存储目录，造成随机失败；禁止再引入第三把锁。
pub(crate) static TEST_STORAGE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug, Clone)]
pub struct ScanCacheReadResult {
    pub entries: Option<Vec<InstalledProgram>>,
    pub cache_hit: bool,
    pub cache_valid: bool,
    pub schema_version: u32,
    pub generated_at: Option<String>,
    pub reason: Option<String>,
}

impl Default for ScanCacheReadResult {
    fn default() -> Self {
        Self {
            entries: None,
            cache_hit: false,
            cache_valid: false,
            schema_version: CACHE_SCHEMA_VERSION,
            generated_at: None,
            reason: None,
        }
    }
}

/// 获取存储目录
fn get_storage_dir() -> Result<PathBuf, UninstallerError> {
    let base_dir = if let Ok(override_dir) = std::env::var(STORAGE_DIR_ENV) {
        PathBuf::from(override_dir)
    } else {
        dirs::data_dir()
            .ok_or_else(|| UninstallerError::Other("无法获取 AppData 目录".to_string()))?
            .join("rust-yu")
    };

    std::fs::create_dir_all(&base_dir)?;
    Ok(base_dir)
}

/// 获取缓存根目录（用于对外展示路径）
pub fn get_storage_root_dir() -> Result<PathBuf, UninstallerError> {
    get_storage_dir()
}

/// 获取程序快照文件路径
fn get_snapshot_file() -> Result<PathBuf, UninstallerError> {
    Ok(get_storage_dir()?.join(SNAPSHOT_FILE_NAME))
}

/// 获取扫描缓存 SQLite 文件路径
fn get_scan_cache_file() -> Result<PathBuf, UninstallerError> {
    Ok(get_storage_dir()?.join(SCAN_CACHE_DB_FILE_NAME))
}

/// 获取扫描缓存文件路径（逻辑上等价于缓存数据库路径）
#[cfg(test)]
pub fn get_scan_cache_database_path() -> Result<PathBuf, UninstallerError> {
    get_scan_cache_file()
}

/// 获取图标缓存目录
pub fn get_icon_cache_dir() -> Result<PathBuf, UninstallerError> {
    let icon_cache_dir = get_storage_dir()?.join(ICON_CACHE_DIR_NAME);
    std::fs::create_dir_all(&icon_cache_dir)?;
    Ok(icon_cache_dir)
}

fn map_sqlite_error(context: &str, error: rusqlite::Error) -> UninstallerError {
    UninstallerError::Other(format!("{context}: {error}"))
}

fn open_scan_cache_connection() -> Result<Connection, UninstallerError> {
    let db_path = get_scan_cache_file()?;
    let connection = Connection::open(&db_path)
        .map_err(|error| map_sqlite_error("打开缓存数据库失败", error))?;

    connection
        .execute_batch(&format!(
            r#"
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS {cache_table} (
                source_selector TEXT NOT NULL,
                cache_key TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                publisher TEXT,
                version TEXT,
                install_date TEXT,
                install_location TEXT,
                uninstall_string TEXT,
                install_source TEXT NOT NULL,
                size_bytes INTEGER,
                estimated_size_bytes INTEGER,
                icon_path TEXT,
                icon_cache_path_32 TEXT,
                icon_cache_path_large TEXT,
                icon_blob_32 BLOB,
                icon_blob_large BLOB,
                size_last_updated_at TEXT,
                payload_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_installed_programs_cache_source_selector
                ON {cache_table}(source_selector);
            CREATE INDEX IF NOT EXISTS idx_installed_programs_cache_name
                ON {cache_table}(name);
            CREATE TABLE IF NOT EXISTS {metadata_table} (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            "#,
            cache_table = CACHE_TABLE_NAME,
            metadata_table = CACHE_METADATA_TABLE_NAME
        ))
        .map_err(|error| map_sqlite_error("初始化缓存数据库结构失败", error))?;

    // 旧缓存只保存外部图标路径；新增 BLOB 列后即使缓存目录被清理，
    // 启动仍可从 SQLite 恢复图标。ALTER 只在列不存在时执行，保证旧数据库可迁移。
    // 图标高清档由 48px 换成 128px，列名同步改为 _large，旧列留着不再写入。
    ensure_cache_column(&connection, "icon_cache_path_large", "TEXT")?;
    ensure_cache_column(&connection, "icon_blob_32", "BLOB")?;
    ensure_cache_column(&connection, "icon_blob_large", "BLOB")?;
    connection
        .execute(
            &format!(
                "UPDATE {} SET value = ?1 WHERE key LIKE ?2 AND value = '8'",
                CACHE_METADATA_TABLE_NAME
            ),
            params![
                CACHE_SCHEMA_VERSION.to_string(),
                format!("{META_KEY_SCHEMA_VERSION}:%")
            ],
        )
        .map_err(|error| map_sqlite_error("迁移缓存版本号失败", error))?;

    Ok(connection)
}

fn ensure_cache_column(
    connection: &Connection,
    column_name: &str,
    column_type: &str,
) -> Result<(), UninstallerError> {
    let mut statement = connection
        .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2 LIMIT 1")
        .map_err(|error| map_sqlite_error("检查缓存列失败", error))?;
    let exists = statement
        .exists(params![CACHE_TABLE_NAME, column_name])
        .map_err(|error| map_sqlite_error("读取缓存列信息失败", error))?;
    if !exists {
        connection
            .execute(
                &format!(
                    "ALTER TABLE {} ADD COLUMN {} {}",
                    CACHE_TABLE_NAME, column_name, column_type
                ),
                [],
            )
            .map_err(|error| map_sqlite_error("迁移缓存列失败", error))?;
    }
    Ok(())
}

fn read_cache_metadata(
    connection: &Connection,
    key: &str,
) -> Result<Option<String>, UninstallerError> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT value FROM {} WHERE key = ?1 LIMIT 1",
            CACHE_METADATA_TABLE_NAME
        ))
        .map_err(|error| map_sqlite_error("准备读取缓存元数据失败", error))?;

    let mut rows = statement
        .query(params![key])
        .map_err(|error| map_sqlite_error("读取缓存元数据失败", error))?;

    if let Some(row) = rows
        .next()
        .map_err(|error| map_sqlite_error("读取缓存元数据结果失败", error))?
    {
        let value = row
            .get::<usize, String>(0)
            .map_err(|error| map_sqlite_error("解析缓存元数据失败", error))?;
        return Ok(Some(value));
    }

    Ok(None)
}

fn write_cache_metadata(
    connection: &Connection,
    key: &str,
    value: &str,
) -> Result<(), UninstallerError> {
    connection
        .execute(
            &format!(
                "INSERT INTO {} (key, value, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                CACHE_METADATA_TABLE_NAME
            ),
            params![key, value, Utc::now().to_rfc3339()],
        )
        .map_err(|error| map_sqlite_error("写入缓存元数据失败", error))?;
    Ok(())
}

fn cache_metadata_key(base_key: &str, source: InstallSourceSelector) -> String {
    format!("{base_key}:{}", source.as_str())
}

pub(crate) fn build_program_cache_key(program: &InstalledProgram) -> String {
    let mut hasher = DefaultHasher::new();
    program.name.to_lowercase().hash(&mut hasher);
    program
        .publisher
        .as_deref()
        .unwrap_or_default()
        .to_lowercase()
        .hash(&mut hasher);
    program
        .uninstall_string
        .as_deref()
        .unwrap_or_default()
        .to_lowercase()
        .hash(&mut hasher);
    program
        .install_location
        .as_deref()
        .unwrap_or_default()
        .to_lowercase()
        .hash(&mut hasher);
    program.install_source.to_string().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn build_scoped_program_cache_key(
    source: InstallSourceSelector,
    program: &InstalledProgram,
) -> String {
    let mut hasher = DefaultHasher::new();
    source.as_str().hash(&mut hasher);
    // 缓存键必须覆盖与 dedupe_and_sort 相同的身份维度：注册表/Store 程序按
    // program.id（稳定注册表路径）去重，两个注册表路径不同但字段完全相同的
    // 条目（典型：64 位视图 + WOW6432Node 双重注册）是合法共存的两条记录，
    // 只哈希字段值会让它们在批量写入时触发主键冲突。
    program.id.to_lowercase().hash(&mut hasher);
    build_program_cache_key(program).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn deserialize_programs_with_normalized_kind(content: &str) -> Vec<InstalledProgram> {
    let mut programs: Vec<InstalledProgram> = serde_json::from_str(content).unwrap_or_default();
    for program in &mut programs {
        program.normalize_uninstall_kind();
    }
    programs
}

/// 保存程序快照
pub fn save_program_snapshot(programs: &[InstalledProgram]) -> Result<(), UninstallerError> {
    let path = get_snapshot_file()?;

    let mut all_programs: Vec<InstalledProgram> = if path.exists() {
        let content = std::fs::read_to_string(&path)?;
        deserialize_programs_with_normalized_kind(&content)
    } else {
        Vec::new()
    };

    for program in programs {
        all_programs.retain(|p| p.name.to_lowercase() != program.name.to_lowercase());
        all_programs.push(program.clone());
    }

    let content = serde_json::to_string_pretty(&all_programs)
        .map_err(|error| UninstallerError::Serde(error.to_string()))?;
    std::fs::write(&path, content)?;

    tracing::info!("已保存 {} 个程序信息到快照", programs.len());
    Ok(())
}

/// 获取所有保存的程序
#[allow(dead_code)]
pub fn get_saved_programs() -> Result<Vec<InstalledProgram>, UninstallerError> {
    let path = get_snapshot_file()?;

    if !path.exists() {
        return Ok(Vec::new());
    }

    let content = std::fs::read_to_string(&path)?;
    let programs = deserialize_programs_with_normalized_kind(&content);

    Ok(programs)
}

/// 根据名称获取保存的程序
#[allow(dead_code)]
pub fn get_saved_program(name: &str) -> Result<Option<InstalledProgram>, UninstallerError> {
    let programs = get_saved_programs()?;
    let name_lower = name.to_lowercase();

    Ok(programs
        .into_iter()
        .find(|program| program.name.to_lowercase().contains(&name_lower)))
}

/// 删除保存的程序信息
pub fn delete_saved_program(name: &str) -> Result<(), UninstallerError> {
    let path = get_snapshot_file()?;

    if !path.exists() {
        return Ok(());
    }

    let content = std::fs::read_to_string(&path)?;
    let mut programs = deserialize_programs_with_normalized_kind(&content);

    let name_lower = name.to_lowercase();
    programs.retain(|program| !program.name.to_lowercase().contains(&name_lower));

    let content = serde_json::to_string_pretty(&programs)
        .map_err(|error| UninstallerError::Serde(error.to_string()))?;
    std::fs::write(&path, content)?;

    Ok(())
}

/// 搜索时优先查询保存的数据
#[allow(dead_code)]
pub fn search_programs_with_fallback(
    query: &str,
) -> Result<Vec<InstalledProgram>, UninstallerError> {
    let saved = get_saved_programs()?;
    let query_lower = query.to_lowercase();

    let matched: Vec<InstalledProgram> = saved
        .into_iter()
        .filter(|program| {
            program.name.to_lowercase().contains(&query_lower)
                || program
                    .publisher
                    .as_ref()
                    .map(|publisher| publisher.to_lowercase().contains(&query_lower))
                    .unwrap_or(false)
        })
        .collect();

    Ok(matched)
}

/// 保存扫描缓存（SQLite）
pub fn save_scan_cache(
    source: InstallSourceSelector,
    entries: &[InstalledProgram],
) -> Result<(), UninstallerError> {
    let mut connection = open_scan_cache_connection()?;
    let transaction = connection
        .transaction()
        .map_err(|error| map_sqlite_error("开启缓存事务失败", error))?;

    if source == InstallSourceSelector::All {
        // 全量扫描是当前设备的权威快照，淘汰旧的来源分区，避免启动时误读过期条目。
        transaction
            .execute(&format!("DELETE FROM {}", CACHE_TABLE_NAME), [])
            .map_err(|error| map_sqlite_error("清理旧缓存失败", error))?;
    }

    transaction
        .execute(
            &format!(
                "DELETE FROM {} WHERE source_selector = ?1",
                CACHE_TABLE_NAME
            ),
            params![source.as_str()],
        )
        .map_err(|error| map_sqlite_error("清空旧缓存失败", error))?;

    let now = Utc::now().to_rfc3339();

    {
        let mut statement = transaction
            .prepare(&format!(
                "INSERT INTO {} (
                    source_selector,
                    cache_key,
                    name,
                    publisher,
                    version,
                    install_date,
                    install_location,
                    uninstall_string,
                    install_source,
                    size_bytes,
                    estimated_size_bytes,
                    icon_path,
                    icon_cache_path_32,
                    icon_cache_path_large,
                size_last_updated_at,
                icon_blob_32,
                icon_blob_large,
                payload_json,
                updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
                CACHE_TABLE_NAME
            ))
            .map_err(|error| map_sqlite_error("准备写入缓存失败", error))?;

        for program in entries {
            let payload_json = serde_json::to_string(program)
                .map_err(|error| UninstallerError::Serde(error.to_string()))?;
            let icon_blob_32 = read_icon_blob(program.icon_cache_path_32.as_deref());
            let icon_blob_large = read_icon_blob(program.icon_cache_path_large.as_deref());
            statement
                .execute(params![
                    source.as_str(),
                    build_scoped_program_cache_key(source, program),
                    program.name,
                    program.publisher,
                    program.version,
                    program.install_date,
                    program.install_location,
                    program.uninstall_string,
                    program.install_source.to_string(),
                    program.size,
                    program.estimated_size,
                    program.icon_path,
                    program.icon_cache_path_32,
                    program.icon_cache_path_large,
                    program.size_last_updated_at,
                    icon_blob_32,
                    icon_blob_large,
                    payload_json,
                    now,
                ])
                .map_err(|error| map_sqlite_error("写入缓存记录失败", error))?;
        }
    }

    write_cache_metadata(
        &transaction,
        &cache_metadata_key(META_KEY_SCHEMA_VERSION, source),
        &CACHE_SCHEMA_VERSION.to_string(),
    )?;
    write_cache_metadata(
        &transaction,
        &cache_metadata_key(META_KEY_GENERATED_AT, source),
        &now,
    )?;

    transaction
        .commit()
        .map_err(|error| map_sqlite_error("提交缓存事务失败", error))?;
    Ok(())
}

/// 读取扫描缓存（包含有效性校验）
pub fn read_scan_cache(
    source: InstallSourceSelector,
    ttl_seconds: i64,
) -> Result<ScanCacheReadResult, UninstallerError> {
    let cache_db_path = get_scan_cache_file()?;
    if !cache_db_path.exists() {
        return Ok(ScanCacheReadResult {
            reason: Some("cache_missing".to_string()),
            ..ScanCacheReadResult::default()
        });
    }

    let connection = open_scan_cache_connection()?;

    let schema_version = read_cache_metadata(
        &connection,
        &cache_metadata_key(META_KEY_SCHEMA_VERSION, source),
    )?
    .and_then(|value| value.parse::<u32>().ok())
    .unwrap_or_default();
    let generated_at = read_cache_metadata(
        &connection,
        &cache_metadata_key(META_KEY_GENERATED_AT, source),
    )?;

    if schema_version != CACHE_SCHEMA_VERSION {
        return Ok(ScanCacheReadResult {
            schema_version,
            generated_at,
            reason: Some("schema_mismatch".to_string()),
            ..ScanCacheReadResult::default()
        });
    }

    let generated_at_value = match generated_at.clone() {
        Some(value) => value,
        None => {
            return Ok(ScanCacheReadResult {
                schema_version,
                reason: Some("cache_missing_generated_at".to_string()),
                ..ScanCacheReadResult::default()
            });
        }
    };

    let generated_at_time = match DateTime::parse_from_rfc3339(&generated_at_value) {
        Ok(value) => value.with_timezone(&Utc),
        Err(_) => {
            return Ok(ScanCacheReadResult {
                schema_version,
                generated_at: Some(generated_at_value),
                reason: Some("cache_invalid_generated_at".to_string()),
                ..ScanCacheReadResult::default()
            });
        }
    };

    // 过期只表示需要后台刷新，不表示启动时不能显示已有数据。调用方会读取
    // cache_hit=true/cache_valid=false，并在不清空列表的情况下启动增量扫描。
    let ttl = ttl_seconds.max(1);
    let cache_expired = Utc::now()
        .signed_duration_since(generated_at_time)
        .num_seconds()
        > ttl;

    let mut statement = connection
        .prepare(&format!(
            "SELECT cache_key, payload_json FROM {} WHERE source_selector = ?1 ORDER BY name COLLATE NOCASE",
            CACHE_TABLE_NAME
        ))
        .map_err(|error| map_sqlite_error("准备读取缓存列表失败", error))?;

    let mut rows = statement
        .query(params![source.as_str()])
        .map_err(|error| map_sqlite_error("读取缓存列表失败", error))?;

    let mut programs = Vec::new();
    let mut missing_blob_targets: Vec<(usize, String, bool, bool)> = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|error| map_sqlite_error("读取缓存行失败", error))?
    {
        let cache_key = row
            .get::<usize, String>(0)
            .map_err(|error| map_sqlite_error("读取缓存键失败", error))?;
        let payload_json = row
            .get::<usize, String>(1)
            .map_err(|error| map_sqlite_error("读取缓存负载失败", error))?;
        if let Ok(mut program) = serde_json::from_str::<InstalledProgram>(&payload_json) {
            program.normalize_uninstall_kind();
            // SQLite 中保存的是持久化索引，图标文件仍可能被用户或清理工具移除。
            // 仅在磁盘文件确实丢失时才按需查询 SQLite BLOB 恢复，避免正常启动时
            // 把整张表的数 MB 图标二进制全部读入内存。
            let missing_32 = program
                .icon_cache_path_32
                .as_deref()
                .map(PathBuf::from)
                .map(|path| !path.is_file())
                .unwrap_or(false);
            let missing_large = program
                .icon_cache_path_large
                .as_deref()
                .map(PathBuf::from)
                .map(|path| !path.is_file())
                .unwrap_or(false);
            if missing_32 {
                program.icon_cache_path_32 = None;
            }
            if missing_large {
                program.icon_cache_path_large = None;
            }
            let need_blob_32 = program.icon_cache_path_32.is_none();
            let need_blob_large = program.icon_cache_path_large.is_none();
            if need_blob_32 || need_blob_large {
                missing_blob_targets.push((programs.len(), cache_key, need_blob_32, need_blob_large));
            }
            programs.push(program);
        }
    }
    drop(rows);
    drop(statement);

    if !missing_blob_targets.is_empty() {
        let mut blob_stmt = connection
            .prepare(&format!(
                "SELECT icon_blob_32, icon_blob_large FROM {} WHERE cache_key = ?1 LIMIT 1",
                CACHE_TABLE_NAME
            ))
            .map_err(|error| map_sqlite_error("准备按需读取图标 BLOB 失败", error))?;
        for (idx, cache_key, need_32, need_large) in missing_blob_targets {
            if let Ok(mut blob_rows) = blob_stmt.query(params![cache_key]) {
                if let Ok(Some(blob_row)) = blob_rows.next() {
                    if need_32 {
                        if let Ok(blob) = blob_row.get::<usize, Option<Vec<u8>>>(0) {
                            programs[idx].icon_cache_path_32 =
                                materialize_icon_blob(blob.as_deref(), 32);
                        }
                    }
                    if need_large {
                        if let Ok(blob) = blob_row.get::<usize, Option<Vec<u8>>>(1) {
                            programs[idx].icon_cache_path_large =
                                materialize_icon_blob(blob.as_deref(), 128);
                        }
                    }
                }
            }
        }
    }

    if programs.is_empty() {
        return Ok(ScanCacheReadResult {
            schema_version,
            generated_at: Some(generated_at_value),
            reason: Some("cache_empty".to_string()),
            ..ScanCacheReadResult::default()
        });
    }

    Ok(ScanCacheReadResult {
        entries: Some(programs),
        cache_hit: true,
        cache_valid: !cache_expired,
        schema_version,
        generated_at: Some(generated_at_value),
        reason: cache_expired.then_some("cache_expired".to_string()),
    })
}

const MAX_ICON_BLOB_BYTES: usize = 2 * 1024 * 1024;

fn read_icon_blob(path: Option<&str>) -> Option<Vec<u8>> {
    let path = path?;
    let bytes = std::fs::read(path).ok()?;
    (bytes.len() <= MAX_ICON_BLOB_BYTES).then_some(bytes)
}

fn materialize_icon_blob(bytes: Option<&[u8]>, size: u32) -> Option<String> {
    let bytes = bytes?;
    if bytes.is_empty() || bytes.len() > MAX_ICON_BLOB_BYTES {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    size.hash(&mut hasher);
    bytes.hash(&mut hasher);
    let cache_dir = get_icon_cache_dir().ok()?.join(size.to_string());
    std::fs::create_dir_all(&cache_dir).ok()?;
    let path = cache_dir.join(format!("sqlite-{:016x}.png", hasher.finish()));
    if !path.is_file() && std::fs::write(&path, bytes).is_err() {
        return None;
    }
    Some(path.to_string_lossy().to_string())
}

/// 使扫描缓存失效
pub fn invalidate_scan_cache() -> Result<(), UninstallerError> {
    let path = get_scan_cache_file()?;
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// 按程序名称移除单个缓存项，避免卸载一个应用时让整个列表失效。
pub fn invalidate_scan_cache_for_program(program_name: &str) -> Result<(), UninstallerError> {
    let connection = open_scan_cache_connection()?;
    connection
        .execute(
            &format!(
                "DELETE FROM {} WHERE lower(name) = lower(?1)",
                CACHE_TABLE_NAME
            ),
            params![program_name],
        )
        .map_err(|error| map_sqlite_error("移除单个程序缓存失败", error))?;
    Ok(())
}

/// 按稳定程序 ID（如 `registry:...` 或 `store:...`）移除缓存条目。
///
/// 卸载工作流传入的是 `program.id` 而不是显示名称；此前误调按 `name` 删除的接口，
/// 导致卸载完成后 SQLite 中仍保留已删除程序及其图标路径。
pub fn invalidate_scan_cache_for_program_id(program_id: &str) -> Result<usize, UninstallerError> {
    let normalized = program_id.trim();
    if normalized.is_empty() {
        return Ok(0);
    }
    let key_path = normalized.strip_prefix("registry:").unwrap_or(normalized);
    let connection = open_scan_cache_connection()?;
    let deleted = connection
        .execute(
            &format!(
                "DELETE FROM {}
                 WHERE lower(coalesce(json_extract(payload_json, '$.id'), '')) = lower(?1)
                    OR lower(coalesce(json_extract(payload_json, '$.uninstall_registry_key_path'), '')) = lower(?2)
                    OR lower(name) = lower(?1)",
                CACHE_TABLE_NAME
            ),
            params![normalized, key_path],
        )
        .map_err(|error| map_sqlite_error("按程序 ID 移除缓存失败", error))?;
    Ok(deleted)
}

/// 按已删除的 Uninstall 注册表项路径批量移除缓存条目。
pub fn invalidate_scan_cache_for_registry_keys(
    key_paths: &[String],
) -> Result<usize, UninstallerError> {
    let mut total = 0usize;
    let normalized_keys: Vec<String> = key_paths
        .iter()
        .map(|raw| raw.trim().replace('/', "\\"))
        .filter(|path| is_uninstall_root_registry_key(path))
        .collect();
    if normalized_keys.is_empty() {
        return Ok(0);
    }

    let connection = open_scan_cache_connection()?;
    let mut statement = connection
        .prepare(&format!(
            "DELETE FROM {}
             WHERE lower(coalesce(json_extract(payload_json, '$.id'), '')) = lower(?1)
                OR lower(coalesce(json_extract(payload_json, '$.uninstall_registry_key_path'), '')) = lower(?2)",
            CACHE_TABLE_NAME
        ))
        .map_err(|error| map_sqlite_error("准备按注册表路径移除缓存失败", error))?;

    for key_path in normalized_keys {
        let bare = key_path.strip_prefix("registry:").unwrap_or(&key_path);
        let prefixed = format!("registry:{bare}");
        total += statement
            .execute(params![prefixed, bare])
            .map_err(|error| map_sqlite_error("按注册表路径移除缓存失败", error))?;
    }
    Ok(total)
}

/// 判断路径是否是 `...\CurrentVersion\Uninstall\<Key>` 本身（而不是其下的值或子键）。
pub fn is_uninstall_root_registry_key(path: &str) -> bool {
    let normalized = path.trim().strip_prefix("registry:").unwrap_or(path.trim());
    let normalized = normalized.replace('/', "\\");
    let lower = normalized.trim_end_matches('\\').to_ascii_lowercase();
    for marker in [
        r"\software\microsoft\windows\currentversion\uninstall\",
        r"\software\wow6432node\microsoft\windows\currentversion\uninstall\",
    ] {
        if let Some(pos) = lower.find(marker) {
            let tail = &lower[pos + marker.len()..];
            if !tail.is_empty() && !tail.contains('\\') {
                return true;
            }
        }
    }
    false
}

/// 增量更新 SQLite 中仍然存在的程序元数据（图标/大小）。
///
/// 后台预热耗时期间用户可能已经卸载了某个程序；如果预热结束时整表覆盖
/// （`save_scan_cache`），会把已删除程序及其图标重新写回 SQLite。这里只对
/// 仍存在于缓存表中的 `cache_key` 执行 `UPDATE`，绝不复活已删除条目。
pub fn update_scan_cache_entries(
    source: InstallSourceSelector,
    entries: &[InstalledProgram],
) -> Result<usize, UninstallerError> {
    if entries.is_empty() {
        return Ok(0);
    }
    let mut connection = open_scan_cache_connection()?;
    let transaction = connection
        .transaction()
        .map_err(|error| map_sqlite_error("开启增量更新缓存事务失败", error))?;
    let now = Utc::now().to_rfc3339();
    let mut updated = 0usize;

    {
        let mut statement = transaction
            .prepare(&format!(
                "UPDATE {} SET
                    size_bytes = ?1,
                    icon_path = ?2,
                    icon_cache_path_32 = ?3,
                    icon_cache_path_large = ?4,
                    size_last_updated_at = ?5,
                    icon_blob_32 = coalesce(?6, icon_blob_32),
                    icon_blob_large = coalesce(?7, icon_blob_large),
                    payload_json = ?8,
                    updated_at = ?9
                 WHERE source_selector = ?10
                   AND lower(coalesce(json_extract(payload_json, '$.id'), '')) = lower(?11)",
                CACHE_TABLE_NAME
            ))
            .map_err(|error| map_sqlite_error("准备增量更新缓存失败", error))?;

        for program in entries {
            let payload_json = serde_json::to_string(program)
                .map_err(|error| UninstallerError::Serde(error.to_string()))?;
            let icon_blob_32 = read_icon_blob(program.icon_cache_path_32.as_deref());
            let icon_blob_large = read_icon_blob(program.icon_cache_path_large.as_deref());
            updated += statement
                .execute(params![
                    program.size,
                    program.icon_path,
                    program.icon_cache_path_32,
                    program.icon_cache_path_large,
                    program.size_last_updated_at,
                    icon_blob_32,
                    icon_blob_large,
                    payload_json,
                    now,
                    source.as_str(),
                    program.id,
                ])
                .map_err(|error| map_sqlite_error("增量更新缓存记录失败", error))?;
        }
    }

    transaction
        .commit()
        .map_err(|error| map_sqlite_error("提交增量更新缓存事务失败", error))?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::modules::lister::models::{InstallSource, InstallSourceSelector};

    fn with_storage_root(test_name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rust-yu-storage-test-{}-{}",
            test_name,
            uuid::Uuid::new_v4()
        ));
        let _ = fs::create_dir_all(&root);
        std::env::set_var(STORAGE_DIR_ENV, &root);
        root
    }

    fn cleanup_storage_root(root: &PathBuf) {
        std::env::remove_var(STORAGE_DIR_ENV);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn read_scan_cache_returns_miss_when_file_not_exists() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("miss");
        let result = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default();
        assert!(!result.cache_hit);
        assert_eq!(result.reason, Some("cache_missing".to_string()));
        cleanup_storage_root(&root);
    }

    #[test]
    fn save_scan_cache_accepts_registry_entries_with_same_fields_but_distinct_ids() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("dup-registry-ids");

        // 同一应用在 64 位视图与 WOW6432Node 下双重注册：注册表路径（id）不同，
        // 但名称/发布者/卸载命令/安装目录完全一致，两条记录必须都能写入缓存。
        let mut machine_view =
            InstalledProgram::new("Same App".to_string(), InstallSource::Registry);
        machine_view.id = "registry:HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SameApp"
            .to_string();
        machine_view.publisher = Some("Same Publisher".to_string());
        machine_view.uninstall_string = Some("MsiExec.exe /X{GUID}".to_string());
        machine_view.install_location = Some("C:\\Program Files\\Same App".to_string());

        let mut wow64_view = machine_view.clone();
        wow64_view.id =
            "registry:HKLM\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SameApp"
                .to_string();

        assert!(save_scan_cache(InstallSourceSelector::Standard, &[machine_view, wow64_view])
            .is_ok());

        let entries = read_scan_cache(InstallSourceSelector::Standard, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default()
            .entries
            .unwrap_or_default();
        assert_eq!(entries.len(), 2);

        cleanup_storage_root(&root);
    }

    #[test]
    fn read_scan_cache_returns_hit_after_save() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("hit");

        let mut program = InstalledProgram::new("Demo".to_string(), InstallSource::Registry);
        program.version = Some("1.0.0".to_string());
        assert!(save_scan_cache(InstallSourceSelector::All, &[program]).is_ok());

        let result = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default();
        assert!(result.cache_hit);
        assert!(result.cache_valid);
        assert!(result.entries.unwrap_or_default().len() == 1);

        cleanup_storage_root(&root);
    }

    #[test]
    fn read_scan_cache_keeps_expired_entries_for_background_refresh() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("expired-visible");
        let program =
            InstalledProgram::new("Stale but visible".to_string(), InstallSource::Registry);
        assert!(save_scan_cache(InstallSourceSelector::All, &[program]).is_ok());
        let connection = open_scan_cache_connection().expect("cache should open");
        let old_time = (Utc::now() - chrono::Duration::days(2)).to_rfc3339();
        assert!(write_cache_metadata(
            &connection,
            &cache_metadata_key(META_KEY_GENERATED_AT, InstallSourceSelector::All),
            &old_time,
        )
        .is_ok());

        let result = read_scan_cache(InstallSourceSelector::All, 1).unwrap_or_default();
        assert!(result.cache_hit);
        assert!(!result.cache_valid);
        assert_eq!(result.reason.as_deref(), Some("cache_expired"));
        assert_eq!(result.entries.unwrap_or_default().len(), 1);
        cleanup_storage_root(&root);
    }

    #[test]
    fn read_scan_cache_restores_icon_paths_and_size_timestamp() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("metadata-fields");
        let icon_32 = root.join("icon-cache").join("32").join("demo.png");
        let icon_large = root.join("icon-cache").join("128").join("demo.png");
        assert!(icon_32
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .is_ok());
        assert!(icon_large
            .parent()
            .map(std::fs::create_dir_all)
            .transpose()
            .is_ok());
        assert!(std::fs::write(&icon_32, b"png").is_ok());
        assert!(std::fs::write(&icon_large, b"png").is_ok());

        let mut program =
            InstalledProgram::new("DemoCacheMeta".to_string(), InstallSource::Registry);
        program.icon_cache_path_32 = Some(icon_32.to_string_lossy().to_string());
        program.icon_cache_path_large = Some(icon_large.to_string_lossy().to_string());
        program.size_last_updated_at = Some("2026-02-15T00:00:00Z".to_string());
        program.size = Some(4096);
        assert!(save_scan_cache(InstallSourceSelector::All, &[program]).is_ok());

        let result = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default();
        assert!(result.cache_hit);
        let entries = result.entries.unwrap_or_default();
        assert_eq!(entries.len(), 1);
        let cached = entries.first().cloned().unwrap_or_else(|| {
            InstalledProgram::new("invalid".to_string(), InstallSource::Unknown)
        });
        assert_eq!(
            cached.icon_cache_path_32,
            Some(icon_32.to_string_lossy().to_string())
        );
        assert_eq!(
            cached.icon_cache_path_large,
            Some(icon_large.to_string_lossy().to_string())
        );
        assert_eq!(
            cached.size_last_updated_at,
            Some("2026-02-15T00:00:00Z".to_string())
        );
        assert_eq!(cached.size, Some(4096));

        cleanup_storage_root(&root);
    }

    #[test]
    fn read_scan_cache_discards_missing_icon_files() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("missing-icon-files");
        let mut program =
            InstalledProgram::new("MissingIconCache".to_string(), InstallSource::Registry);
        program.icon_cache_path_32 =
            Some(root.join("missing-32.png").to_string_lossy().to_string());
        program.icon_cache_path_large =
            Some(root.join("missing-128.png").to_string_lossy().to_string());
        assert!(save_scan_cache(InstallSourceSelector::All, &[program]).is_ok());

        let entries = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default()
            .entries
            .unwrap_or_default();
        let cached = entries.first();
        assert!(cached
            .and_then(|item| item.icon_cache_path_32.as_ref())
            .is_none());
        assert!(cached
            .and_then(|item| item.icon_cache_path_large.as_ref())
            .is_none());

        cleanup_storage_root(&root);
    }

    #[test]
    fn read_scan_cache_detects_schema_mismatch() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("schema");

        let connection = open_scan_cache_connection().unwrap_or_else(|_| panic!("open db failed"));
        assert!(write_cache_metadata(
            &connection,
            &cache_metadata_key(META_KEY_SCHEMA_VERSION, InstallSourceSelector::All),
            "999",
        )
        .is_ok());
        assert!(write_cache_metadata(
            &connection,
            &cache_metadata_key(META_KEY_GENERATED_AT, InstallSourceSelector::All),
            &Utc::now().to_rfc3339(),
        )
        .is_ok());

        let result = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default();
        assert!(!result.cache_hit);
        assert_eq!(result.reason, Some("schema_mismatch".to_string()));

        cleanup_storage_root(&root);
    }

    #[test]
    fn force_cache_invalidation_removes_cache_file() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("invalidate");
        let program = InstalledProgram::new("Demo".to_string(), InstallSource::Registry);
        assert!(save_scan_cache(InstallSourceSelector::All, &[program]).is_ok());
        assert!(get_scan_cache_file()
            .map(|path| path.exists())
            .unwrap_or(false));

        assert!(invalidate_scan_cache().is_ok());
        assert!(!get_scan_cache_file()
            .map(|path| path.exists())
            .unwrap_or(true));

        cleanup_storage_root(&root);
    }

    #[test]
    fn read_scan_cache_is_scoped_by_source_selector() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("source-scoped");

        let all_program = InstalledProgram::new("AllOnly".to_string(), InstallSource::Store);
        let standard_program =
            InstalledProgram::new("StandardOnly".to_string(), InstallSource::Registry);
        assert!(save_scan_cache(InstallSourceSelector::All, &[all_program]).is_ok());
        assert!(save_scan_cache(InstallSourceSelector::Standard, &[standard_program]).is_ok());

        let all_result = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default();
        let standard_result =
            read_scan_cache(InstallSourceSelector::Standard, DEFAULT_CACHE_TTL_SECONDS)
                .unwrap_or_default();
        let all_entries = all_result.entries.unwrap_or_default();
        let standard_entries = standard_result.entries.unwrap_or_default();

        assert_eq!(all_entries.len(), 1);
        assert_eq!(standard_entries.len(), 1);
        assert_eq!(
            all_entries.first().map(|program| program.name.clone()),
            Some("AllOnly".to_string())
        );
        assert_eq!(
            standard_entries.first().map(|program| program.name.clone()),
            Some("StandardOnly".to_string())
        );

        cleanup_storage_root(&root);
    }

    #[test]
    fn save_all_scan_cache_removes_stale_source_partitions() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("all-replaces-source-partitions");
        let stale = InstalledProgram::new("Stale Registry".to_string(), InstallSource::Registry);
        let fresh = InstalledProgram::new("Fresh Store".to_string(), InstallSource::Store);

        assert!(save_scan_cache(InstallSourceSelector::Standard, &[stale]).is_ok());
        assert!(save_scan_cache(InstallSourceSelector::All, &[fresh]).is_ok());

        let connection = open_scan_cache_connection().expect("cache should open");
        let count: i64 = connection
            .query_row(
                &format!("SELECT COUNT(*) FROM {}", CACHE_TABLE_NAME),
                [],
                |row| row.get(0),
            )
            .expect("cache count should be readable");
        assert_eq!(count, 1);

        cleanup_storage_root(&root);
    }

    #[test]
    fn get_saved_programs_backfills_uninstall_kind_from_install_source() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("snapshot-backfill-kind");
        let snapshot_path = get_snapshot_file().unwrap_or_else(|_| PathBuf::new());

        fs::write(
            &snapshot_path,
            r#"[
                {
                    "id": "store-id",
                    "name": "Cached Store App",
                    "publisher": null,
                    "version": null,
                    "install_date": null,
                    "install_location": null,
                    "uninstall_string": null,
                    "quiet_uninstall_string": null,
                    "install_source": "Store",
                    "size": null,
                    "icon_path": null,
                    "icon_cache_path_32": null,
                    "icon_cache_path_large": null,
                    "size_last_updated_at": null,
                    "icon_data_url": null,
                    "icon_data_url_32": null,
                    "icon_data_url_48": null,
                    "estimated_size": null,
                    "display_version": null,
                    "url_info_about": null,
                    "help_link": null,
                    "install_date_source": "unknown",
                    "install_date_confidence": "unknown",
                    "icon_source": "unknown",
                    "icon_confidence": "unknown",
                    "size_source": "unknown",
                    "size_confidence": "unknown",
                    "metadata_confidence": "unknown"
                }
            ]"#,
        )
        .unwrap_or_else(|error| panic!("failed to write snapshot fixture: {error}"));

        let programs = get_saved_programs().unwrap_or_default();

        assert_eq!(programs.len(), 1);
        assert_eq!(
            programs[0].uninstall_kind,
            crate::modules::lister::models::UninstallKind::Store
        );

        cleanup_storage_root(&root);
    }

    #[test]
    fn invalidate_scan_cache_for_program_id_deletes_matching_registry_entry() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("invalidate-by-id");

        let mut target = InstalledProgram::new("Choice".to_string(), InstallSource::Registry);
        target.id =
            r"registry:HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\ChoicePro"
                .to_string();
        target.uninstall_registry_key_path = Some(
            r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\ChoicePro"
                .to_string(),
        );
        let mut keep = InstalledProgram::new("KeepApp".to_string(), InstallSource::Registry);
        keep.id = r"registry:HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\KeepApp"
            .to_string();
        assert!(save_scan_cache(InstallSourceSelector::All, &[target.clone(), keep]).is_ok());

        let deleted = invalidate_scan_cache_for_program_id(&target.id).expect("应成功按 ID 删除");
        assert_eq!(deleted, 1);

        let entries = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default()
            .entries
            .unwrap_or_default();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "KeepApp");

        cleanup_storage_root(&root);
    }

    #[test]
    fn invalidate_scan_cache_for_registry_keys_only_matches_uninstall_roots() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("invalidate-by-reg-root");

        let mut target = InstalledProgram::new("Choice".to_string(), InstallSource::Registry);
        let key_path =
            r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\ChoicePro";
        target.id = format!("registry:{key_path}");
        target.uninstall_registry_key_path = Some(key_path.to_string());
        assert!(save_scan_cache(InstallSourceSelector::All, &[target]).is_ok());

        assert!(!is_uninstall_root_registry_key(&format!(
            "{key_path}\\DisplayName"
        )));
        assert!(is_uninstall_root_registry_key(key_path));

        let deleted_value =
            invalidate_scan_cache_for_registry_keys(&[format!("{key_path}\\DisplayName")])
                .expect("值路径不应误删");
        assert_eq!(deleted_value, 0);

        let deleted_root = invalidate_scan_cache_for_registry_keys(&[key_path.to_string()])
            .expect("根键应删除对应缓存");
        assert_eq!(deleted_root, 1);

        cleanup_storage_root(&root);
    }

    #[test]
    fn update_scan_cache_entries_never_resurrects_deleted_programs() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("update-no-resurrect");

        let mut deleted = InstalledProgram::new("Deleted".to_string(), InstallSource::Registry);
        deleted.id = r"registry:HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Deleted"
            .to_string();
        let mut surviving = InstalledProgram::new("Surviving".to_string(), InstallSource::Registry);
        surviving.id =
            r"registry:HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Surviving"
                .to_string();
        assert!(save_scan_cache(
            InstallSourceSelector::All,
            &[deleted.clone(), surviving.clone()]
        )
        .is_ok());

        assert_eq!(
            invalidate_scan_cache_for_program_id(&deleted.id).expect("应删除缓存"),
            1
        );

        // 模拟后台预热带着旧快照完成：只应更新 Surviving，绝不复活 Deleted。
        surviving.size = Some(12_345);
        let updated = update_scan_cache_entries(
            InstallSourceSelector::All,
            &[deleted, surviving],
        )
        .expect("增量更新应成功");
        assert_eq!(updated, 1);

        let entries = read_scan_cache(InstallSourceSelector::All, DEFAULT_CACHE_TTL_SECONDS)
            .unwrap_or_default()
            .entries
            .unwrap_or_default();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Surviving");
        assert_eq!(entries[0].size, Some(12_345));

        cleanup_storage_root(&root);
    }

    #[test]
    fn cache_paths_are_under_storage_root() {
        let _guard = super::TEST_STORAGE_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = with_storage_root("paths");

        let storage_root = get_storage_root_dir().unwrap_or_else(|_| PathBuf::new());
        let icon_cache_dir = get_icon_cache_dir().unwrap_or_else(|_| PathBuf::new());
        let scan_db_path = get_scan_cache_database_path().unwrap_or_else(|_| PathBuf::new());

        assert!(storage_root.starts_with(&root));
        assert!(icon_cache_dir.starts_with(&root));
        assert!(scan_db_path.starts_with(&root));
        assert!(icon_cache_dir.exists());
        assert_eq!(
            scan_db_path.file_name().and_then(|name| name.to_str()),
            Some(SCAN_CACHE_DB_FILE_NAME)
        );

        cleanup_storage_root(&root);
    }
}
