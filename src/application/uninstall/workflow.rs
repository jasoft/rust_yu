use super::error::{UninstallError, UninstallErrorCode};
use super::fingerprint::fingerprint_program;
use super::models::{
    CleanupSelection, ResidueReview, UninstallEvent, UninstallEventPayload, UninstallJob,
    UninstallOutcome, UninstallPhase, UninstallPlan,
};
use super::ports::UninstallPort;
use super::state::UninstallStateMachine;
use crate::modules::lister::models::UninstallKind;
use crate::modules::scanner::models::Trace;

pub async fn plan_uninstall<P: UninstallPort>(
    port: &P,
    program_id: &str,
) -> Result<UninstallJob, UninstallError> {
    let program = port.resolve_program_by_id(program_id).await?;
    let fingerprint = fingerprint_program(&program);
    // 失效安装不允许进入标准卸载流程：否则用户确认后流程必然在“运行卸载器”
    // 阶段失败，表现为卸载走不下去。两类信号都拦截：
    // 1) Legacy 路由没有任何可用卸载命令（注册表只剩条目）；
    // 2) 分析器判定安装记录失效——安装目录、卸载程序、显示图标全部不存在，
    //    此时即使 UninstallString 还在，它指向的卸载器也已无法运行。
    // MSI/Store 路由总能构造出 msiexec/powershell 命令，因此只需拦截 Legacy。
    let missing_uninstall_command = program.uninstall_kind == UninstallKind::Legacy
        && program
            .preferred_uninstall_string()
            .map(str::trim)
            .unwrap_or_default()
            .is_empty();
    if missing_uninstall_command || program.is_broken_installation {
        return Err(UninstallError::new(
            UninstallErrorCode::UninstallerMissing,
            format!(
                "{} 的安装记录已失效，无法执行标准卸载；可改用“强制卸载”按安装目录清理残留",
                program.name
            ),
        ));
    }
    port.save_snapshot(&program).await?;

    let plan = UninstallPlan {
        job_id: super::models::UninstallJobId::new(),
        route: crate::modules::uninstall::route_name(program.uninstall_kind).to_string(),
        confirmation_message: format!(
            "确认卸载 {}？卸载器结束后将继续核验和扫描残留。",
            program.name
        ),
        fingerprint,
        program,
    };
    let mut job = UninstallJob::from_plan(plan);
    UninstallStateMachine::new(&mut job)
        .transition(UninstallPhase::Planned, UninstallEventPayload::Planned)?;
    Ok(job)
}

pub async fn execute_uninstall<P: UninstallPort>(
    port: &P,
    job: &mut UninstallJob,
    timeout_secs: u64,
) -> Result<ResidueReview, UninstallError> {
    execute_uninstall_with_progress(port, job, timeout_secs, |_| {}).await
}

/// 判断残留项是否应在复核页默认勾选。
/// 仅默认选择明确关联的高置信度项；服务/计划任务尚不支持配置级备份恢复
/// （cleaner 会安全拒删），因此即使高置信度也不默认勾选。
fn is_default_selected_trace(trace: &Trace) -> bool {
    !trace.is_critical
        && trace.confidence == crate::modules::scanner::models::Confidence::High
        && !matches!(
            trace.trace_type,
            crate::modules::scanner::models::TraceType::Service
                | crate::modules::scanner::models::TraceType::ScheduledTask
        )
}

fn select_default_trace_ids(traces: &[Trace]) -> Vec<String> {
    traces
        .iter()
        .filter(|trace| is_default_selected_trace(trace))
        .map(|trace| trace.id.clone())
        .collect()
}

pub async fn execute_uninstall_with_progress<P, F>(
    port: &P,
    job: &mut UninstallJob,
    timeout_secs: u64,
    mut on_event: F,
) -> Result<ResidueReview, UninstallError>
where
    P: UninstallPort,
    F: FnMut(&UninstallEvent),
{
    require_phase(job, UninstallPhase::Planned)?;

    let current = match port.resolve_program_by_id(&job.snapshot.program.id).await {
        Ok(program) => program,
        Err(error) => return fail_job_with_progress(job, error, &mut on_event),
    };
    if fingerprint_program(&current) != job.snapshot.fingerprint {
        return fail_job_with_progress(
            job,
            UninstallError::new(
                UninstallErrorCode::TargetChanged,
                "目标程序信息已变化，请重新生成卸载计划",
            ),
            &mut on_event,
        );
    }

    if let Err(error) = port.ensure_administrator().await {
        return fail_job_with_progress(job, error, &mut on_event);
    }
    if let Err(error) = port.save_snapshot(&job.snapshot.program).await {
        return fail_job_with_progress(job, error, &mut on_event);
    }
    transition_with_progress(
        job,
        UninstallPhase::RunningUninstaller,
        UninstallEventPayload::UninstallerStarted {
            command_summary: "已交由受控卸载器执行".to_string(),
        },
        &mut on_event,
    )?;

    let execution = match port
        .run_uninstaller(&job.snapshot.program, timeout_secs)
        .await
    {
        Ok(result) => result,
        Err(error) => return fail_job_with_progress(job, error, &mut on_event),
    };
    if execution.user_cancelled {
        return cancel_job_with_progress(
            job,
            UninstallError::new(UninstallErrorCode::UninstallerCancelled, "用户取消了卸载"),
            &mut on_event,
        );
    }
    if !execution.successful {
        return fail_job_with_progress(
            job,
            UninstallError::new(UninstallErrorCode::UninstallerFailed, "卸载器返回失败状态"),
            &mut on_event,
        );
    }
    transition_with_progress(
        job,
        UninstallPhase::VerifyingRemoval,
        UninstallEventPayload::UninstallerCompleted {
            exit_code: execution.exit_code,
            reboot_required: execution.reboot_required,
        },
        &mut on_event,
    )?;

    let verification = match port
        .verify_removal(&job.snapshot.program, timeout_secs)
        .await
    {
        Ok(result) => result,
        Err(error) => return fail_job_with_progress(job, error, &mut on_event),
    };
    if !verification.removed {
        return fail_job_with_progress(
            job,
            UninstallError::new(
                UninstallErrorCode::RemovalNotConfirmed,
                "卸载命令已结束，但程序仍未确认移除",
            ),
            &mut on_event,
        );
    }
    transition_with_progress(
        job,
        UninstallPhase::ScanningResidues,
        UninstallEventPayload::RemovalVerified { removed: true },
        &mut on_event,
    )?;

    let traces = match port.scan_residues(&job.snapshot.program).await {
        Ok(traces) => traces
            .into_iter()
            .filter(|trace| trace.exists)
            .collect::<Vec<_>>(),
        Err(error) if error.code == UninstallErrorCode::UninstallerCancelled => {
            return cancel_job_with_progress(job, error, &mut on_event);
        }
        Err(error) => return fail_job_with_progress(job, error, &mut on_event),
    };
    let default_selected_ids = select_default_trace_ids(&traces);
    job.snapshot.traces = traces.clone();
    job.residue_review = ResidueReview {
        traces,
        default_selected_ids,
    };
    if job.residue_review.traces.is_empty() {
        transition_with_progress(
            job,
            UninstallPhase::Completed,
            UninstallEventPayload::ResiduesScanned { count: 0 },
            &mut on_event,
        )?;
        job.outcome = Some(UninstallOutcome {
            success: true,
            message: "卸载完成，未发现残留".to_string(),
            exit_code: execution.exit_code,
            reboot_required: execution.reboot_required,
            ..UninstallOutcome::default()
        });
    } else {
        transition_with_progress(
            job,
            UninstallPhase::AwaitingCleanupConfirmation,
            UninstallEventPayload::ResiduesScanned {
                count: job.residue_review.traces.len(),
            },
            &mut on_event,
        )?;
    }

    Ok(job.residue_review.clone())
}

pub async fn clean_uninstall_residues<P: UninstallPort>(
    port: &P,
    job: &mut UninstallJob,
    selection: CleanupSelection,
) -> Result<UninstallOutcome, UninstallError> {
    clean_uninstall_residues_with_progress(port, job, selection, |_| {}).await
}

pub async fn clean_uninstall_residues_with_progress<P, F>(
    port: &P,
    job: &mut UninstallJob,
    selection: CleanupSelection,
    mut on_event: F,
) -> Result<UninstallOutcome, UninstallError>
where
    P: UninstallPort,
    F: FnMut(&UninstallEvent),
{
    require_phase(job, UninstallPhase::AwaitingCleanupConfirmation)?;
    if !selection.confirm {
        return Err(UninstallError::new(
            UninstallErrorCode::ConfirmationRequired,
            "清理残留必须明确确认",
        ));
    }

    let requested = selection.trace_ids;
    let mut selected = Vec::with_capacity(requested.len());
    for trace_id in &requested {
        let trace = job
            .snapshot
            .traces
            .iter()
            .find(|candidate| candidate.id == *trace_id)
            .ok_or_else(|| {
                UninstallError::new(
                    UninstallErrorCode::TraceNotInPlan,
                    "清理目标不属于当前卸载计划",
                )
            })?;
        if selected.iter().any(|item: &Trace| item.id == trace.id) {
            return Err(UninstallError::new(
                UninstallErrorCode::TraceNotInPlan,
                "清理目标包含重复的 trace id",
            ));
        }
        selected.push(trace.clone());
    }

    if selected.is_empty() {
        let total_cleaned = job
            .cleanup_results
            .iter()
            .filter(|item| item.success)
            .count();
        let total_bytes_freed: u64 = job
            .cleanup_results
            .iter()
            .filter(|item| item.success)
            .map(|item| item.bytes_freed)
            .sum();
        let total_found = total_cleaned + job.snapshot.traces.len();
        let message = if total_cleaned > 0 {
            format!("卸载完成，已清理 {total_cleaned} 项残留并跳过剩余项")
        } else {
            "卸载完成，已跳过残留清理".to_string()
        };
        transition_with_progress(
            job,
            UninstallPhase::Completed,
            UninstallEventPayload::Finished {
                success: true,
                message: message.clone(),
            },
            &mut on_event,
        )?;
        let outcome = UninstallOutcome {
            success: true,
            message,
            traces_found: total_found,
            traces_cleaned: total_cleaned,
            bytes_freed: total_bytes_freed,
            ..UninstallOutcome::default()
        };
        job.outcome = Some(outcome.clone());
        return Ok(outcome);
    }

    job.snapshot.selected_trace_ids = requested;
    transition_with_progress(
        job,
        UninstallPhase::CleaningResidues,
        UninstallEventPayload::CleanupStarted {
            count: selected.len(),
        },
        &mut on_event,
    )?;
    let cleaned = match port.clean_traces(&selected).await {
        Ok(results) => results,
        Err(error) => return fail_job_with_progress(job, error, &mut on_event),
    };
    // 清理结果必须累计而不是覆盖：部分失败后用户会重试，历史报告要保留
    // 每一次尝试的真实结果，否则重试一次就把之前的失败记录抹掉了。
    job.cleanup_results.extend(
        selected
            .iter()
            .zip(cleaned.iter())
            .map(
                |(trace, result)| crate::modules::cleaner::models::CleanResult {
                    trace_id: trace.id.clone(),
                    path: trace.path.clone(),
                    success: result.success,
                    error: result.error.clone(),
                    bytes_freed: result.bytes_freed,
                    backup_id: result.backup_id.clone(),
                },
            ),
    );
    if let Err(error) = port.invalidate_cache(&job.snapshot.program.id).await {
        return fail_job_with_progress(job, error, &mut on_event);
    }
    let success_count = cleaned.iter().filter(|item| item.success).count();
    let failed_count = cleaned.len().saturating_sub(success_count);
    let bytes_freed = cleaned
        .iter()
        .filter(|item| item.success)
        .map(|item| item.bytes_freed)
        .sum();
    // 部分失败绝不能落到终态 Failed：终点状态会让状态机拒绝重试、跳过和
    // 取消，用户被永久卡在复核页（实测 Clack Clack 的两项 MuiCache 残留）。
    // 正确处理是退回「等待清理确认」，只把没清掉的项目留在列表里，
    // 用户既可以再次尝试，也可以显式跳过清理完成卸载。
    let failed_traces = selected
        .iter()
        .zip(cleaned.iter())
        .filter(|(_, result)| !result.success)
        .map(|(trace, result)| (trace.clone(), result.error.clone()))
        .collect::<Vec<_>>();

    let succeeded_ids = selected
        .iter()
        .zip(cleaned.iter())
        .filter(|(_, result)| result.success)
        .map(|(trace, _)| trace.id.clone())
        .collect::<std::collections::HashSet<_>>();

    if failed_traces.is_empty() {
        let total_cleaned = job
            .cleanup_results
            .iter()
            .filter(|item| item.success)
            .count();
        let total_bytes_freed: u64 = job
            .cleanup_results
            .iter()
            .filter(|item| item.success)
            .map(|item| item.bytes_freed)
            .sum();
        let remaining_unselected = job
            .snapshot
            .traces
            .iter()
            .filter(|trace| !succeeded_ids.contains(&trace.id))
            .count();
        let total_found = total_cleaned + remaining_unselected;
        let outcome = UninstallOutcome {
            success: true,
            message: format!("卸载完成，已清理 {total_cleaned} 项残留"),
            traces_found: total_found,
            traces_cleaned: total_cleaned,
            bytes_freed: total_bytes_freed,
            ..UninstallOutcome::default()
        };
        transition_with_progress(
            job,
            UninstallPhase::Completed,
            UninstallEventPayload::CleanupCompleted {
                success_count,
                failed_count,
            },
            &mut on_event,
        )?;
        job.outcome = Some(outcome.clone());
        return Ok(outcome);
    }

    // 失败原因逐条写日志：截图与报告只展示汇总，排查必须能拿到完整原因。
    for (trace, reason) in &failed_traces {
        tracing::warn!(
            job_id = %job.snapshot.job_id.0,
            trace_id = %trace.id,
            trace_type = %trace.trace_type,
            path = %trace.path,
            reason = reason.as_deref().unwrap_or("未提供原因"),
            "残留清理失败项"
        );
    }
    let first_reason = failed_traces
        .first()
        .and_then(|(_, reason)| reason.clone())
        .unwrap_or_else(|| "原因未记录".to_string());
    let mut message = format!(
        "已清理 {success_count} 项残留，{failed_count} 项未能清理：{first_reason}；可重试或跳过清理完成卸载"
    );
    if failed_count > 1 {
        message.push_str(&format!("（共 {failed_count} 项失败，完整原因见日志）"));
    }
    // 只移除已成功清理的项：失败项与本轮未勾选的剩余项都要保留，避免误丢未处理候选。
    job.snapshot
        .traces
        .retain(|trace| !succeeded_ids.contains(&trace.id));
    job.residue_review.traces = job.snapshot.traces.clone();
    job.residue_review.default_selected_ids = select_default_trace_ids(&job.snapshot.traces);
    job.snapshot.selected_trace_ids.clear();
    let outcome = UninstallOutcome {
        success: false,
        message,
        traces_found: job.snapshot.traces.len(),
        traces_cleaned: success_count,
        bytes_freed,
        ..UninstallOutcome::default()
    };
    transition_with_progress(
        job,
        UninstallPhase::AwaitingCleanupConfirmation,
        UninstallEventPayload::CleanupCompleted {
            success_count,
            failed_count,
        },
        &mut on_event,
    )?;
    job.outcome = Some(outcome.clone());
    Ok(outcome)
}

fn require_phase(job: &UninstallJob, expected: UninstallPhase) -> Result<(), UninstallError> {
    if job.phase != expected {
        return Err(UninstallError::invalid_state(format!(
            "当前卸载阶段为 {:?}，需要 {:?}",
            job.phase, expected
        )));
    }
    Ok(())
}

fn transition(
    job: &mut UninstallJob,
    phase: UninstallPhase,
    payload: UninstallEventPayload,
) -> Result<(), UninstallError> {
    UninstallStateMachine::new(job)
        .transition(phase, payload)
        .map(|_| ())
}

fn transition_with_progress<F>(
    job: &mut UninstallJob,
    phase: UninstallPhase,
    payload: UninstallEventPayload,
    on_event: &mut F,
) -> Result<(), UninstallError>
where
    F: FnMut(&UninstallEvent),
{
    transition(job, phase, payload)?;
    if let Some(event) = job.events.last() {
        on_event(event);
    }
    Ok(())
}

fn fail_job_with_progress<T, F>(
    job: &mut UninstallJob,
    error: UninstallError,
    on_event: &mut F,
) -> Result<T, UninstallError>
where
    F: FnMut(&UninstallEvent),
{
    if !job.phase.is_terminal() {
        if transition(
            job,
            UninstallPhase::Failed,
            UninstallEventPayload::Finished {
                success: false,
                message: error.message.clone(),
            },
        )
        .is_ok()
        {
            if let Some(event) = job.events.last() {
                on_event(event);
            }
        }
    }
    Err(error)
}

fn cancel_job_with_progress<T, F>(
    job: &mut UninstallJob,
    error: UninstallError,
    on_event: &mut F,
) -> Result<T, UninstallError>
where
    F: FnMut(&UninstallEvent),
{
    if !job.phase.is_terminal()
        && transition(
            job,
            UninstallPhase::Cancelled,
            UninstallEventPayload::Finished {
                success: false,
                message: error.message.clone(),
            },
        )
        .is_ok()
    {
        if let Some(event) = job.events.last() {
            on_event(event);
        }
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::{
        clean_uninstall_residues, execute_uninstall, execute_uninstall_with_progress,
        plan_uninstall,
    };
    use crate::application::uninstall::error::{UninstallError, UninstallErrorCode};
    use crate::application::uninstall::models::{CleanupSelection, UninstallJob};
    use crate::application::uninstall::ports::{
        CleanedTrace, RemovalVerification, UninstallPort, UninstallerExecution,
    };
    use crate::modules::lister::models::{InstallSource, InstalledProgram};
    use crate::modules::scanner::models::{Confidence, Trace, TraceType};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakePort {
        calls: Arc<Mutex<Vec<&'static str>>>,
        program: InstalledProgram,
        traces: Vec<Trace>,
        fail_scan: bool,
        cancel_scan: bool,
    }

    impl FakePort {
        fn new() -> Self {
            let mut program = InstalledProgram::new("Demo".to_string(), InstallSource::Registry);
            program.id = "demo-id".to_string();
            program.uninstall_string = Some("demo-uninstall /S".to_string());
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                program,
                traces: vec![Trace::new(
                    "Demo".to_string(),
                    TraceType::File,
                    r"C:\Demo.leftover".to_string(),
                )
                .with_confidence(Confidence::High)],
                fail_scan: false,
                cancel_scan: false,
            }
        }

        fn record(&self, name: &'static str) {
            self.calls
                .lock()
                .expect("test mutex should not be poisoned")
                .push(name);
        }
    }

    #[async_trait]
    impl UninstallPort for FakePort {
        async fn resolve_program_by_id(
            &self,
            _program_id: &str,
        ) -> Result<InstalledProgram, UninstallError> {
            self.record("resolve");
            Ok(self.program.clone())
        }

        async fn save_snapshot(&self, _program: &InstalledProgram) -> Result<(), UninstallError> {
            self.record("snapshot");
            Ok(())
        }

        async fn ensure_administrator(&self) -> Result<(), UninstallError> {
            self.record("precheck");
            Ok(())
        }

        async fn run_uninstaller(
            &self,
            _program: &InstalledProgram,
            _timeout_secs: u64,
        ) -> Result<UninstallerExecution, UninstallError> {
            self.record("run");
            Ok(UninstallerExecution {
                successful: true,
                exit_code: Some(0),
                reboot_required: false,
                user_cancelled: false,
                used_job_object: true,
            })
        }

        async fn verify_removal(
            &self,
            _program: &InstalledProgram,
            _timeout_secs: u64,
        ) -> Result<RemovalVerification, UninstallError> {
            self.record("verify");
            Ok(RemovalVerification {
                removed: true,
                still_registered: false,
                install_dir_exists: false,
                store_package_present: false,
            })
        }

        async fn scan_residues(
            &self,
            _program: &InstalledProgram,
        ) -> Result<Vec<Trace>, UninstallError> {
            self.record("scan");
            if self.fail_scan {
                return Err(UninstallError::new(
                    UninstallErrorCode::ResidueScanFailed,
                    "scan failed",
                ));
            }
            if self.cancel_scan {
                return Err(UninstallError::new(
                    UninstallErrorCode::UninstallerCancelled,
                    "scan cancelled",
                ));
            }
            Ok(self.traces.clone())
        }

        async fn clean_traces(
            &self,
            _traces: &[Trace],
        ) -> Result<Vec<CleanedTrace>, UninstallError> {
            self.record("clean");
            Ok(vec![CleanedTrace {
                trace_id_hash: 1,
                success: true,
                error: None,
                bytes_freed: 10,
                backup_id: None,
            }])
        }

        async fn invalidate_cache(&self, _program_id: &str) -> Result<(), UninstallError> {
            self.record("invalidate");
            Ok(())
        }
    }

    async fn planned_job(port: &FakePort) -> UninstallJob {
        plan_uninstall(port, "demo-id")
            .await
            .expect("fake plan should succeed")
    }

    #[tokio::test]
    async fn plan_rejects_legacy_program_without_uninstall_command() {
        let mut port = FakePort::new();
        port.program.uninstall_string = None;
        port.program.quiet_uninstall_string = None;

        let error = plan_uninstall(&port, "demo-id")
            .await
            .expect_err("missing uninstaller must fail the plan");

        assert_eq!(error.code, UninstallErrorCode::UninstallerMissing);
        // 计划失败不能留下快照等副作用，避免残留半初始化的卸载任务。
        assert!(!port
            .calls
            .lock()
            .expect("test mutex should not be poisoned")
            .contains(&"snapshot"));
    }

    #[tokio::test]
    async fn plan_rejects_broken_installation_even_with_uninstall_string() {
        let mut port = FakePort::new();
        // 分析器判定失效：卸载命令指向的文件已不存在，标准卸载必然失败。
        port.program.is_broken_installation = true;

        let error = plan_uninstall(&port, "demo-id")
            .await
            .expect_err("broken installation must fail the plan");

        assert_eq!(error.code, UninstallErrorCode::UninstallerMissing);
        assert!(!port
            .calls
            .lock()
            .expect("test mutex should not be poisoned")
            .contains(&"snapshot"));
    }

    #[tokio::test]
    async fn plan_allows_legacy_program_with_uninstall_command() {
        let port = FakePort::new();
        plan_uninstall(&port, "demo-id")
            .await
            .expect("legacy program with uninstall command should plan");
    }

    #[tokio::test]
    async fn execute_uses_strict_resolve_snapshot_precheck_run_verify_scan_order() {
        let port = FakePort::new();
        let mut job = planned_job(&port).await;
        execute_uninstall(&port, &mut job, 1)
            .await
            .expect("fake execute should succeed");
        assert_eq!(
            *port
                .calls
                .lock()
                .expect("test mutex should not be poisoned"),
            vec!["resolve", "snapshot", "resolve", "precheck", "snapshot", "run", "verify", "scan"]
        );
    }

    #[tokio::test]
    async fn progress_callback_receives_each_phase_before_execute_returns() {
        let port = FakePort::new();
        let mut job = planned_job(&port).await;
        let phases = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&phases);

        execute_uninstall_with_progress(&port, &mut job, 1, |event| {
            observed
                .lock()
                .expect("progress mutex should not be poisoned")
                .push(event.phase);
        })
        .await
        .expect("fake execute should succeed");

        assert_eq!(
            *phases
                .lock()
                .expect("progress mutex should not be poisoned"),
            vec![
                crate::application::uninstall::UninstallPhase::RunningUninstaller,
                crate::application::uninstall::UninstallPhase::VerifyingRemoval,
                crate::application::uninstall::UninstallPhase::ScanningResidues,
                crate::application::uninstall::UninstallPhase::AwaitingCleanupConfirmation,
            ]
        );
    }

    #[tokio::test]
    async fn resolve_failure_during_execute_marks_job_failed() {
        #[derive(Clone)]
        struct MissingOnExecutePort(FakePort);

        #[async_trait]
        impl UninstallPort for MissingOnExecutePort {
            async fn resolve_program_by_id(
                &self,
                program_id: &str,
            ) -> Result<InstalledProgram, UninstallError> {
                if self
                    .0
                    .calls
                    .lock()
                    .expect("test mutex should not be poisoned")
                    .contains(&"resolve")
                {
                    return Err(UninstallError::new(
                        UninstallErrorCode::JobNotFound,
                        "程序在执行前已消失",
                    ));
                }
                self.0.resolve_program_by_id(program_id).await
            }
            async fn save_snapshot(
                &self,
                program: &InstalledProgram,
            ) -> Result<(), UninstallError> {
                self.0.save_snapshot(program).await
            }
            async fn ensure_administrator(&self) -> Result<(), UninstallError> {
                self.0.ensure_administrator().await
            }
            async fn run_uninstaller(
                &self,
                program: &InstalledProgram,
                timeout_secs: u64,
            ) -> Result<UninstallerExecution, UninstallError> {
                self.0.run_uninstaller(program, timeout_secs).await
            }
            async fn verify_removal(
                &self,
                program: &InstalledProgram,
                timeout_secs: u64,
            ) -> Result<RemovalVerification, UninstallError> {
                self.0.verify_removal(program, timeout_secs).await
            }
            async fn scan_residues(
                &self,
                program: &InstalledProgram,
            ) -> Result<Vec<Trace>, UninstallError> {
                self.0.scan_residues(program).await
            }
            async fn clean_traces(
                &self,
                traces: &[Trace],
            ) -> Result<Vec<CleanedTrace>, UninstallError> {
                self.0.clean_traces(traces).await
            }
            async fn invalidate_cache(&self, program_id: &str) -> Result<(), UninstallError> {
                self.0.invalidate_cache(program_id).await
            }
        }

        let port = MissingOnExecutePort(FakePort::new());
        let mut job = plan_uninstall(&port, "demo-id")
            .await
            .expect("initial plan should succeed");
        let err = execute_uninstall(&port, &mut job, 1)
            .await
            .expect_err("missing program during execute must return error");
        assert_eq!(err.code, UninstallErrorCode::JobNotFound);
        assert_eq!(
            job.phase,
            crate::application::uninstall::UninstallPhase::Failed
        );
    }

    #[tokio::test]
    async fn scan_failure_does_not_call_cleanup() {
        let mut port = FakePort::new();
        port.fail_scan = true;
        let mut job = planned_job(&port).await;
        assert!(execute_uninstall(&port, &mut job, 1).await.is_err());
        assert!(!port
            .calls
            .lock()
            .expect("test mutex should not be poisoned")
            .contains(&"clean"));
    }

    #[tokio::test]
    async fn only_high_confidence_non_critical_residues_are_selected_by_default() {
        let mut port = FakePort::new();
        port.traces.push(
            Trace::new(
                "Demo".to_string(),
                TraceType::File,
                r"C:\Temp\demo-cache.log".to_string(),
            )
            .with_confidence(Confidence::Medium),
        );
        let mut job = planned_job(&port).await;

        let review = execute_uninstall(&port, &mut job, 1)
            .await
            .expect("fake execute should succeed");

        assert_eq!(
            review.default_selected_ids,
            vec![review.traces[0].id.clone()]
        );
        assert!(!review.default_selected_ids.contains(&review.traces[1].id));
    }

    #[tokio::test]
    async fn cancelled_residue_scan_transitions_to_cancelled() {
        let mut port = FakePort::new();
        port.cancel_scan = true;
        let mut job = planned_job(&port).await;

        let error = execute_uninstall(&port, &mut job, 1)
            .await
            .expect_err("cancelled scan should stop the workflow");

        assert_eq!(error.code, UninstallErrorCode::UninstallerCancelled);
        assert_eq!(
            job.phase,
            crate::application::uninstall::UninstallPhase::Cancelled
        );
    }

    #[tokio::test]
    async fn unknown_trace_id_is_rejected_without_touching_clean_port() {
        let port = FakePort::new();
        let mut job = planned_job(&port).await;
        execute_uninstall(&port, &mut job, 1)
            .await
            .expect("fake execute should succeed");
        let error = clean_uninstall_residues(
            &port,
            &mut job,
            CleanupSelection {
                trace_ids: vec!["not-in-plan".to_string()],
                confirm: true,
            },
        )
        .await
        .expect_err("unknown trace must be rejected");
        assert_eq!(error.code, UninstallErrorCode::TraceNotInPlan);
        assert!(!port
            .calls
            .lock()
            .expect("test mutex should not be poisoned")
            .contains(&"clean"));
    }

    #[tokio::test]
    async fn cleanup_preserves_result_details_for_historical_reports() {
        let port = FakePort::new();
        let mut job = planned_job(&port).await;
        execute_uninstall(&port, &mut job, 1)
            .await
            .expect("fake execute should succeed");
        let trace_id = job.snapshot.traces[0].id.clone();

        clean_uninstall_residues(
            &port,
            &mut job,
            CleanupSelection {
                trace_ids: vec![trace_id],
                confirm: true,
            },
        )
        .await
        .expect("fake cleanup should succeed");

        assert_eq!(job.cleanup_results.len(), 1);
        assert_eq!(job.cleanup_results[0].path, r"C:\Demo.leftover");
        assert!(job.cleanup_results[0].success);
        assert_eq!(job.cleanup_results[0].bytes_freed, 10);
        assert_eq!(
            job.outcome.as_ref().map(|outcome| outcome.bytes_freed),
            Some(10)
        );
    }

    #[derive(Clone)]
    struct FlakyCleanPort {
        base: FakePort,
        fail_second_once: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl UninstallPort for FlakyCleanPort {
        async fn resolve_program_by_id(
            &self,
            program_id: &str,
        ) -> Result<InstalledProgram, UninstallError> {
            self.base.resolve_program_by_id(program_id).await
        }
        async fn save_snapshot(&self, program: &InstalledProgram) -> Result<(), UninstallError> {
            self.base.save_snapshot(program).await
        }
        async fn ensure_administrator(&self) -> Result<(), UninstallError> {
            self.base.ensure_administrator().await
        }
        async fn run_uninstaller(
            &self,
            program: &InstalledProgram,
            timeout_secs: u64,
        ) -> Result<UninstallerExecution, UninstallError> {
            self.base.run_uninstaller(program, timeout_secs).await
        }
        async fn verify_removal(
            &self,
            program: &InstalledProgram,
            timeout_secs: u64,
        ) -> Result<RemovalVerification, UninstallError> {
            self.base.verify_removal(program, timeout_secs).await
        }
        async fn scan_residues(
            &self,
            program: &InstalledProgram,
        ) -> Result<Vec<Trace>, UninstallError> {
            self.base.scan_residues(program).await
        }
        async fn clean_traces(
            &self,
            traces: &[Trace],
        ) -> Result<Vec<CleanedTrace>, UninstallError> {
            let should_fail = self
                .fail_second_once
                .swap(false, std::sync::atomic::Ordering::SeqCst);
            Ok(traces
                .iter()
                .enumerate()
                .map(|(index, _)| {
                    if should_fail && index == 1 {
                        CleanedTrace {
                            trace_id_hash: index as u64,
                            success: false,
                            error: Some("测试模拟失败".to_string()),
                            bytes_freed: 0,
                            backup_id: None,
                        }
                    } else {
                        CleanedTrace {
                            trace_id_hash: index as u64,
                            success: true,
                            error: None,
                            bytes_freed: 100,
                            backup_id: None,
                        }
                    }
                })
                .collect())
        }
        async fn invalidate_cache(&self, program_id: &str) -> Result<(), UninstallError> {
            self.base.invalidate_cache(program_id).await
        }
    }

    #[tokio::test]
    async fn partial_cleanup_failure_returns_to_review_and_allows_retry_or_skip() {
        let mut base = FakePort::new();
        base.traces.push(
            Trace::new(
                "Demo".to_string(),
                TraceType::RegistryValue,
                r"HKCU\Software\Demo\FailedOnce".to_string(),
            )
            .with_confidence(Confidence::High),
        );
        base.traces.push(
            Trace::new(
                "Demo".to_string(),
                TraceType::File,
                r"C:\Demo.unselected".to_string(),
            )
            .with_confidence(Confidence::Low),
        );

        let port = FlakyCleanPort {
            base: base.clone(),
            fail_second_once: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        let mut job = plan_uninstall(&port, "demo-id")
            .await
            .expect("plan should succeed");
        execute_uninstall(&port, &mut job, 1)
            .await
            .expect("execute should succeed");
        let first_two = vec![
            job.snapshot.traces[0].id.clone(),
            job.snapshot.traces[1].id.clone(),
        ];
        let unselected_id = job.snapshot.traces[2].id.clone();

        // 第一轮：第 1 项成功、第 2 项失败 -> 必须退回 AwaitingCleanupConfirmation，不能锁死在 Failed
        let first = clean_uninstall_residues(
            &port,
            &mut job,
            CleanupSelection {
                trace_ids: first_two.clone(),
                confirm: true,
            },
        )
        .await
        .expect("partial failure should return outcome instead of locking state");
        assert!(!first.success);
        assert_eq!(
            job.phase,
            crate::application::uninstall::UninstallPhase::AwaitingCleanupConfirmation
        );
        // 第 1 项已移除，第 2 项（失败）和第 3 项（未选中）必须都在剩余列表里
        assert_eq!(job.residue_review.traces.len(), 2);
        assert!(job
            .residue_review
            .traces
            .iter()
            .any(|trace| trace.id == first_two[1]));
        assert!(job
            .residue_review
            .traces
            .iter()
            .any(|trace| trace.id == unselected_id));

        // 第二轮重试失败项：应该成功进入 Completed，并累计两轮清理结果
        let second = clean_uninstall_residues(
            &port,
            &mut job,
            CleanupSelection {
                trace_ids: vec![first_two[1].clone()],
                confirm: true,
            },
        )
        .await
        .expect("retry should succeed");
        assert!(second.success);
        assert_eq!(
            job.phase,
            crate::application::uninstall::UninstallPhase::Completed
        );
        assert_eq!(second.traces_cleaned, 2);
        assert_eq!(second.traces_found, 3);
        assert_eq!(second.bytes_freed, 200);

        // 对照：部分失败后点击“跳过清理”（空选择）也必须直接完成并保留已清理计数
        let skip_port = FlakyCleanPort {
            base,
            fail_second_once: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        };
        let mut skip_job = plan_uninstall(&skip_port, "demo-id")
            .await
            .expect("plan should succeed");
        execute_uninstall(&skip_port, &mut skip_job, 1)
            .await
            .expect("execute should succeed");
        let ids = vec![
            skip_job.snapshot.traces[0].id.clone(),
            skip_job.snapshot.traces[1].id.clone(),
        ];
        let _ = clean_uninstall_residues(
            &skip_port,
            &mut skip_job,
            CleanupSelection {
                trace_ids: ids,
                confirm: true,
            },
        )
        .await
        .expect("partial failure");
        let skipped = clean_uninstall_residues(
            &skip_port,
            &mut skip_job,
            CleanupSelection {
                trace_ids: Vec::new(),
                confirm: true,
            },
        )
        .await
        .expect("skip after partial failure should succeed");
        assert!(skipped.success);
        assert_eq!(
            skip_job.phase,
            crate::application::uninstall::UninstallPhase::Completed
        );
        assert_eq!(skipped.traces_cleaned, 1);
        assert_eq!(skipped.traces_found, 3);
    }
}
