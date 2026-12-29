pub mod bootstrap;
pub mod commands;
pub mod elevation;
pub mod single_instance;
pub mod state;
mod window_state;

use commands::*;

use std::path::PathBuf;

use tauri::Manager;
use warp::Filter;

#[derive(Debug, serde::Deserialize)]
struct IconFileQuery {
    path: String,
}

#[derive(Debug, Default, serde::Deserialize)]
struct ProgramListApiQuery {
    source: Option<String>,
    search: Option<String>,
    refresh: Option<bool>,
}

// 启动 HTTP API 服务器（用于开发模式）
fn start_api_server() {
    use rust_yu_lib::modules::lister;

    // 获取程序列表的 API 路由
    let programs_route = warp::path!("api" / "programs")
        .and(warp::get())
        .and(warp::query::<ProgramListApiQuery>())
        .map(move |query_params: ProgramListApiQuery| {
            let source = query_params
                .source
                .as_deref()
                .and_then(lister::models::InstallSourceSelector::parse)
                .unwrap_or(lister::models::InstallSourceSelector::All);
            // 调用缓存版本接口，避免每次请求都重复做图标/大小计算
            let query = lister::models::ListProgramsQuery {
                source,
                search: query_params.search.clone(),
                refresh: query_params.refresh.unwrap_or(false),
                cache_ttl_seconds: lister::storage::DEFAULT_CACHE_TTL_SECONDS,
            };
            let result = lister::list_programs_with_cache(query);

            // 转换为 API 响应格式
            let response: Vec<serde_json::Value> = match result {
                Ok(program_response) => program_response
                    .programs
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "id": p.id,
                            "name": p.name,
                            "publisher": p.publisher,
                            "version": p.version,
                            "install_location": p.install_location,
                            "is_broken_installation": p.is_broken_installation,
                            "install_date": p.install_date,
                            "last_used": p.last_used,
                            "uninstall_string": p.uninstall_string,
                            "install_source": p.install_source.to_string(),
                            "size": p.size,
                            "icon_path": p.icon_path,
                            "icon_cache_path_32": p.icon_cache_path_32,
                            "icon_cache_path_large": p.icon_cache_path_large,
                            "size_last_updated_at": p.size_last_updated_at,
                            "icon_data_url": p.icon_data_url,
                            "icon_data_url_32": p.icon_data_url_32,
                            "icon_data_url_48": p.icon_data_url_48,
                            "estimated_size": p.estimated_size,
                            "install_date_source": p.install_date_source,
                            "install_date_confidence": p.install_date_confidence,
                            "icon_source": p.icon_source,
                            "icon_confidence": p.icon_confidence,
                            "size_source": p.size_source,
                            "size_confidence": p.size_confidence,
                            "metadata_confidence": p.metadata_confidence,
                        })
                    })
                    .collect(),
                Err(e) => {
                    tracing::error!("Failed to list programs: {}", e);
                    vec![serde_json::json!({ "error": e.to_string() })]
                }
            };

            warp::reply::json(&response)
        });

    // 读取图标缓存文件（仅允许 icon-cache 目录）
    let icon_route = warp::path!("api" / "icon")
        .and(warp::get())
        .and(warp::query::<IconFileQuery>())
        .and_then(|query: IconFileQuery| async move {
            let icon_root = match lister::storage::get_icon_cache_dir() {
                Ok(path) => path,
                Err(error) => {
                    tracing::warn!("icon route: get icon cache dir failed: {}", error);
                    return Err(warp::reject::not_found());
                }
            };

            let requested_path = PathBuf::from(query.path);
            let canonical_root = match std::fs::canonicalize(&icon_root) {
                Ok(path) => path,
                Err(_) => return Err(warp::reject::not_found()),
            };
            let canonical_requested = match std::fs::canonicalize(&requested_path) {
                Ok(path) => path,
                Err(_) => return Err(warp::reject::not_found()),
            };

            if !canonical_requested.starts_with(&canonical_root) {
                tracing::warn!(
                    "icon route: rejected path outside icon cache: {}",
                    canonical_requested.to_string_lossy()
                );
                return Err(warp::reject::not_found());
            }

            match tokio::fs::read(&canonical_requested).await {
                Ok(bytes) => {
                    let response = warp::http::Response::builder()
                        .header("content-type", "image/png")
                        .body(bytes);
                    match response {
                        Ok(ok) => Ok(ok),
                        Err(_) => Err(warp::reject::not_found()),
                    }
                }
                Err(_) => Err(warp::reject::not_found()),
            }
        });

    // 仅开发调试使用：允许本地前端页面跨域读取程序列表
    let cors = warp::cors()
        .allow_any_origin()
        .allow_methods(vec!["GET"])
        .allow_headers(vec!["content-type"]);

    let routes = programs_route.or(icon_route).with(cors);

    // 在后台线程启动服务器
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            warp::serve(routes).run(([127, 0, 0, 1], 8080)).await;
        });
    });

    tracing::info!("HTTP API 服务器已启动: http://localhost:8080");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 桌面端统一写按天滚动文件日志，避免 release 无控制台时丢失全部诊断信息。
    let log_dir = rust_yu_lib::modules::common::logging::init_desktop_logging(true);
    let is_admin = rust_yu_lib::utils::ensure_running_as_administrator().is_ok();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        arch = std::env::consts::ARCH,
        is_admin = is_admin,
        log_dir = %log_dir.display(),
        "Rust Yu Tauri 进程启动"
    );

    // 启动 HTTP API 服务器（用于开发模式）
    // 也可以通过环境变量 RUST_YU_API_PORT 来指定端口
    if std::env::var("RUST_YU_ENABLE_API").is_ok() {
        start_api_server();
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // 官方插件负责窗口位置/尺寸持久化；自写插件只补“退出时是否最小化”这一位，
        // 两者职责不重叠，必须同时注册，否则窗口状态一个都不会恢复。
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(window_state::plugin())
        .manage(state::UninstallCoordinator::new())
        .manage(DeveloperFixtureInstaller::default())
        .setup(|app| {
            tracing::info!("Rust Yu Tauri 应用启动");
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_cleanup_policy_profiles,
            plan_program_hibernation,
            apply_program_hibernation,
            wake_program_hibernation,
            create_inventory_baseline,
            compare_inventory_baseline,
            plan_backup,
            list_backup_sessions,
            get_backup_session,
            restore_backup_session,
            delete_backup_session,
            plan_install_monitor,
            start_install_monitor,
            complete_install_monitor,
            cancel_install_monitor,
            delete_install_monitor,
            expire_install_monitor_sessions,
            record_install_monitor_process,
            list_install_monitor_sessions,
            get_install_monitor_session,
            get_install_monitor_traces,
            export_install_monitor,
            get_force_uninstall_startup_target,
            get_force_uninstall_context_menu,
            set_force_uninstall_context_menu,
            get_shortcut_uninstall_startup_target,
            get_shortcut_uninstall_context_menu,
            set_shortcut_uninstall_context_menu,
            resolve_shortcut_uninstall_target,
            capture_hunter_target,
            scan_browser_data,
            clean_browser_data,
            get_program_health,
            list_programs,
            get_program_registry_values,
            warmup_program_metadata,
            open_program_install_location,
            search_programs,
            scan_traces,
            clean_traces,
            list_cleaner_entries,
            scan_cleaner_entries,
            clean_cleaner_entries,
            plan_file_shred,
            execute_file_shred,
            plan_force_uninstall,
            clean_force_uninstall,
            search_force_uninstall_candidates,
            plan_uninstall,
            execute_uninstall,
            clean_uninstall_residues,
            finish_uninstall,
            cancel_uninstall,
            dismiss_uninstall,
            get_uninstall_job,
            log_frontend_event,
            get_log_directory,
            get_reports,
            get_report,
            export_report,
            export_evidence_bundle,
            delete_report,
            list_startup_items,
            get_startup_item,
            list_startup_sources,
            plan_startup_action,
            apply_startup_action,
            rollback_startup_action,
            plan_add_startup_item,
            add_startup_item,
            list_developer_fixtures,
            install_developer_fixtures,
            check_for_updates,
            download_update,
            apply_update_and_restart,
        ])
        .run(tauri::generate_context!())
        .expect("启动 Tauri 应用时出错");
}
