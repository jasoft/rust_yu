use rust_yu_lib::application::uninstall::{
    clean_uninstall_residues_with_progress as run_clean_uninstall_residues,
    execute_uninstall_with_progress as run_execute_uninstall, plan_uninstall as run_plan_uninstall,
    CleanupSelection, ProductionUninstallPort, UninstallEvent, UninstallJob, UninstallPhase,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use super::{require_administrator, CommandError};
use crate::state::UninstallCoordinator;

pub const UNINSTALL_JOB_PROGRESS_EVENT: &str = "uninstall-job-progress";

#[derive(Debug, Clone, Deserialize)]
pub struct PlanUninstallRequest {
    pub program_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExecuteUninstallRequest {
    pub job_id: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CleanUninstallResiduesRequest {
    pub job_id: String,
    pub selection: CleanupSelection,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FinishUninstallRequest {
    pub job_id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CancelUninstallRequest {
    pub job_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UninstallJobResponse {
    pub job: UninstallJob,
}

fn default_timeout() -> u64 {
    120
}

#[tauri::command]
pub async fn plan_uninstall(
    app: AppHandle,
    coordinator: State<'_, UninstallCoordinator>,
    request: PlanUninstallRequest,
) -> Result<UninstallJobResponse, CommandError> {
    tracing::info!(program_id = %request.program_id, "收到卸载计划请求");
    require_administrator()?;
    coordinator.begin_plan().map_err(|error| {
        tracing::warn!(program_id = %request.program_id, error = %error, "拒绝开启卸载计划");
        CommandError::from(error)
    })?;
    let port = ProductionUninstallPort::default();
    let result = run_plan_uninstall(&port, &request.program_id).await;
    let job = match result {
        Ok(job) => job,
        Err(error) => {
            tracing::warn!(program_id = %request.program_id, error = %error, "生成卸载计划失败");
            let _ = coordinator.abort_plan();
            return Err(CommandError::from(error));
        }
    };
    coordinator
        .commit_plan(job.clone())
        .map_err(CommandError::from)?;
    tracing::info!(
        job_id = %job.snapshot.job_id.0,
        program = %job.snapshot.program.name,
        route = %job.snapshot.route,
        "卸载计划已提交"
    );
    emit_job_events(&app, &job);
    Ok(UninstallJobResponse { job })
}

#[tauri::command]
pub async fn execute_uninstall(
    app: AppHandle,
    coordinator: State<'_, UninstallCoordinator>,
    request: ExecuteUninstallRequest,
) -> Result<UninstallJobResponse, CommandError> {
    tracing::info!(
        job_id = %request.job_id,
        timeout_secs = request.timeout_secs,
        "开始执行卸载与残留扫描"
    );
    require_administrator()?;
    let mut job = coordinator
        .begin_operation(&request.job_id, UninstallPhase::Planned)
        .map_err(|error| {
            tracing::warn!(job_id = %request.job_id, error = %error, "无法开始执行卸载");
            CommandError::from(error)
        })?;
    let cancellation = coordinator
        .cancellation_token(&request.job_id)
        .map_err(CommandError::from)?;
    let port = ProductionUninstallPort::with_cancellation(cancellation);
    let result = run_execute_uninstall(&port, &mut job, request.timeout_secs, |event| {
        tracing::info!(
            job_id = %event.job_id.0,
            sequence = event.sequence,
            phase = ?event.phase,
            payload = ?event.payload,
            "卸载任务阶段事件"
        );
        emit_job_event(&app, event);
    })
    .await;
    coordinator
        .commit_operation(job.clone())
        .map_err(CommandError::from)?;
    if let Err(error) = &result {
        tracing::error!(
            job_id = %request.job_id,
            phase = ?job.phase,
            error = %error,
            "执行卸载或扫描残留失败"
        );
    } else {
        tracing::info!(
            job_id = %request.job_id,
            phase = ?job.phase,
            traces_found = job.residue_review.traces.len(),
            "执行卸载与残留扫描结束"
        );
    }
    finalize_job_result(result, &job)?;
    Ok(UninstallJobResponse { job })
}

#[tauri::command]
pub async fn clean_uninstall_residues(
    app: AppHandle,
    coordinator: State<'_, UninstallCoordinator>,
    request: CleanUninstallResiduesRequest,
) -> Result<UninstallJobResponse, CommandError> {
    tracing::info!(
        job_id = %request.job_id,
        selected_count = request.selection.trace_ids.len(),
        confirm = request.selection.confirm,
        "开始清理已确认残留"
    );
    require_administrator()?;
    let mut job = coordinator
        .begin_operation(&request.job_id, UninstallPhase::AwaitingCleanupConfirmation)
        .map_err(|error| {
            tracing::warn!(job_id = %request.job_id, error = %error, "拒绝清理残留请求");
            CommandError::from(error)
        })?;
    let port = ProductionUninstallPort::default();
    let result = run_clean_uninstall_residues(&port, &mut job, request.selection, |event| {
        tracing::info!(
            job_id = %event.job_id.0,
            sequence = event.sequence,
            phase = ?event.phase,
            payload = ?event.payload,
            "残留清理阶段事件"
        );
        emit_job_event(&app, event);
    })
    .await;
    coordinator
        .commit_operation(job.clone())
        .map_err(CommandError::from)?;
    if let Err(error) = &result {
        tracing::error!(
            job_id = %request.job_id,
            phase = ?job.phase,
            error = %error,
            "残留清理命令失败"
        );
    } else {
        tracing::info!(
            job_id = %request.job_id,
            phase = ?job.phase,
            remaining_traces = job.residue_review.traces.len(),
            outcome = ?job.outcome,
            "残留清理阶段结束"
        );
    }
    finalize_job_result(result, &job)?;
    Ok(UninstallJobResponse { job })
}

#[tauri::command]
pub async fn finish_uninstall(
    app: AppHandle,
    coordinator: State<'_, UninstallCoordinator>,
    request: FinishUninstallRequest,
) -> Result<UninstallJobResponse, CommandError> {
    tracing::info!(job_id = %request.job_id, "用户选择跳过清理并完成卸载");
    require_administrator()?;
    let mut job = coordinator
        .begin_operation(&request.job_id, UninstallPhase::AwaitingCleanupConfirmation)
        .map_err(|error| {
            tracing::warn!(job_id = %request.job_id, error = %error, "拒绝完成卸载请求");
            CommandError::from(error)
        })?;
    let port = ProductionUninstallPort::default();
    let result = run_clean_uninstall_residues(
        &port,
        &mut job,
        CleanupSelection {
            trace_ids: Vec::new(),
            confirm: true,
        },
        |event| {
            emit_job_event(&app, event);
        },
    )
    .await;
    coordinator
        .commit_operation(job.clone())
        .map_err(CommandError::from)?;
    finalize_job_result(result, &job)?;
    Ok(UninstallJobResponse { job })
}

#[tauri::command]
pub fn get_uninstall_job(
    coordinator: State<'_, UninstallCoordinator>,
    job_id: String,
) -> Result<UninstallJobResponse, CommandError> {
    let job = coordinator.snapshot(&job_id).map_err(CommandError::from)?;
    Ok(UninstallJobResponse { job })
}

fn emit_job_events(app: &AppHandle, job: &UninstallJob) {
    for event in &job.events {
        emit_job_event(app, event);
    }
}

#[tauri::command]
pub fn cancel_uninstall(
    coordinator: State<'_, UninstallCoordinator>,
    request: CancelUninstallRequest,
) -> Result<(), CommandError> {
    tracing::info!(job_id = %request.job_id, "请求取消正在运行的卸载扫描");
    coordinator
        .request_cancellation(&request.job_id)
        .map_err(|error| {
            tracing::warn!(job_id = %request.job_id, error = %error, "取消卸载请求未生效");
            CommandError::from(error)
        })
}

#[tauri::command]
pub fn dismiss_uninstall(
    coordinator: State<'_, UninstallCoordinator>,
    request: CancelUninstallRequest,
) -> Result<(), CommandError> {
    tracing::info!(job_id = %request.job_id, "关闭卸载向导并释放卸载任务");
    let dismissed = coordinator
        .dismiss_job(&request.job_id)
        .map_err(|error| {
            tracing::warn!(job_id = %request.job_id, error = %error, "释放卸载任务失败");
            CommandError::from(error)
        })?;
    if let Some(job) = dismissed {
        if let Err(error) = rust_yu_lib::reporter::history::save_job_report(&job) {
            tracing::warn!(
                job_id = %job.snapshot.job_id.0,
                error = %error,
                "保存已退出卸载任务的报告失败"
            );
        }
    }
    Ok(())
}

fn emit_job_event(app: &AppHandle, event: &UninstallEvent) {
    let _ = app.emit(UNINSTALL_JOB_PROGRESS_EVENT, event);
}

fn finalize_job_result<T>(
    result: Result<T, rust_yu_lib::application::uninstall::UninstallError>,
    job: &UninstallJob,
) -> Result<(), CommandError> {
    let operation_result = result.map_err(CommandError::from);
    let report_result = if job.phase.is_terminal() {
        rust_yu_lib::reporter::history::save_job_report(job)
            .map(|_| ())
            .map_err(|error| CommandError::new(format!("卸载报告保存失败: {error}")))
    } else {
        Ok(())
    };
    match (operation_result, report_result) {
        (Ok(_), Ok(())) => Ok(()),
        (Ok(_), Err(report_error)) => Err(report_error),
        (Err(operation_error), Ok(())) => Err(operation_error),
        (Err(operation_error), Err(report_error)) => Err(CommandError::new(format!(
            "{}；{}",
            operation_error.message, report_error.message
        ))),
    }
}
